use crate::app::{load_durable_tasks, App, AgentEvent, BackgroundTask, MonitorEntry};
use crate::provider::ChatProvider;
use crate::tools_exec;
use omo_core::agents::{self, AgentMode};
use omo_core::config::SubagentDepthLimit;
use omo_core::model;
use omo_core::session::Session;
use omo_core::util;
use serde_json::{json, Value};

fn urlencode(input: &str) -> String {
    let mut out = String::new();
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64_decode(input: &str) -> Option<String> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    let mut i = 0usize;
    while i < clean.len() {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for j in 0..4 {
            let b = *clean.get(i + j)?;
            if b == b'=' {
                pad += 1;
                vals[j] = 0;
            } else if pad > 0 {
                return None;
            } else {
                vals[j] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return None,
                };
            }
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad < 1 {
            out.push((vals[2] << 6) | vals[3]);
        }
        i += 4;
    }
    String::from_utf8(out).ok()
}

pub(crate) fn decode_data_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if meta.to_ascii_lowercase().ends_with(";base64") {
        return base64_decode(payload);
    }
    Some(percent_decode(payload))
}

pub fn tool_web_search(query: &str) -> Result<String, String> {
    let url = format!("https://lite.duckduckgo.com/lite/?q={}", urlencode(query));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(45))
        .build();
    let body = agent
        .get(&url)
        .set("User-Agent", "OhMyOpenCode/5.0 (Rust)")
        .call()
        .map_err(|e| format!("web_search request failed: {e}"))?
        .into_string()
        .map_err(|e| format!("web_search read failed: {e}"))?;
    let stripped = strip_html_min(&body);
    let data_url = format!("data:text/plain,{}", urlencode(&stripped));
    let decoded = decode_data_url(&data_url).unwrap_or(stripped);
    Ok(util::truncate_bytes(&decoded, 8000))
}

fn strip_html_min(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut last_space = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => {
                if ch.is_whitespace() {
                    if !last_space {
                        out.push(' ');
                        last_space = true;
                    }
                } else {
                    out.push(ch);
                    last_space = false;
                }
            }
            _ => {}
        }
    }
    out.trim().to_string()
}

fn bool_arg(args: &Value, key: &str) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn non_empty_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn string_list(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) struct TaskChildPlan {
    pub(crate) session: Session,
    pub(crate) prompt: String,
    pub(crate) agent_id: String,
    pub(crate) description: String,
    pub(crate) is_follow_up: bool,
}

