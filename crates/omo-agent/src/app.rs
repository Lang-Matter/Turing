use crate::provider::{ChatProvider, ChatRequest, Usage};
use crate::tools_exec;
use omo_core::agents::{self, AgentMode, AgentSpec};
use omo_core::config::{self, Config, Credential};
use omo_core::hooks::{self, HookContext, HookEvent, HookLog, HookRunResult};
use omo_core::logging;
use omo_core::model;
use omo_core::moore::MooreMachine;
use omo_core::plan;
use omo_core::plugins::PluginRegistry;
use omo_core::session::{ChatMessage, Session, SessionStore, TodoItem};
use omo_core::slash;
use omo_core::tools;
use omo_core::util;
use omo_core::{APP_NAME, APP_TAGLINE, APP_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub enum AgentEvent {
    Status(String),
    AssistantDelta(String),
    Stopped,
    Assistant(String),
    ToolCall { name: String, arguments: String },
    ToolResult { name: String, content: String },
    Subagent { id: String, agent: String, status: String, steps: usize, preview: String },
    Compacted { removed: usize, tokens_before: usize, summary: String },
    Error(String),
    Done { usage: Usage, steps: usize },
}

#[derive(Clone, Debug)]
pub struct SlashOutcome {
    pub lines: Vec<String>,
    pub quit: bool,
    pub agent_prompt: Option<String>,
    pub direct_subagent: Option<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct SubagentRun {
    pub id: String,
    pub agent: String,
    pub kind: String,
    pub read_only: bool,
    pub prompt: String,
    pub status: String,
    pub steps: usize,
    pub duration_ms: u64,
    pub result: String,
    pub model: String,
    pub session_id: String,
    pub parent_id: String,
    pub description: String,
    pub depth: usize,
}

#[derive(Debug)]
pub struct SubagentBudget {
    pub max_total_spawns: usize,
    pub max_total_model_steps: usize,
    total_spawns: std::sync::atomic::AtomicUsize,
    total_model_steps: std::sync::atomic::AtomicUsize,
}

impl SubagentBudget {
    pub const DEFAULT_MAX_TOTAL_SPAWNS: usize = 128;
    pub const DEFAULT_MAX_TOTAL_MODEL_STEPS: usize = 512;

    pub fn new(max_total_spawns: usize, max_total_model_steps: usize) -> Self {
        Self {
            max_total_spawns,
            max_total_model_steps,
            total_spawns: std::sync::atomic::AtomicUsize::new(0),
            total_model_steps: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn consume(
        counter: &std::sync::atomic::AtomicUsize,
        limit: usize,
        label: &str,
        field_name: &str,
    ) -> Result<(), String> {
        let mut current = counter.load(std::sync::atomic::Ordering::SeqCst);
        loop {
            if current >= limit {
                return Err(format!(
                    "Subagent {label} budget exhausted ({field_name} = {limit}). Delegate fewer nested steps or raise the budget."
                ));
            }
            match counter.compare_exchange_weak(
                current,
                current + 1,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            ) {
                Ok(_) => return Ok(()),
                Err(actual) => current = actual,
            }
        }
    }

    pub fn try_consume_spawn(&self) -> Result<(), String> {
        Self::consume(&self.total_spawns, self.max_total_spawns, "spawn", "max_total_spawns")
    }

    pub fn try_consume_model_step(&self) -> Result<(), String> {
        Self::consume(
            &self.total_model_steps,
            self.max_total_model_steps,
            "model step",
            "max_total_model_steps",
        )
    }

    pub fn spawns_used(&self) -> usize {
        self.total_spawns.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn model_steps_used(&self) -> usize {
        self.total_model_steps.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Default for SubagentBudget {
    fn default() -> Self {
        Self::new(
            Self::DEFAULT_MAX_TOTAL_SPAWNS,
            Self::DEFAULT_MAX_TOTAL_MODEL_STEPS,
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SessionPick<'a> {
    Latest,
    Id(&'a str),
    Blank,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct DurableTask {
    pub id: String,
    pub subject: String,
    pub description: String,
    pub status: String,
    pub blocked_by: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackgroundTask {
    pub id: String,
    pub description: String,
    pub status: String,
    pub result: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct TeamState {
    pub goal: Option<String>,
    pub members: Vec<String>,
    pub messages: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MonitorEntry {
    pub id: String,
    pub description: String,
    pub command: String,
    pub filter: String,
    pub status: String,
}

pub struct App {
    pub config: Config,
    pub plugins: PluginRegistry,
    pub agents: Vec<AgentSpec>,
    pub session: Session,
    pub store: SessionStore,
    pub memory: omo_core::memory::MemoryStore,
    pub todos: Vec<TodoItem>,
    pub durable_tasks: Vec<DurableTask>,
    pub team: TeamState,
    pub monitors: BTreeMap<String, MonitorEntry>,
    pub background: BTreeMap<String, BackgroundTask>,
    pub credential: Option<Credential>,
    pub credential_error: Option<String>,
    pub theme: String,
    pub last_usage: Usage,
    pub logs: Vec<String>,
    pub cwd: PathBuf,
    pub subagents: Vec<SubagentRun>,
    pub depth: usize,
    pub subagent_budget: std::sync::Arc<SubagentBudget>,
    pub hook_log: HookLog,
    session_start_hook_fired: bool,
}

/// Tools allowed for read-only agents when strict read-only gating is enabled.
pub fn is_strict_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "read"
            | "grep"
            | "glob"
            | "ls"
            | "web_fetch"
            | "web_search"
            | "skill"
            | "get_goal"
            | "moore_status"
            | "memory_search"
            | "memory_list"
            | "task_get"
            | "task_list"
            | "session_list"
            | "session_read"
            | "session_search"
            | "session_info"
            | "lsp_status"
            | "lsp_diagnostics"
            | "lsp_find_references"
            | "lsp_symbols"
            | "ast_grep_search"
            | "background_output"
            | "team_status"
            | "monitor_status"
            | "comment_check"
    )
}

fn tasks_path(cwd: &Path) -> PathBuf {
    cwd.join(".omo").join("tasks.json")
}

pub(crate) fn load_durable_tasks(cwd: &Path) -> Vec<DurableTask> {
    std::fs::read_to_string(tasks_path(cwd))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn find_computer_engine() -> Option<PathBuf> {
    static ENGINE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    if let Some(hit) = ENGINE.get() {
        return hit.clone();
    }
    let found = (|| {
        let paths = config::OmoPaths::discover(Path::new("."));
        let runtime = paths.home.join("binary-runtime");
        let entries = std::fs::read_dir(runtime).ok()?;
        let mut versions: Vec<PathBuf> =
            entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        versions.sort();
        for version in versions.into_iter().rev() {
            let candidate = version
                .join("native")
                .join("prebuilds")
                .join("win32-x64")
                .join("senpi-desktop-engine.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    })();
    if found.is_some() {
        let _ = ENGINE.set(found.clone());
    }
    found
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RustcProbe {
    Version(String),
    NotOnPath,
    Failed(String),
}

fn classify_rustc_output(success: bool, code: Option<i32>, stdout: &str, stderr: &str) -> RustcProbe {
    if success {
        let v = stdout.trim().to_string();
        return if v.is_empty() {
            RustcProbe::Failed("rustc exited 0 with empty output".to_string())
        } else {
            RustcProbe::Version(v)
        };
    }
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    RustcProbe::Failed(if first.is_empty() {
        format!("rustc exited with status {}", code.unwrap_or(-1))
    } else {
        first.to_string()
    })
}

fn probe_rustc_program(program: &str) -> RustcProbe {
    let mut command = util::hidden_command(program);
    command.arg("--version");
    match command.output() {
        Ok(out) => classify_rustc_output(
            out.status.success(),
            out.status.code(),
            &String::from_utf8_lossy(&out.stdout),
            &String::from_utf8_lossy(&out.stderr),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RustcProbe::NotOnPath,
        Err(e) => RustcProbe::Failed(format!("could not run rustc: {e}")),
    }
}

fn rustc_probe() -> RustcProbe {
    static RUSTC_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(v) = RUSTC_VERSION.get() {
        return RustcProbe::Version(v.clone());
    }
    match probe_rustc_program("rustc") {
        RustcProbe::Version(v) => {
            let _ = RUSTC_VERSION.set(v.clone());
            RustcProbe::Version(v)
        }
        other => other,
    }
}

impl App {
    pub fn new(cwd: &Path) -> Result<Self, String> {
        Self::open(cwd, SessionPick::Latest)
    }

    pub fn open(cwd: &Path, pick: SessionPick) -> Result<Self, String> {
        logging::init();
        let cwd = cwd.to_path_buf();
        let config = Config::load(&cwd)?;
        config.paths.ensure_dirs().map_err(|e| format!("create code dirs: {e}"))?;
        let plugins = PluginRegistry::from_config(&config);
        let agents = agents::builtin_agents(&config);
        let store = SessionStore::new(config.paths.sessions_dir.clone());
        let cwd_string = cwd.display().to_string();
        let session = match pick {
            SessionPick::Latest => store
                .latest_root_for_cwd(&cwd_string, None)
                .unwrap_or_else(|| Session::new(&cwd)),
            SessionPick::Id(id) => match store.load(id) {
                Ok(loaded) if !loaded.is_orchestrator() => {
                    return Err(format!(
                        "Cannot resume subagent session {id} as a main session."
                    ));
                }
                Ok(loaded) => loaded,
                Err(_) => Session::new(&cwd),
            },
            SessionPick::Blank => Session::new(&cwd),
        };
        Self::build_app(cwd, config, plugins, agents, store, session, 0)
    }

    /// Open any session inside a verified thread lineage (root, sub-orchestrator, or nested
    /// subagent) to deliver a direct reply while preserving its true `depth` from disk.
    /// Rejects missing ancestors, `root_id` mismatches, and parent cycles.
    pub fn open_thread_reply(cwd: &Path, session_id: &str) -> Result<Self, String> {
        logging::init();
        let cwd = cwd.to_path_buf();
        let config = Config::load(&cwd)?;
        config.paths.ensure_dirs().map_err(|e| format!("create code dirs: {e}"))?;
        let plugins = PluginRegistry::from_config(&config);
        let agents = agents::builtin_agents(&config);
        let store = SessionStore::new(config.paths.sessions_dir.clone());
        let verified_depth = store.verify_lineage(session_id)?;
        let session = store.load(session_id)?;
        Self::build_app(cwd, config, plugins, agents, store, session, verified_depth)
    }

    fn build_app(
        cwd: PathBuf,
        config: Config,
        plugins: PluginRegistry,
        agents: Vec<AgentSpec>,
        store: SessionStore,
        mut session: Session,
        depth: usize,
    ) -> Result<Self, String> {
        session.model_id = model::only_model().id.to_string();
        session.depth = depth;
        let manual_effort = session.meta.get("reasoning_manual").map(|v| v.as_str()) == Some("1");
        if !manual_effort && (session.reasoning.is_empty() || session.reasoning == model::only_model().default_reasoning || session.reasoning == "auto") {
            session.reasoning = "auto".to_string();
        }
        match agents::find_agent(&agents, &session.active_agent) {
            Some(a) if depth == 0 || a.mode != agents::AgentMode::Primary => {
                session.active_agent = a.id.clone();
            }
            Some(a) => {
                return Err(format!(
                    "Subagent session {} cannot run primary agent '{}'",
                    session.id, a.id
                ));
            }
            None if depth == 0 => {
                session.active_agent = "sisyphus".to_string();
            }
            None if session.active_agent.trim().is_empty() => {
                session.active_agent = "unspecified-low".to_string();
            }
            None => {}
        }
        let memory = omo_core::memory::MemoryStore::load(&config.paths.memory_dir);
        let (credential, credential_error) = match config::resolve_openrouter_key(&config) {
            Ok(c) => (Some(c), None),
            Err(e) => (None, Some(e)),
        };
        let durable_tasks = load_durable_tasks(&cwd);
        let todos = session.todo.clone();
        let theme = session
            .meta
            .get("theme")
            .cloned()
            .unwrap_or_else(|| "light".to_string());
        session.sync_automaton_lineage();
        let subagents = if depth == 0 {
            Self::rehydrate_persisted_subagents(&store, &session.id)
        } else {
            Vec::new()
        };
        let app = Self {
            config,
            plugins,
            agents,
            session,
            store,
            memory,
            todos,
            durable_tasks,
            team: TeamState::default(),
            monitors: BTreeMap::new(),
            background: BTreeMap::new(),
            credential,
            credential_error,
            theme,
            last_usage: Usage::default(),
            logs: Vec::new(),
            cwd,
            subagents,
            depth,
            subagent_budget: std::sync::Arc::new(SubagentBudget::default()),
            hook_log: HookLog::default(),
            session_start_hook_fired: false,
        };
        let _ = app.config.save_settings(&json!({
            "cwd": app.cwd.display().to_string(),
            "credential_source": app.credential.as_ref().map(|c| c.source.clone()),
        }));
        Ok(app)
    }

    fn rehydrate_persisted_subagents(store: &SessionStore, root_id: &str) -> Vec<SubagentRun> {
        let mut loaded: Vec<Session> = Vec::new();
        for summary in store.list() {
            if summary.id == root_id {
                continue;
            }
            if let Ok(s) = store.load(&summary.id) {
                if s.parent_id.is_some() {
                    loaded.push(s);
                }
            }
        }
        let parent_map: std::collections::HashMap<String, String> = loaded
            .iter()
            .filter_map(|s| s.parent_id.as_ref().map(|p| (s.id.clone(), p.clone())))
            .collect();
        let mut descendants: Vec<(usize, Session)> = Vec::new();
        for s in loaded {
            let mut cursor = s.id.as_str();
            let mut seen = std::collections::HashSet::new();
            let mut hops = 0usize;
            let mut reaches_root = false;
            while hops < crate::app_tools::HARD_SAFETY_SUBAGENT_DEPTH && seen.insert(cursor.to_string()) {
                let Some(pid) = parent_map.get(cursor) else {
                    break;
                };
                hops += 1;
                if pid == root_id {
                    reaches_root = true;
                    break;
                }
                cursor = pid.as_str();
            }
            if reaches_root {
                descendants.push((hops, s));
            }
        }
        descendants.sort_by(|a, b| {
            a.1.created_at
                .cmp(&b.1.created_at)
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        descendants
            .into_iter()
            .map(|(hops, s)| {
                let prompt = s
                    .messages
                    .iter()
                    .find(|m| m.role == "user")
                    .map(|m| m.content.clone())
                    .unwrap_or_else(|| s.title.clone());
                let result = s
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
                    .map(|m| m.content.clone())
                    .unwrap_or_default();
                let steps = s.messages.iter().filter(|m| m.role == "assistant").count();
                SubagentRun {
                    id: s.id.clone(),
                    session_id: s.id.clone(),
                    parent_id: s.parent_id.unwrap_or_else(|| root_id.to_string()),
                    agent: s.active_agent.clone(),
                    kind: "subagent".into(),
                    status: if s.automaton.state == omo_core::moore::MooreState::Error {
                        "error".into()
                    } else {
                        "completed".into()
                    },
                    steps,
                    duration_ms: 0,
                    read_only: false,
                    depth: s.depth.max(hops),
                    model: s.model_id.clone(),
                    description: s.title.clone(),
                    prompt,
                    result,
                }
            })
            .collect()
    }

    pub(crate) fn child_app(&self, mut child_session: Session) -> App {
        child_session.sync_automaton_lineage();
        let todos = child_session.todo.clone();
        let durable_tasks = load_durable_tasks(&self.cwd);
        let memory = omo_core::memory::MemoryStore::load(&self.config.paths.memory_dir);
        let store = SessionStore::new(self.config.paths.sessions_dir.clone());
        App {
            config: self.config.clone(),
            plugins: self.plugins.clone(),
            agents: self.agents.clone(),
            session: child_session,
            store,
            memory,
            todos,
            durable_tasks,
            team: TeamState::default(),
            monitors: BTreeMap::new(),
            background: BTreeMap::new(),
            credential: self.credential.clone(),
            credential_error: self.credential_error.clone(),
            theme: self.theme.clone(),
            last_usage: Usage::default(),
            logs: Vec::new(),
            cwd: self.cwd.clone(),
            subagents: Vec::new(),
            depth: self.depth + 1,
            subagent_budget: self.subagent_budget.clone(),
            hook_log: HookLog::default(),
            session_start_hook_fired: false,
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.store.save(&self.session)
    }

    pub fn save_tasks(&self) -> Result<(), String> {
        let path = tasks_path(&self.cwd);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&self.durable_tasks).unwrap_or_default(),
        )
        .map_err(|e| format!("write {}: {e}", path.display()))
    }

    pub fn provider(&self) -> Result<crate::provider::OpenRouterProvider, String> {
        if let Some(pid) = self.session.meta.get("provider").cloned() {
            if pid != "openrouter" {
                if let Some(c) = config::resolve_provider_key(&pid) {
                    if let Some(p) = crate::provider::OpenRouterProvider::for_provider(&pid, c.key) {
                        return Ok(p);
                    }
                }
            }
        }
        match &self.credential {
            Some(c) => Ok(crate::provider::OpenRouterProvider::new(c.key.clone())),
            None => {
                if let Some(c) = config::resolve_provider_key("opencode-go") {
                    if let Some(p) = crate::provider::OpenRouterProvider::for_provider("opencode-go", c.key) {
                        return Ok(p);
                    }
                }
                Err(self
                    .credential_error
                    .clone()
                    .unwrap_or_else(|| "OpenRouter key unavailable".to_string()))
            }
        }
    }

    pub fn effort_policy(&self) -> String {
        let r = self.session.reasoning.trim();
        if r == "auto" || r.is_empty() { "auto".to_string() } else { r.to_string() }
    }

    pub fn auto_reasoning(&self, prompt: &str) -> String {
        let agent_lvl = self.active_agent().map(|a| a.reasoning.as_str()).unwrap_or("high");
        let base = match agent_lvl {
            "max" => "max",
            "xhigh" => "xhigh",
            "high" => "high",
            "medium" => "medium",
            "low" => "low",
            "off" => "off",
            _ => "high",
        };
        let len = model::REASONING_LEVELS.len();
        let mut idx = model::REASONING_LEVELS.iter().position(|l| *l == base).unwrap_or(3).min(len - 1);
        let p = prompt.to_ascii_lowercase();
        let chars = prompt.chars().count();
        let hard = [
            "architect", "debug", "root cause", "concurren", "race", "deadlock", "migrat", "security", "audit", "refactor", "design", "optimi", "profile", "prove", "proof", "algorithm", "invariant", "multi-crate", "protocol", "compiler", "unsafe", "fuzz", "diagnose", "troubleshoot", "benchmark",
        ];
        let trivial = chars < 120
            && ["typo", "rename", "format", "comment", "bump", "where is", "what is", "list ", "show "].iter().any(|w| p.contains(w));
        let hard_hit = hard.iter().any(|w| p.contains(w)) || chars > 1200;
        if hard_hit && idx < 4 {
            idx += 1;
        }
        if self.session.goal.is_active() {
            if idx < 3 {
                idx = 3;
            }
            if self.session.goal.iterations >= 3 && idx < 4 {
                idx += 1;
            }
        }
        if p.contains("ultracode") || agent_lvl == "max" {
            idx = 5;
        }
        if trivial && !hard_hit && !self.session.goal.is_active() && idx > 2 {
            idx -= 1;
        }
        if agent_lvl == "low" && !hard_hit && !self.session.goal.is_active() {
            idx = 1;
        }
        if agent_lvl == "off" {
            idx = 0;
        }
        model::REASONING_LEVELS[idx.min(len - 1)].to_string()
    }

    pub fn effective_reasoning(&self, prompt: &str) -> String {
        if let Some(force) = self.session.meta.get("force_reasoning") {
            if let Ok(lv) = model::normalize_reasoning(force) {
                return lv.to_string();
            }
        }
        let r = self.session.reasoning.trim();
        if r != "auto" && !r.is_empty() {
            if let Ok(lv) = model::normalize_reasoning(r) {
                return lv.to_string();
            }
        }
        self.auto_reasoning(prompt)
    }

    pub fn compaction_settings(&self) -> (bool, usize, usize, usize) {
        let enabled = self.session.meta.get("autocompact").map(|v| v != "off" && v != "false").unwrap_or(true);
        let pct = self.session.meta.get("autocompact_pct").and_then(|v| v.parse::<u64>().ok()).unwrap_or(60).clamp(10, 95) as usize;
        let keep = self.session.meta.get("autocompact_keep").and_then(|v| v.parse::<usize>().ok()).unwrap_or(12).max(2);
        let max_msgs = self
            .session
            .meta
            .get("autocompact_max_messages")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(120)
            .max(keep + 2);
        (enabled, pct, keep, max_msgs)
    }

    pub fn needs_auto_compact(&self) -> Option<String> {
        let (enabled, pct, _, max_msgs) = self.compaction_settings();
        if !enabled {
            return None;
        }
        let est = self.session.estimate_tokens();
        let ctx = model::only_model().context_window as usize;
        let threshold = ctx * pct / 100;
        if self.session.messages.len() > max_msgs {
            return Some(format!("{} messages > {} limit", self.session.messages.len(), max_msgs));
        }
        if est > threshold {
            return Some(format!("~{est} tokens > {pct}% of {ctx} context"));
        }
        None
    }

    pub fn compact_with_provider(
        &mut self,
        provider: &dyn ChatProvider,
        keep_override: Option<usize>,
        reason: Option<&str>,
        on_event: &mut dyn FnMut(AgentEvent),
    ) -> bool {
        let (_, _, keep_default, _) = self.compaction_settings();
        let keep = keep_override.unwrap_or(keep_default);
        let split = self.session.compaction_split(keep);
        if split == 0 {
            on_event(AgentEvent::Status("Nothing to compact.".to_string()));
            return false;
        }
        let tokens_before = self.session.estimate_tokens();
        let mut transcript = String::new();
        for m in &self.session.messages[..split] {
            let txt = util::truncate_chars(&m.content, 3000);
            if txt.trim().is_empty() {
                continue;
            }
            transcript.push_str(&format!("[{}] {}\n", m.role, txt));
            if transcript.chars().count() > 80_000 {
                transcript.push_str("…(transcript truncated)\n");
                break;
            }
        }
        let sys = "You are the conversation compactor for Oh My OpenCode. Write a dense, faithful summary that lets the agent continue seamlessly: the user's goal and constraints, decisions made, files and symbols touched and why, commands and tests run with results, errors and fixes, open todos and next steps. Never invent facts. Plain text, short headed sections, no preamble.".to_string();
        let user = format!(
            "Compaction reason: {}\n\nConversation to summarize:\n{}",
            reason.unwrap_or("context limit"),
            transcript
        );
        let req = ChatRequest::new(vec![ChatMessage::system(sys), ChatMessage::user(user)], Vec::new(), "low");
        let t0 = std::time::Instant::now();
        let summary = match provider.complete(&req) {
            Ok(r) if !r.content.trim().is_empty() => Some(r.content.trim().to_string()),
            Ok(_) => None,
            Err(e) => {
                logging::warn("compact", format!("summary request failed: {e}"));
                None
            }
        };
        logging::timed("compact", "summary request", t0.elapsed().as_millis() as u64);
        let trimmed = summary.as_deref().map(|s| util::truncate_chars(s, 12_000));
        let msg = self.session.compact_with_summary(keep, trimmed.as_deref());
        self.session.automaton.step("compacted");
        self.session.meta.insert("last_compacted_at".into(), util::now_unix().to_string());
        let count: u32 = self.session.meta.get("compaction_count").and_then(|v| v.parse().ok()).unwrap_or(0);
        self.session.meta.insert("compaction_count".into(), (count + 1).to_string());
        let after = self.session.estimate_tokens();
        logging::info("compact", format!("{msg} ~{tokens_before} → ~{after} tokens ({})", reason.unwrap_or("manual")));
        let _ = self.save();
        on_event(AgentEvent::Status(format!("{msg} ~{tokens_before} → ~{after} tokens")));
        on_event(AgentEvent::Compacted {
            removed: split,
            tokens_before,
            summary: util::truncate_chars(summary.as_deref().unwrap_or(""), 300),
        });
        true
    }

    pub fn maybe_auto_compact(&mut self, provider: &dyn ChatProvider, on_event: &mut dyn FnMut(AgentEvent)) -> bool {
        match self.needs_auto_compact() {
            Some(reason) => {
                logging::info("compact", format!("auto-compaction triggered: {reason}"));
                self.compact_with_provider(provider, None, Some(&reason), on_event)
            }
            None => false,
        }
    }

    pub fn compact_now(&mut self, keep: Option<usize>, on_event: &mut dyn FnMut(AgentEvent)) -> String {
        let keep = keep.unwrap_or_else(|| self.compaction_settings().2);
        let provider = match self.provider() {
            Ok(p) => p,
            Err(e) => {
                on_event(AgentEvent::Status(format!("Compaction summary unavailable ({e}); using heuristic.")));
                let tokens_before = self.session.estimate_tokens();
                let split = self.session.compaction_split(keep);
                let msg = self.session.compact_with_summary(keep, None);
                self.session.automaton.step("compacted");
                let _ = self.save();
                on_event(AgentEvent::Status(msg.clone()));
                if split > 0 {
                    on_event(AgentEvent::Compacted {
                        removed: split,
                        tokens_before,
                        summary: String::new(),
                    });
                }
                return msg;
            }
        };
        if self.compact_with_provider(&provider, Some(keep), Some("manual /compact"), on_event) {
            format!("Compacted transcript — kept the latest {keep} messages plus a model-written summary.")
        } else {
            "Nothing to compact.".to_string()
        }
    }

    pub fn refresh_credentials(&mut self) {
        match config::resolve_openrouter_key(&self.config) {
            Ok(c) => {
                self.credential = Some(c);
                self.credential_error = None;
            }
            Err(e) => {
                self.credential = None;
                self.credential_error = Some(e);
            }
        }
    }

    fn reset_runtime_state(&mut self) {
        self.subagents.clear();
        self.team = TeamState::default();
        self.background.clear();
        self.monitors.clear();
        self.last_usage = Usage::default();
        self.hook_log.clear();
        self.session_start_hook_fired = false;
    }

    fn run_lifecycle_hooks(&mut self, ctx: &HookContext<'_>) -> HookRunResult {
        let res = hooks::run_hooks(&self.config.hooks, ctx);
        self.hook_log.extend(res.records.clone());
        res
    }

    pub fn fire_session_start_hooks(&mut self) -> Result<(), String> {
        if self.session_start_hook_fired {
            return Ok(());
        }
        let session_id = self.session.id.clone();
        let thread_id = self.session.effective_thread_id().to_string();
        let agent = self.session.active_agent.clone();
        let cwd = self.cwd.clone();
        let ctx = HookContext {
            event: HookEvent::SessionStart,
            session_id: &session_id,
            thread_id: &thread_id,
            agent: &agent,
            cwd: &cwd,
            tool_name: None,
            tool_input: None,
            tool_output: None,
            tool_ok: None,
            stop_reason: None,
        };
        let res = self.run_lifecycle_hooks(&ctx);
        if res.blocked {
            return Err(res
                .block_reason
                .unwrap_or_else(|| "SessionStart hook blocked execution.".to_string()));
        }
        self.session_start_hook_fired = true;
        Ok(())
    }

    pub fn goal_loop_enabled(&self) -> bool {
        self.session.meta.get("goal_loop").map(|v| v != "off" && v != "false").unwrap_or(true)
    }

    pub fn goal_max_iterations(&self) -> usize {
        self.session.meta.get("goal_max_iterations").and_then(|v| v.parse::<usize>().ok()).unwrap_or(25).clamp(1, 200)
    }

    pub fn run_with_loop(
        &mut self,
        input: &str,
        provider: &dyn ChatProvider,
        on_event: &mut dyn FnMut(AgentEvent),
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<String, String> {
        let mut result = self.run_turn_cancellable(input, provider, on_event, cancel)?;
        let max = self.goal_max_iterations();
        let mut iters = 0usize;
        loop {
            if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
                return Err("Stopped by user.".to_string());
            }
            if let Some(after_prompt) = self.session.meta.remove("after_prompt") {
                on_event(AgentEvent::Status(
                    "Running queued after-turn prompt.".to_string(),
                ));
                match self.run_turn_cancellable(&after_prompt, provider, on_event, cancel) {
                    Ok(text) => {
                        result = text;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            if !self.goal_loop_enabled() {
                break;
            }
            if !self.session.goal.is_active() {
                break;
            }
            if iters >= max {
                let msg = format!("Goal loop paused after {max} continuation(s) — raise it with /autoloop max <n> or /goal pause.");
                logging::info("loop", msg.clone());
                on_event(AgentEvent::Status(msg));
                break;
            }
            let Some(prompt) = self.session.goal.continuation_prompt() else { break; };
            iters += 1;
            logging::info("loop", format!("goal continuation {iters}/{max} session={}", self.session.id));
            on_event(AgentEvent::Status(format!("Goal loop — continuation {iters}/{max}")));
            match self.run_turn_cancellable(&prompt, provider, on_event, cancel) {
                Ok(text) => result = text,
                Err(e) => return Err(e),
            }
        }
        Ok(result)
    }

    pub fn repair_dangling_tool_calls(&mut self) {
        let msgs = self.session.messages.clone();
        let mut out: Vec<ChatMessage> = Vec::with_capacity(msgs.len());
        let mut i = 0usize;
        while i < msgs.len() {
            let m = &msgs[i];
            out.push(m.clone());
            if m.role == "assistant" && !m.tool_calls.is_empty() {
                let mut j = i + 1;
                let mut answered: Vec<String> = Vec::new();
                while j < msgs.len() && msgs[j].role == "tool" {
                    answered.push(msgs[j].tool_call_id.clone().unwrap_or_default());
                    out.push(msgs[j].clone());
                    j += 1;
                }
                for tc in &m.tool_calls {
                    if !answered.iter().any(|entry| entry == &tc.id) {
                        out.push(ChatMessage::tool(&tc.id, &tc.name, "Tool execution interrupted.".to_string()));
                    }
                }
                i = j;
            } else {
                i += 1;
            }
        }
        self.session.messages = out;
    }

    pub fn credential_label(&self) -> String {
        if let Some(pid) = self
            .session
            .meta
            .get("provider")
            .map(String::as_str)
            .filter(|p| *p != "openrouter")
        {
            if let Some(info) = config::find_provider(pid) {
                return match config::resolve_provider_key(info.id) {
                    Some(c) => format!("{} [{}]", c.redacted(), info.id),
                    None => format!("MISSING ({} not connected — /connect {})", info.name, info.id),
                };
            }
        }
        match &self.credential {
            Some(c) => c.redacted(),
            None => "MISSING (set OPENROUTER_API_KEY or sign in with OmO Native)".to_string(),
        }
    }

    pub fn active_agent(&self) -> Option<&AgentSpec> {
        agents::find_agent(&self.agents, &self.session.active_agent)
    }

    pub fn status_report(&self) -> Vec<String> {
        let model = model::only_model();
        let mut lines = vec![
            format!("{APP_NAME} {APP_VERSION} — {APP_TAGLINE}"),
            format!("Model: {} [{}]", model.display_name, model.id),
            "Model catalog: locked — 1 model available post-install".to_string(),
            format!("Reasoning: {}", self.session.reasoning),
            format!("Active agent: {}", self.session.active_agent),
            format!(
                "Session: {} '{}' — {} messages, {} user turns, {} chars",
                self.session.id,
                self.session.title,
                self.session.messages.len(),
                self.session.user_prompt_count(),
                self.session.char_count()
            ),
            format!("Goal: {}", self.session.goal.status_line()),
            format!(
                "Moore: state={} output={} events={} frozen={} snapshots={}",
                self.session.automaton.state.as_str(),
                self.session.automaton.state.output(),
                self.session.automaton.event_count,
                self.session.automaton.frozen,
                self.session.automaton.snapshots.len()
            ),
            format!(
                "Plugins: {} enabled / {} total ({} core)",
                self.plugins.enabled_ids().len(),
                self.plugins.specs.len(),
                self.plugins.specs.iter().filter(|p| p.kind == omo_core::plugins::PluginKind::Core).count()
            ),
            format!("Tools enabled: {}", self.plugins.enabled_tools().len()),
            format!("Memory notes: {}", self.memory.notes.len()),
            format!("Credential: {}", self.credential_label()),
            format!("Workspace: {}", self.cwd.display()),
            format!("Theme: {}", self.theme),
        ];
        if self.last_usage.total_tokens > 0
            || self.last_usage.prompt_tokens > 0
            || self.last_usage.completion_tokens > 0
        {
            lines.push(format!(
                "Last usage: prompt={} completion={} total={}",
                self.last_usage.prompt_tokens,
                self.last_usage.completion_tokens,
                self.last_usage.total_tokens
            ));
        }
        lines.push(format!(
            "Hooks: {} configured · {}",
            self.config.hooks.rule_count(),
            self.hook_log.summary_line()
        ));
        lines.push(format!(
            "Telemetry: {}",
            logging::telemetry_summary().summary_line()
        ));
        lines.push(format!("Config sources: {}", if self.config.sources.is_empty() { "(defaults)".to_string() } else { self.config.sources.join(", ") }));
        for note in &self.config.notes {
            lines.push(format!("Config note: {note}"));
        }
        lines
    }

    pub fn doctor_report(&self) -> Vec<String> {
        self.doctor_report_with_rustc(rustc_probe())
    }

    pub(crate) fn doctor_report_with_rustc(&self, rustc: RustcProbe) -> Vec<String> {
        let mut lines = Vec::new();
        let push = |lines: &mut Vec<String>, ok: bool, hard: bool, label: &str, detail: String| {
            let level = if ok {
                "PASS"
            } else if hard {
                "FAIL"
            } else {
                "WARN"
            };
            lines.push(format!("{level} {label}: {detail}"));
        };
        let model_ok = model::AVAILABLE_MODELS.len() == 1;
        push(&mut lines, model_ok, true, "model lock", format!(
            "{} model(s) exposed; only {}",
            model::AVAILABLE_MODELS.len(),
            model::only_model().display_name
        ));
        let active_provider = self
            .session
            .meta
            .get("provider")
            .map(String::as_str)
            .filter(|p| *p != "openrouter")
            .and_then(|pid| config::find_provider(pid).map(|info| (pid, info)));
        match active_provider {
            Some((pid, info)) => match config::resolve_provider_key(pid) {
                Some(c) => push(&mut lines, true, true, &format!("{} key", info.name), c.redacted()),
                None => push(
                    &mut lines,
                    false,
                    true,
                    &format!("{} key", info.name),
                    format!("{} is not connected (/connect {})", info.name, info.id),
                ),
            },
            None => match &self.credential {
                Some(c) => push(&mut lines, true, true, "openrouter key", c.redacted()),
                None => push(
                    &mut lines,
                    false,
                    true,
                    "openrouter key",
                    self.credential_error.clone().unwrap_or_default(),
                ),
            },
        }
        push(&mut lines, true, true, "config", if self.config.sources.is_empty() { "defaults".into() } else { self.config.sources.join(", ") });
        for note in &self.config.notes {
            lines.push(format!("INFO config: {note}"));
        }
        push(&mut lines, !self.plugins.specs.is_empty(), true, "plugins", format!(
            "{} specs, {} enabled, {} tools enabled",
            self.plugins.specs.len(),
            self.plugins.enabled_ids().len(),
            self.plugins.enabled_tools().len()
        ));
        for w in &self.plugins.warnings {
            lines.push(format!("WARN plugin manifest: {w}"));
        }
        push(&mut lines, self.agents.len() > 6, true, "agents", format!("{} agents/categories", self.agents.len()));
        push(&mut lines, self.store.dir.exists(), false, "sessions", self.store.dir.display().to_string());
        let agents_md = self.cwd.join("AGENTS.md").is_file();
        push(&mut lines, agents_md, false, "AGENTS.md", if agents_md { "project instructions found".into() } else { "not present".into() });
        let opencode_desktop = self.cwd.join("opencode").join("packages").join("desktop").join("Cargo.toml").is_file();
        push(&mut lines, opencode_desktop, false, "opencode submodule", if opencode_desktop {
            "OpenCode Desktop (Rune) present".into()
        } else {
            "not checked out in this workspace (submodule pointer may be uninitialized)".into()
        });
        match find_computer_engine() {
            Some(p) => push(&mut lines, true, false, "computer-use engine", p.display().to_string()),
            None => push(&mut lines, false, false, "computer-use engine", "senpi-desktop-engine binary not found under ~/.omo/binary-runtime".into()),
        }
        let paths = config::OmoPaths::discover(&self.cwd);
        let local_bin = paths
            .home
            .parent()
            .map(|p| p.join(".local").join("bin"))
            .unwrap_or_else(|| paths.home.join(".local").join("bin"));
        let omo_bin = local_bin.join("omo.exe");
        push(&mut lines, omo_bin.is_file(), false, "OmO Native", if omo_bin.is_file() { omo_bin.display().to_string() } else { "omo.exe not found".into() });
        push(&mut lines, self.memory.dir.exists(), false, "memory", format!("{} notes in {}", self.memory.notes.len(), self.memory.dir.display()));
        push(
            &mut lines,
            self.hook_log.total_blocked == 0 && self.hook_log.total_failed == 0,
            false,
            "hooks",
            format!(
                "{} rule(s) configured · {}",
                self.config.hooks.rule_count(),
                self.hook_log.summary_line()
            ),
        );
        let tel = logging::telemetry_summary();
        push(
            &mut lines,
            !tel.remote_upload,
            true,
            "telemetry",
            format!(
                "local-only JSONL · {}{}",
                tel.summary_line(),
                tel.path
                    .as_deref()
                    .map(|p| format!(" · {p}"))
                    .unwrap_or_default()
            ),
        );
        let env_report = config::harness_env_report();
        let env_set = env_report.iter().filter(|e| e.set).count();
        push(
            &mut lines,
            true,
            false,
            "env",
            format!("{env_set}/{} harness env var(s) set (values redacted)", env_report.len()),
        );
        for entry in env_report {
            lines.push(format!(
                "INFO env {}: {}",
                entry.name,
                if entry.set { "set" } else { "unset" }
            ));
        }
        match rustc {
            RustcProbe::Version(v) => push(&mut lines, true, false, "rustc", v),
            RustcProbe::NotOnPath => push(
                &mut lines,
                false,
                false,
                "rustc",
                "not on PATH (optional for precompiled binaries)".into(),
            ),
            RustcProbe::Failed(msg) => push(&mut lines, false, false, "rustc", format!("unavailable: {msg}")),
        }
        lines
    }

    pub fn handoff_markdown(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("# Handoff — {}\n\n", self.session.title));
        out.push_str(&format!("- Generated: {}\n", util::format_unix(util::now_unix())));
        out.push_str(&format!("- Session: {}\n", self.session.id));
        out.push_str(&format!("- Workspace: {}\n", self.cwd.display()));
        out.push_str(&format!("- Model: {} (only model)\n", model::only_model().display_name));
        out.push_str(&format!("- Agent: {}\n", self.session.active_agent));
        out.push_str(&format!("- Goal: {}\n\n", self.session.goal.status_line()));
        out.push_str("## Current state\n\n");
        let recent: Vec<&ChatMessage> = self.session.messages.iter().rev().take(10).collect();
        if recent.is_empty() {
            out.push_str("No conversation yet.\n");
        } else {
            for m in recent.into_iter().rev() {
                let label = match m.role.as_str() {
                    "user" => "User",
                    "assistant" => "Assistant",
                    "tool" => "Tool",
                    other => other,
                };
                out.push_str(&format!("- **{label}**: {}\n", util::truncate_chars(m.content.trim(), 400)));
            }
        }
        out.push_str("\n## Open todos\n\n");
        if self.todos.is_empty() {
            out.push_str("None.\n");
        } else {
            for t in &self.todos {
                out.push_str(&format!("- [{}] {}\n", if t.status == "completed" { "x" } else { " " }, t.content));
            }
        }
        out.push_str("\n## Next steps\n\n");
        if self.session.goal.is_active() || self.session.goal.is_paused() {
            out.push_str(&format!("1. Continue the active goal: {}\n", self.session.goal.objective.clone().unwrap_or_default()));
        } else {
            out.push_str("1. Review the conversation above and continue the task.\n");
        }
        out.push_str("2. Read the current files before editing; verify on the real surface.\n");
        out.push_str(&format!("3. Resume with: omo-code --resume {}\n", self.session.id));
        out
    }

    pub fn system_prompt(&self, user_query: &str) -> String {
        let m = model::only_model();
        let mut prompt = String::new();
        prompt.push_str(&format!(
            "You are {APP_NAME} (Rust), a native Oh My OpenAgent coding agent running in the OpenCode Rust stack.\n\
             Model: {} ({}) — this is the only model available post-install.\nWorkspace: {}\nDate: {}\n\n",
            m.display_name,
            m.api_model,
            self.cwd.display(),
            util::format_unix(util::now_unix())
        ));
        if let Some(agent) = self.active_agent() {
            prompt.push_str(&format!(
                "Active agent: {} ({}) — {}\n{}\n\n",
                agent.id, agent.kind, agent.description, agent.prompt
            ));
        }
        let mut subagents: Vec<&AgentSpec> = self
            .agents
            .iter()
            .filter(|a| a.mode != AgentMode::Primary)
            .collect();
        subagents.sort_by(|a, b| a.id.cmp(&b.id));
        if !subagents.is_empty() {
            prompt.push_str("Available subagents (task agent field):\n");
            for a in subagents {
                let description = if a.description.trim().is_empty() {
                    "This subagent should only be called when explicitly requested."
                } else {
                    a.description.trim()
                };
                prompt.push_str(&format!("- {}: {}\n", a.id, description));
            }
            prompt.push('\n');
        }
        prompt.push_str(
            "Operating rules:\n\
             - Read a file before editing it; prefer edit over rewriting whole files.\n\
             - Gather facts with read, grep, glob, ls and bash before deciding.\n\
             - Run the relevant check or build to verify changes on the real surface.\n\
             - Use todo_write for multi-step work and goal tools when a goal is active.\n\
             - Never invent file contents or APIs. [slash commands starting with / are human interface, not tools]\n\n",
        );
        if let Some(cont) = self.session.goal.continuation_prompt() {
            prompt.push_str(&cont);
            prompt.push_str("\n\n");
        }
        let agents_md = self.cwd.join("AGENTS.md");
        if let Ok(text) = std::fs::read_to_string(&agents_md) {
            prompt.push_str("Project instructions (AGENTS.md):\n");
            prompt.push_str(&util::truncate_chars(&text, 6000));
            prompt.push_str("\n\n");
        }
        let memory_ctx = self.memory.recall_context(user_query, 4);
        if !memory_ctx.is_empty() {
            prompt.push_str(&memory_ctx);
            prompt.push_str("\n\n");
        }
        let enabled: Vec<&str> = self
            .plugins
            .specs
            .iter()
            .filter(|p| self.plugins.is_enabled(&p.id))
            .map(|p| p.id.as_str())
            .collect();
        prompt.push_str(&format!("Enabled OmO plugins: {}\n", enabled.join(", ")));
        let skills = self.plugins.enabled_skills();
        if !skills.is_empty() {
            prompt.push_str(&format!("Available skills (load with the skill tool): {}\n", skills.join(", ")));
        }
        if !self.todos.is_empty() {
            prompt.push_str("\nCurrent todos:\n");
            for t in &self.todos {
                prompt.push_str(&format!("- [{}] {} (id {})\n", t.status, t.content, t.id));
            }
        }
        if let Some(note) = self.session.meta.get("btw") {
            prompt.push_str(&format!("\nUser by-the-way note: {note}\n"));
        }
        prompt.push_str(&format!(
            "\nMoore automaton: state={} output={} events={} frozen={}\n",
            self.session.automaton.state.as_str(),
            self.session.automaton.state.output(),
            self.session.automaton.event_count,
            self.session.automaton.frozen
        ));
        prompt
    }

    pub fn handle_slash(&mut self, input: &str) -> SlashOutcome {
        let mut out = SlashOutcome {
            lines: Vec::new(),
            quit: false,
            agent_prompt: None,
            direct_subagent: None,
        };
        let parsed = match slash::parse_slash(input) {
            Some(p) => p,
            None => {
                out.lines.push("Not a slash command.".to_string());
                return out;
            }
        };
        let spec = match slash::find_spec(&parsed.name) {
            Some(s) => s,
            None => {
                let suggestions = slash::suggestions(&parsed.name);
                out.lines.push(format!("Unknown command /{}.", parsed.name));
                if !suggestions.is_empty() {
                    out.lines.push(format!(
                        "Did you mean: {}",
                        suggestions.iter().take(5).map(|c| format!("/{}", c.name)).collect::<Vec<_>>().join(", ")
                    ));
                }
                out.lines.push("Run /help for all commands.".to_string());
                return out;
            }
        };
        if !self.plugins.is_command_enabled(spec.name) {
            let owner = self
                .plugins
                .plugin_for_command(spec.name)
                .map(|p| p.id.clone())
                .unwrap_or_else(|| "unknown".to_string());
            out.lines.push(format!(
                "/{} belongs to plugin '{}', which is disabled. Enable it with /plugin enable {}",
                spec.name, owner, owner
            ));
            return out;
        }
        let args = parsed.args.clone();
        let rest = parsed.raw_args.trim().to_string();
        let session_before = serde_json::to_string(&self.session).ok();
        match spec.name {
            "help" => {
                if let Some(first) = args.first() {
                    match slash::help_for(first) {
                        Some(lines) => out.lines.extend(lines),
                        None => {
                            out.lines.push(format!("Unknown command '{first}'. Run /help."));
                        }
                    }
                } else {
                    out.lines.push(format!("{APP_NAME} {APP_VERSION} — slash commands"));
                    out.lines.push("Type a prompt to talk to the agent, or use a command below.".to_string());
                    out.lines.extend(slash::help_lines());
                }
            }
            "commands" => {
                for c in slash::COMMANDS {
                    out.lines.push(format!(
                        "/{:<18} [{}]  {}",
                        c.name, c.plugin, c.summary
                    ));
                }
            }
            "status" => out.lines.extend(self.status_report()),
            "doctor" => out.lines.extend(self.doctor_report()),
            "models" => {
                out.lines.push("Available models (post-install catalog):".to_string());
                for choice in model::model_choices() {
                    out.lines.push(format!("  {choice}"));
                }
                out.lines.push(format!(
                    "Strict policy: exactly {} model. Every agent, category and fallback uses it.",
                    model::AVAILABLE_MODELS.len()
                ));
            }
            "model" => {
                if !args.is_empty() {
                    match model::resolve_model(&rest) {
                        Ok(m) => out.lines.push(format!(
                            "Already using the only available model: {} [{}]",
                            m.display_name, m.id
                        )),
                        Err(e) => out.lines.push(e),
                    }
                } else {
                    let m = model::only_model();
                    out.lines.push(format!("Current model: {} [{}]", m.display_name, m.id));
                    out.lines.push(format!(
                        "Context window: {} tokens, max output: {}, reasoning: {}",
                        m.context_window, m.max_output, self.session.reasoning
                    ));
                    out.lines.push("This is the only model available post-install. See /models.".to_string());
                }
            }
            "agent" => {
                if let Some(first) = args.first() {
                    match agents::find_agent(&self.agents, first) {
                        Some(a) => {
                            self.session.active_agent = a.id.clone();
                            if self.session.meta.get("reasoning_manual").map(|v| v.as_str()) != Some("1") {
                                self.session.reasoning = "auto".to_string();
                            }
                            out.lines.push(format!("Active role → {} [{}] ({})", a.name, a.id, a.kind));
                            out.lines.push(a.description.clone());
                            out.lines.push(format!("Default effort: {} · auto-selected when reasoning is auto · model: {}", a.reasoning, a.model_display));
                        }
                        None => {
                            out.lines.push(format!("Unknown role '{first}'."));
                            out.lines.push(self.agent_list_line());
                        }
                    }
                } else if let Some(a) = self.active_agent() {
                    out.lines.push(format!("Active role: {} [{}] ({}) · effort policy: {}", a.name, a.id, a.kind, self.effort_policy()));
                    out.lines.push(a.description.clone());
                }
            }
            "agents" => {
                out.lines.push(format!("Active role: {}", self.active_agent().map(|a| a.name.clone()).unwrap_or_else(|| self.session.active_agent.clone())));
                out.lines.push("Agents (Oh My OpenAgent roles):".to_string());
                for a in &self.agents {
                    if a.kind == "agent" {
                        out.lines.push(format!(
                            "  @{:<24} {:<24} ({}) {}{}",
                            a.id,
                            a.name,
                            a.reasoning,
                            a.description,
                            if a.read_only { " [read-only]" } else { "" }
                        ));
                    }
                }
                out.lines.push("Categories (task tool categories):".to_string());
                for a in agents::categories(&self.agents) {
                    out.lines.push(format!("  @{:<24} ({}) {}", a.id, a.reasoning, a.description));
                }
                out.lines.push(format!("Model for all of them: {}", model::only_model().display_name));
                out.lines.push("Switch with /agent <name>. Run one directly with /subagent <name> <prompt>.".to_string());
            }
            "thinking" | "efforts" => {
                if let Some(first) = args.first() {
                    let f = first.to_ascii_lowercase();
                    if f == "auto" || f == "role" || f == "autonomous" {
                        self.session.reasoning = "auto".to_string();
                        self.session.meta.remove("reasoning_manual");
                        let sample = self.auto_reasoning("continue the task");
                        out.lines.push(format!("Reasoning effort: auto — chosen per turn from the active role and task difficulty (sample: {sample})."));
                    } else {
                        match model::normalize_reasoning(first) {
                            Ok(level) => {
                                self.session.reasoning = level.to_string();
                                self.session.meta.insert("reasoning_manual".into(), "1".into());
                                out.lines.push(format!("Reasoning effort pinned to '{level}'. Use /thinking auto to return to autonomous selection."));
                            }
                            Err(e) => out.lines.push(e),
                        }
                    }
                } else {
                    out.lines.push(format!("Reasoning effort policy: {} (effective now: {})", self.effort_policy(), self.effective_reasoning("continue the task")));
                    out.lines.push(format!("Valid: auto, {}", model::REASONING_LEVELS.join(", ")));
                }
            }
            "autocompact" => {
                let first = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                match first.as_str() {
                    "" | "status" => {
                        let (en, pct, keep, max_msgs) = self.compaction_settings();
                        out.lines.push(format!(
                            "Auto-compaction: {} · threshold {}% of {} ctx · keep {} · max {} messages · {} compaction(s) so far",
                            if en { "on" } else { "off" },
                            pct,
                            model::only_model().context_window,
                            keep,
                            max_msgs,
                            self.session.meta.get("compaction_count").map(String::as_str).unwrap_or("0")
                        ));
                        out.lines.push(format!("Now: ~{} tokens, {} messages", self.session.estimate_tokens(), self.session.messages.len()));
                        if let Some(why) = self.needs_auto_compact() {
                            out.lines.push(format!("Next turn will auto-compact after completion: {why}"));
                        }
                    }
                    "on" => {
                        self.session.meta.insert("autocompact".into(), "on".into());
                        out.lines.push("Auto-compaction enabled — runs after every turn once the threshold is reached.".into());
                    }
                    "off" => {
                        self.session.meta.insert("autocompact".into(), "off".into());
                        out.lines.push("Auto-compaction disabled. Use /compact to compact manually.".into());
                    }
                    "threshold" => {
                        if let Some(v) = args.get(1).and_then(|s| s.trim_end_matches('%').parse::<u64>().ok()) {
                            let v = v.clamp(10, 95);
                            self.session.meta.insert("autocompact_pct".into(), v.to_string());
                            out.lines.push(format!("Compaction threshold set to {v}% of the context window."));
                        } else {
                            out.lines.push("Usage: /autocompact threshold <10-95>".into());
                        }
                    }
                    "max-messages" | "max" => {
                        if let Some(v) = args.get(1).and_then(|s| s.parse::<usize>().ok()) {
                            let v = v.max(4);
                            self.session.meta.insert("autocompact_max_messages".into(), v.to_string());
                            out.lines.push(format!("Compaction message limit set to {v}."));
                        } else {
                            out.lines.push("Usage: /autocompact max-messages <n>".into());
                        }
                    }
                    "keep" => {
                        if let Some(v) = args.get(1).and_then(|s| s.parse::<usize>().ok()) {
                            let v = v.max(2);
                            self.session.meta.insert("autocompact_keep".into(), v.to_string());
                            out.lines.push(format!("Compaction keeps the latest {v} messages."));
                        } else {
                            out.lines.push("Usage: /autocompact keep <n>".into());
                        }
                    }
                    other => out.lines.push(format!("Unknown /autocompact option '{other}'. Use: status | on | off | threshold <pct> | max-messages <n> | keep <n>")),
                }
            }
            "autoloop" => {
                let first = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                match first.as_str() {
                    "" | "status" => {
                        out.lines.push(format!(
                            "Autonomous goal loop: {} · max {} continuations · goal: {}",
                            if self.goal_loop_enabled() { "on" } else { "off" },
                            self.goal_max_iterations(),
                            self.session.goal.status_line()
                        ));
                    }
                    "on" => {
                        self.session.meta.insert("goal_loop".into(), "on".into());
                        out.lines.push("Autonomous goal loop enabled — active goals continue after each turn until complete, paused, or max iterations.".into());
                    }
                    "off" => {
                        self.session.meta.insert("goal_loop".into(), "off".into());
                        out.lines.push("Autonomous goal loop disabled.".into());
                    }
                    "max" => {
                        if let Some(v) = args.get(1).and_then(|s| s.parse::<usize>().ok()) {
                            let v = v.clamp(1, 200);
                            self.session.meta.insert("goal_max_iterations".into(), v.to_string());
                            out.lines.push(format!("Goal loop cap set to {v} continuations."));
                        } else {
                            out.lines.push("Usage: /autoloop max <1-200>".into());
                        }
                    }
                    other => out.lines.push(format!("Unknown /autoloop option '{other}'. Use: status | on | off | max <n>")),
                }
            }
            "logs" => {
                let n = args.first().and_then(|s| s.parse::<usize>().ok()).unwrap_or(40).clamp(1, 300);
                let lines = logging::recent(n);
                if lines.is_empty() {
                    out.lines.push("No log lines captured yet (set OMO_LOG=debug for more detail).".to_string());
                } else {
                    out.lines.extend(lines);
                }
                if let Some(path) = logging::log_path() {
                    out.lines.push(format!("Log file: {path}"));
                }
            }
            "perf" => {
                out.lines.push(format!(
                    "Session ~{} tokens across {} messages · store index {} files · log {}",
                    self.session.estimate_tokens(),
                    self.session.messages.len(),
                    self.store.dir.display(),
                    logging::log_path().unwrap_or_else(|| "(uninitialised)".into())
                ));
                let timings = logging::recent_timings(40);
                if timings.is_empty() {
                    out.lines.push("No timings recorded yet.".to_string());
                } else {
                    out.lines.push("Recent timings:".to_string());
                    out.lines.extend(timings);
                }
            }
            "connect" => {
                if args.is_empty() {
                    out.lines.push("Connect a provider — OpenCode desktop style:".to_string());
                    for p in config::PROVIDERS {
                        let cred = config::resolve_provider_key(p.id);
                        out.lines.push(format!(
                            "  {:<13} {:<12} {} — {}",
                            p.id,
                            p.name,
                            if cred.is_some() { "connected" } else { "not connected" },
                            p.note
                        ));
                        if let Some(c) = cred {
                            out.lines.push(format!("      key: {}", c.redacted()));
                        }
                    }
                    out.lines.push("Usage: /connect \"OpenCode Go\" <api-key> · /connect opencode-zen <api-key> · /connect openrouter <api-key>".to_string());
                    out.lines.push("In the desktop app, /connect opens the Connect dialog.".to_string());
                } else {
                    match config::parse_provider_args(&args) {
                        Some((info, rest_args)) => {
                            if rest_args.is_empty() {
                                out.lines.push(format!("{} selected. Provide its API key: /connect {} <api-key> (desktop opens the Connect dialog).", info.name, info.id));
                                if let Some(c) = config::resolve_provider_key(info.id) {
                                    out.lines.push(format!("Currently connected: {}", c.redacted()));
                                }
                            } else if rest_args.len() > 1 {
                                out.lines.push(format!("Usage: /connect {} <api-key> — API key must be a single argument with no whitespace.", info.id));
                            } else {
                                let key = &rest_args[0];
                                if key.is_empty() || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
                                    out.lines.push(format!("{}: API key must not contain whitespace or control characters.", info.name));
                                } else {
                                    match config::save_provider_key(info.id, key) {
                                        Ok(msg) => {
                                            out.lines.push(msg);
                                            self.session.meta.insert("connected_provider".into(), info.id.to_string());
                                            self.session.meta.insert("provider".into(), info.id.to_string());
                                            self.refresh_credentials();
                                            logging::info("connect", format!("provider {} connected", info.id));
                                        }
                                        Err(e) => out.lines.push(e),
                                    }
                                }
                            }
                        }
                        None => {
                            let shown = args.first().cloned().unwrap_or_default();
                            out.lines.push(format!("Unknown provider '{}'. Known: OpenCode Go (opencode-go), OpenCode Zen (opencode-zen), OpenRouter (openrouter).", shown));
                        }
                    }
                }
            }
            "disconnect" => {
                if args.is_empty() {
                    out.lines.push("Usage: /disconnect <opencode-go|opencode-zen|openrouter>".to_string());
                } else {
                    match config::parse_provider_args(&args) {
                        Some((info, rest)) if rest.is_empty() => {
                            match config::remove_provider_key(info.id) {
                                Ok(msg) => {
                                    out.lines.push(msg);
                                    if self.session.meta.get("provider").map(String::as_str) == Some(info.id) {
                                        self.session.meta.remove("provider");
                                    }
                                    if self.session.meta.get("connected_provider").map(String::as_str) == Some(info.id) {
                                        self.session.meta.remove("connected_provider");
                                    }
                                    self.refresh_credentials();
                                }
                                Err(e) => out.lines.push(e),
                            }
                        }
                        Some(_) => out.lines.push("Usage: /disconnect <opencode-go|opencode-zen|openrouter>".to_string()),
                        None => {
                            let shown = args.first().cloned().unwrap_or_default();
                            out.lines.push(format!("Unknown provider '{}'.", shown));
                        }
                    }
                }
            }
            "subagent" => {
                if args.is_empty() {
                    out.lines.push("Usage: /subagent <agent> <prompt> — runs the subagent directly with DeepSeek and records it in the Subagents panel.".to_string());
                    out.lines.push(self.subagent_roles_line());
                } else {
                    let name = args[0].clone();
                    let prompt = args[1..].join(" ").trim().to_string();
                    match agents::find_agent(&self.agents, &name) {
                        Some(a) if !prompt.is_empty() => {
                            out.lines.push(format!("Subagent {} ({}) started with {}.", a.name, a.id, model::only_model().display_name));
                            out.direct_subagent = Some((a.id.clone(), prompt));
                        }
                        Some(_) => out.lines.push(format!("Missing prompt. Usage: /subagent {} <prompt>", name)),
                        None => {
                            out.lines.push(format!("Unknown subagent role '{name}'."));
                            out.lines.push(self.subagent_roles_line());
                        }
                    }
                }
            }
            "subagents" => {
                if self.subagents.is_empty() {
                    out.lines.push("No subagent runs in this session yet. Use /subagent <agent> <prompt> or let the agent call the task tool.".to_string());
                } else {
                    out.lines.push(format!("Subagent runs ({}):", self.subagents.len()));
                    for r in self.subagents.iter().rev().take(20) {
                        out.lines.push(format!(
                            "  {} [{}] {} · {} · {} step(s) · {}ms · {}",
                            r.id,
                            r.status,
                            r.agent,
                            r.model,
                            r.steps,
                            r.duration_ms,
                            util::truncate_chars(&r.prompt.replace('\n', " "), 80)
                        ));
                    }
                }
                out.lines.push(self.subagent_roles_line());
            }
            "map" => {
                let target = if rest.is_empty() { "the workspace root".to_string() } else { rest.clone() };
                out.agent_prompt = Some(format!(
                    "Build a repository map of {target}. Delegate the search with the task tool to the explore agent (subagent_type \"explore\"), then report: top-level layout and purpose of each crate/module, entry points, build/test/lint commands, where the main concerns live (config, provider, session store, tools, UI) with exact file paths, and the 5-10 most important files to read first. Concise, path-backed, no edits."
                ));
                out.lines.push(format!("Mapping {target} via the explore subagent…"));
            }
            "ultracode" => {
                if rest.is_empty() {
                    out.lines.push("Usage: /ultracode <task> — max-effort Sisyphus orchestration with autonomous goal loop.".to_string());
                } else {
                    self.session.goal.set(&rest);
                    self.session.meta.insert("force_reasoning".into(), "max".into());
                    out.agent_prompt = Some(format!(
                        "ULTRACODE MODE. Task: {rest}\n\nYou are Sisyphus orchestrating at maximum effort. 1) Restate the goal and acceptance criteria. 2) Decompose into independent workstreams and delegate them in parallel using the task tool with the best category (ultrabrain, deep, visual-engineering, artistry, quick, unspecified-high, writing) or named agent (explore, oracle, hephaestus, metis, momus, librarian). 3) Integrate the results yourself and resolve conflicts. 4) Verify on the real surface: run the relevant tests/build and inspect the output. 5) When every criterion is proven, call update_goal with status \"complete\" and an audit note. Keep iterating autonomously until then."
                    ));
                    out.lines.push(format!("Ultracode armed: goal set, effort max, autonomous loop active · {}", model::only_model().display_name));
                }
            }
            "mass-ulw" => {
                if rest.is_empty() {
                    out.lines.push("Usage: /mass-ulw <task> (aliases: /ulw-loop, /ralph-loop) — DAG-wave goal loop through Atlas.".to_string());
                } else {
                    self.session.goal.set(&rest);
                    self.session.meta.insert("force_reasoning".into(), "xhigh".into());
                    out.agent_prompt = Some(format!(
                        "MASS-ULW / RALPH LOOP. Task: {rest}\n\nAct as Atlas executing waves: 1) Write the task dependency graph and parallel waves (todo_write). 2) For each ready wave, delegate every independent task in parallel with the task tool to the matching category/agent, then collect and verify each result. 3) Update the todos and boulder state as waves complete. 4) Run the proving checks after every wave. 5) Loop autonomously until the task is fully verified, then call update_goal with status \"complete\" and an audit note."
                    ));
                    out.lines.push(format!("Mass-ulw armed: goal set, effort xhigh, autonomous loop active · {}", model::only_model().display_name));
                }
            }
            "goal" => {
                let lower = rest.to_ascii_lowercase();
                if rest.is_empty() || lower == "show" {
                    out.lines.push(self.session.goal.status_line());
                    if let Some(obj) = &self.session.goal.objective {
                        out.lines.push(format!("Objective: {obj}"));
                    }
                    if !self.session.goal.audit_notes.is_empty() {
                        out.lines.push(format!("Audit notes: {}", self.session.goal.audit_notes.join(" | ")));
                    }
                } else if lower == "pause" {
                    out.lines.push(self.session.goal.pause());
                } else if lower == "resume" {
                    out.lines.push(self.session.goal.resume());
                } else if lower == "clear" {
                    out.lines.push(self.session.goal.clear());
                } else {
                    out.lines.push(self.session.goal.set(&rest));
                    out.lines.push("Autonomous goal loop is active while the goal is active — continuations run after each turn until complete, paused, or the /autoloop cap. Use /goal pause or Esc to stop it.".to_string());
                }
            }
            "stop-continuation" => {
                let mut lines = vec![self.session.goal.pause()];
                let cleared = plan::clear_boulder(&self.cwd);
                lines.push(if cleared { "Boulder state cleared.".to_string() } else { "No boulder state to clear.".to_string() });
                out.lines.extend(lines);
            }
            "refactor" => {
                if rest.is_empty() {
                    out.lines.push("Usage: /refactor <target> [--scope=file|module|project] [--strategy=safe|aggressive]".to_string());
                } else {
                    out.agent_prompt = Some(format!(
                        "Refactor: {rest}\n\nWorkflow: (1) read the target and its callers, (2) check language-server diagnostics / syntax, (3) analyze architecture before changes, (4) make small safe refactors matching existing style, (5) run the relevant tests/build and report what changed and what was verified. Do not change public behavior unless the request asks for it."
                    ));
                    out.lines.push(format!("Starting refactor workflow for: {rest}"));
                }
            }
            "ulw-execute" => {
                let plan_name = args.iter().find(|a| !a.starts_with("--")).map(|s| s.as_str());
                match plan::load_plan(&self.cwd, plan_name) {
                    Ok(work_plan) => {
                        let boulder = plan::Boulder {
                            plan_name: Some(work_plan.name.clone()),
                            step: work_plan.steps.iter().find(|s| !s.done).map(|s| s.index).unwrap_or(1),
                            status: "in_progress".to_string(),
                            updated_at: util::now_unix(),
                        };
                        let _ = plan::save_boulder(&self.cwd, &boulder);
                        if !self.session.goal.is_active() {
                            self.session.goal.set(&format!("Execute plan: {}", work_plan.title));
                        }
                        let mut prompt = format!(
                            "Execute this work plan: {}\nPlan file: {}\n\nSteps:\n",
                            work_plan.title, work_plan.path
                        );
                        for s in &work_plan.steps {
                            prompt.push_str(&format!("{}. [{}] {}\n", s.index, if s.done { "x" } else { " " }, s.text));
                        }
                        prompt.push_str("\nFollow the plan in order, register todos, verify each step on the real surface, and stop only when the plan is complete or you are genuinely blocked.");
                        out.agent_prompt = Some(prompt);
                        out.lines.push(format!(
                            "Loaded plan '{}' ({} steps, {} done). Boulder set at step {}.",
                            work_plan.title,
                            work_plan.steps.len(),
                            work_plan.steps.iter().filter(|s| s.done).count(),
                            boulder.step
                        ));
                    }
                    Err(e) => out.lines.push(e),
                }
            }
            "remove-ai-slops" => {
                let scope = if rest.is_empty() { "the current diff and files changed on this branch".to_string() } else { rest.clone() };
                out.agent_prompt = Some(format!(
                    "Remove AI-generated code smells from {scope}. First inspect the diff/files. Remove verbose or redundant comments, redundant error handling, over-abstracted helpers, junk tests (prose pins, source greps, mock echoes), and generic phrasing. Preserve behavior and run the relevant tests afterwards."
                ));
                out.lines.push(format!("Starting remove-ai-slops review for {scope}."));
            }
            "handoff" => {
                let mut md = self.handoff_markdown();
                if !rest.is_empty() {
                    md.push_str(&format!("\n## Extra notes\n\n{rest}\n"));
                }
                self.config.paths.handoffs_dir.exists().then_some(()).unwrap_or_else(|| {
                    let _ = std::fs::create_dir_all(&self.config.paths.handoffs_dir);
                });
                let file = self
                    .config
                    .paths
                    .handoffs_dir
                    .join(format!("handoff-{}-{}.md", self.session.id, util::now_unix()));
                match std::fs::write(&file, &md) {
                    Ok(_) => {
                        out.lines.push(format!("Handoff written to {}", file.display()));
                        out.lines.push(format!("Resume with: omo-code --resume {}", self.session.id));
                    }
                    Err(e) => out.lines.push(format!("Failed to write handoff: {e}")),
                }
            }
            "hyperplan" => {
                if rest.is_empty() {
                    out.lines.push("Usage: /hyperplan <goal>".to_string());
                } else {
                    out.agent_prompt = Some(format!(
                        "Run an adversarial hyperplan for: {rest}\n\nProcess: (1) draft a concrete plan with scope, decisions, verification and risks; (2) red-team it from at least two hostile roles: an implementer who must build it and a reviewer who must break it (edge cases, security, concurrency, Windows behavior, missing verification); (3) resolve every disagreement into a decision; (4) output the final decision-complete plan with numbered steps and explicit checks."
                    ));
                    out.lines.push(format!("Starting hyperplan for: {rest}"));
                }
            }
            "init-deep" => {
                out.agent_prompt = Some(format!(
                    "Analyze this repository and generate a hierarchical AGENTS.md knowledge base.{} Cover directory structure, build/run/test commands, conventions, architecture boundaries and gotchas. Keep each file concise and grounded in files you actually read.",
                    if rest.is_empty() { String::new() } else { format!(" Arguments: {rest}.") }
                ));
                out.lines.push("Starting init-deep AGENTS.md generation.".to_string());
            }
            "skill" => {
                if let Some(first) = args.first() {
                    match tools_exec::tool_skill(&self.cwd, first) {
                        Ok(text) => out.lines.push(text),
                        Err(e) => out.lines.push(e),
                    }
                } else {
                    out.lines.push(format!("Enabled skills: {}", self.plugins.enabled_skills().join(", ")));
                    out.lines.push("Usage: /skill <name>".to_string());
                }
            }
            "skills" => {
                out.lines.push(format!("Plugin skills: {}", self.plugins.enabled_skills().join(", ")));
                let paths = config::OmoPaths::discover(&self.cwd);
                for dir in [
                    self.cwd.join(".agents").join("skills"),
                    config::home_dir().join(".config").join("opencode").join("skills"),
                    paths.agent_dir.join("skills"),
                ] {
                    if let Ok(entries) = std::fs::read_dir(&dir) {
                        let mut names: Vec<String> = entries
                            .filter_map(|e| e.ok())
                            .filter(|e| e.path().join("SKILL.md").is_file())
                            .map(|e| e.file_name().to_string_lossy().to_string())
                            .collect();
                        names.sort();
                        if !names.is_empty() {
                            out.lines.push(format!("{}: {}", dir.display(), names.join(", ")));
                        }
                    }
                }
            }
            "plugins" => out.lines.extend(self.plugins.summary_lines()),
            "plugin" => {
                match (args.first().map(|s| s.as_str()), args.get(1).map(|s| s.as_str())) {
                    (Some("enable"), Some(id)) => match self.plugins.set_enabled(id, true) {
                        Ok(_) => {
                            self.config.plugin_overrides.insert(id.to_string(), true);
                            let _ = self.config.save_settings(&json!({"cwd": self.cwd.display().to_string()}));
                            out.lines.push(format!("Plugin '{id}' enabled."));
                        }
                        Err(e) => out.lines.push(e),
                    },
                    (Some("disable"), Some(id)) => match self.plugins.set_enabled(id, false) {
                        Ok(_) => {
                            self.config.plugin_overrides.insert(id.to_string(), false);
                            let _ = self.config.save_settings(&json!({"cwd": self.cwd.display().to_string()}));
                            out.lines.push(format!("Plugin '{id}' disabled."));
                        }
                        Err(e) => out.lines.push(e),
                    },
                    (Some("status"), Some(id)) => {
                        let state = self.plugins.is_enabled(id);
                        let spec = self.plugins.specs.iter().find(|p| p.id == id);
                        out.lines.push(format!(
                            "Plugin '{}' is {}, commands: {}",
                            id,
                            if state { "enabled" } else { "disabled" },
                            spec.map(|s| if s.commands.is_empty() { "(none)".to_string() } else { s.commands.join(" ") }).unwrap_or_else(|| "unknown plugin".into())
                        ));
                    }
                    _ => {
                        out.lines.push("Usage: /plugin enable <id> | /plugin disable <id> | /plugin status <id>".to_string());
                        out.lines.push(format!("{} plugin specs; run /plugins to list.", self.plugins.specs.len()));
                    }
                }
            }
            "moore" => {
                let sub = args.first().map(|s| s.as_str()).unwrap_or("status");
                if sub == "dot" {
                    out.lines.push("Mermaid state diagram:".to_string());
                    out.lines.push(self.session.automaton.mermaid());
                    out.lines.push("Graphviz DOT:".to_string());
                    out.lines.push(self.session.automaton.dot());
                } else {
                    let arg = if args.len() > 1 { args[1..].join(" ") } else { String::new() };
                    match self.session.automaton.drive(sub, &arg) {
                        Ok(msg) => out.lines.push(msg),
                        Err(e) => out.lines.push(e),
                    }
                    if sub == "freeze" || sub == "resume" {
                        self.session.trigger_state.trigger(sub, util::now_millis());
                    }
                }
            }
            "computer" => {
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
                match sub.as_str() {
                    "on" => match self.plugins.set_enabled("plugin-computer-use", true) {
                        Ok(_) => {
                            self.config.plugin_overrides.insert("plugin-computer-use".into(), true);
                            let _ = self.config.save_settings(&json!({"cwd": self.cwd.display().to_string()}));
                            out.lines.push("Computer use enabled. Input still requires OS permissions.".to_string());
                        }
                        Err(e) => out.lines.push(e),
                    },
                    "off" => match self.plugins.set_enabled("plugin-computer-use", false) {
                        Ok(_) => {
                            self.config.plugin_overrides.insert("plugin-computer-use".into(), false);
                            let _ = self.config.save_settings(&json!({"cwd": self.cwd.display().to_string()}));
                            out.lines.push("Computer use disabled.".to_string());
                        }
                        Err(e) => out.lines.push(e),
                    },
                    "stop" => out.lines.push(self.session.automaton.drive("freeze", "").unwrap_or_default()),
                    "resume" => out.lines.push(self.session.automaton.drive("resume", "").unwrap_or_default()),
                    _ => {
                        out.lines.push(format!(
                            "Computer use: plugin {}, engine {}",
                            if self.plugins.is_enabled("plugin-computer-use") { "enabled" } else { "disabled" },
                            match find_computer_engine() {
                                Some(p) => format!("ready at {}", p.display()),
                                None => "not found (run OmO Native doctor)".to_string(),
                            }
                        ));
                        out.lines.push("Subcommands: on | off | status | stop | resume".to_string());
                    }
                }
            }
            "memory" => {
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "list".to_string());
                match sub.as_str() {
                    "list" => out.lines.push(self.memory.render()),
                    "search" => {
                        let q = args[1..].join(" ");
                        let hits = self.memory.search(&q);
                        if hits.is_empty() {
                            out.lines.push(format!("No memory notes match '{q}'."));
                        } else {
                            out.lines.push(format!("{} match(es) for '{q}':", hits.len()));
                            for (score, n) in hits {
                                out.lines.push(format!("  [{:.2}] [{}] {}: {}", score, n.id, n.title, util::truncate_chars(&n.body, 200)));
                            }
                        }
                    }
                    "add" => {
                        let text = rest.strip_prefix("add").unwrap_or(&rest).trim().to_string();
                        match self.memory.add(&text, &[]) {
                            Ok(n) => out.lines.push(format!("Saved memory note {}: {}", n.id, n.title)),
                            Err(e) => out.lines.push(e),
                        }
                    }
                    "clear" => {
                        let ids: Vec<String> = self.memory.notes.iter().map(|n| n.id.clone()).collect();
                        for id in ids {
                            let _ = self.memory.remove(&id);
                        }
                        out.lines.push("Memory cleared.".to_string());
                    }
                    _ => out.lines.push("Usage: /memory [list|search <query>|add <text>|clear]".to_string()),
                }
            }
            "remember" => {
                if rest.is_empty() {
                    out.lines.push("Usage: /remember <text>".to_string());
                } else {
                    match self.memory.add(&rest, &[]) {
                        Ok(n) => out.lines.push(format!("Remembered [{}]: {}", n.id, n.title)),
                        Err(e) => out.lines.push(e),
                    }
                }
            }
            "sessions" => {
                let list = self.store.list();
                if list.is_empty() {
                    out.lines.push("No persisted sessions yet.".to_string());
                } else {
                    out.lines.push(format!("Sessions ({}):", list.len()));
                    for s in list {
                        let current = if s.id == self.session.id { "*" } else { " " };
                        out.lines.push(format!(
                            "{current} {} | {} | {} msgs | {} | {}",
                            s.id,
                            s.title,
                            s.messages,
                            util::format_unix(s.updated_at),
                            s.cwd
                        ));
                    }
                }
            }
            "resume" => {
                let target = if let Some(first) = args.first() {
                    let list = self.store.list();
                    match list.iter().find(|s| s.id == *first || s.id.starts_with(first)) {
                        Some(summary) => match self.store.load(&summary.id) {
                            Ok(s) => Some(s),
                            Err(e) => {
                                out.lines.push(e);
                                None
                            }
                        },
                        None => None,
                    }
                } else {
                    self.store
                        .latest_root_for_cwd(&self.cwd.display().to_string(), Some(&self.session.id))
                };
                match target {
                    Some(s) if !s.is_orchestrator() => {
                        out.lines.push(format!(
                            "Cannot resume subagent session {} as a main session.",
                            s.id
                        ));
                    }
                    Some(mut s) => {
                        let _ = self.save();
                        s.model_id = model::only_model().id.to_string();
                        if s.reasoning.is_empty() {
                            s.reasoning = self.config.reasoning.clone();
                        }
                        self.todos = s.todo.clone();
                        let id = s.id.clone();
                        let title = s.title.clone();
                        let count = s.messages.len();
                        self.session = s;
                        self.session.sync_automaton_lineage();
                        self.reset_runtime_state();
                        if self.depth == 0 {
                            self.subagents =
                                Self::rehydrate_persisted_subagents(&self.store, &self.session.id);
                        }
                        out.lines.push(format!(
                            "Resumed session {id} '{title}' ({count} messages)."
                        ));
                    }
                    None => out.lines.push("No session to resume.".to_string()),
                }
            }
            "new" => {
                let _ = self.save();
                let mut session = Session::new(&self.cwd);
                if !rest.is_empty() {
                    session.title = rest.clone();
                }
                session.reasoning = "auto".to_string();
                self.session = session;
                self.todos.clear();
                self.reset_runtime_state();
                out.lines.push(format!("New session {} started.", self.session.id));
            }
            "clear" => {
                self.session.messages.clear();
                self.session.redo_stack.clear();
                self.session.redo_groups.clear();
                self.session.automaton = MooreMachine::new(&self.session.id);
                self.session.sync_automaton_lineage();
                out.lines.push("Session transcript cleared.".to_string());
            }
            "compact" => {
                let keep_override = args.first().and_then(|s| s.parse::<usize>().ok()).map(|v| v.max(2));
                let mut events: Vec<String> = Vec::new();
                let msg = self.compact_now(keep_override, &mut |ev| {
                    if let AgentEvent::Status(s) = ev {
                        events.push(s);
                    }
                });
                out.lines.extend(events);
                out.lines.push(msg);
                out.lines.push(format!("~{} tokens, {} messages left. In the desktop app /compact writes a model summary before trimming.", self.session.estimate_tokens(), self.session.messages.len()));
            }
            "undo" => {
                out.lines.push(self.session.undo().unwrap_or_else(|| "Nothing to undo.".to_string()));
            }
            "redo" => {
                out.lines.push(self.session.redo().unwrap_or_else(|| "Nothing to redo.".to_string()));
            }
            "tasks" => {
                if self.todos.is_empty() {
                    out.lines.push("No todos.".to_string());
                } else {
                    out.lines.push("Todos:".to_string());
                    for t in &self.todos {
                        out.lines.push(format!("  #{:<3} [{}] {}", t.id, t.status, t.content));
                    }
                }
                if !self.durable_tasks.is_empty() {
                    out.lines.push("Durable tasks:".to_string());
                    for t in &self.durable_tasks {
                        out.lines.push(format!("  {} [{}] {} {}", t.id, t.status, t.subject, if t.blocked_by.is_empty() { String::new() } else { format!("blockedBy: {}", t.blocked_by.join(",")) }));
                    }
                }
            }
            "tools" => {
                let enabled = tools::enabled_tool_specs(&self.plugins);
                out.lines.push(format!("Enabled tools: {}", enabled.len()));
                for t in &enabled {
                    let plugin = self.plugins.plugin_for_tool(t.name).map(|p| p.id.clone()).unwrap_or_else(|| "core".into());
                    out.lines.push(format!("  {:<22} [{}] {}", t.name, plugin, t.description));
                }
                let all = tools::tool_specs();
                if all.len() > enabled.len() {
                    out.lines.push(format!("{} tool(s) hidden by disabled plugins.", all.len() - enabled.len()));
                }
            }
            "bug" => {
                let mut report = String::new();
                report.push_str(&format!("# Bug report — {APP_NAME} {APP_VERSION}\n\n"));
                report.push_str(&format!("- Time: {}\n", util::format_unix(util::now_unix())));
                report.push_str(&format!("- Workspace: {}\n", self.cwd.display()));
                report.push_str(&format!("- Note: {}\n\n", if rest.is_empty() { "(none)" } else { &rest }));
                report.push_str("## Status\n\n");
                for line in self.status_report() {
                    report.push_str(&format!("- {line}\n"));
                }
                report.push_str("\n## Doctor\n\n");
                for line in self.doctor_report() {
                    report.push_str(&format!("- {line}\n"));
                }
                report.push_str("\n## Recent transcript (redacted)\n\n");
                for m in self.session.messages.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev() {
                    let safe_content = util::redact_secrets(&util::truncate_chars(&m.content, 1200));
                    report.push_str(&format!("### {} ({})\n\n{}\n\n", m.role, util::format_unix(m.at), safe_content));
                }
                let file = self.config.paths.reports_dir.join(format!("bug-{}.md", util::now_unix()));
                let report = util::redact_secrets(&report);
                match std::fs::write(&file, report) {
                    Ok(_) => out.lines.push(format!("Bug report written to {}", file.display())),
                    Err(e) => out.lines.push(format!("Could not write bug report: {e}")),
                }
            }
            "theme" => {
                if let Some(first) = args.first() {
                    let t = first.to_ascii_lowercase();
                    if ["light", "dark", "system"].contains(&t.as_str()) {
                        self.theme = t.clone();
                        self.session.meta.insert("theme".into(), t.clone());
                        out.lines.push(format!("Theme set to {t}."));
                    } else {
                        out.lines.push("Usage: /theme [light|dark|system]".to_string());
                    }
                } else {
                    out.lines.push(format!("Theme: {}", self.theme));
                }
            }
            "version" => {
                out.lines.push(format!("{APP_NAME} {APP_VERSION} — {APP_TAGLINE}"));
                out.lines.push(format!("Model: {}", model::only_model().display_name));
            }
            "init" => {
                let _ = std::fs::create_dir_all(&self.memory.dir);
                let _ = std::fs::create_dir_all(&self.config.paths.handoffs_dir);
                out.lines.push(format!(
                    "Memory repository initialised at {} ({} notes).",
                    self.memory.dir.display(),
                    self.memory.notes.len()
                ));
                out.lines.push("Use /remember <text> or memory_add to persist notes; /reflect or /dream to synthesise.".to_string());
            }
            "recompile" => {
                let ctx = self.memory.recall_context("", 6);
                out.lines.push(format!(
                    "Memory block recompiled: {} note(s), {} chars, injected on the next agent turn.",
                    self.memory.notes.len(),
                    ctx.len()
                ));
            }
            "memory-repository" => {
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
                match sub.as_str() {
                    "set" => {
                        let url = args.get(1).cloned().unwrap_or_default();
                        if url.is_empty() {
                            out.lines.push("Usage: /memory-repository set <url>".to_string());
                        } else {
                            self.session.meta.insert("memory_repository".into(), url.clone());
                            out.lines.push(format!("Memory repository remote set to {url} (push-only; automatic push is not enabled in this build)."));
                        }
                    }
                    "unset" => {
                        self.session.meta.remove("memory_repository");
                        out.lines.push("Memory repository remote removed.".to_string());
                    }
                    "push" => match self.session.meta.get("memory_repository") {
                        Some(url) => out.lines.push(format!(
                            "Memory repository remote: {url}. Automatic push is not enabled in this build; notes live at {}.",
                            self.memory.dir.display()
                        )),
                        None => out.lines.push("No memory repository remote configured. Use /memory-repository set <url>.".to_string()),
                    },
                    _ => out.lines.push(format!(
                        "Memory repository: {} | remote: {} | notes: {}",
                        self.memory.dir.display(),
                        self.session.meta.get("memory_repository").cloned().unwrap_or_else(|| "(none)".into()),
                        self.memory.notes.len()
                    )),
                }
            }
            "sleeptime" => {
                out.lines.push(format!(
                    "Sleeptime memory: manual (no background scheduler in this build). Identity: {}. Notes: {}.",
                    self.session.id,
                    self.memory.notes.len()
                ));
            }
            "reflect" => {
                let focus = if rest.is_empty() {
                    "recent work and durable decisions".to_string()
                } else {
                    rest.clone()
                };
                out.agent_prompt = Some(format!(
                    "Memory reflection: review the recent conversation and existing memory notes, then save concise durable notes with memory_add (tags: [\"reflection\"]) about decisions, conventions, pitfalls and open work. Focus: {focus}. Do not store secrets. Summarize what you saved."
                ));
                out.lines.push(format!("Starting memory reflection on: {focus}"));
            }
            "dream" => {
                let focus = if rest.is_empty() {
                    "all sessions and memory notes".to_string()
                } else {
                    rest.clone()
                };
                out.agent_prompt = Some(format!(
                    "Memory synthesis (dream): use session_list/session_read/session_search and memory_search to find recurring themes, unresolved work and durable facts across sessions. Save a small set of consolidated notes with memory_add (tags: [\"dream\"]) and report them. Focus: {focus}."
                ));
                out.lines.push("Starting memory synthesis across sessions.".to_string());
            }
            "facts" => {
                let facts: Vec<&omo_core::memory::MemoryNote> = self
                    .memory
                    .notes
                    .iter()
                    .filter(|n| n.tags.iter().any(|t| t.eq_ignore_ascii_case("fact")))
                    .collect();
                if facts.is_empty() {
                    out.lines.push("No fact notes. Use /remember with a fact, or memory_add with tags [\"fact\"].".to_string());
                } else {
                    out.lines.push(format!("Fact notes ({}):", facts.len()));
                    for n in facts {
                        out.lines.push(format!("  [{}] {}", n.id, util::truncate_chars(&n.body, 300)));
                    }
                }
            }
            "agreements" => match args.first().map(|s| s.as_str()).unwrap_or("list") {
                "add" => {
                    let text = rest.strip_prefix("add").unwrap_or(&rest).trim().to_string();
                    if text.is_empty() {
                        out.lines.push("Usage: /agreements add <text>".to_string());
                    } else {
                        match self.memory.add(&text, &["agreement".to_string()]) {
                            Ok(n) => out.lines.push(format!("Agreement {} added: {}", n.id, n.title)),
                            Err(e) => out.lines.push(e),
                        }
                    }
                }
                "drop" => {
                    let id = args.get(1).cloned().unwrap_or_default();
                    match self.memory.remove(&id) {
                        Ok(true) => out.lines.push(format!("Agreement {id} dropped.")),
                        _ => out.lines.push(format!("No agreement '{id}'.")),
                    }
                }
                _ => {
                    let notes: Vec<&omo_core::memory::MemoryNote> = self
                        .memory
                        .notes
                        .iter()
                        .filter(|n| n.tags.iter().any(|t| t.eq_ignore_ascii_case("agreement")))
                        .collect();
                    if notes.is_empty() {
                        out.lines.push("No standing agreements. Use /agreements add <text>.".to_string());
                    } else {
                        out.lines.push(format!("Standing agreements ({}):", notes.len()));
                        for n in notes {
                            out.lines.push(format!("  [{}] {}", n.id, util::truncate_chars(&n.body, 300)));
                        }
                    }
                }
            },
            "memfs" => {
                out.lines.push(format!("Memory files in {}:", self.memory.dir.display()));
                match std::fs::read_dir(&self.memory.dir) {
                    Ok(entries) => {
                        let mut rows: Vec<String> = entries
                            .filter_map(|e| e.ok())
                            .filter(|e| e.path().is_file())
                            .map(|e| {
                                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                                format!("  {} ({} bytes)", e.file_name().to_string_lossy(), size)
                            })
                            .collect();
                        rows.sort();
                        if rows.is_empty() {
                            out.lines.push("  (empty)".to_string());
                        } else {
                            out.lines.extend(rows);
                        }
                    }
                    Err(e) => out.lines.push(format!("  error: {e}")),
                }
            }
            "palace" => {
                let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                for n in &self.memory.notes {
                    if n.tags.is_empty() {
                        *counts.entry("(untagged)".to_string()).or_insert(0) += 1;
                    } else {
                        for t in &n.tags {
                            *counts.entry(t.clone()).or_insert(0) += 1;
                        }
                    }
                }
                if counts.is_empty() {
                    out.lines.push("Memory palace is empty.".to_string());
                } else {
                    out.lines.push(format!("Memory palace ({} notes):", self.memory.notes.len()));
                    for (tag, count) in counts {
                        out.lines.push(format!("  {tag}: {count}"));
                    }
                }
            }
            "people" => {
                let people: Vec<&omo_core::memory::MemoryNote> = self
                    .memory
                    .notes
                    .iter()
                    .filter(|n| n.tags.iter().any(|t| t.eq_ignore_ascii_case("person") || t.eq_ignore_ascii_case("people")))
                    .collect();
                if people.is_empty() {
                    out.lines.push("No people notes. Add one with memory_add and tag it \"person\".".to_string());
                } else {
                    for n in people {
                        out.lines.push(format!("  [{}] {}", n.id, n.title));
                    }
                }
            }
            "search" => {
                let q = rest.trim().to_string();
                if q.is_empty() {
                    out.lines.push("Usage: /search <query>".to_string());
                } else {
                    let terms: Vec<String> = q
                        .to_ascii_lowercase()
                        .split(|c: char| !c.is_alphanumeric())
                        .filter(|t| t.len() > 1)
                        .map(str::to_string)
                        .collect();
                    let mut hits: Vec<String> = Vec::new();
                    for summary in self.store.list() {
                        if let Ok(sess) = self.store.load(&summary.id) {
                            for m in &sess.messages {
                                let hay = m.content.to_ascii_lowercase();
                                if terms.iter().any(|t| hay.contains(t)) {
                                    hits.push(format!(
                                        "{} [{}] {}: {}",
                                        sess.id,
                                        m.role,
                                        util::format_unix(m.at),
                                        util::truncate_chars(m.content.trim(), 200)
                                    ));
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
                    for (score, n) in self.memory.search(&q).iter().take(5) {
                        hits.push(format!("memory [{:.2}] [{}] {}", score, n.id, util::truncate_chars(&n.body, 200)));
                    }
                    if hits.is_empty() {
                        out.lines.push(format!("No session or memory matches for '{q}'."));
                    } else {
                        out.lines.push(format!("{} match(es) for '{q}':", hits.len()));
                        out.lines.extend(hits);
                    }
                }
            }
            "history" => {
                let count = args.first().and_then(|a| a.parse::<usize>().ok()).unwrap_or(20);
                if self.session.messages.is_empty() {
                    out.lines.push("Transcript is empty.".to_string());
                } else {
                    let start = self.session.messages.len().saturating_sub(count);
                    for (i, m) in self.session.messages.iter().enumerate().skip(start) {
                        out.lines.push(format!(
                            "{:>3}. [{}] {}",
                            i + 1,
                            m.role,
                            util::truncate_chars(&m.content.replace('\n', " "), 140)
                        ));
                    }
                }
            }
            "export" => {
                let arg = args.first().cloned().unwrap_or_default();
                let (format, path) = if arg.is_empty() {
                    ("md", self.config.paths.handoffs_dir.join(format!("export-{}.md", self.session.id)))
                } else if arg.eq_ignore_ascii_case("json") {
                    ("json", self.config.paths.handoffs_dir.join(format!("export-{}.json", self.session.id)))
                } else if arg.eq_ignore_ascii_case("md") {
                    ("md", self.config.paths.handoffs_dir.join(format!("export-{}.md", self.session.id)))
                } else {
                    let requested = PathBuf::from(&arg);
                    let resolved = if requested.is_absolute() {
                        requested
                    } else {
                        self.cwd.join(requested)
                    };
                    ("md", resolved)
                };
                let content = if format == "json" {
                    serde_json::to_string_pretty(&self.session).unwrap_or_default()
                } else {
                    let mut md = format!("# Session {} — {}\n\n", self.session.id, self.session.title);
                    for m in &self.session.messages {
                        md.push_str(&format!("## {} ({})\n\n{}\n\n", m.role, util::format_unix(m.at), m.content));
                    }
                    md
                };
                match std::fs::write(&path, content) {
                    Ok(_) => out.lines.push(format!("Exported {} transcript to {}", format, path.display())),
                    Err(e) => out.lines.push(format!("Export failed: {e}")),
                }
            }
            "feedback" => {
                let mut report = String::new();
                report.push_str(&format!("# Feedback — {APP_NAME} {APP_VERSION}\n\n"));
                report.push_str(&format!("- Time: {}\n", util::format_unix(util::now_unix())));
                report.push_str(&format!("- Note: {}\n\n", if rest.is_empty() { "(none)" } else { &rest }));
                for line in self.status_report() {
                    report.push_str(&format!("- {line}\n"));
                }
                let file = self.config.paths.reports_dir.join(format!("feedback-{}.md", util::now_unix()));
                let report = util::redact_secrets(&report);
                match std::fs::write(&file, report) {
                    Ok(_) => out.lines.push(format!("Feedback report written to {}", file.display())),
                    Err(e) => out.lines.push(format!("Could not write feedback report: {e}")),
                }
            }
            "after" => {
                let lower = rest.to_ascii_lowercase();
                if rest.is_empty() || lower == "show" {
                    match self.session.meta.get("after_prompt") {
                        Some(p) => out.lines.push(format!("After-turn prompt queued: {p}")),
                        None => out.lines.push("No after-turn prompt queued. Use /after <prompt>.".to_string()),
                    }
                } else if lower == "clear" {
                    self.session.meta.remove("after_prompt");
                    out.lines.push("After-turn prompt cleared.".to_string());
                } else {
                    self.session.meta.insert("after_prompt".into(), rest.clone());
                    out.lines.push(format!("Queued after-turn prompt: {rest}"));
                }
            }
            "btw" => {
                let lower = rest.to_ascii_lowercase();
                if rest.is_empty() || lower == "show" {
                    match self.session.meta.get("btw") {
                        Some(n) => out.lines.push(format!("BTW note: {n}")),
                        None => out.lines.push("No BTW note.".to_string()),
                    }
                } else if lower == "clear" {
                    self.session.meta.remove("btw");
                    out.lines.push("BTW note cleared.".to_string());
                } else {
                    self.session.meta.insert("btw".into(), rest.clone());
                    out.lines.push(format!("BTW note set: {rest}"));
                }
            }
            "remote" => out.lines.push(
                "Remote device sessions: not configured in this local build (no OmO account/device service linked). Local workspace sessions: run /sessions.".to_string(),
            ),
            "beta" => out.lines.push(format!(
                "Channel: stable. {} {}. Reinstall with the beta channel to switch.",
                APP_NAME, APP_VERSION
            )),
            "side-panel-diff" => {
                let cwd = self.cwd.display().to_string();
                let run = |extra: &[&str]| -> Result<String, String> {
                    let mut cmd = util::hidden_command("git");
                    cmd.arg("-C").arg(&cwd).arg("diff").arg("--stat");
                    for e in extra {
                        cmd.arg(e);
                    }
                    match cmd.output() {
                        Ok(o) if o.status.success() => {
                            Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
                        }
                        Ok(o) => {
                            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                            Err(if stderr.is_empty() {
                                format!("git exited with status {}", o.status.code().unwrap_or(-1))
                            } else {
                                stderr
                            })
                        }
                        Err(e) => Err(format!("git diff failed: {e}")),
                    }
                };
                match (run(&[]), run(&["--cached"])) {
                    (Err(e), _) | (_, Err(e))
                        if e.to_ascii_lowercase().contains("not a git repository") =>
                    {
                        out.lines.push(format!("Not a git repository: {e}"));
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        out.lines.push(format!("git diff failed: {e}"));
                    }
                    (Ok(unstaged), Ok(staged)) => {
                        if unstaged.is_empty() && staged.is_empty() {
                            out.lines.push("Working tree diff: (no changes)".to_string());
                        } else {
                            if !unstaged.is_empty() {
                                out.lines.push("Unstaged changes:".to_string());
                                out.lines.extend(unstaged.lines().map(str::to_string));
                            }
                            if !staged.is_empty() {
                                out.lines.push("Staged changes:".to_string());
                                out.lines.extend(staged.lines().map(str::to_string));
                            }
                        }
                    }
                }
            }
            "files" => {
                let limit = args.first().and_then(|a| a.parse::<usize>().ok()).unwrap_or(200).clamp(1, 2000);
                let files = tools_exec::walk_files(&self.cwd, limit * 4 + 400);
                let mut shown: Vec<String> = Vec::new();
                for f in &files {
                    if let Ok(rel) = f.strip_prefix(&self.cwd) {
                        let r = rel.to_string_lossy().replace('\\', "/");
                        if r.starts_with("oh-my-openagent/")
                            || r.starts_with("oh-my-openagent-pi/")
                            || r.starts_with("omo-desktop/")
                            || r.starts_with("opencode/")
                        {
                            continue;
                        }
                        shown.push(r);
                        if shown.len() >= limit {
                            break;
                        }
                    }
                }
                if shown.is_empty() {
                    out.lines.push("No workspace files found.".to_string());
                } else {
                    out.lines.push(format!("Workspace files ({} shown, limit {}):", shown.len(), limit));
                    out.lines.extend(shown);
                }
            }
            "task-kill" => {
                let id = args.first().cloned().unwrap_or_default();
                if id.is_empty() {
                    out.lines.push("Usage: /task-kill <id>".to_string());
                } else if let Some(t) = self.background.get_mut(&id) {
                    t.status = "cancelled".to_string();
                    out.lines.push(format!("Cancelled background task {id}."));
                } else if let Some(t) = self.durable_tasks.iter_mut().find(|t| t.id == id) {
                    t.status = "deleted".to_string();
                    let _ = self.save_tasks();
                    out.lines.push(format!("Marked durable task {id} deleted."));
                } else {
                    out.lines.push(format!("task-kill: no task '{id}' (see /tasks or /dag)."));
                }
            }
            "dag" => {
                out.lines.push(format!(
                    "DAG overview — {} todo(s), {} durable task(s), {} background task(s)",
                    self.todos.len(),
                    self.durable_tasks.len(),
                    self.background.len()
                ));
                for t in &self.durable_tasks {
                    out.lines.push(format!(
                        "  {} [{}] {}{}",
                        t.id,
                        t.status,
                        t.subject,
                        if t.blocked_by.is_empty() { String::new() } else { format!(" <- {}", t.blocked_by.join(", ")) }
                    ));
                }
                for t in &self.todos {
                    out.lines.push(format!("  todo #{} [{}] {}", t.id, t.status, t.content));
                }
                for t in self.background.values() {
                    out.lines.push(format!("  {} [{}] {}", t.id, t.status, t.description));
                }
            }
            "inbox" | "mailbox" => {
                let store = omo_core::mailbox::MailboxStore::open_default();
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                match sub.as_str() {
                    "claim" => {
                        if let Some(id) = args.get(1) {
                            match store.claim(id) {
                                Ok(env) => out.lines.push(format!("Claimed {} ({})", env.id, env.topic)),
                                Err(e) => out.lines.push(format!("Error: {e}")),
                            }
                        } else {
                            out.lines.push("Usage: /inbox claim <message-id>".to_string());
                        }
                    }
                    "ack" => {
                        if let Some(id) = args.get(1) {
                            match store.ack(id) {
                                Ok(env) => out.lines.push(format!("Acknowledged {} ({}) -> archive", env.id, env.topic)),
                                Err(e) => out.lines.push(format!("Error: {e}")),
                            }
                        } else {
                            out.lines.push("Usage: /inbox ack <message-id>".to_string());
                        }
                    }
                    "fail" => {
                        if let Some(id) = args.get(1) {
                            let reason = if args.len() > 2 { args[2..].join(" ") } else { "failed".to_string() };
                            match store.fail(id, &reason) {
                                Ok(env) => out.lines.push(format!(
                                    "Moved {} to deadletter ({})",
                                    env.id,
                                    env.failure_reason.as_deref().unwrap_or("failed")
                                )),
                                Err(e) => out.lines.push(format!("Error: {e}")),
                            }
                        } else {
                            out.lines.push("Usage: /inbox fail <message-id> [reason]".to_string());
                        }
                    }
                    _ => {
                        let filter = if sub.is_empty() || sub == "all" {
                            omo_core::mailbox::MailboxFilter::all()
                        } else {
                            omo_core::mailbox::MailboxFilter::for_harness(sub)
                        };
                        let items = store.list_inbox(&filter);
                        if items.is_empty() {
                            out.lines.push(format!(
                                "Inbox empty ({}). Send via /mail <to-harness> [topic ::] <body>.",
                                store.root().display()
                            ));
                        } else {
                            out.lines.push(format!(
                                "Inbox ({} message(s), dir {}):",
                                items.len(),
                                store.root().display()
                            ));
                            for m in items.iter().take(20) {
                                let to_h = omo_core::util::redact_secrets(m.to.harness.as_deref().unwrap_or("*"));
                                let from_h = omo_core::util::redact_secrets(&m.from.harness);
                                let from_a = omo_core::util::redact_secrets(&m.from.actor);
                                let topic = omo_core::util::redact_secrets(&m.topic);
                                let preview = omo_core::util::truncate_chars(&omo_core::util::redact_secrets(&m.body), 90);
                                out.lines.push(format!(
                                    "  [{}] {} | {}/{} -> {} | {}: {}",
                                    m.status.as_str(),
                                    m.id,
                                    from_h,
                                    from_a,
                                    to_h,
                                    topic,
                                    preview
                                ));
                            }
                        }
                    }
                }
            }
            "outbox" => {
                let store = omo_core::mailbox::MailboxStore::open_default();
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                let filter = if sub.is_empty() || sub == "all" {
                    omo_core::mailbox::MailboxFilter::all()
                } else {
                    omo_core::mailbox::MailboxFilter::for_harness(sub)
                };
                let items = store.list_outbox(&filter);
                if items.is_empty() {
                    out.lines.push(format!("Outbox empty ({}).", store.root().display()));
                } else {
                    out.lines.push(format!("Outbox ({} message(s)):", items.len()));
                    for m in items.iter().take(20) {
                        let to_h = omo_core::util::redact_secrets(m.to.harness.as_deref().unwrap_or("*"));
                        let topic = omo_core::util::redact_secrets(&m.topic);
                        let preview = omo_core::util::truncate_chars(&omo_core::util::redact_secrets(&m.body), 90);
                        out.lines.push(format!(
                            "  [{}] {} | -> {} | {}: {}",
                            m.status.as_str(),
                            m.id,
                            to_h,
                            topic,
                            preview
                        ));
                    }
                }
            }
            "mail" | "send-mail" => {
                let raw = rest.trim();
                let Some((to_token, msg_rest)) = raw.split_once(char::is_whitespace) else {
                    out.lines.push("Usage: /mail <to-harness> [topic :: ] <body>".to_string());
                    return out;
                };
                let msg_rest = msg_rest.trim();
                let (topic, body) = if let Some((t, b)) = msg_rest.split_once(" :: ") {
                    (t.trim().to_string(), b.trim().to_string())
                } else {
                    ("Message".to_string(), msg_rest.to_string())
                };
                if body.is_empty() {
                    out.lines.push("Error: message body cannot be empty.".to_string());
                    return out;
                }
                let to_harness = if to_token == "*" || to_token.eq_ignore_ascii_case("all") {
                    None
                } else {
                    Some(to_token.to_string())
                };
                let store = omo_core::mailbox::MailboxStore::open_default();
                let env = omo_core::mailbox::MailboxEnvelope::new(
                    omo_core::mailbox::MailboxParty {
                        harness: "turing".to_string(),
                        actor: self.session.active_agent.clone(),
                        session_id: Some(self.session.id.clone()),
                        workspace: Some(self.cwd.display().to_string()),
                    },
                    omo_core::mailbox::MailboxTarget {
                        harness: to_harness,
                        actor: None,
                        channel: None,
                        session_id: None,
                    },
                    omo_core::mailbox::MailboxKind::Task,
                    topic,
                    body,
                );
                match store.send(env) {
                    Ok(saved) => out.lines.push(format!(
                        "Sent {} to {} ({})",
                        saved.id,
                        saved.to.harness.as_deref().unwrap_or("*"),
                        saved.topic
                    )),
                    Err(e) => out.lines.push(format!("Error: {e}")),
                }
            }
            "quit" => {
                let _ = self.save();
                out.quit = true;
                out.lines.push("Goodbye.".to_string());
            }
            other => {
                out.lines.push(format!("Command /{other} is registered but not implemented in this build."));
            }
        }
        if !out.quit {
            let session_after = serde_json::to_string(&self.session).ok();
            if session_before.is_some() && session_before != session_after {
                let _ = self.save();
            }
        }
        out
    }

    fn agent_list_line(&self) -> String {
        let mut names: Vec<String> = self.agents.iter().map(|a| format!("@{}", a.id)).collect();
        names.sort();
        format!("Available: {}", names.join(" "))
    }

    fn subagent_roles_line(&self) -> String {
        let mut roles: Vec<&str> = self
            .agents
            .iter()
            .filter(|a| a.kind == "agent" && a.mode != AgentMode::Primary)
            .map(|a| a.id.as_str())
            .collect();
        roles.sort();
        format!("Subagent roles: {} · categories for the task tool: {}", roles.join(", "), agents::categories(&self.agents).iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", "))
    }

    pub fn run_turn(
        &mut self,
        input: &str,
        provider: &dyn ChatProvider,
        on_event: &mut dyn FnMut(AgentEvent),
    ) -> Result<String, String> {
        self.run_turn_cancellable(input, provider, on_event, None)
    }

    pub fn run_turn_cancellable(
        &mut self,
        input: &str,
        provider: &dyn ChatProvider,
        on_event: &mut dyn FnMut(AgentEvent),
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<String, String> {
        self.run_turn_internal(input, provider, on_event, cancel, true)
    }

    pub fn retry_turn_cancellable(
        &mut self,
        input: &str,
        provider: &dyn ChatProvider,
        on_event: &mut dyn FnMut(AgentEvent),
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<String, String> {
        self.run_turn_internal(input, provider, on_event, cancel, false)
    }

    fn run_turn_internal(
        &mut self,
        input: &str,
        provider: &dyn ChatProvider,
        on_event: &mut dyn FnMut(AgentEvent),
        cancel: Option<&std::sync::atomic::AtomicBool>,
        push_user: bool,
    ) -> Result<String, String> {
        let prompt = input.trim().to_string();
        if prompt.is_empty() {
            return Err("empty prompt".to_string());
        }
        let t0 = std::time::Instant::now();
        let effort = self.effective_reasoning(&prompt);
        self.session.meta.remove("force_reasoning");
        self.session.meta.insert("last_effort".into(), effort.clone());
        let agent_id = self.session.active_agent.clone();
        let agent_name = agents::display_name(&self.agents, &agent_id);
        logging::info(
            "turn",
            format!("start session={} role={} effort={} push_user={}", self.session.id, agent_id, effort, push_user),
        );
        self.session.automaton.step("prompt");
        self.session.trigger_state.trigger("prompt", util::now_millis());
        on_event(AgentEvent::Status(format!(
            "{} [{effort}] · {agent_name}",
            model::only_model().display_name
        )));
        if push_user {
            self.session.push(ChatMessage::user(prompt.clone()));
        }
        let system = self.system_prompt(&prompt);
        let max_steps = 24usize;
        let mut steps = 0usize;
        let mut turn_usage = Usage::default();
        let mut stop_hook_ran = false;
        let result = (|| -> Result<String, String> {
            if let Err(msg) = self.fire_session_start_hooks() {
                return Err(msg);
            }
            loop {
                if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
                    return Err("Stopped by user.".to_string());
                }
                if self.depth > 0 {
                    self.subagent_budget.try_consume_model_step()?;
                }
                if steps >= max_steps {
                    let notice = format!(
                        "Reached the {max_steps}-step tool limit for one turn. Send another prompt to continue."
                    );
                    self.session.push(ChatMessage::assistant(notice.clone(), Vec::new()));
                    let stop_res = {
                        let session_id = self.session.id.clone();
                        let thread_id = self.session.effective_thread_id().to_string();
                        let agent = self.session.active_agent.clone();
                        let cwd = self.cwd.clone();
                        let ctx = HookContext {
                            event: HookEvent::Stop,
                            session_id: &session_id,
                            thread_id: &thread_id,
                            agent: &agent,
                            cwd: &cwd,
                            tool_name: None,
                            tool_input: None,
                            tool_output: None,
                            tool_ok: Some(true),
                            stop_reason: Some("completed"),
                        };
                        self.run_lifecycle_hooks(&ctx)
                    };
                    stop_hook_ran = true;
                    if stop_res.blocked {
                        return Err(stop_res
                            .block_reason
                            .unwrap_or_else(|| "Stop hook blocked completion.".to_string()));
                    }
                    if self.session.goal.is_active() {
                        self.session.goal.iterations += 1;
                        self.session.goal.updated_at = util::now_unix();
                    }
                    self.session.automaton.step("idle");
                    self.session.trigger_state.trigger("turn_completed", util::now_millis());
                    on_event(AgentEvent::Assistant(notice.clone()));
                    on_event(AgentEvent::Done {
                        usage: self.last_usage.clone(),
                        steps,
                    });
                    return Ok(notice);
                }
                steps += 1;
                self.session.automaton.step("model_request");
                self.session.trigger_state.trigger("model_request", util::now_millis());
                let mut messages = Vec::with_capacity(self.session.messages.len() + 1);
                messages.push(ChatMessage::system(system.clone()));
                messages.extend(self.session.messages.clone());
                let req = ChatRequest::new(
                    messages,
                    tools::tool_definitions_json(&self.plugins),
                    &effort,
                );
                let resp = provider.complete_streaming(
                    &req,
                    &mut |delta| {
                        on_event(AgentEvent::AssistantDelta(delta.to_string()));
                    },
                    cancel,
                )?;
                turn_usage.prompt_tokens = turn_usage
                    .prompt_tokens
                    .saturating_add(resp.usage.prompt_tokens);
                turn_usage.completion_tokens = turn_usage
                    .completion_tokens
                    .saturating_add(resp.usage.completion_tokens);
                turn_usage.total_tokens = turn_usage
                    .total_tokens
                    .saturating_add(resp.usage.total_tokens);
                if resp.usage.total_tokens > 0
                    || resp.usage.prompt_tokens > 0
                    || resp.usage.completion_tokens > 0
                    || self.last_usage == Usage::default()
                {
                    self.last_usage = resp.usage.clone();
                }
                if resp.tool_calls.is_empty() {
                    let content = if resp.content.trim().is_empty() {
                        "(empty response)".to_string()
                    } else {
                        resp.content.trim().to_string()
                    };
                    self.session.push(ChatMessage::assistant(content.clone(), Vec::new()));
                    let stop_res = {
                        let session_id = self.session.id.clone();
                        let thread_id = self.session.effective_thread_id().to_string();
                        let agent = self.session.active_agent.clone();
                        let cwd = self.cwd.clone();
                        let ctx = HookContext {
                            event: HookEvent::Stop,
                            session_id: &session_id,
                            thread_id: &thread_id,
                            agent: &agent,
                            cwd: &cwd,
                            tool_name: None,
                            tool_input: None,
                            tool_output: None,
                            tool_ok: Some(true),
                            stop_reason: Some("completed"),
                        };
                        self.run_lifecycle_hooks(&ctx)
                    };
                    stop_hook_ran = true;
                    if stop_res.blocked {
                        return Err(stop_res
                            .block_reason
                            .unwrap_or_else(|| "Stop hook blocked completion.".to_string()));
                    }
                    if self.session.goal.is_active() {
                        self.session.goal.iterations += 1;
                        self.session.goal.updated_at = util::now_unix();
                    }
                    self.session.automaton.step("turn_completed");
                    self.session.trigger_state.trigger("turn_completed", util::now_millis());
                    on_event(AgentEvent::Assistant(content.clone()));
                    self.maybe_auto_compact(provider, on_event);
                    on_event(AgentEvent::Done {
                        usage: resp.usage.clone(),
                        steps,
                    });
                    return Ok(content);
                }
                let calls = resp.tool_calls.clone();
                self.session.push(ChatMessage::assistant(resp.content.clone(), calls.clone()));
                for (ci, tc) in calls.iter().enumerate() {
                    if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
                        for rest in &calls[ci..] {
                            self.session.push(ChatMessage::tool(&rest.id, &rest.name, "Stopped by user.".to_string()));
                        }
                        return Err("Stopped by user.".to_string());
                    }
                    self.session.automaton.step("tool_request");
                    self.session.trigger_state.trigger("tool_request", util::now_millis());
                    on_event(AgentEvent::ToolCall {
                        name: tc.name.clone(),
                        arguments: util::truncate_chars(&tc.arguments, 300),
                    });
                    let tool_result = self.execute_tool(tc, provider, cancel, on_event);
                    self.session.push(ChatMessage::tool(&tc.id, &tc.name, tool_result.clone()));
                    self.session.automaton.step("tool_result");
                    self.session.trigger_state.trigger("tool_result", util::now_millis());
                    on_event(AgentEvent::ToolResult {
                        name: tc.name.clone(),
                        content: util::truncate_chars(&tool_result, 600),
                    });
                }
            }
        })();
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        let stop_reason_label = match &result {
            Ok(_) => "completed",
            Err(e) if e == "Stopped by user." => "stopped",
            Err(_) => "error",
        };
        let result = if !stop_hook_ran {
            let stop_hook_res = {
                let session_id = self.session.id.clone();
                let thread_id = self.session.effective_thread_id().to_string();
                let agent = self.session.active_agent.clone();
                let cwd = self.cwd.clone();
                let ctx = HookContext {
                    event: HookEvent::Stop,
                    session_id: &session_id,
                    thread_id: &thread_id,
                    agent: &agent,
                    cwd: &cwd,
                    tool_name: None,
                    tool_input: None,
                    tool_output: None,
                    tool_ok: Some(result.is_ok()),
                    stop_reason: Some(stop_reason_label),
                };
                self.run_lifecycle_hooks(&ctx)
            };
            if result.is_ok() && stop_hook_res.blocked {
                Err(stop_hook_res
                    .block_reason
                    .unwrap_or_else(|| "Stop hook blocked completion.".to_string()))
            } else {
                result
            }
        } else {
            result
        };
        let telemetry_event = match &result {
            Ok(_) => "turn_complete",
            Err(e) if e == "Stopped by user." => "turn_stopped",
            Err(_) => "turn_error",
        };
        logging::record_telemetry(
            telemetry_event,
            json!({
                "session_id": self.session.id,
                "thread_id": self.session.effective_thread_id(),
                "agent": agent_id,
                "effort": effort,
                "provider": provider.name(),
                "model": model::only_model().api_model,
                "prompt_tokens": turn_usage.prompt_tokens,
                "completion_tokens": turn_usage.completion_tokens,
                "total_tokens": turn_usage.total_tokens,
                "est_tokens": self.session.estimate_tokens(),
                "steps": steps,
                "elapsed_ms": elapsed_ms,
                "ok": result.is_ok(),
            }),
        );
        match &result {
            Ok(_) => {
                let _ = self.save();
                logging::info("turn", format!("done session={} in {elapsed_ms}ms effort={effort}", self.session.id));
            }
            Err(e) if e == "Stopped by user." => {
                logging::info("turn", format!("stopped session={} after {elapsed_ms}ms", self.session.id));
                on_event(AgentEvent::Stopped);
                let _ = self.save();
            }
            Err(e) => {
                logging::error("turn", format!("failed session={} after {elapsed_ms}ms: {}", self.session.id, util::truncate_chars(e, 300)));
                self.session.automaton.step("error");
                self.session.trigger_state.trigger("error", util::now_millis());
                on_event(AgentEvent::Error(e.clone()));
                let _ = self.save();
            }
        }
        logging::timed("turn", "turn", elapsed_ms);
        result
    }

    pub fn execute_tool(
        &mut self,
        tc: &omo_core::session::ToolCall,
        provider: &dyn ChatProvider,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        on_event: &mut dyn FnMut(AgentEvent),
    ) -> String {
        let args = match crate::provider::repair_tool_arguments(&tc.arguments) {
            Ok(args) => args,
            Err(e) => return format!("Error: {e}"),
        };
        if self.config.strict_read_only {
            if let Some(agent) = agents::find_agent(&self.agents, &self.session.active_agent) {
                if agent.read_only && !is_strict_read_only_tool(&tc.name) {
                    return format!(
                        "Tool '{}' is blocked: agent '{}' is read-only and strict read-only gating is enabled.",
                        tc.name, agent.id
                    );
                }
            }
        }
        if !self.plugins.is_tool_enabled(&tc.name) {
            let owner = self
                .plugins
                .plugin_for_tool(&tc.name)
                .map(|p| p.id.clone())
                .unwrap_or_else(|| "unknown".to_string());
            return format!(
                "Tool '{}' is disabled (plugin '{}' is off). Ask the user to enable it with /plugin enable {}.",
                tc.name, owner, owner
            );
        }
        {
            let session_id = self.session.id.clone();
            let thread_id = self.session.effective_thread_id().to_string();
            let agent = self.session.active_agent.clone();
            let cwd = self.cwd.clone();
            let ctx = HookContext {
                event: HookEvent::PreToolUse,
                session_id: &session_id,
                thread_id: &thread_id,
                agent: &agent,
                cwd: &cwd,
                tool_name: Some(&tc.name),
                tool_input: Some(&args),
                tool_output: None,
                tool_ok: None,
                stop_reason: None,
            };
            let pre = self.run_lifecycle_hooks(&ctx);
            if pre.blocked {
                let reason = pre
                    .block_reason
                    .unwrap_or_else(|| format!("Tool '{}' blocked by PreToolUse hook.", tc.name));
                return format!("Error: {reason}");
            }
        }
        let t0 = std::time::Instant::now();
        let mut out = self
            .execute_stateful_tool(&tc.name, &args, provider, cancel, on_event)
            .unwrap_or_else(|| match tools_exec::execute_fs_tool(&self.cwd, &tc.name, &args, cancel) {
                Some(result) => result.unwrap_or_else(|e| format!("Error: {e}")),
                None => format!("Error: unknown tool '{}'", tc.name),
            });
        let ms = t0.elapsed().as_millis() as u64;
        if tc.name != "bash" {
            logging::slow("tools", &format!("tool {}", tc.name), ms, 5000);
        }
        {
            let session_id = self.session.id.clone();
            let thread_id = self.session.effective_thread_id().to_string();
            let agent = self.session.active_agent.clone();
            let cwd = self.cwd.clone();
            let tool_ok = !out.starts_with("Error:");
            let ctx = HookContext {
                event: HookEvent::PostToolUse,
                session_id: &session_id,
                thread_id: &thread_id,
                agent: &agent,
                cwd: &cwd,
                tool_name: Some(&tc.name),
                tool_input: Some(&args),
                tool_output: Some(&out),
                tool_ok: Some(tool_ok),
                stop_reason: None,
            };
            let post = self.run_lifecycle_hooks(&ctx);
            if post.blocked {
                let reason = post
                    .block_reason
                    .unwrap_or_else(|| format!("Tool '{}' flagged by PostToolUse hook.", tc.name));
                out.push_str(&format!("\n[PostToolUse hook blocked: {reason}]"));
            }
        }
        out
    }
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use crate::provider::{ChatProvider, ChatRequest, ChatResponse, Usage};
    use omo_core::session::ToolCall;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    struct ScriptedProvider {
        calls: AtomicUsize,
        set_cancel_on_first: Option<Arc<AtomicBool>>,
        tool_calls_first: bool,
    }

    impl ChatProvider for ScriptedProvider {
        fn complete(&self, _req: &ChatRequest) -> Result<ChatResponse, String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                if let Some(c) = &self.set_cancel_on_first {
                    c.store(true, Ordering::SeqCst);
                }
                if self.tool_calls_first {
                    return Ok(ChatResponse {
                        content: String::new(),
                        tool_calls: vec![
                            ToolCall { id: "call_a".into(), name: "bash".into(), arguments: "{\"command\":\"echo a\"}".into() },
                            ToolCall { id: "call_b".into(), name: "bash".into(), arguments: "{\"command\":\"echo b\"}".into() },
                        ],
                        finish_reason: "tool_calls".into(),
                        usage: Usage { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
                        model: "test".into(),
                        reasoning_text: String::new(),
                    });
                }
            }
            Ok(ChatResponse {
                content: "done".into(),
                tool_calls: Vec::new(),
                finish_reason: "stop".into(),
                usage: Usage { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
                model: "test".into(),
                reasoning_text: String::new(),
            })
        }
        fn name(&self) -> &str {
            "scripted"
        }
    }

    fn temp_app() -> (App, std::path::PathBuf) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "omo-agent-test-{}-{n}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("OMO_HOME", &dir);
        std::env::set_var("OMO_CODE_HOME", dir.join("code"));
        let app = App::new(&dir).expect("app");
        (app, dir)
    }

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn isolated_key_env() -> Vec<(&'static str, Option<std::ffi::OsString>)> {
        let keys = [
            "OPENROUTER_API_KEY",
            "OMO_OPENROUTER_API_KEY",
            "OPENCODE_API_KEY",
            "OMO_OPENCODE_API_KEY",
            "OMO_SUBAGENT_DEPTH",
            "OPENCODE_SUBAGENT_DEPTH",
        ];
        let saved: Vec<(&'static str, Option<std::ffi::OsString>)> =
            keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
        for k in keys {
            std::env::remove_var(k);
        }
        saved
    }

    fn restore_env(saved: Vec<(&'static str, Option<std::ffi::OsString>)>) {
        for (k, v) in saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }

    fn ok_text(content: &str) -> Result<ChatResponse, String> {
        Ok(ChatResponse {
            content: content.to_string(),
            finish_reason: "stop".to_string(),
            ..Default::default()
        })
    }

    #[test]
    fn cancel_retry_and_transactional_tool_stop() {
        let _lock = env_lock();
        let (mut app, dir) = temp_app();
        let prov = ScriptedProvider { calls: AtomicUsize::new(0), set_cancel_on_first: None, tool_calls_first: false };
        let cancel = AtomicBool::new(true);
        let mut event_count = 0usize;
        let res = app.run_turn_cancellable("hello", &prov, &mut |_| event_count += 1, Some(&cancel));
        assert_eq!(res, Err("Stopped by user.".to_string()));
        assert_eq!(prov.calls.load(Ordering::SeqCst), 0);
        assert!(event_count >= 1);
        assert_eq!(app.session.messages.iter().filter(|m| m.role == "user").count(), 1);

        let cancel2 = AtomicBool::new(true);
        let res2 = app.retry_turn_cancellable("hello", &prov, &mut |_| {}, Some(&cancel2));
        assert_eq!(res2, Err("Stopped by user.".to_string()));
        assert_eq!(app.session.messages.iter().filter(|m| m.role == "user").count(), 1);

        let cancel3 = Arc::new(AtomicBool::new(false));
        let prov3 = ScriptedProvider { calls: AtomicUsize::new(0), set_cancel_on_first: Some(cancel3.clone()), tool_calls_first: true };
        let res3 = app.run_turn_cancellable("use tools", &prov3, &mut |_| {}, Some(cancel3.as_ref()));
        assert_eq!(res3, Err("Stopped by user.".to_string()));
        assert_eq!(prov3.calls.load(Ordering::SeqCst), 1);
        let assistant_with_calls = app.session.messages.iter().find(|m| m.role == "assistant" && !m.tool_calls.is_empty()).expect("assistant tool_calls message");
        assert_eq!(assistant_with_calls.tool_calls.len(), 2);
        let tool_results: Vec<_> = app.session.messages.iter().filter(|m| m.role == "tool").collect();
        assert_eq!(tool_results.len(), 2);
        assert!(tool_results.iter().all(|m| m.content == "Stopped by user."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_report_marks_hard_blockers_fail_and_optional_checks_warn() {
        let _lock = env_lock();
        let (mut app, dir) = temp_app();
        app.credential = None;
        app.credential_error = Some("credential unavailable".to_string());
        app.plugins.specs.clear();
        let report = app.doctor_report();
        let find = |label: &str| {
            report
                .iter()
                .find(|line| line.contains(&format!(" {label}: ")))
                .cloned()
                .unwrap_or_default()
        };
        assert!(find("model lock").starts_with("PASS "));
        assert!(find("openrouter key").starts_with("FAIL "));
        assert!(find("plugins").starts_with("FAIL "));
        assert!(find("AGENTS.md").starts_with("WARN "));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_thread_reply_verifies_lineage_and_preserves_depth() {
        let _lock = env_lock();
        let dir = std::env::temp_dir().join(format!(
            "omo-agent-reply-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev_home = std::env::var_os("OMO_HOME");
        let prev_code = std::env::var_os("OMO_CODE_HOME");
        std::env::set_var("OMO_HOME", &dir);
        std::env::set_var("OMO_CODE_HOME", &dir);

        let root_app = App::open(&dir, SessionPick::Blank).expect("root app");
        let root_id = root_app.session.id.clone();
        root_app.save().unwrap();
        let child = Session::new_child(&root_app.session, &dir, "explore", "child");
        let child_id = child.id.clone();
        root_app.store.save(&child).unwrap();
        let grandchild = Session::new_child(&child, &dir, "oracle", "grand");
        let grandchild_id = grandchild.id.clone();
        root_app.store.save(&grandchild).unwrap();

        // Top-level SessionPick::Id must still refuse child sessions.
        assert!(App::open(&dir, SessionPick::Id(&child_id)).is_err());

        // Thread reply opens root (depth 0), child (depth 1), grandchild (depth 2).
        let r0 = App::open_thread_reply(&dir, &root_id).unwrap();
        assert_eq!(r0.depth, 0);
        let r1 = App::open_thread_reply(&dir, &child_id).unwrap();
        assert_eq!(r1.depth, 1);
        let r2 = App::open_thread_reply(&dir, &grandchild_id).unwrap();
        assert_eq!(r2.depth, 2);

        // Tampered depth on disk is overridden by verified ancestor chain length on both App and Session.
        let mut tampered = grandchild.clone();
        tampered.depth = 0;
        root_app.store.save(&tampered).unwrap();
        let r2_verified = App::open_thread_reply(&dir, &grandchild_id).unwrap();
        assert_eq!(r2_verified.depth, 2);
        assert_eq!(r2_verified.session.depth, 2);

        // Custom/unknown child active_agent is preserved (not rewritten to sisyphus).
        let mut custom = Session::new_child(&root_app.session, &dir, "custom-worker", "custom");
        custom.id = "ses_custom_child".into();
        root_app.store.save(&custom).unwrap();
        let rc = App::open_thread_reply(&dir, "ses_custom_child").unwrap();
        assert_eq!(rc.session.active_agent, "custom-worker");

        // Empty active_agent on a child session falls back to "unspecified-low" (never Primary).
        let mut empty_child = Session::new_child(&root_app.session, &dir, "", "empty-agent");
        empty_child.id = "ses_empty_child".into();
        root_app.store.save(&empty_child).unwrap();
        let rec = App::open_thread_reply(&dir, "ses_empty_child").unwrap();
        assert_eq!(rec.session.active_agent, "unspecified-low");
        rec.save().unwrap();
        let rec2 = App::open_thread_reply(&dir, "ses_empty_child").unwrap();
        assert_eq!(rec2.session.active_agent, "unspecified-low");

        // Primary agent on a child session must be rejected.
        let mut bad_primary = Session::new_child(&root_app.session, &dir, "sisyphus", "bad");
        bad_primary.id = "ses_bad_primary".into();
        root_app.store.save(&bad_primary).unwrap();
        let err = App::open_thread_reply(&dir, "ses_bad_primary").err().unwrap();
        assert!(err.contains("cannot run primary agent"), "{err}");

        // SessionPick::Id must reject sessions with depth > 0 even if parent_id is None.
        let mut forged = Session::new(&dir);
        forged.id = "ses_forged_depth".into();
        forged.depth = 1;
        root_app.store.save(&forged).unwrap();
        assert!(App::open(&dir, SessionPick::Id("ses_forged_depth")).is_err());

        // Missing ancestor must fail.
        let mut orphan = Session::new(&dir);
        orphan.id = "ses_orphan".into();
        orphan.parent_id = Some("ses_missing".into());
        root_app.store.save(&orphan).unwrap();
        assert!(App::open_thread_reply(&dir, "ses_orphan").is_err());

        // Cycle must fail.
        let mut ca = Session::new(&dir);
        ca.id = "ses_cyc_a".into();
        ca.parent_id = Some("ses_cyc_b".into());
        let mut cb = Session::new(&dir);
        cb.id = "ses_cyc_b".into();
        cb.parent_id = Some("ses_cyc_a".into());
        root_app.store.save(&ca).unwrap();
        root_app.store.save(&cb).unwrap();
        assert!(App::open_thread_reply(&dir, "ses_cyc_a").is_err());

        match prev_home {
            Some(v) => std::env::set_var("OMO_HOME", v),
            None => std::env::remove_var("OMO_HOME"),
        }
        match prev_code {
            Some(v) => std::env::set_var("OMO_CODE_HOME", v),
            None => std::env::remove_var("OMO_CODE_HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_rustc_errors_are_warn_with_stderr_and_not_classified_as_not_on_path() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (app, dir) = temp_app();
        let failed = classify_rustc_output(
            false,
            Some(1),
            "",
            "error: rustup could not choose a version of rustc\nmore",
        );
        match &failed {
            RustcProbe::Failed(msg) => {
                assert_eq!(msg, "error: rustup could not choose a version of rustc")
            }
            other => panic!("expected failure, got {other:?}"),
        }
        let report = app.doctor_report_with_rustc(failed);
        let line = report.iter().find(|l| l.contains(" rustc: ")).unwrap();
        assert!(line.starts_with("WARN rustc:"), "{line}");
        assert!(line.contains("rustup could not choose a version of rustc"), "{line}");
        let missing = app.doctor_report_with_rustc(probe_rustc_program("omo-definitely-missing-rustc"));
        let line = missing.iter().find(|l| l.contains(" rustc: ")).unwrap();
        assert!(line.starts_with("WARN rustc:"), "{line}");
        assert!(line.contains("not on PATH"), "{line}");
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connect_disconnect_provider_matrix_validation_refresh_and_provider_aware_status() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let auth = dir.join("agent").join("auth.json");
        let auth_json = |path: &std::path::Path| -> serde_json::Value {
            std::fs::read_to_string(path)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_else(|| json!({}))
        };
        let out = app.handle_slash("/connect OpenCode Go");
        assert!(out.lines.join(" ").contains("OpenCode Go selected"), "{:?}", out.lines);
        assert!(!auth.is_file() || auth_json(&auth).get("opencode-go").is_none());
        let out = app.handle_slash("/connect opencode-go sk-go-test");
        assert!(out.lines.join(" ").contains("Connected OpenCode Go"), "{:?}", out.lines);
        let out = app.handle_slash("/connect OpenCode Zen sk-zen-test-123");
        assert!(out.lines.join(" ").contains("Connected OpenCode Zen"), "{:?}", out.lines);
        let saved_json = auth_json(&auth);
        assert_eq!(saved_json["opencode-go"]["key"], "sk-go-test");
        assert_eq!(saved_json["opencode-zen"]["key"], "sk-zen-test-123");
        app.session.meta.insert("provider".into(), "opencode-zen".into());
        assert!(app.credential_label().contains("[opencode-zen]"), "{}", app.credential_label());
        assert!(!app.credential_label().starts_with("MISSING"), "{}", app.credential_label());
        let doctor = app.doctor_report();
        let line = doctor
            .iter()
            .find(|l| l.contains("OpenCode Zen key:"))
            .cloned()
            .unwrap_or_default();
        assert!(line.starts_with("PASS "), "{line}");
        let out = app.handle_slash("/connect openrouter sk-test-123 http://127.0.0.1:9999/v1");
        assert!(out.lines.join(" ").contains("Usage: /connect openrouter"), "{:?}", out.lines);
        assert!(auth_json(&auth).get("openrouter").is_none());
        let _ = app.handle_slash("/connect openrouter sk-or-refresh-key-123456");
        assert_eq!(
            app.credential.as_ref().map(|c| c.key.as_str()),
            Some("sk-or-refresh-key-123456")
        );
        assert!(app.credential_error.is_none());
        let _ = app.handle_slash("/connect OpenCode Zen sk-zen-test-123");
        let out = app.handle_slash("/disconnect OpenCode Zen");
        assert!(out.lines.join(" ").contains("Disconnected OpenCode Zen"), "{:?}", out.lines);
        let saved_json = auth_json(&auth);
        assert!(saved_json.get("opencode-zen").is_none(), "{saved_json}");
        assert_eq!(saved_json["opencode-go"]["key"], "sk-go-test");
        assert_ne!(app.session.meta.get("provider").map(String::as_str), Some("opencode-zen"));
        let out = app.handle_slash("/disconnect openrouter");
        assert!(out.lines.join(" ").contains("Disconnected OpenRouter"), "{:?}", out.lines);
        assert!(app.credential.is_none());
        assert!(app.credential_error.is_some());
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bug_and_feedback_reports_redact_secrets() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        app.session
            .push(ChatMessage::user("my key is sk-secret-bug-123456 and api_key=supersecret"));
        let out = app.handle_slash("/bug note sk-secret-note-123456");
        let report_path = out
            .lines
            .iter()
            .find_map(|l| l.strip_prefix("Bug report written to "))
            .expect("bug report path");
        let report = std::fs::read_to_string(report_path).unwrap();
        assert!(!report.contains("sk-secret-bug-123456"), "bug report leaked transcript secret");
        assert!(!report.contains("sk-secret-note-123456"), "bug report leaked note secret");
        assert!(!report.contains("supersecret"), "bug report leaked api_key");
        assert!(report.contains("REDACTED"), "{report}");
        let out = app.handle_slash("/feedback sk-secret-feedback-123456");
        let report_path = out
            .lines
            .iter()
            .find_map(|l| l.strip_prefix("Feedback report written to "))
            .expect("feedback report path");
        let report = std::fs::read_to_string(report_path).unwrap();
        assert!(!report.contains("sk-secret-feedback-123456"));
        assert!(report.contains("REDACTED"));
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_and_resume_reset_runtime_state() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let seed = |app: &mut App| {
            app.subagents.push(SubagentRun {
                id: "sub_x".into(),
                agent: "explore".into(),
                kind: "agent".into(),
                read_only: true,
                prompt: "p".into(),
                status: "running".into(),
                steps: 1,
                duration_ms: 0,
                result: String::new(),
                model: "m".into(),
                session_id: "s".into(),
                parent_id: "p".into(),
                description: "d".into(),
                depth: 1,
            });
            app.team.goal = Some("g".into());
            app.team.members = vec!["lead".into()];
            app.background.insert(
                "bg_x".into(),
                BackgroundTask {
                    id: "bg_x".into(),
                    description: "d".into(),
                    status: "running".into(),
                    result: None,
                },
            );
            app.monitors.insert(
                "mon_x".into(),
                MonitorEntry {
                    id: "mon_x".into(),
                    description: "d".into(),
                    command: "c".into(),
                    filter: "f".into(),
                    status: "armed".into(),
                },
            );
            app.session.trigger_state.trigger("prompt", 123);
            app.last_usage = Usage {
                prompt_tokens: 1,
                completion_tokens: 2,
                total_tokens: 3,
            };
        };
        seed(&mut app);
        let out = app.handle_slash("/new");
        assert!(out.lines.join(" ").contains("New session"), "{:?}", out.lines);
        assert!(app.subagents.is_empty());
        assert!(app.team.goal.is_none() && app.team.members.is_empty());
        assert!(app.background.is_empty());
        assert!(app.monitors.is_empty());
        assert_eq!(app.session.trigger_state.events, 0);
        assert_eq!(app.last_usage.total_tokens, 0);
        seed(&mut app);
        let other = Session::new(&dir);
        let other_id = other.id.clone();
        app.store.save(&other).unwrap();
        let out = app.handle_slash(&format!("/resume {other_id}"));
        assert!(out.lines.join(" ").contains(&other_id), "{:?}", out.lines);
        assert!(app.subagents.is_empty());
        assert!(app.team.goal.is_none() && app.team.members.is_empty());
        assert!(app.background.is_empty());
        assert!(app.monitors.is_empty());
        assert_eq!(app.session.trigger_state.events, 0);
        assert_eq!(app.last_usage.total_tokens, 0);
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_preserves_casing_and_resolves_against_cwd() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        app.session.push(ChatMessage::user("hello export"));
        let out = app.handle_slash("/export MyReportCase.md");
        assert!(out.lines.join(" ").contains("Exported md transcript"), "{:?}", out.lines);
        let target = dir.join("MyReportCase.md");
        assert!(target.is_file(), "export did not resolve against app cwd: {:?}", out.lines);
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(names.iter().any(|n| n == "MyReportCase.md"), "filename casing changed: {names:?}");
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_reports_not_a_git_repository_instead_of_no_changes() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let out = app.handle_slash("/diff");
        let joined = out.lines.join("\n");
        assert!(joined.contains("Not a git repository"), "{joined}");
        assert!(!joined.contains("(no changes)"), "{joined}");
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compact_uses_configured_keep_and_compact_now_forwards_events() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        app.credential = None;
        app.credential_error = Some("no credential in test".into());
        app.session.meta.insert("autocompact_keep".into(), "3".into());
        for i in 0..5 {
            app.session.push(ChatMessage::user(format!("msg-{i}")));
        }
        let out = app.handle_slash("/compact");
        let joined = out.lines.join(" ");
        assert!(joined.contains("Compacted"), "{joined}");
        assert_eq!(app.session.messages.len(), 4, "expected summary + 3 kept");
        for i in 0..5 {
            app.session.push(ChatMessage::user(format!("extra-{i}")));
        }
        let mut events = Vec::new();
        let msg = app.compact_now(Some(3), &mut |ev| events.push(ev));
        assert!(msg.contains("Compacted"), "{msg}");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Status(_))), "{events:?}");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Compacted { .. })), "{events:?}");
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn after_prompt_runs_post_turn() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let provider = crate::provider::ScriptedProvider::new(
            "test",
            vec![ok_text("first answer"), ok_text("after answer")],
        );
        let _ = app.handle_slash("/after second queued prompt");
        let res = app.run_with_loop("first prompt", &provider, &mut |_| {}, None).unwrap();
        assert_eq!(res, "after answer", "after-turn prompt did not run");
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 2, "expected initial + after turn");
        assert!(
            requests[1]
                .messages
                .iter()
                .any(|m| m.role == "user" && m.content == "second queued prompt"),
            "after prompt missing from request"
        );
        assert!(app.session.meta.get("after_prompt").is_none());
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn twenty_four_step_limit_updates_state_and_emits_done() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let responses: Vec<Result<ChatResponse, String>> = (0..30)
            .map(|_| {
                Ok(ChatResponse {
                    content: String::new(),
                    tool_calls: vec![ToolCall {
                        id: util::unique_id("call"),
                        name: "moore_status".into(),
                        arguments: "{}".into(),
                    }],
                    finish_reason: "tool_calls".into(),
                    ..Default::default()
                })
            })
            .collect();
        let provider = crate::provider::ScriptedProvider::new("test", responses);
        app.session.goal.set("finish the limit test");
        let mut saw_done = false;
        let res = app
            .run_turn_cancellable(
                "loop",
                &provider,
                &mut |ev| {
                    if matches!(ev, AgentEvent::Done { .. }) {
                        saw_done = true;
                    }
                },
                None,
            )
            .unwrap();
        assert!(res.contains("24-step tool limit"), "{res}");
        assert_eq!(app.session.goal.iterations, 1, "goal iterations must increment on limit exit");
        assert!(saw_done, "AgentEvent::Done was not emitted on the step limit exit");
        let last = app.session.messages.last().expect("messages");
        assert_eq!(last.role, "assistant");
        assert!(last.content.contains("24-step tool limit"), "{:?}", last.content);
        assert!(
            matches!(app.session.automaton.state, omo_core::moore::MooreState::Idle),
            "automaton should be idle, got {:?}",
            app.session.automaton.state
        );
        let timings = logging::recent_timings(300);
        assert!(
            timings.iter().any(|t| t.starts_with("turn:")),
            "missing fixed turn timing label: {timings:?}"
        );
        assert!(
            !timings
                .iter()
                .any(|t| t.contains(&format!("turn {}", app.session.id))),
            "session id leaked into turn timing label"
        );
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_info_defaults_to_current_session_and_task_ids_are_unique() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let provider = crate::provider::ScriptedProvider::new("test", vec![]);
        let info = app
            .execute_stateful_tool("session_info", &json!({}), &provider, None, &mut |_| {})
            .unwrap();
        assert!(info.contains(&format!("session {}", app.session.id)), "{info}");
        let r1 = app
            .execute_stateful_tool("task_create", &json!({"subject":"one"}), &provider, None, &mut |_| {})
            .unwrap();
        let first_id = app.durable_tasks[0].id.clone();
        assert!(r1.contains(&first_id), "{r1}");
        app.durable_tasks.clear();
        let _ = app
            .execute_stateful_tool("task_create", &json!({"subject":"two"}), &provider, None, &mut |_| {})
            .unwrap();
        let second_id = app.durable_tasks[0].id.clone();
        assert_ne!(first_id, second_id, "task ids collided after durable_tasks shrank");
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_memory_add_is_visible_to_parent_after_task_completes() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let provider = crate::provider::ScriptedProvider::new(
            "test",
            vec![
                Ok(ChatResponse {
                    content: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "c1".into(),
                        name: "memory_add".into(),
                        arguments: r#"{"text":"child saved note","tags":["child"]}"#.into(),
                    }],
                    finish_reason: "tool_calls".into(),
                    ..Default::default()
                }),
                ok_text("child done"),
            ],
        );
        let out = app
            .execute_stateful_tool(
                "task",
                &json!({"subagent_type":"explore","prompt":"remember something"}),
                &provider,
                None,
                &mut |_| {},
            )
            .expect("task handled");
        assert!(out.contains("Subagent explore finished"), "{out}");
        assert!(
            app.memory.notes.iter().any(|n| n.body.contains("child saved note")),
            "parent memory did not reload child note: {:?}",
            app.memory.notes
        );
        let timings = logging::recent_timings(300);
        assert!(
            timings.iter().any(|t| t.starts_with("subagent.explore:")),
            "missing low-cardinality subagent timing label: {timings:?}"
        );
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_done_steps_accumulate_across_goal_continuations() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let p1 = crate::provider::ScriptedProvider::new("test", vec![ok_text("first")]);
        let out = app
            .execute_stateful_tool(
                "task",
                &json!({"subagent_type":"explore","prompt":"start"}),
                &p1,
                None,
                &mut |_| {},
            )
            .expect("task handled");
        let sid = out
            .split("sessionID: ")
            .nth(1)
            .and_then(|rest| {
                rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .next()
            })
            .expect("session id in task output")
            .to_string();
        let mut child = app.store.load(&sid).expect("load child session");
        child.goal.set("finish the task");
        child.meta.insert("goal_max_iterations".into(), "1".into());
        app.store.save(&child).expect("save child session");

        let p2 = crate::provider::ScriptedProvider::new(
            "test",
            vec![ok_text("second"), ok_text("third")],
        );
        let out2 = app
            .execute_stateful_tool(
                "task",
                &json!({"subagent_type":"explore","prompt":"continue","sessionID": sid}),
                &p2,
                None,
                &mut |_| {},
            )
            .expect("follow-up task handled");
        assert!(out2.contains("Subagent explore finished"), "{out2}");
        let run = app.subagents.last().expect("follow-up run recorded");
        assert_eq!(run.session_id, sid);
        assert_eq!(
            run.steps, 2,
            "done_steps must accumulate across turns instead of keeping only the last Done event"
        );
        assert_ne!(
            app.subagents.first().unwrap().id,
            run.id,
            "subagent run ids must be unique"
        );
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slash_subagent_handles_quoted_agent_name_and_prompt() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        let out = app.handle_slash("/subagent \"Sisyphus - ultraworker\" hi");
        assert!(out.lines.join(" ").contains("Sisyphus"), "{:?}", out.lines);
        assert_eq!(out.direct_subagent, Some(("sisyphus".to_string(), "hi".to_string())));
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_depth_hard_safety_limit_is_sixteen() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        app.depth = crate::app_tools::HARD_SAFETY_SUBAGENT_DEPTH;
        let err = app
            .plan_task_child(&json!({"prompt":"x","subagent_type":"explore"}), "task")
            .err()
            .expect("depth 16 must be rejected");
        assert!(err.contains("safety limit"), "{err}");
        app.depth = 15;
        assert!(app
            .plan_task_child(&json!({"prompt":"x","subagent_type":"explore"}), "task")
            .is_ok());
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_persists_thread_trigger_state_across_save_and_resume() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        app.session.trigger_state.trigger("prompt", 1_000);
        let alert = app.session.trigger_state.tick(61_000, false).expect("stall alert");
        assert_eq!(alert.role, "debugger");
        let sid = app.session.id.clone();
        app.save().unwrap();
        let mut reopened = App::open(&dir, SessionPick::Id(&sid)).unwrap();
        assert_eq!(reopened.session.trigger_state.events, 1);
        assert_eq!(reopened.session.trigger_state.open_alerts().len(), 1);
        assert_eq!(reopened.session.trigger_state.pending_since_ms, Some(1_000));
        reopened.session.trigger_state.trigger("tool_result", 62_000);
        assert!(reopened.session.trigger_state.tick(70_000, false).is_none());
        assert!(reopened.session.trigger_state.open_alerts().is_empty());
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_transitions_capture_causal_lineage() {
        let _lock = env_lock();
        let saved = isolated_key_env();
        let (mut app, dir) = temp_app();
        app.session.thread_id = Some("thr_trace".into());
        app.session.sync_automaton_lineage();
        let _ = app.session.automaton.step("prompt");
        let parent_id = app.session.id.clone();
        let parent_seq = app.session.automaton.event_count;
        let provider = crate::provider::ScriptedProvider::new("test", vec![ok_text("child done")]);
        let out = app
            .execute_stateful_tool(
                "task",
                &json!({"subagent_type":"explore","prompt":"trace lineage"}),
                &provider,
                None,
                &mut |_| {},
            )
            .expect("task handled");
        assert!(out.contains("Subagent explore finished"), "{out}");
        let run = app.subagents.last().expect("run recorded").clone();
        let child = app.store.load(&run.session_id).expect("child saved");
        assert!(!child.automaton.transitions.is_empty(), "child must record transitions");
        for tr in &child.automaton.transitions {
            assert_eq!(tr.thread_id.as_deref(), Some("thr_trace"), "{tr:?}");
            assert_eq!(tr.parent_session_id.as_deref(), Some(parent_id.as_str()), "{tr:?}");
            assert_eq!(tr.parent_seq, Some(parent_seq), "{tr:?}");
            assert_eq!(tr.subagent_run_id.as_deref(), Some(run.id.as_str()), "{tr:?}");
            assert!(tr.diagnostic.is_none(), "child valid turn produced diagnostic: {tr:?}");
        }
        assert_eq!(child.meta.get("subagent_run_id").map(String::as_str), Some(run.id.as_str()));
        assert_eq!(child.meta.get("parent_seq").map(String::as_str), Some(parent_seq.to_string().as_str()));
        restore_env(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_budget_defaults_allow_128_spawns_and_512_model_steps() {
        let budget = SubagentBudget::default();
        assert_eq!(SubagentBudget::DEFAULT_MAX_TOTAL_SPAWNS, 128);
        assert_eq!(SubagentBudget::DEFAULT_MAX_TOTAL_MODEL_STEPS, 512);
        assert_eq!(budget.max_total_spawns, 128);
        assert_eq!(budget.max_total_model_steps, 512);
    }
}
