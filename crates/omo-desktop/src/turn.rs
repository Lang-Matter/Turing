use crate::{first_chars, plural, workspace_arg, AgentEvent, App, ChatMessage, ChatProvider, OmoDesktopApp, RunState, SessionPick, WorkerJob, WorkerMsg, MODEL_LABEL};
use omo_desktop::tabs::save_workspace_threads_atomic;
use omo_desktop::threads::{
    load_session_thread_meta, save_session_thread_meta, HarnessKind, QueuedFollowUp,
};
use omo_desktop::ui_state::{
    append_live_text, finish_live_tool_result, push_live_tool_call, set_live_assistant_text,
    ErrorBannerState, LiveSubagent,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, TryRecvError};
use std::sync::Arc;

impl OmoDesktopApp {
    pub(crate) fn start_worker_retry(&mut self, prompt: String) {
        let active = self.active.clone();
        self.spawn_job(active, WorkerJob::Turn { prompt, retry: true });
    }

    pub(crate) fn spawn_new_depth0_session(&mut self, thread_id: String, prompt: String, harness: HarnessKind) -> Option<String> {
        let thread_title = self
            .workspace_threads
            .get(&thread_id)
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "New thread".to_string());
        let next_order = self.next_root_order();
        match App::open(&workspace_arg(), SessionPick::Blank) {
            Ok(mut app) => {
                app.session.title = first_chars(&prompt, 48);
                save_session_thread_meta(&mut app.session.meta, &thread_id, &thread_title, next_order, harness);
                let id = app.session.id.clone();
                let _ = app.save();
                self.session_meta_cache.insert(id.clone(), (app.session.updated_at, false));
                self.apps.insert(id.clone(), app);
                self.workspace_threads.rename_if_default(&thread_id, &prompt, omo_core::util::now_unix());
                let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
                self.active = id.clone();
                self.follow = true;
                self.expanded_sessions.insert(id.clone());
                self.refresh();
                self.spawn_job(id.clone(), WorkerJob::Turn { prompt, retry: false });
                Some(id)
            }
            Err(e) => {
                self.push_toast(format!("Could not spawn new session: {e}"));
                None
            }
        }
    }

    pub(crate) fn queue_follow_up(&mut self, session: &str, item: QueuedFollowUp) {
        self.queued_by.entry(session.to_string()).or_default().push(item);
    }

    pub(crate) fn queued_for(&self, session: &str) -> &[QueuedFollowUp] {
        self.queued_by.get(session).map(Vec::as_slice).unwrap_or(&[])
    }

    #[allow(dead_code)]
    pub(crate) fn remove_queued(&mut self, session: &str, idx: usize) {
        if let Some(q) = self.queued_by.get_mut(session) {
            if idx < q.len() {
                q.remove(idx);
            }
            if q.is_empty() {
                self.queued_by.remove(session);
            }
        }
    }

    pub(crate) fn pop_next_queued(&mut self, session: &str) -> Option<QueuedFollowUp> {
        let q = self.queued_by.get_mut(session)?;
        if q.is_empty() {
            self.queued_by.remove(session);
            return None;
        }
        let item = q.remove(0);
        if q.is_empty() {
            self.queued_by.remove(session);
        }
        Some(item)
    }

    pub(crate) fn dispatch_next_queued(&mut self, sid: &str) {
        if self.runs.contains_key(sid) {
            return;
        }
        while let Some(item) = self.pop_next_queued(sid) {
            match item {
                QueuedFollowUp::Prompt(text) if text.trim_start().starts_with('/') => {
                    // Target-aware slash dispatch works even when this session is not the
                    // active tab anymore.
                    self.exec_slash_for(sid, &text);
                    if self.runs.contains_key(sid) {
                        break;
                    }
                    continue;
                }
                QueuedFollowUp::Prompt(text) => {
                    self.spawn_job(sid.to_string(), WorkerJob::Turn { prompt: text, retry: false });
                    break;
                }
                QueuedFollowUp::SubagentFollowUp {
                    child_session_id,
                    agent,
                    prompt,
                } => {
                    self.spawn_job(
                        sid.to_string(),
                        WorkerJob::SubagentFollowUp {
                            child_session_id,
                            agent,
                            prompt,
                        },
                    );
                    break;
                }
            }
        }
    }

    pub(crate) fn spawn_job(&mut self, session: String, job: WorkerJob) {
        if self.runs.contains_key(&session) {
            match job {
                WorkerJob::Turn { prompt, retry: false } if !prompt.trim().is_empty() => {
                    let preview = first_chars(&prompt, 64);
                    self.queue_follow_up(&session, QueuedFollowUp::Prompt(prompt));
                    let msg = format!("Session busy — queued follow-up: {preview}");
                    if session == self.active {
                        self.events.push(msg);
                        self.push_toast("Session busy — queued follow-up.");
                    } else {
                        self.events_by.entry(session).or_default().push(msg);
                    }
                }
                WorkerJob::SubagentFollowUp {
                    child_session_id,
                    agent,
                    prompt,
                } if !prompt.trim().is_empty() => {
                    let preview = first_chars(&prompt, 64);
                    self.queue_follow_up(
                        &session,
                        QueuedFollowUp::SubagentFollowUp {
                            child_session_id,
                            agent: agent.clone(),
                            prompt,
                        },
                    );
                    let msg = format!("Session busy — queued reply to {agent}: {preview}");
                    if session == self.active {
                        self.events.push(msg);
                        self.push_toast(format!("Session busy — queued reply to {agent}."));
                    } else {
                        self.events_by.entry(session).or_default().push(msg);
                    }
                }
                _ => {
                    let msg = "This session already has a turn running — switch to another session to work in parallel.".to_string();
                    if session == self.active {
                        self.events.push(msg);
                    } else {
                        self.events_by.entry(session).or_default().push(msg);
                    }
                }
            }
            return;
        }
        let is_active = session == self.active;
        let Some(mut app) = self.apps.remove(&session) else {
            let msg = "Session unavailable — press Retry or restart the app.".to_string();
            if is_active {
                self.error_state.record_failure(msg.clone(), None);
                self.toast = Some((msg, std::time::Instant::now()));
            } else {
                self.session_last.insert(session.clone(), (Some(msg), None));
            }
            return;
        };
        let prompt_for_run = match &job {
            WorkerJob::Turn { prompt, .. } => Some(prompt.clone()),
            _ => None,
        };
        let run_harness = load_session_thread_meta(&app.session.meta).harness;
        let run_title = if let WorkerJob::Turn { prompt, .. } = &job {
            if app.session.title == "New session" && !prompt.trim().is_empty() {
                first_chars(prompt, 48)
            } else {
                app.session.title.clone()
            }
        } else {
            app.session.title.clone()
        };
        let initial_status = match &job {
            WorkerJob::Turn { prompt, retry: false } => {
                if is_active {
                    if let Some(snap) = self.snapshot.as_mut() {
                        snap.messages.push(ChatMessage::user(prompt.clone()));
                        if snap.session_title == "New session" && !run_title.is_empty() {
                            snap.session_title = run_title.clone();
                            if let Some(entry) = snap.sessions.iter_mut().find(|s| s.id == snap.session_id) {
                                entry.title = run_title.clone();
                            }
                        }
                    }
                    self.error_state.clear_on_start();
                }
                format!("Thinking with {}...", MODEL_LABEL)
            }
            WorkerJob::Turn { retry: true, .. } => {
                if is_active {
                    self.error_state.clear_on_start();
                }
                format!("Retrying with {}...", MODEL_LABEL)
            }
            WorkerJob::Subagent { agent, prompt } => {
                if is_active {
                    self.error_state.clear_on_start();
                }
                self.live_registry.insert_pending(
                    &session,
                    agent.clone(),
                    first_chars(prompt, 160),
                );
                format!("Subagent {agent} running with {}...", MODEL_LABEL)
            }
            WorkerJob::SubagentFollowUp { agent, prompt, .. } => {
                if is_active {
                    self.error_state.clear_on_start();
                }
                self.live_registry.insert_pending(
                    &session,
                    agent.clone(),
                    first_chars(prompt, 160),
                );
                format!("Replying to {agent} with {}...", MODEL_LABEL)
            }
            WorkerJob::Compact { .. } => "Compacting transcript...".to_string(),
        };
        if is_active {
            self.status = initial_status.clone();
        }
        if let WorkerJob::Turn { prompt, retry: false } = &job {
            let line = format!("> {prompt}");
            if is_active {
                self.events.push(line);
            } else {
                self.events_by.entry(session.clone()).or_default().push(line);
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel::<WorkerMsg>();
        self.runs.insert(
            session.clone(),
            RunState {
                rx,
                cancel: cancel.clone(),
                started: std::time::Instant::now(),
                status: initial_status.clone(),
                title: run_title,
                live_stream: String::new(),
                live_tool: None,
                live_segments: Vec::new(),
                prompt: prompt_for_run,
                harness: run_harness,
            },
        );
        let job_name = match &job {
            WorkerJob::Turn { retry: false, .. } => "turn",
            WorkerJob::Turn { retry: true, .. } => "retry",
            WorkerJob::Subagent { .. } => "subagent",
            WorkerJob::SubagentFollowUp { .. } => "subagent_followup",
            WorkerJob::Compact { .. } => "compact",
        };
        omo_core::logging::info("worker", format!("spawn session={session} job={job_name}"));
        let session_id = app.session.id.clone();
        let tx_events = tx.clone();
        std::thread::spawn(move || {
            let provider = match app.provider() {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(WorkerMsg::Done(Box::new(app), Err(e)));
                    return;
                }
            };
            let mut callback = |event: AgentEvent| {
                let _ = tx_events.send(WorkerMsg::Event(event));
            };
            let work = std::panic::AssertUnwindSafe(|| match job {
                WorkerJob::Turn { prompt, retry: false } => {
                    app.run_with_loop(&prompt, &provider as &dyn ChatProvider, &mut callback, Some(cancel.as_ref()))
                }
                WorkerJob::Turn { prompt, retry: true } => {
                    app.retry_turn_cancellable(&prompt, &provider as &dyn ChatProvider, &mut callback, Some(cancel.as_ref()))
                }
                WorkerJob::Subagent { agent, prompt } => {
                    app.run_direct_subagent(&agent, &prompt, &provider as &dyn ChatProvider, &mut callback, Some(cancel.as_ref()))
                }
                WorkerJob::SubagentFollowUp { child_session_id, agent, prompt } => {
                    if !app.plugins.is_tool_enabled("task") {
                        Err("Subagents are disabled: enable the plugin with /plugin enable plugin-subagents".to_string())
                    } else {
                        let args = serde_json::json!({
                            "session_id": child_session_id,
                            "agent": agent,
                            "prompt": prompt,
                        });
                        match app.execute_stateful_tool("task", &args, &provider as &dyn ChatProvider, Some(cancel.as_ref()), &mut callback) {
                            Some(r) if r.starts_with("Error:") => Err(r),
                            Some(r) => Ok(r),
                            None => Err(format!("subagent role '{agent}' is unavailable")),
                        }
                    }
                }
                WorkerJob::Compact { keep } => {
                    let mut sink = |ev: AgentEvent| callback(ev);
                    Ok(app.compact_now(keep, &mut sink))
                }
            });
            let result = match std::panic::catch_unwind(work) {
                Ok(r) => r,
                Err(payload) => {
                    let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                        s.to_string()
                    } else if let Some(s) = payload.downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "unknown panic".to_string()
                    };
                    app.repair_dangling_tool_calls();
                    let _ = app.save();
                    omo_core::logging::error("worker", format!("panic in session {session_id}: {msg}"));
                    Err(format!("Worker panicked while running the turn: {msg}"))
                }
            };
            let _ = tx.send(WorkerMsg::Done(Box::new(app), result));
        });
    }

    pub(crate) fn request_stop(&mut self) {
        if let Some(run) = self.runs.get_mut(&self.active) {
            run.cancel.store(true, Ordering::Relaxed);
            run.status = "Stopping...".to_string();
            self.status = "Stopping...".to_string();
        }
    }

    pub(crate) fn poll_worker(&mut self) {
        let run_ids: Vec<String> = self.runs.keys().cloned().collect();
        let mut finished: Vec<(String, Box<App>, Result<String, String>)> = Vec::new();
        let mut disconnected: Vec<String> = Vec::new();
        for sid in run_ids {
            let mut events: Vec<AgentEvent> = Vec::new();
            let mut msg_done: Option<(Box<App>, Result<String, String>)> = None;
            let mut disc = false;
            if let Some(run) = self.runs.get(&sid) {
                loop {
                    match run.rx.try_recv() {
                        Ok(WorkerMsg::Event(event)) => events.push(event),
                        Ok(WorkerMsg::Done(app, result)) => {
                            msg_done = Some((app, result));
                            break;
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            disc = true;
                            break;
                        }
                    }
                }
            }
            if !events.is_empty() {
                self.apply_events(&sid, events);
            }
            if let Some((app, result)) = msg_done {
                finished.push((sid, app, result));
            } else if disc {
                disconnected.push(sid);
            }
        }
        for (sid, app, result) in finished {
            self.finish_run(sid, *app, result);
        }
        for sid in disconnected {
            self.handle_disconnect(sid);
        }
    }

    fn apply_events(&mut self, sid: &str, events: Vec<AgentEvent>) {
        let is_active = sid == self.active;
        let stopping = self.runs.get(sid).map(|r| r.cancel.load(Ordering::Relaxed)).unwrap_or(false);
        let mut lines: Vec<String> = Vec::new();
        for ev in events {
            match ev {
                AgentEvent::Status(s) => {
                    if let Some(run) = self.runs.get_mut(sid) {
                        if !stopping {
                            run.status = s.clone();
                        }
                    }
                    if is_active && !stopping {
                        self.status = s;
                    }
                }
                AgentEvent::AssistantDelta(d) => {
                    if let Some(run) = self.runs.get_mut(sid) {
                        run.live_stream.push_str(&d);
                        append_live_text(&mut run.live_segments, &d);
                    }
                }
                AgentEvent::Stopped => {
                    if let Some(run) = self.runs.get_mut(sid) {
                        run.status = "Stopped".to_string();
                    }
                    if is_active {
                        self.status = "Stopped".to_string();
                    }
                }
                AgentEvent::Assistant(text) => {
                    lines.push(format!("assistant: {}", first_chars(&text, 400)));
                    if let Some(run) = self.runs.get_mut(sid) {
                        if !stopping {
                            run.status = "Answer received".to_string();
                        }
                        run.live_stream = text.clone();
                        set_live_assistant_text(&mut run.live_segments, text);
                    }
                    if is_active && !stopping {
                        self.status = "Answer received".to_string();
                    }
                }
                AgentEvent::ToolCall { name, arguments } => {
                    if let Some(run) = self.runs.get_mut(sid) {
                        if !stopping {
                            run.status = format!("Tool: {name}");
                        }
                        run.live_tool = Some((name.clone(), String::new()));
                        push_live_tool_call(&mut run.live_segments, name.clone());
                    }
                    if is_active && !stopping {
                        self.status = format!("Tool: {name}");
                    }
                    lines.push(format!("-> {name}({})", first_chars(&arguments, 160)));
                }
                AgentEvent::ToolResult { name, content } => {
                    lines.push(format!("<- {name}: {}", first_chars(&content, 180)));
                    if let Some(run) = self.runs.get_mut(sid) {
                        run.live_tool = Some((name.clone(), content.clone()));
                        finish_live_tool_result(&mut run.live_segments, &name, content);
                    }
                }
                AgentEvent::Subagent { id, agent, status, steps, preview } => {
                    self.live_registry.upsert(
                        sid,
                        LiveSubagent {
                            id,
                            agent: agent.clone(),
                            status: status.clone(),
                            steps,
                            preview: preview.clone(),
                        },
                    );
                    if let Some(run) = self.runs.get_mut(sid) {
                        if !stopping {
                            run.status = format!("Subagent {agent}: {status}");
                        }
                    }
                    if is_active && !stopping {
                        self.status = format!("Subagent {agent}: {status}");
                    }
                    lines.push(format!("subagent {agent} [{status}] {steps} step(s): {}", first_chars(&preview, 160)));
                }
                AgentEvent::Compacted { removed, tokens_before, summary } => {
                    lines.push(format!(
                        "compacted {removed} message(s) (~{tokens_before} tokens before) {}",
                        first_chars(&summary, 160)
                    ));
                }
                AgentEvent::Error(e) => {
                    if let Some(run) = self.runs.get_mut(sid) {
                        run.status = format!("Error: {}", first_chars(&e, 120));
                    }
                    if is_active {
                        self.status = format!("Error: {}", first_chars(&e, 120));
                        let prompt = self.runs.get(sid).and_then(|r| r.prompt.clone());
                        self.error_state.record_failure(e.clone(), prompt);
                    }
                    lines.push(format!("ERROR: {e}"));
                }
                AgentEvent::Done { usage, steps } => {
                    if usage.total_tokens > 0 {
                        lines.push(format!("done in {}, {} tokens", plural(steps as usize, "step"), usage.total_tokens));
                    }
                }
            }
        }
        if !lines.is_empty() {
            let target = if is_active { &mut self.events } else { self.events_by.entry(sid.to_string()).or_default() };
            target.extend(lines);
            if target.len() > 400 {
                let drain = target.len() - 400;
                target.drain(0..drain);
            }
        }
    }

    pub(crate) fn finish_run(&mut self, sid: String, app: App, result: Result<String, String>) {
        let run = self.runs.remove(&sid);
        let prompt = run.as_ref().and_then(|r| r.prompt.clone());
        let partial_stream = run
            .as_ref()
            .map(|r| {
                let j = omo_desktop::ui_state::joined_live_text(&r.live_segments);
                if j.is_empty() {
                    r.live_stream.trim().to_string()
                } else {
                    j
                }
            })
            .unwrap_or_default();
        let elapsed_ms = run.as_ref().map(|r| r.started.elapsed().as_millis() as u64).unwrap_or(0);
        let is_active = sid == self.active;
        let stopped = matches!(&result, Err(e) if e == "Stopped by user.");
        let mut app = app;
        if is_active {
            if let Some(t) = self.theme_override.take() {
                app.theme = t.clone();
                app.session.meta.insert("theme".into(), t);
                let _ = app.save();
            }
        }
        let title = app.session.title.clone();
        let finished_ids: Vec<String> = app.subagents.iter().map(|r| r.id.clone()).collect();
        self.live_registry.prune_session(&sid, &finished_ids);
        self.optimistic_replies.retain(|r| r.session_id != sid);
        self.tree_cache.invalidate(&sid);
        self.session_meta_cache.insert(sid.clone(), (app.session.updated_at, app.session.parent_id.is_some()));
        if let Some(tid) = app.session.meta.get(omo_desktop::threads::META_THREAD_ID) {
            if let Some(prompt_s) = prompt.as_deref() {
                self.workspace_threads.rename_if_default(tid, prompt_s, omo_core::util::now_unix());
                let _ = save_workspace_threads_atomic(&self.tabs_path, &self.workspace_threads);
            }
        }
        self.apps.insert(sid.clone(), app);
        omo_core::logging::timed("worker", &format!("finish {sid}"), elapsed_ms);
        let mut lines: Vec<String> = Vec::new();
        let status = match &result {
            Ok(text) => {
                if text.chars().count() > 80 {
                    format!("Done — {}", first_chars(text, 80))
                } else if text.is_empty() {
                    "Done".to_string()
                } else {
                    format!("Done — {text}")
                }
            }
            Err(e) if stopped => {
                lines.push("stopped by user".to_string());
                "Stopped".to_string()
            }
            Err(e) => {
                lines.push(format!("ERROR: {e}"));
                format!("Error: {}", first_chars(e, 140))
            }
        };
        self.last_status.insert(sid.clone(), status.clone());
        if is_active {
            self.status = status.clone();
            match &result {
                Ok(_) => self.error_state.record_success_or_stop(),
                Err(_) if stopped => self.error_state.record_success_or_stop(),
                Err(e) => self.error_state.record_failure(e.clone(), prompt.clone()),
            }
            self.events.extend(lines);
            if self.events.len() > 400 {
                let d = self.events.len() - 400;
                self.events.drain(0..d);
            }
            self.subagent_expanded = None;
        } else {
            self.events_by.entry(sid.clone()).or_default().extend(lines);
            let mut es = ErrorBannerState::none();
            if let Err(e) = &result {
                if !stopped {
                    es.record_failure(e.clone(), prompt);
                }
            }
            self.session_last.insert(sid.clone(), es.to_tuple());
            self.unread.insert(sid.clone());
            self.push_toast(format!("Session '{}' finished — {status}", first_chars(&title, 32)));
        }
        let failed = result.is_err();
        let pending_q = self.queued_for(&sid).len();
        if stopped {
            if pending_q > 0 {
                self.push_toast(format!(
                    "Stopped — {} queued follow-up(s) preserved.",
                    pending_q
                ));
            }
            if !partial_stream.is_empty() {
                if let Some(a) = self.apps.get_mut(&sid) {
                    a.session.push(ChatMessage::assistant(partial_stream.clone(), Vec::new()));
                    let _ = a.save();
                }
            }
        } else if failed && pending_q > 0 && is_active {
            self.push_toast(format!(
                "Turn failed — {} queued follow-up(s) preserved.",
                pending_q
            ));
        }
        self.refresh();
        if !stopped && !failed {
            self.dispatch_next_queued(&sid);
        }
    }

    fn handle_disconnect(&mut self, sid: String) {
        let is_active = sid == self.active;
        let run = self.runs.remove(&sid);
        let lost_prompt = run.and_then(|r| r.prompt);
        self.live_registry.clear_session(&sid);
        self.optimistic_replies.retain(|r| r.session_id != sid);
        self.tree_cache.invalidate(&sid);
        omo_core::logging::error("worker", format!("worker channel disconnected for session {sid}"));
        if let Ok(app) = App::open(&workspace_arg(), SessionPick::Id(&sid)) {
            self.session_meta_cache.insert(sid.clone(), (app.session.updated_at, app.session.parent_id.is_some()));
            self.apps.insert(sid.clone(), app);
        }
        let err_msg = "Worker disconnected before the turn finished. Reloaded the session store; send your prompt again.".to_string();
        if is_active {
            self.refresh();
            self.status = "Worker disconnected".to_string();
            self.error_state.record_failure(err_msg, lost_prompt);
            self.push_toast("Worker disconnected — session reloaded.");
        } else {
            self.last_status.insert(sid.clone(), "Worker disconnected".to_string());
            self.session_last.insert(sid.clone(), (Some(err_msg), lost_prompt));
            self.unread.insert(sid.clone());
            self.push_toast(format!("Background session {} disconnected.", first_chars(&sid, 16)));
        }
    }
}