impl App {
    /// Returns the verified hop count from `self.session.id` down to `candidate` (1 for direct child,
    /// 2 for grandchild, etc.), bounded by `HARD_SAFETY_SUBAGENT_DEPTH` and guarded against cycles.
    fn descendant_depth_hops(&self, candidate: &Session) -> Option<usize> {
        if candidate.id == self.session.id {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        seen.insert(candidate.id.clone());
        let mut cursor = candidate.parent_id.clone();
        let mut hops = 0usize;
        while let Some(parent_id) = cursor {
            hops += 1;
            if hops > HARD_SAFETY_SUBAGENT_DEPTH {
                return None;
            }
            if parent_id == self.session.id {
                return Some(hops);
            }
            if !seen.insert(parent_id.clone()) {
                return None;
            }
            match self.store.load(&parent_id) {
                Ok(parent) => cursor = parent.parent_id,
                Err(_) => return None,
            }
        }
        None
    }

    pub(crate) fn plan_task_child(&self, args: &Value, tool_name: &str) -> Result<TaskChildPlan, String> {
        let prompt = str_arg(args, "prompt");
        if prompt.trim().is_empty() {
            return Err(format!("{tool_name}: missing 'prompt'"));
        }
        if self.depth >= HARD_SAFETY_SUBAGENT_DEPTH {
            return Err(format!(
                "Subagent depth safety limit reached ({HARD_SAFETY_SUBAGENT_DEPTH})."
            ));
        }
        if let SubagentDepthLimit::Max(limit) = self.config.subagent_depth {
            if self.depth >= limit {
                return Err(format!(
                    "Subagent depth limit reached ({limit}). Increase \"OMO_SUBAGENT_DEPTH\" to allow nested subagents."
                ));
            }
        }
        let explicit_target = non_empty_arg(args, "agent")
            .or_else(|| non_empty_arg(args, "subagent_type"))
            .or_else(|| non_empty_arg(args, "category"));
        let explicit_agent = match explicit_target {
            Some(target) => {
                let resolved = agents::find_agent(&self.agents, target);
                if let Some(a) = resolved {
                    if a.mode == AgentMode::Primary {
                        return Err(format!("Agent {target} cannot run as a subagent"));
                    }
                }
                Some(resolved.map(|a| a.id.clone()).unwrap_or_else(|| target.to_string()))
            }
            None => None,
        };
        if let Some(raw_model) = non_empty_arg(args, "model") {
            model::resolve_model(raw_model)?;
        }
        let session_id = non_empty_arg(args, "sessionID").or_else(|| non_empty_arg(args, "session_id"));
        if let Some(id) = session_id {
            let mut loaded = self
                .store
                .load(id)
                .map_err(|_| format!("Subagent session not found: {id}"))?;
            let Some(hops) = self.descendant_depth_hops(&loaded) else {
                return Err(format!("Session {id} is not a child of the current session"));
            };
            let verified_depth = loaded.depth.max(self.depth.saturating_add(hops));
            if verified_depth > HARD_SAFETY_SUBAGENT_DEPTH {
                return Err(format!(
                    "Subagent depth safety limit reached ({HARD_SAFETY_SUBAGENT_DEPTH})."
                ));
            }
            loaded.depth = verified_depth;
            let agent_id = match explicit_agent {
                Some(agent_id) => {
                    if loaded.active_agent != agent_id {
                        loaded.active_agent = agent_id.clone();
                        loaded.reasoning = "auto".to_string();
                    }
                    agent_id
                }
                None => loaded.active_agent.clone(),
            };
            let description = match non_empty_arg(args, "description") {
                Some(d) => {
                    loaded.title = d.to_string();
                    d.to_string()
                }
                None => loaded.title.clone(),
            };
            return Ok(TaskChildPlan {
                session: loaded,
                prompt: prompt.to_string(),
                agent_id,
                description,
                is_follow_up: true,
            });
        }
        let agent_id = match explicit_agent {
            Some(id) => id,
            None => {
                let target = if tool_name == "call_omo_agent" { "explore" } else { "unspecified-low" };
                agents::find_agent(&self.agents, target)
                    .map(|a| a.id.clone())
                    .unwrap_or_else(|| target.to_string())
            }
        };
        let description = non_empty_arg(args, "description")
            .map(str::to_string)
            .unwrap_or_else(|| {
                let first_line = prompt
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or(prompt.trim());
                util::truncate_chars(first_line, 60)
            });
        let session = Session::new_child(&self.session, &self.cwd, &agent_id, &description);
        let mut child_prompt = format!("You are a subagent spawned by another session.\n{prompt}");
        for skill in string_list(args, "load_skills") {
            if let Ok(text) = tools_exec::tool_skill(&self.cwd, &skill) {
                child_prompt.push_str("\n\n");
                child_prompt.push_str(&util::truncate_chars(&text, 6000));
            }
        }
        Ok(TaskChildPlan {
            session,
            prompt: child_prompt,
            agent_id,
            description,
            is_follow_up: false,
        })
    }

    pub fn execute_stateful_tool(
        &mut self,
        name: &str,
        args: &Value,
        provider: &dyn ChatProvider,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        on_event: &mut dyn FnMut(AgentEvent),
    ) -> Option<String> {
        let result: Option<Result<String, String>> = match name {
            "create_goal" => {
                let objective = str_arg(args, "objective");
                if objective.trim().is_empty() {
                    Some(Err("create_goal: missing 'objective'".into()))
                } else {
                    Some(Ok(self.session.goal.set(objective)))
                }
            }
            "update_goal" => {
                let status = str_arg(args, "status").to_ascii_lowercase();
                let note = str_arg(args, "note");
                let outcome = match status.as_str() {
                    "complete" | "completed" => {
                        let objective = str_arg(args, "objective");
                        if !objective.trim().is_empty() {
                            self.session.goal.set(objective);
                        }
                        let msg = self.session.goal.complete(note);
                        self.session.automaton.step("goal_complete");
                        on_event(AgentEvent::Status("Goal completed after audit.".to_string()));
                        Ok(msg)
                    }
                    "pause" | "paused" => Ok(self.session.goal.pause()),
                    "resume" | "active" => {
                        let objective = str_arg(args, "objective");
                        if !objective.trim().is_empty() {
                            Ok(self.session.goal.set(objective))
                        } else {
                            Ok(self.session.goal.resume())
                        }
                    }
                    other => Err(format!(
                        "update_goal: invalid status '{other}' (use complete, pause, resume or active)"
                    )),
                };
                Some(outcome)
            }
            "get_goal" => Some(Ok(format!(
                "{}\nobjective: {}\niterations: {}\naudit: {}",
                self.session.goal.status_line(),
                self.session.goal.objective.clone().unwrap_or_else(|| "(none)".into()),
                self.session.goal.iterations,
                if self.session.goal.audit_notes.is_empty() {
                    "(none)".to_string()
                } else {
                    self.session.goal.audit_notes.join(" | ")
                }
            ))),
            "moore_status" => Some(Ok(self.session.automaton.summary())),
            "moore_drive" => {
                let verb = str_arg(args, "verb");
                let arg = str_arg(args, "arg");
                Some(self.session.automaton.drive(verb, arg))
            }
            "memory_add" => {
                let text = str_arg(args, "text");
                let tags = string_list(args, "tags");
                Some(self.memory.add(text, &tags).map(|n| {
                    format!("Saved memory note {}: {}", n.id, n.title)
                }))
            }
            "memory_search" => {
                let query = str_arg(args, "query");
                let hits = self.memory.search(query);
                if hits.is_empty() {
                    Some(Ok(format!("No memory notes match '{query}'.")))
                } else {
                    let lines: Vec<String> = hits
                        .into_iter()
                        .map(|(score, n)| {
                            format!("[{score:.2}] [{}] {}: {}", n.id, n.title, util::truncate_chars(&n.body, 240))
                        })
                        .collect();
                    Some(Ok(lines.join("\n")))
                }
            }
            "memory_list" => Some(Ok(self.memory.render())),
            "todo_write" => {
                let mut todos = Vec::new();
                if let Some(items) = args.get("todos").and_then(|v| v.as_array()) {
                    for (i, item) in items.iter().enumerate() {
                        let content = item
                            .get("content")
                            .or_else(|| item.get("activeForm"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let status = item
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("pending")
                            .to_string();
                        todos.push(omo_core::session::TodoItem {
                            id: i + 1,
                            content,
                            status,
                            active_form: item
                                .get("active_form")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                        });
                    }
                }
                let summary = format!("Updated {} todo(s).", todos.len());
                self.todos = todos;
                self.session.todo = self.todos.clone();
                Some(Ok(summary))
            }
            "task_create" => {
                let subject = str_arg(args, "subject");
                if subject.trim().is_empty() {
                    Some(Err("task_create: missing 'subject'".into()))
                } else {
                    let id = util::unique_id("T");
                    self.durable_tasks.push(crate::app::DurableTask {
                        id: id.clone(),
                        subject: subject.to_string(),
                        description: str_arg(args, "description").to_string(),
                        status: "pending".to_string(),
                        blocked_by: string_list(args, "blocked_by"),
                    });
                    let _ = self.save_tasks();
                    Some(Ok(format!("Created task {id}: {subject}")))
                }
            }
            "task_get" => {
                let id = str_arg(args, "id");
                match self.durable_tasks.iter().find(|t| t.id == id) {
                    Some(t) => Some(Ok(format!(
                        "{} [{}] {} — {} (blockedBy: {})",
                        t.id,
                        t.status,
                        t.subject,
                        t.description,
                        if t.blocked_by.is_empty() { "(none)".into() } else { t.blocked_by.join(",") }
                    ))),
                    None => Some(Err(format!("task_get: no task '{id}'"))),
                }
            }
            "task_list" => {
                if self.durable_tasks.is_empty() {
                    Some(Ok("No durable tasks.".to_string()))
                } else {
                    let lines: Vec<String> = self
                        .durable_tasks
                        .iter()
                        .map(|t| format!("{} [{}] {} {}", t.id, t.status, t.subject, if t.blocked_by.is_empty() { String::new() } else { format!("blockedBy: {}", t.blocked_by.join(",")) }))
                        .collect();
                    Some(Ok(lines.join("\n")))
                }
            }
            "task_update" => {
                let id = str_arg(args, "id").to_string();
                let status = str_arg(args, "status").to_string();
                let description = str_arg(args, "description").to_string();
                match self.durable_tasks.iter_mut().find(|t| t.id == id) {
                    Some(t) => {
                        if !status.is_empty() {
                            t.status = status;
                        }
                        if !description.is_empty() {
                            t.description = description;
                        }
                        let msg = format!("Updated task {} → {}", t.id, t.status);
                        let _ = self.save_tasks();
                        Some(Ok(msg))
                    }
                    None => Some(Err(format!("task_update: no task '{id}'"))),
                }
            }
            "task" | "call_omo_agent" => Some((|| -> Result<String, String> {
                let plan = self.plan_task_child(args, name)?;
                self.subagent_budget.try_consume_spawn()?;
                let agent_spec = agents::find_agent(&self.agents, &plan.agent_id).cloned();
                let agent_id = plan.agent_id.clone();
                let agent_kind = agent_spec
                    .as_ref()
                    .map(|a| a.kind.clone())
                    .unwrap_or_else(|| "agent".to_string());
                let read_only = agent_spec.as_ref().map(|a| a.read_only).unwrap_or(false);
                let session_id = plan.session.id.clone();
                let parent_id = if plan.is_follow_up {
                    plan.session
                        .parent_id
                        .clone()
                        .unwrap_or_else(|| self.session.id.clone())
                } else {
                    self.session.id.clone()
                };
                let parent_thread_id = self.session.effective_thread_id().to_string();
                let parent_seq = self.session.automaton.event_count;
                let depth = if plan.is_follow_up {
                    plan.session.depth.max(self.depth + 1)
                } else {
                    self.depth + 1
                };
                let description = plan.description.clone();
                let raw_prompt = str_arg(args, "prompt").to_string();
                let run_id = util::unique_id("sub");
                let t0 = std::time::Instant::now();
                self.subagents.push(crate::app::SubagentRun {
                    id: run_id.clone(),
                    agent: agent_id.clone(),
                    kind: agent_kind,
                    read_only,
                    prompt: raw_prompt.clone(),
                    status: "running".to_string(),
                    steps: 0,
                    duration_ms: 0,
                    result: String::new(),
                    model: model::only_model().display_name.to_string(),
                    session_id: session_id.clone(),
                    parent_id: parent_id.clone(),
                    description,
                    depth,
                });
                on_event(AgentEvent::Subagent {
                    id: run_id.clone(),
                    agent: agent_id.clone(),
                    status: "running".to_string(),
                    steps: 0,
                    preview: util::truncate_chars(&plan.prompt, 160),
                });
                omo_core::logging::info(
                    "subagent",
                    format!(
                        "start {run_id} agent={agent_id} session={session_id} depth={depth} follow_up={} read_only={read_only}",
                        plan.is_follow_up
                    ),
                );
                let run_idx = self.subagents.len() - 1;
                let mut child = self.child_app(plan.session);
                child.depth = depth;
                child.session.depth = depth;
                child.session.meta.insert("subagent_run_id".into(), run_id.clone());
                child.session.meta.insert("parent_seq".into(), parent_seq.to_string());
                child.session.automaton.set_lineage(
                    Some(parent_thread_id),
                    child
                        .session
                        .parent_id
                        .clone()
                        .or_else(|| Some(parent_id.clone())),
                    Some(parent_seq),
                    Some(run_id.clone()),
                );
                let (outcome, tool_steps, done_steps) = {
                    let subagents = &mut self.subagents;
                    let mut tool_steps = 0usize;
                    let mut done_steps = 0usize;
                    let mut child_sink = |ev: AgentEvent| match ev {
                        AgentEvent::Status(s) => {
                            on_event(AgentEvent::Subagent {
                                id: run_id.clone(),
                                agent: agent_id.clone(),
                                status: "running".to_string(),
                                steps: tool_steps,
                                preview: s,
                            });
                        }
                        AgentEvent::ToolCall { name, arguments } => {
                            tool_steps += 1;
                            if let Some(run) = subagents.get_mut(run_idx) {
                                run.steps = tool_steps;
                            }
                            on_event(AgentEvent::Subagent {
                                id: run_id.clone(),
                                agent: agent_id.clone(),
                                status: "running".to_string(),
                                steps: tool_steps,
                                preview: util::truncate_chars(&format!("{name}: {arguments}"), 240),
                            });
                        }
                        AgentEvent::ToolResult { name, content } => {
                            on_event(AgentEvent::Subagent {
                                id: run_id.clone(),
                                agent: agent_id.clone(),
                                status: "running".to_string(),
                                steps: tool_steps,
                                preview: util::truncate_chars(&format!("{name} → {content}"), 240),
                            });
                        }
                        AgentEvent::Compacted { removed, .. } => {
                            on_event(AgentEvent::Subagent {
                                id: run_id.clone(),
                                agent: agent_id.clone(),
                                status: "running".to_string(),
                                steps: tool_steps,
                                preview: format!("compacted {removed} message(s)"),
                            });
                        }
                        AgentEvent::Subagent { id: nid, agent: nagent, status, steps: nsteps, preview } => {
                            on_event(AgentEvent::Subagent {
                                id: run_id.clone(),
                                agent: agent_id.clone(),
                                status: "running".to_string(),
                                steps: tool_steps,
                                preview: format!("[{nagent}/{nid}] {status} ({nsteps}): {preview}"),
                            });
                        }
                        AgentEvent::Done { steps, .. } => {
                            done_steps += steps;
                        }
                        _ => {}
                    };
                    let res = child.run_with_loop(&plan.prompt, provider, &mut child_sink, cancel);
                    (res, tool_steps, done_steps)
                };
                let grandchildren = std::mem::take(&mut child.subagents);
                self.durable_tasks = load_durable_tasks(&self.cwd);
                self.memory = omo_core::memory::MemoryStore::load(&self.config.paths.memory_dir);
                let ms = t0.elapsed().as_millis() as u64;
                let steps = if done_steps == 0 { tool_steps } else { done_steps };
                match outcome {
                    Ok(text) => {
                        if let Some(run) = self.subagents.get_mut(run_idx) {
                            run.status = "completed".to_string();
                            run.steps = steps;
                            run.duration_ms = ms;
                            run.result = util::truncate_chars(&text, 12_000);
                        }
                        self.subagents.extend(grandchildren);
                        on_event(AgentEvent::Subagent {
                            id: run_id.clone(),
                            agent: agent_id.clone(),
                            status: "completed".to_string(),
                            steps,
                            preview: util::truncate_chars(&text, 240),
                        });
                        omo_core::logging::timed("subagent", &format!("subagent.{agent_id}"), ms);
                        if bool_arg(args, "run_in_background") {
                            let id = util::unique_id("bg");
                            self.background.insert(
                                id.clone(),
                                BackgroundTask {
                                    id: id.clone(),
                                    description: format!("{agent_id}: {}", util::truncate_chars(&raw_prompt, 80)),
                                    status: "completed".to_string(),
                                    result: Some(text.clone()),
                                },
                            );
                            Ok(format!(
                                "Background task {id} completed synchronously in this build (single-process runner). sessionID: {session_id}\n\n{text}"
                            ))
                        } else {
                            Ok(format!(
                                "Subagent {agent_id} finished (sessionID: {session_id}).\n\n{text}"
                            ))
                        }
                    }
                    Err(e) => {
                        let status = if e == "Stopped by user." { "cancelled" } else { "error" };
                        if let Some(run) = self.subagents.get_mut(run_idx) {
                            run.status = status.to_string();
                            run.steps = steps;
                            run.duration_ms = ms;
                            run.result = format!("Error: {e}");
                        }
                        self.subagents.extend(grandchildren);
                        on_event(AgentEvent::Subagent {
                            id: run_id.clone(),
                            agent: agent_id.clone(),
                            status: status.to_string(),
                            steps,
                            preview: util::truncate_chars(&e, 200),
                        });
                        omo_core::logging::warn("subagent", format!("{run_id} {agent_id} failed after {ms}ms: {e}"));
                        Err(format!("subagent '{agent_id}' failed: {e}"))
                    }
                }
            })()),
            "background_output" => {
                let id = str_arg(args, "task_id");
                match self.background.get(id) {
                    Some(t) => Some(Ok(format!(
                        "{} [{}] {}\n{}",
                        t.id,
                        t.status,
                        t.description,
                        t.result.clone().unwrap_or_else(|| "(no result yet)".into())
                    ))),
                    None => Some(Err(format!("background_output: no task '{id}'"))),
                }
            }
            "background_cancel" => {
                let id = str_arg(args, "task_id");
                match self.background.get_mut(id) {
                    Some(t) => {
                        t.status = "cancelled".to_string();
                        Some(Ok(format!("Cancelled background task {id}.")))
                    }
                    None => Some(Err(format!("background_cancel: no task '{id}'"))),
                }
            }
            "skill_mcp" => Some(Ok(
                "No skill-embedded MCP servers are configured in this install."
                    .to_string(),
            )),
            "session_list" => {
                let list = self.store.list();
                if list.is_empty() {
                    Some(Ok("No persisted sessions.".to_string()))
                } else {
                    let lines: Vec<String> = list
                        .into_iter()
                        .take(args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize)
                        .map(|s| format!("{} | {} | {} msgs | {} | {}", s.id, s.title, s.messages, util::format_unix(s.updated_at), s.cwd))
                        .collect();
                    Some(Ok(lines.join("\n")))
                }
            }
            "session_read" => {
                let id = str_arg(args, "session_id");
                match self.store.load(id) {
                    Ok(s) => {
                        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
                        let start = s.messages.len().saturating_sub(limit);
                        let lines: Vec<String> = s
                            .messages
                            .iter()
                            .skip(start)
                            .map(|m| format!("[{}] {}", m.role, util::truncate_chars(&m.content, 800)))
                            .collect();
                        Some(Ok(lines.join("\n")))
                    }
                    Err(e) => Some(Err(e)),
                }
            }
            "session_search" => {
                let query = str_arg(args, "query").to_ascii_lowercase();
                let terms: Vec<String> = query
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|t| t.len() > 1)
                    .map(str::to_string)
                    .collect();
                if terms.is_empty() {
                    Some(Err("session_search: empty query".into()))
                } else {
                    let mut hits = Vec::new();
                    for summary in self.store.list() {
                        if let Ok(s) = self.store.load(&summary.id) {
                            for m in &s.messages {
                                let hay = m.content.to_ascii_lowercase();
                                if terms.iter().any(|t| hay.contains(t)) {
                                    hits.push(format!("{} [{}]: {}", s.id, m.role, util::truncate_chars(m.content.trim(), 240)));
                                    if hits.len() >= 20 {
                                        break;
                                    }
                                }
                            }
                        }
                        if hits.len() >= 20 {
                            break;
                        }
                    }
                    Some(Ok(if hits.is_empty() { "No session matches.".to_string() } else { hits.join("\n") }))
                }
            }
            "session_info" => {
                let raw_id = str_arg(args, "session_id");
                let loaded = if raw_id.trim().is_empty() {
                    Ok(self.session.clone())
                } else {
                    self.store.load(raw_id)
                };
                match loaded {
                    Ok(s) => Some(Ok(format!(
                        "session {} '{}'\ncwd: {}\ncreated: {}\nupdated: {}\nmessages: {}\nchars: {}\ngoal: {}\nautomaton: {} events, state {}\nmodel: {}",
                        s.id, s.title, s.cwd, util::format_unix(s.created_at), util::format_unix(s.updated_at), s.messages.len(), s.char_count(), s.goal.status_line(), s.automaton.event_count, s.automaton.state.as_str(), s.model_id
                    ))),
                    Err(e) => Some(Err(e)),
                }
            }
            "lsp_status" => {
                let mut lines = Vec::new();
                for (bin, args) in [
                    ("rust-analyzer", vec!["--version"]),
                    ("clangd", vec!["--version"]),
                    ("typescript-language-server", vec!["--version"]),
                ] {
                    let mut found = None;
                    for candidate in lsp_probe_candidates(bin) {
                        if let Some(version) = probe_tool_version(&candidate, &args) {
                            found = Some(format!("{bin}: available — {version}"));
                            break;
                        }
                    }
                    lines.push(found.unwrap_or_else(|| format!("{bin}: not installed")));
                }
                Some(Ok(lines.join("\n")))
            }
            "lsp_diagnostics" => {
                let path = str_arg(args, "path");
                if path.ends_with(".rs") && self.cwd.join("Cargo.toml").is_file() {
                    match util::hidden_command("cargo")
                        .args(["check", "--quiet", "--message-format", "short"])
                        .current_dir(&self.cwd)
                        .output()
                    {
                        Ok(o) => {
                            let text = format!(
                                "{}{}",
                                String::from_utf8_lossy(&o.stdout),
                                String::from_utf8_lossy(&o.stderr)
                            );
                            let trimmed = text.trim();
                            Some(Ok(if trimmed.is_empty() {
                                "cargo check: clean".to_string()
                            } else {
                                util::truncate_bytes(trimmed, 8000)
                            }))
                        }
                        Err(e) => Some(Err(format!("cargo check failed to start: {e}"))),
                    }
                } else {
                    Some(Ok("No language server is attached for this file. For Rust files in a Cargo workspace, lsp_diagnostics runs cargo check.".to_string()))
                }
            }
            "lsp_rename" | "lsp_find_references" | "lsp_symbols" => Some(Ok(
                "No live language-server session is attached in this build. Use grep/glob/read for symbol navigation, or lsp_diagnostics for Rust cargo check."
                    .to_string(),
            )),
            "ast_grep_search" => {
                let pattern = str_arg(args, "pattern");
                let path = if str_arg(args, "path").is_empty() { "." } else { str_arg(args, "path") };
                match find_sg() {
                    Some(bin) => match ast_grep_command(&bin, pattern, None, path)
                        .current_dir(&self.cwd)
                        .output()
                    {
                        Ok(o) => Some(Ok(util::truncate_bytes(&format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), 8000))),
                        Err(e) => Some(Err(format!("ast-grep failed: {e}"))),
                    },
                    None => Some(Ok("ast-grep (`sg`) is not installed. Install it or use grep for literal patterns.".to_string())),
                }
            }
            "ast_grep_replace" => {
                let pattern = str_arg(args, "pattern");
                let rewrite = str_arg(args, "rewrite");
                let path = if str_arg(args, "path").is_empty() { "." } else { str_arg(args, "path") };
                match find_sg() {
                    Some(bin) => match ast_grep_command(&bin, pattern, Some(rewrite), path)
                        .current_dir(&self.cwd)
                        .output()
                    {
                        Ok(o) => Some(Ok(util::truncate_bytes(&format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), 8000))),
                        Err(e) => Some(Err(format!("ast-grep rewrite failed: {e}"))),
                    },
                    None => Some(Ok("ast-grep (`sg`) is not installed.".to_string())),
                }
            }
            "web_search" => {
                let query = str_arg(args, "query");
                if query.trim().is_empty() {
                    Some(Err("web_search: missing 'query'".into()))
                } else {
                    Some(tool_web_search(query))
                }
            }
            "computer" => {
                let action = str_arg(args, "action");
                let engine = crate::app::find_computer_engine();
                let enabled = self.plugins.is_enabled("plugin-computer-use");
                Some(Ok(format!(
                    "computer engine: {} | plugin: {} | action '{}' accepted only by the interactive OmO desktop engine (run /computer status). Native input requires OS permissions and the OmO Native runtime.",
                    match engine { Some(p) => format!("ready at {}", p.display()), None => "not found".into() },
                    if enabled { "enabled" } else { "disabled" },
                    if action.is_empty() { "status" } else { action }
                )))
            }
            "team_create" => {
                self.team.goal = Some(str_arg(args, "goal").to_string());
                let members = string_list(args, "members");
                self.team.members = if members.is_empty() { vec!["lead".into()] } else { members };
                Some(Ok(format!(
                    "Team created for '{}' with {} member(s): {}",
                    str_arg(args, "goal"),
                    self.team.members.len(),
                    self.team.members.join(", ")
                )))
            }
            "team_send" => {
                let member = str_arg(args, "member");
                let message = str_arg(args, "message");
                if !self.team.members.iter().any(|m| m == member) {
                    Some(Err(format!("team_send: unknown member '{member}'")))
                } else {
                    self.team.messages.push(format!("to {member}: {message}"));
                    Some(Ok(format!("Message queued for {member}.")))
                }
            }
            "team_status" => Some(Ok(format!(
                "Team goal: {}\nMembers: {}\nMessages: {}",
                self.team.goal.clone().unwrap_or_else(|| "(none)".into()),
                self.team.members.join(", "),
                self.team.messages.len()
            ))),
            "monitor_start" => {
                let id = util::unique_id("mon");
                self.monitors.insert(
                    id.clone(),
                    MonitorEntry {
                        id: id.clone(),
                        description: str_arg(args, "description").to_string(),
                        command: str_arg(args, "command").to_string(),
                        filter: str_arg(args, "filter").to_string(),
                        status: "armed".to_string(),
                    },
                );
                Some(Ok(format!("Monitor {id} armed: {}", str_arg(args, "description"))))
            }
            "monitor_status" => {
                if self.monitors.is_empty() {
                    Some(Ok("No monitors armed.".to_string()))
                } else {
                    let lines: Vec<String> = self
                        .monitors
                        .values()
                        .map(|m| format!("{} [{}] {} :: {}", m.id, m.status, m.description, util::truncate_chars(&m.command, 100)))
                        .collect();
                    Some(Ok(lines.join("\n")))
                }
            }
            "monitor_stop" => {
                let id = str_arg(args, "id");
                Some(Ok(if self.monitors.remove(id).is_some() {
                    format!("Monitor {id} stopped.")
                } else {
                    format!("monitor_stop: no monitor '{id}'")
                }))
            }
            "openclaw_send" => Some(Ok(
                "OpenClaw bridge is not configured in this install. Enable plugin-openclaw and add its credentials to send messages."
                    .to_string(),
            )),
            _ => None,
        };
        result.map(|r| r.unwrap_or_else(|e| format!("Error: {e}")))
    }

    pub fn run_direct_subagent(
        &mut self,
        agent_arg: &str,
        prompt: &str,
        provider: &dyn ChatProvider,
        on_event: &mut dyn FnMut(AgentEvent),
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<String, String> {
        if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
            return Err("Stopped by user.".to_string());
        }
        if !self.plugins.is_tool_enabled("task") {
            return Err("Subagents are disabled: enable the plugin with /plugin enable plugin-subagents".to_string());
        }
        let args = json!({"subagent_type": agent_arg, "prompt": prompt});
        match self.execute_stateful_tool("task", &args, provider, cancel, on_event) {
            Some(r) if r.starts_with("Error:") => Err(r),
            Some(r) => Ok(r),
            None => Err(format!("subagent role '{agent_arg}' is unavailable")),
        }
    }
}

pub(crate) const HARD_SAFETY_SUBAGENT_DEPTH: usize = 16;

fn lsp_probe_candidates(bin: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        if bin == "typescript-language-server" {
            return vec![format!("{bin}.cmd"), bin.to_string()];
        }
    }
    vec![bin.to_string()]
}

fn probe_tool_version(candidate: &str, args: &[&str]) -> Option<String> {
    let parse = |o: std::process::Output| -> Option<String> {
        if o.status.success() {
            Some(
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string(),
            )
        } else {
            None
        }
    };
    if let Ok(o) = util::hidden_command(candidate).args(args).output() {
        if let Some(v) = parse(o) {
            return Some(v);
        }
    }
    #[cfg(windows)]
    if candidate.ends_with(".cmd") || candidate.ends_with(".bat") {
        if let Ok(o) = util::hidden_command("cmd")
            .arg("/C")
            .arg(candidate)
            .args(args)
            .output()
        {
            if let Some(v) = parse(o) {
                return Some(v);
            }
        }
    }
    let _ = args;
    None
}

fn find_sg() -> Option<String> {
    for bin in ["sg", "ast-grep"] {
        if util::hidden_command(bin).arg("--version").output().map(|o| o.status.success()).unwrap_or(false) {
            return Some(bin.to_string());
        }
    }
    None
}

fn ast_grep_command(bin: &str, pattern: &str, rewrite: Option<&str>, path: &str) -> std::process::Command {
    let mut cmd = util::hidden_command(bin);
    cmd.arg("run").arg("-p").arg(pattern);
    if let Some(rewrite) = rewrite {
        cmd.arg("-r").arg(rewrite).arg("--update-all");
    }
    cmd.arg("--").arg(path);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_data_urls_locally() {
        assert_eq!(
            decode_data_url("data:text/plain,hello%20caf%C3%A9%20%E2%80%94").as_deref(),
            Some("hello café —")
        );
        assert_eq!(
            decode_data_url("data:text/plain;base64,aGVsbG8=").as_deref(),
            Some("hello")
        );
        assert!(decode_data_url("https://example.com").is_none());
    }

    #[test]
    fn ast_grep_command_places_double_dash_before_path() {
        let search: Vec<String> = ast_grep_command("sg", "foo", None, "-p")
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(search, ["run", "-p", "foo", "--", "-p"]);
        let replace: Vec<String> = ast_grep_command("sg", "foo", Some("bar"), ".")
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            replace,
            ["run", "-p", "foo", "-r", "bar", "--update-all", "--", "."]
        );
    }

    #[test]
    fn typescript_lsp_probe_includes_cmd_shim_on_windows() {
        let candidates = lsp_probe_candidates("typescript-language-server");
        #[cfg(windows)]
        assert_eq!(candidates[0], "typescript-language-server.cmd");
        #[cfg(not(windows))]
        assert_eq!(candidates[0], "typescript-language-server");
        assert_eq!(lsp_probe_candidates("rust-analyzer"), vec!["rust-analyzer"]);
    }
}
