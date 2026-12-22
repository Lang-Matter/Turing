use crate::goal::GoalState;
use crate::logging;
use crate::moore::{MooreMachine, ThreadTriggerState};
use crate::util;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub at: u64,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
            at: util::now_unix(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
            at: util::now_unix(),
        }
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            name: None,
            at: util::now_unix(),
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            name: Some(name.into()),
            at: util::now_unix(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: usize,
    pub content: String,
    pub status: String,
    pub active_form: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HarnessKind {
    #[default]
    Moore,
    Google,
    Anthropic,
    Codex,
    #[serde(alias = "open-code")]
    OpenCode,
}

impl HarnessKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            HarnessKind::Moore => "moore",
            HarnessKind::Google => "google",
            HarnessKind::Anthropic => "anthropic",
            HarnessKind::Codex => "codex",
            HarnessKind::OpenCode => "opencode",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "google" | "gemini" | "antigravity" => HarnessKind::Google,
            "anthropic" | "claude" | "claude-code" => HarnessKind::Anthropic,
            "codex" | "openai" => HarnessKind::Codex,
            "opencode" | "open-code" => HarnessKind::OpenCode,
            _ => HarnessKind::Moore,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub messages: Vec<ChatMessage>,
    pub automaton: MooreMachine,
    pub goal: GoalState,
    pub model_id: String,
    pub reasoning: String,
    pub active_agent: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub root_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub depth: usize,
    #[serde(default)]
    pub harness: HarnessKind,
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub todo: Vec<TodoItem>,
    #[serde(default)]
    pub meta: BTreeMap<String, String>,
    #[serde(default)]
    pub redo_stack: Vec<ChatMessage>,
    #[serde(default)]
    pub redo_groups: Vec<Vec<ChatMessage>>,
    #[serde(default)]
    pub trigger_state: ThreadTriggerState,
}

impl Session {
    pub fn new(cwd: &Path) -> Self {
        let id = util::unique_id("ses");
        let now = util::now_unix();
        let mut automaton = MooreMachine::new(&id);
        automaton.set_lineage(Some(id.clone()), None, None, None);
        Self {
            id: id.clone(),
            title: "New session".to_string(),
            cwd: cwd.display().to_string(),
            created_at: now,
            updated_at: now,
            messages: Vec::new(),
            automaton,
            goal: GoalState::default(),
            model_id: crate::model::only_model().id.to_string(),
            reasoning: "auto".to_string(),
            active_agent: "sisyphus".to_string(),
            parent_id: None,
            root_id: None,
            thread_id: None,
            depth: 0,
            harness: HarnessKind::default(),
            project_path: None,
            todo: Vec::new(),
            meta: BTreeMap::new(),
            redo_stack: Vec::new(),
            redo_groups: Vec::new(),
            trigger_state: ThreadTriggerState::default(),
        }
    }

    /// Re-stamp the Moore automaton's causal lineage context from this session's
    /// thread, parent link and subagent metadata.
    pub fn sync_automaton_lineage(&mut self) {
        let thread_id = Some(self.effective_thread_id().to_string());
        let parent_session_id = self
            .parent_id
            .clone()
            .or_else(|| self.automaton.parent_session_id.clone());
        let parent_seq = self
            .meta
            .get("parent_seq")
            .and_then(|v| v.parse::<u64>().ok())
            .or(self.automaton.parent_seq);
        let subagent_run_id = self
            .meta
            .get("subagent_run_id")
            .cloned()
            .or_else(|| self.automaton.subagent_run_id.clone());
        self.automaton
            .set_lineage(thread_id, parent_session_id, parent_seq, subagent_run_id);
    }

    /// Create a new top-level (`depth = 0`, `parent_id = None`) session inside an existing
    /// or newly named Thread.
    pub fn new_in_thread(cwd: impl AsRef<Path>, thread_id: impl Into<String>) -> Self {
        let mut session = Self::new(cwd.as_ref());
        let tid = thread_id.into();
        let trimmed = tid.trim();
        if !trimmed.is_empty() {
            session.thread_id = Some(trimmed.to_string());
        }
        session.sync_automaton_lineage();
        session
    }

    /// True iff this session is a Depth-0 Orchestrator (`depth == 0 && parent_id.is_none()`).
    pub fn is_orchestrator(&self) -> bool {
        self.depth == 0 && self.parent_id.is_none()
    }

    /// Effective project path for Thread `linked_projects` aggregation.
    pub fn effective_project_path(&self) -> &str {
        self.project_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.cwd)
    }

    /// Effective thread identifier: explicit `thread_id` if present and non-empty, otherwise
    /// `self.id` (so legacy root sessions act as 1-session threads).
    pub fn effective_thread_id(&self) -> &str {
        self.thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }

    pub fn new_child(parent: &Session, cwd: &Path, agent_id: &str, title: &str) -> Self {
        let mut child = Self::new(cwd);
        child.parent_id = Some(parent.id.clone());
        child.root_id = parent.root_id.clone().or_else(|| Some(parent.id.clone()));
        child.thread_id = Some(parent.effective_thread_id().to_string());
        child.depth = parent.depth + 1;
        child.harness = parent.harness;
        child.project_path = parent.project_path.clone();
        child.active_agent = agent_id.to_string();
        child.reasoning = "auto".to_string();
        child.title = title.to_string();
        child.automaton.set_lineage(
            Some(child.effective_thread_id().to_string()),
            child.parent_id.clone(),
            Some(parent.automaton.event_count),
            None,
        );
        child
    }

    pub fn push(&mut self, message: ChatMessage) {
        if self.title == "New session" && message.role == "user" {
            let text = message.content.trim();
            if !text.is_empty() {
                self.title = util::truncate_chars(text.lines().next().unwrap_or(text), 64);
            }
        }
        self.redo_stack.clear();
        self.redo_groups.clear();
        self.updated_at = util::now_unix();
        self.messages.push(message);
    }

    pub fn user_prompt_count(&self) -> usize {
        self.messages.iter().filter(|m| m.role == "user").count()
    }

    pub fn char_count(&self) -> usize {
        self.messages.iter().map(|m| m.content.chars().count()).sum()
    }

    pub fn undo(&mut self) -> Option<String> {
        let mut popped = Vec::new();
        while let Some(msg) = self.messages.pop() {
            popped.push(msg);
            if popped.last().map(|m| m.role.as_str()) == Some("user") {
                break;
            }
            if self.messages.is_empty() {
                break;
            }
        }
        if popped.is_empty() {
            return None;
        }
        popped.reverse();
        self.redo_groups.push(popped);
        self.updated_at = util::now_unix();
        Some("Undid the last exchange. Use /redo to restore it.".to_string())
    }

    pub fn redo(&mut self) -> Option<String> {
        if let Some(group) = self.redo_groups.pop() {
            self.messages.extend(group);
            self.updated_at = util::now_unix();
            return Some("Restored the undone exchange.".to_string());
        }
        if !self.redo_stack.is_empty() {
            // Legacy compatibility: sessions written before `redo_groups` stored a flat slice
            // per undone exchange (each exchange chronological, newest-undone first). Split on
            // user-message boundaries so each redo restores one exchange in exact order.
            let legacy = std::mem::take(&mut self.redo_stack);
            let mut groups: Vec<Vec<ChatMessage>> = Vec::new();
            let mut current: Vec<ChatMessage> = Vec::new();
            for msg in legacy {
                if msg.role == "user" && !current.is_empty() {
                    groups.push(std::mem::take(&mut current));
                }
                current.push(msg);
            }
            if !current.is_empty() {
                groups.push(current);
            }
            self.redo_groups = groups;
            if let Some(group) = self.redo_groups.pop() {
                self.messages.extend(group);
                self.updated_at = util::now_unix();
                return Some("Restored the undone exchange.".to_string());
            }
        }
        None
    }

    pub fn estimate_tokens(&self) -> usize {
        self.messages
            .iter()
            .map(|m| {
                let calls: usize = m.tool_calls.iter().map(|t| t.name.len() + t.arguments.len()).sum();
                m.content.chars().count() / 4 + calls / 4 + 8
            })
            .sum()
    }

    pub fn compaction_split(&self, keep_last: usize) -> usize {
        if keep_last == 0 || self.messages.len() <= keep_last {
            return 0;
        }
        let mut split = self.messages.len() - keep_last;
        loop {
            while split > 0
                && (self.messages[split].role == "tool"
                    || (self.messages[split - 1].role == "assistant"
                        && !self.messages[split - 1].tool_calls.is_empty()))
            {
                split -= 1;
            }
            if split == 0 {
                return 0;
            }
            let mut seen_calls = std::collections::HashSet::new();
            let mut earliest_owner: Option<usize> = None;
            for msg in &self.messages[split..] {
                if msg.role == "assistant" {
                    for tc in &msg.tool_calls {
                        if !tc.id.is_empty() {
                            seen_calls.insert(tc.id.as_str());
                        }
                    }
                } else if msg.role == "tool" {
                    if let Some(id) = msg.tool_call_id.as_deref().filter(|id| !id.is_empty()) {
                        if !seen_calls.contains(id) {
                            if let Some(owner) = self.messages[..split].iter().rposition(|m| {
                                m.role == "assistant"
                                    && m.tool_calls.iter().any(|tc| tc.id == id)
                            }) {
                                earliest_owner = Some(match earliest_owner {
                                    Some(prev) => prev.min(owner),
                                    None => owner,
                                });
                            }
                        }
                    }
                }
            }
            if let Some(owner) = earliest_owner {
                split = owner;
            } else {
                break;
            }
        }
        split
    }

    pub fn compact_with_summary(&mut self, keep_last: usize, summary: Option<&str>) -> String {
        let split = self.compaction_split(keep_last);
        if split == 0 {
            return "Nothing to compact.".to_string();
        }
        let removed: Vec<ChatMessage> = self.messages.drain(0..split).collect();
        let removed_count = removed.len();
        let user_turns = removed.iter().filter(|m| m.role == "user").count();
        let chars: usize = removed.iter().map(|m| m.content.chars().count()).sum();
        let body = match summary {
            Some(s) if !s.trim().is_empty() => format!(
                "[Compacted {removed_count} earlier messages ({user_turns} user turns, {chars} chars) — summary]\n{}",
                s.trim()
            ),
            _ => format!("[Compacted {removed_count} earlier messages: {user_turns} user turns, {chars} chars]"),
        };
        self.messages.insert(0, ChatMessage::user(body));
        self.redo_stack.clear();
        self.redo_groups.clear();
        self.updated_at = util::now_unix();
        format!("Compacted {removed_count} message(s) into a summary.")
    }

    pub fn compact(&mut self, keep_last: usize) -> String {
        self.compact_with_summary(keep_last, None)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub updated_at: u64,
    pub messages: usize,
}

/// Extended per-session summary stored in `_index.json` carrying 3-tier hierarchy metadata
/// (Thread -> Depth-0 session -> Depth 1..N nested subagent). Kept separate from
/// `SessionSummary` so external literal constructors (e.g. `omo-desktop`) remain unchanged.
/// `_index.json` stays a flat map keyed by session id so legacy `SessionSummary` readers
/// remain wire-compatible.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionNodeSummary {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub updated_at: u64,
    pub messages: usize,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub root_id: Option<String>,
    #[serde(default)]
    pub depth: usize,
    #[serde(default)]
    pub active_agent: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub harness: HarnessKind,
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub index_version: u32,
}

/// Aggregated Thread summary for top-bar tabs (groups one or more Depth-0 Orchestrator Sessions
/// across one or more linked projects).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadSummary {
    pub thread_id: String,
    pub title: String,
    pub cwd: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub session_count: usize,
    pub latest_session_id: String,
    #[serde(default)]
    pub linked_projects: Vec<String>,
}

const INDEX_SCHEMA_VERSION: u32 = 4;
const INDEX_LOCK_STALE_SECS: u64 = 30;
const MAX_LINEAGE_HOPS: usize = 256;

impl SessionNodeSummary {
    pub fn is_orchestrator(&self) -> bool {
        self.depth == 0 && self.parent_id.is_none()
    }

    pub fn effective_project_path(&self) -> &str {
        self.project_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.cwd)
    }

    pub fn effective_thread_id(&self) -> &str {
        self.thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }

    pub fn to_session_summary(&self) -> SessionSummary {
        SessionSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            cwd: self.cwd.clone(),
            updated_at: self.updated_at,
            messages: self.messages,
        }
    }
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id != "_index"
        && id != "_index.json"
        && !id.contains("..")
        && !id.contains('/')
        && !id.contains('\\')
        && !id.chars().any(|c| c.is_control())
}

fn normalize_cwd(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    #[cfg(windows)]
    {
        s = s.to_ascii_lowercase();
    }
    s
}

fn dir_mutex(dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let raw_key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let key = PathBuf::from(normalize_cwd(&raw_key.to_string_lossy()));
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

struct FileLockGuard {
    path: PathBuf,
    owned: bool,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        if self.owned {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub struct SessionStore {
    pub dir: PathBuf,
}

impl SessionStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn path_for(&self, id: &str) -> Result<PathBuf, String> {
        if !valid_session_id(id) {
            return Err(format!("invalid session id '{id}'"));
        }
        Ok(self.dir.join(format!("{id}.json")))
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join("_index.json")
    }

    fn index_lock_path(&self) -> PathBuf {
        self.dir.join("_index.lock")
    }

    fn with_index_lock<T>(&self, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("create sessions dir: {e}"))?;
        let local = dir_mutex(&self.dir);
        let _local_guard = local.lock().unwrap_or_else(|p| p.into_inner());
        let lock_path = self.index_lock_path();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut guard = FileLockGuard {
            path: lock_path.clone(),
            owned: false,
        };
        let mut backoff_ms = 2u64;
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "{} {}", std::process::id(), util::now_unix());
                    guard.owned = true;
                    break;
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists
                        || e.kind() == std::io::ErrorKind::PermissionDenied
                        || matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33)) =>
                {
                    // On Windows NTFS `create_new` can transiently return ACCESS_DENIED
                    // (5) or a sharing violation (32/33) while another process unlinks the
                    // lock file, so retry those errors instead of aborting.
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        if let Ok(md) = std::fs::metadata(&lock_path) {
                            if let Ok(modified) = md.modified() {
                                if SystemTime::now()
                                    .duration_since(modified)
                                    .map(|age| age.as_secs() >= INDEX_LOCK_STALE_SECS)
                                    .unwrap_or(false)
                                {
                                    let stale_claim = self.dir.join(format!(
                                        "_index.lock.stale.{}",
                                        util::unique_id("claim")
                                    ));
                                    if std::fs::rename(&lock_path, &stale_claim).is_ok() {
                                        let _ = std::fs::remove_file(&stale_claim);
                                    }
                                    continue;
                                }
                            }
                        }
                    }
                    if Instant::now() >= deadline {
                        return Err(format!("timed out waiting for {}", lock_path.display()));
                    }
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms * 2).min(50);
                }
                Err(e) => return Err(format!("acquire lock {}: {e}", lock_path.display())),
            }
        }
        let result = f();
        drop(guard);
        result
    }

    fn read_index_raw(&self) -> Option<BTreeMap<String, SessionNodeSummary>> {
        let text = std::fs::read_to_string(self.index_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write_index(&self, map: &BTreeMap<String, SessionNodeSummary>) -> Result<(), String> {
        let json = serde_json::to_string(map).map_err(|e| format!("encode session index: {e}"))?;
        util::atomic_write(&self.index_path(), json.as_bytes())
    }

    fn node_summary_of(session: &Session) -> SessionNodeSummary {
        SessionNodeSummary {
            id: session.id.clone(),
            title: session.title.clone(),
            cwd: session.cwd.clone(),
            updated_at: session.updated_at,
            messages: session.messages.len(),
            thread_id: session.thread_id.clone(),
            parent_id: session.parent_id.clone(),
            root_id: session.root_id.clone(),
            depth: session.depth,
            active_agent: session.active_agent.clone(),
            created_at: session.created_at,
            harness: session.harness,
            project_path: session.project_path.clone(),
            index_version: INDEX_SCHEMA_VERSION,
        }
    }

    fn session_files(&self) -> Vec<(String, PathBuf, Option<SystemTime>)> {
        let mut files = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let fname = match path.file_name().and_then(|f| f.to_str()) {
                    Some(f) if f != "_index.json" => f,
                    _ => continue,
                };
                if fname.starts_with('.') {
                    continue;
                }
                let stem = match fname.strip_suffix(".json") {
                    Some(s) if !s.is_empty() && valid_session_id(s) => s.to_string(),
                    _ => continue,
                };
                let mtime = entry.metadata().ok().and_then(|m| m.modified().ok());
                files.push((stem, path, mtime));
            }
        }
        files
    }

    fn session_file_unusable(path: &Path, stem: &str) -> bool {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Session>(&text) {
                Ok(session) => session.id != stem,
                Err(_) => true,
            },
            Err(_) => true,
        }
    }

    fn load_index_map_inner(&self, write_if_rebuilt: bool) -> BTreeMap<String, SessionNodeSummary> {
        let t0 = Instant::now();
        let files = self.session_files();
        if files.is_empty() {
            if let Some(map) = self.read_index_raw() {
                if map.is_empty() {
                    logging::timed("store", "list(index)", t0.elapsed().as_millis() as u64);
                    return map;
                }
            }
            logging::timed("store", "list(index)", t0.elapsed().as_millis() as u64);
            return BTreeMap::new();
        }
        let index_mtime = std::fs::metadata(self.index_path())
            .ok()
            .and_then(|m| m.modified().ok());

        if let Some(map) = self.read_index_raw() {
            let schema_ok = map
                .values()
                .all(|e| e.index_version >= INDEX_SCHEMA_VERSION);
            let fresh = match index_mtime {
                Some(idx_t) => files
                    .iter()
                    .all(|(_, _, mt)| mt.map(|t| t <= idx_t).unwrap_or(true)),
                None => false,
            };
            let no_extra_keys = map
                .keys()
                .all(|key| files.iter().any(|(id, _, _)| id == key));
            let missing_ids: Vec<(&String, &PathBuf)> = files
                .iter()
                .filter(|(id, _, _)| !map.contains_key(id))
                .map(|(id, path, _)| (id, path))
                .collect();
            let missing_all_unusable = missing_ids
                .iter()
                .all(|(id, path)| Self::session_file_unusable(path, id));
            if schema_ok && fresh && no_extra_keys && missing_all_unusable {
                logging::timed("store", "list(index)", t0.elapsed().as_millis() as u64);
                return map;
            }
        }

        let mut map = BTreeMap::new();
        for (stem, path, _) in files {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(session) = serde_json::from_str::<Session>(&text) {
                    if session.id != stem {
                        logging::warn(
                            "store",
                            format!(
                                "skipping {}: id {:?} != stem {:?}",
                                path.display(),
                                session.id,
                                stem
                            ),
                        );
                        continue;
                    }
                    map.insert(stem, Self::node_summary_of(&session));
                }
            }
        }
        if write_if_rebuilt {
            let _ = self.write_index(&map);
        }
        logging::timed("store", "list(scan)", t0.elapsed().as_millis() as u64);
        map
    }

    fn load_index_map_locked(&self) -> BTreeMap<String, SessionNodeSummary> {
        self.load_index_map_inner(true)
    }

    fn load_index_map(&self) -> BTreeMap<String, SessionNodeSummary> {
        if !self.dir.exists() {
            return BTreeMap::new();
        }
        self.with_index_lock(|| Ok(self.load_index_map_inner(true)))
            .unwrap_or_else(|_| self.load_index_map_inner(false))
    }

    pub fn save(&self, session: &Session) -> Result<(), String> {
        let t0 = Instant::now();
        let path = self.path_for(&session.id)?;
        let json = serde_json::to_string(session).map_err(|e| format!("encode session: {e}"))?;
        let summary = Self::node_summary_of(session);
        self.with_index_lock(|| {
            util::atomic_write(&path, json.as_bytes())?;
            let mut map = self.read_index_raw().unwrap_or_default();
            map.insert(session.id.clone(), summary);
            self.write_index(&map)?;
            Ok(())
        })?;
        logging::timed("store", &format!("save {}", session.id), t0.elapsed().as_millis() as u64);
        Ok(())
    }

    pub fn load(&self, id: &str) -> Result<Session, String> {
        let t0 = Instant::now();
        let path = self.path_for(id)?;
        let text = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let parsed = serde_json::from_str::<Session>(&text).map_err(|e| format!("parse {}: {e}", path.display()));
        logging::timed("store", &format!("load {id}"), t0.elapsed().as_millis() as u64);
        let parsed = parsed?;
        if parsed.id != id {
            logging::warn(
                "store",
                format!("session id mismatch: requested {id:?}, file declares {:?}", parsed.id),
            );
            return Err(format!(
                "session id mismatch: requested {id}, file declares {}",
                parsed.id
            ));
        }
        Ok(parsed)
    }

    pub fn list(&self) -> Vec<SessionSummary> {
        let mut out: Vec<SessionSummary> = self
            .load_index_map()
            .values()
            .map(SessionNodeSummary::to_session_summary)
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.id.cmp(&a.id)));
        out
    }

    /// List Threads (top-bar tabs) by grouping Depth-0 (`parent_id == None`) Orchestrator
    /// Sessions by their effective `thread_id`. Aggregates `linked_projects` across Depth-0
    /// sessions and bubbles `updated_at` from nested descendant replies so active threads rise
    /// to the top.
    pub fn list_threads(&self, cwd: Option<&str>) -> Vec<ThreadSummary> {
        let want = cwd.map(normalize_cwd);
        let all = self.load_index_map();
        let mut groups: BTreeMap<String, Vec<SessionNodeSummary>> = BTreeMap::new();
        let mut thread_max_updated: HashMap<String, u64> = HashMap::new();
        for s in all.values() {
            let tid = s.effective_thread_id().to_string();
            let entry = thread_max_updated.entry(tid.clone()).or_insert(s.updated_at);
            if s.updated_at > *entry {
                *entry = s.updated_at;
            }
            if s.is_orchestrator() {
                groups.entry(tid).or_default().push(s.clone());
            }
        }
        let mut out: Vec<ThreadSummary> = groups
            .into_iter()
            .filter_map(|(thread_id, mut members)| {
                if let Some(w) = &want {
                    let matches = members.iter().any(|s| {
                        normalize_cwd(s.effective_project_path()) == *w
                            || normalize_cwd(&s.cwd) == *w
                    });
                    if !matches {
                        return None;
                    }
                }
                members.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
                let first = &members[0];
                let latest = members
                    .iter()
                    .max_by(|a, b| {
                        a.updated_at
                            .cmp(&b.updated_at)
                            .then_with(|| a.created_at.cmp(&b.created_at))
                            .then_with(|| a.id.cmp(&b.id))
                    })
                    .unwrap_or(first);
                let mut seen_projects: HashMap<String, String> = HashMap::new();
                for m in &members {
                    let proj = m.effective_project_path().trim();
                    if !proj.is_empty() {
                        seen_projects
                            .entry(normalize_cwd(proj))
                            .or_insert_with(|| proj.to_string());
                    }
                }
                let mut linked_projects: Vec<String> = seen_projects.into_values().collect();
                linked_projects.sort();
                let updated_at = thread_max_updated
                    .get(&thread_id)
                    .copied()
                    .unwrap_or(latest.updated_at)
                    .max(latest.updated_at);
                Some(ThreadSummary {
                    thread_id,
                    title: first.title.clone(),
                    cwd: latest.cwd.clone(),
                    created_at: first.created_at,
                    updated_at,
                    session_count: members.len(),
                    latest_session_id: latest.id.clone(),
                    linked_projects,
                })
            })
            .collect();
        out.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.thread_id.cmp(&a.thread_id))
        });
        out
    }

    /// List all Depth-0 sessions inside `thread_id`, sorted by `created_at` ASCENDING
    /// (up-to-down stacking inside the Thread view).
    pub fn list_thread_sessions(&self, thread_id: &str) -> Vec<SessionNodeSummary> {
        let mut out: Vec<SessionNodeSummary> = self
            .load_index_map()
            .into_values()
            .filter(|s| s.is_orchestrator() && s.effective_thread_id() == thread_id)
            .collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// List Depth-0 root sessions (`parent_id == None && depth == 0`), sorted by `updated_at` descending.
    pub fn list_root_threads(&self, cwd: Option<&str>) -> Vec<SessionNodeSummary> {
        let want = cwd.map(normalize_cwd);
        let mut out: Vec<SessionNodeSummary> = self
            .load_index_map()
            .into_values()
            .filter(SessionNodeSummary::is_orchestrator)
            .filter(|s| match &want {
                Some(w) => {
                    normalize_cwd(s.effective_project_path()) == *w
                        || normalize_cwd(&s.cwd) == *w
                }
                None => true,
            })
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.id.cmp(&a.id)));
        out
    }

    /// List direct child sessions of `parent_id`, sorted chronologically (`created_at` asc).
    pub fn list_children(&self, parent_id: &str) -> Vec<SessionNodeSummary> {
        let mut out: Vec<SessionNodeSummary> = self
            .load_index_map()
            .into_values()
            .filter(|s| s.parent_id.as_deref() == Some(parent_id))
            .collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Return all descendants of a Depth-0 (or parent) session ordered by `depth` asc,
    /// `created_at` asc, `id` asc, protected against cycles.
    pub fn list_thread_tree(&self, root_id: &str) -> Vec<SessionNodeSummary> {
        let map = self.load_index_map();
        if !map.contains_key(root_id) {
            return Vec::new();
        }
        let mut by_parent: HashMap<String, Vec<SessionNodeSummary>> = HashMap::new();
        for s in map.values() {
            if let Some(pid) = &s.parent_id {
                by_parent.entry(pid.clone()).or_default().push(s.clone());
            }
        }
        let mut out = Vec::new();
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        visited.insert(root_id.to_string());
        queue.push_back(root_id.to_string());
        while let Some(pid) = queue.pop_front() {
            if let Some(kids) = by_parent.get(&pid) {
                for kid in kids {
                    if visited.insert(kid.id.clone()) {
                        out.push(kid.clone());
                        queue.push_back(kid.id.clone());
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            a.depth
                .cmp(&b.depth)
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    /// Verify a session's ancestor chain from disk with cycle detection and return its
    /// true `depth` (`0` for root sessions).
    pub fn verify_lineage(&self, session_id: &str) -> Result<usize, String> {
        let target = self.load(session_id)?;
        let mut visited = HashSet::new();
        visited.insert(target.id.clone());
        let mut current = target.clone();
        let mut depth = 0usize;
        while let Some(parent_id) = current.parent_id.clone() {
            if depth >= MAX_LINEAGE_HOPS {
                return Err(format!(
                    "Session lineage for {session_id} exceeds max depth ({MAX_LINEAGE_HOPS})"
                ));
            }
            if !visited.insert(parent_id.clone()) {
                return Err(format!(
                    "Cycle detected in session lineage involving {parent_id}"
                ));
            }
            current = self
                .load(&parent_id)
                .map_err(|e| format!("Missing ancestor session {parent_id} for {session_id}: {e}"))?;
            depth += 1;
        }
        let root_id = current.id;
        if let Some(declared_root) = &target.root_id {
            if declared_root != &root_id {
                return Err(format!(
                    "Session {session_id} root_id mismatch: declared {declared_root}, actual {root_id}"
                ));
            }
        }
        Ok(depth)
    }

    pub fn latest(&self) -> Option<Session> {
        let summaries = self.list();
        let first = summaries.first()?;
        self.load(&first.id).ok()
    }

    pub fn latest_root_for_cwd(&self, cwd: &str, exclude_id: Option<&str>) -> Option<Session> {
        let want = normalize_cwd(cwd);
        let mut candidates: Vec<SessionNodeSummary> = self
            .load_index_map()
            .into_values()
            .filter(SessionNodeSummary::is_orchestrator)
            .filter(|s| exclude_id != Some(s.id.as_str()))
            .filter(|s| normalize_cwd(&s.cwd) == want)
            .collect();
        candidates.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.id.cmp(&a.id)));
        let first = candidates.first()?;
        self.load(&first.id).ok()
    }

    pub fn delete(&self, id: &str) -> bool {
        let Ok(path) = self.path_for(id) else {
            return false;
        };
        self.with_index_lock(|| {
            let ok = std::fs::remove_file(&path).is_ok();
            if ok {
                if let Some(mut map) = self.read_index_raw() {
                    map.remove(id);
                    let _ = self.write_index(&map);
                }
            }
            Ok(ok)
        })
        .unwrap_or(false)
    }

    /// Delete a session and all of its descendants atomically under the index lock.
    /// Returns the number of deleted session files.
    pub fn delete_tree(&self, session_id: &str) -> Result<usize, String> {
        self.with_index_lock(|| {
            let mut map = self.load_index_map_locked();
            if !map.contains_key(session_id) {
                return Ok(0);
            }
            let deleted = self.delete_subtrees_locked(&mut map, &[session_id.to_string()]);
            self.write_index(&map)?;
            Ok(deleted)
        })
    }

    /// Delete an entire Thread (all sessions whose effective `thread_id` matches, plus all
    /// of their descendants including orphans) atomically under the index lock.
    pub fn delete_thread(&self, thread_id: &str) -> Result<usize, String> {
        self.with_index_lock(|| {
            let mut map = self.load_index_map_locked();
            let roots: Vec<String> = map
                .values()
                .filter(|s| s.effective_thread_id() == thread_id)
                .map(|s| s.id.clone())
                .collect();
            if roots.is_empty() {
                return Ok(0);
            }
            let deleted = self.delete_subtrees_locked(&mut map, &roots);
            self.write_index(&map)?;
            Ok(deleted)
        })
    }

    fn delete_subtrees_locked(
        &self,
        map: &mut BTreeMap<String, SessionNodeSummary>,
        roots: &[String],
    ) -> usize {
        let mut by_parent: HashMap<String, Vec<String>> = HashMap::new();
        for s in map.values() {
            if let Some(pid) = &s.parent_id {
                by_parent.entry(pid.clone()).or_default().push(s.id.clone());
            }
        }
        let root_set: HashSet<&str> = roots.iter().map(String::as_str).collect();
        let mut to_delete = Vec::new();
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        // Seed BFS only with subtree heads whose parent is not also in `roots` so parents
        // enqueue before descendants regardless of BTreeMap key order.
        for root_id in roots {
            let is_head = map
                .get(root_id)
                .and_then(|s| s.parent_id.as_deref())
                .map(|pid| !root_set.contains(pid))
                .unwrap_or(true);
            if is_head && visited.insert(root_id.clone()) {
                queue.push_back(root_id.clone());
            }
        }
        while let Some(id) = queue.pop_front() {
            if let Some(kids) = by_parent.get(&id) {
                for kid in kids {
                    if visited.insert(kid.clone()) {
                        queue.push_back(kid.clone());
                    }
                }
            }
            to_delete.push(id);
        }
        // Fallback drain for any cyclic roots that have no acyclic head.
        for root_id in roots {
            if visited.insert(root_id.clone()) {
                queue.push_back(root_id.clone());
                while let Some(id) = queue.pop_front() {
                    if let Some(kids) = by_parent.get(&id) {
                        for kid in kids {
                            if visited.insert(kid.clone()) {
                                queue.push_back(kid.clone());
                            }
                        }
                    }
                    to_delete.push(id);
                }
            }
        }
        let mut deleted = 0usize;
        // Delete leaves before parents so crash interruption never orphans children.
        for id in to_delete.into_iter().rev() {
            let Ok(path) = self.path_for(&id) else {
                map.remove(&id);
                continue;
            };
            if std::fs::remove_file(&path).is_ok() {
                map.remove(&id);
                deleted += 1;
            }
        }
        deleted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_store_round_trip_and_history_ops() {
        let dir = std::env::temp_dir().join(format!("omo-sessions-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let mut s = Session::new(Path::new("C:/work"));
        s.push(ChatMessage::user("first prompt"));
        s.push(ChatMessage::assistant("done", vec![]));
        s.push(ChatMessage::user("second prompt"));
        s.push(ChatMessage::assistant("done again", vec![]));
        assert_eq!(s.title, "first prompt");
        store.save(&s).unwrap();
        let loaded = store.load(&s.id).unwrap();
        assert_eq!(loaded.messages.len(), 4);
        assert_eq!(store.list().len(), 1);
        let mut s = loaded;
        assert!(s.undo().is_some());
        assert_eq!(s.messages.len(), 2);
        assert!(s.redo().is_some());
        assert_eq!(s.messages.len(), 4);
        let msg = s.compact(2);
        assert!(msg.contains("Compacted"));
        assert_eq!(s.messages.len(), 3);
        assert!(store.delete(&s.id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_store_index_cache_rebuilds_when_missing_or_stale() {
        let dir = std::env::temp_dir().join(format!("omo-sessions-index-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let mut a = Session::new(Path::new("C:/work"));
        a.id = "ses_a".to_string();
        a.push(ChatMessage::user("first"));
        let mut b = Session::new(Path::new("C:/work"));
        b.id = "ses_b".to_string();
        b.push(ChatMessage::user("second"));
        store.save(&a).unwrap();
        store.save(&b).unwrap();
        let index_path = dir.join("_index.json");
        assert!(index_path.is_file(), "save() must write the index");
        assert_eq!(store.list().len(), 2);

        std::fs::remove_file(&index_path).unwrap();
        assert_eq!(store.list().len(), 2);
        assert!(index_path.is_file(), "list() must rebuild a missing index");

        let mut c = Session::new(Path::new("C:/work"));
        c.id = "ses_c".to_string();
        c.push(ChatMessage::user("third"));
        std::fs::write(dir.join("ses_c.json"), serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(store.list().len(), 3, "a stale index must be refreshed from disk");
        let index: BTreeMap<String, SessionSummary> =
            serde_json::from_str(&std::fs::read_to_string(&index_path).unwrap()).unwrap();
        assert!(index.contains_key("ses_c"));

        assert!(store.delete("ses_b"));
        let index: BTreeMap<String, SessionSummary> =
            serde_json::from_str(&std::fs::read_to_string(&index_path).unwrap()).unwrap();
        assert!(!index.contains_key("ses_b"), "delete() must drop the id from the index");
        assert_eq!(store.list().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compact_with_summary_keeps_tail_and_never_starts_on_a_tool_message() {
        let mut s = Session::new(Path::new("C:/work"));
        s.push(ChatMessage::user("u1"));
        s.push(ChatMessage::assistant("a1", vec![]));
        s.push(ChatMessage::user("u2"));
        s.push(ChatMessage::assistant(
            "a2",
            vec![ToolCall { id: "call1".into(), name: "bash".into(), arguments: "{}".into() }],
        ));
        s.push(ChatMessage::tool("call1", "bash", "tool output"));
        s.push(ChatMessage::assistant("a3", vec![]));
        s.push(ChatMessage::user("u3"));

        let result = s.compact_with_summary(3, Some("summary-marker"));

        assert_eq!(result, "Compacted 3 message(s) into a summary.");
        assert_eq!(s.messages.len(), 5, "3 removed, 1 summary inserted, 4 kept");
        assert_eq!(s.messages[0].role, "user");
        assert!(s.messages[0].content.contains("summary-marker"), "{:?}", s.messages[0].content);
        let kept: Vec<&str> = s.messages[1..].iter().map(|m| m.role.as_str()).collect();
        assert_eq!(kept, vec!["assistant", "tool", "assistant", "user"]);
        assert_ne!(s.messages[1].role, "tool");
    }

    #[test]
    fn compact_with_summary_reports_nothing_to_compact_for_short_sessions() {
        let mut s = Session::new(Path::new("C:/work"));
        s.push(ChatMessage::user("u1"));
        s.push(ChatMessage::assistant("a1", vec![]));
        assert_eq!(s.compact_with_summary(5, Some("unused")), "Nothing to compact.");
        assert_eq!(s.messages.len(), 2);
        assert_eq!(s.messages[0].content, "u1");
    }

    #[test]
    fn estimate_tokens_grows_with_content_and_tool_call_arguments() {
        let base = {
            let mut s = Session::new(Path::new("C:/work"));
            s.push(ChatMessage::assistant("ok", vec![]));
            s.estimate_tokens()
        };
        let longer_content = {
            let mut s = Session::new(Path::new("C:/work"));
            s.push(ChatMessage::user("x".repeat(4000)));
            s.estimate_tokens()
        };
        assert!(longer_content > base + 500, "{longer_content} vs {base}");

        let plain_call = {
            let mut s = Session::new(Path::new("C:/work"));
            s.push(ChatMessage::assistant(
                "ok",
                vec![ToolCall { id: "1".into(), name: "bash".into(), arguments: "{}".into() }],
            ));
            s.estimate_tokens()
        };
        let big_call = {
            let mut s = Session::new(Path::new("C:/work"));
            s.push(ChatMessage::assistant(
                "ok",
                vec![ToolCall {
                    id: "1".into(),
                    name: "bash".into(),
                    arguments: "{\"command\":\"echo\"}".repeat(200),
                }],
            ));
            s.estimate_tokens()
        };
        assert!(big_call > plain_call + 100, "{big_call} vs {plain_call}");
    }

    #[test]
    fn session_ids_are_unique_within_process() {
        let cwd = Path::new("C:/work");
        let ids: std::collections::HashSet<String> =
            (0..200).map(|_| Session::new(cwd).id).collect();
        assert_eq!(ids.len(), 200);
    }

    #[test]
    fn new_child_links_parent_depth_agent_and_defaults() {
        let parent = Session::new(Path::new("C:/work"));
        let child = Session::new_child(&parent, Path::new("C:/work"), "explore", "child task");
        assert_eq!(child.parent_id.as_deref(), Some(parent.id.as_str()));
        assert_eq!(child.depth, 1);
        assert_eq!(child.active_agent, "explore");
        assert_eq!(child.reasoning, "auto");
        assert_eq!(child.title, "child task");
        assert!(child.messages.is_empty());
        assert!(child.todo.is_empty());
        assert!(child.meta.is_empty());
        assert!(child.redo_stack.is_empty());
        assert!(!child.goal.is_active());
        assert_eq!(child.model_id, crate::model::only_model().id);
        assert_ne!(child.id, parent.id);
        assert_eq!(child.automaton.parent_session_id.as_deref(), Some(parent.id.as_str()));
        assert_eq!(child.automaton.thread_id.as_deref(), Some(child.effective_thread_id()));
        assert_eq!(child.automaton.parent_seq, Some(parent.automaton.event_count));

        let grandchild = Session::new_child(&child, Path::new("C:/work"), "oracle", "nested");
        assert_eq!(grandchild.parent_id.as_deref(), Some(child.id.as_str()));
        assert_eq!(grandchild.depth, 2);

        let mut value = serde_json::to_value(&child).unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.remove("parent_id");
        obj.remove("depth");
        let legacy: Session = serde_json::from_value(value).unwrap();
        assert!(legacy.parent_id.is_none());
        assert_eq!(legacy.depth, 0);
    }

    #[test]
    fn session_trigger_state_is_serde_default_and_persists() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-trigger-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let mut s = Session::new(Path::new("C:/work"));
        s.id = "ses_trigger_state".into();
        assert_eq!(s.trigger_state.events, 0);
        s.trigger_state.trigger("prompt", 1_000);
        let _ = s.trigger_state.tick(61_000, false);
        assert_eq!(s.trigger_state.open_alerts().len(), 1);
        store.save(&s).unwrap();
        let loaded: Session = store.load("ses_trigger_state").unwrap();
        assert_eq!(loaded.trigger_state.events, 1);
        assert_eq!(loaded.trigger_state.open_alerts().len(), 1);
        assert_eq!(loaded.trigger_state.pending_since_ms, Some(1_000));

        // Legacy session JSON without `trigger_state` deserializes via #[serde(default)].
        let mut value = serde_json::to_value(&s).unwrap();
        value.as_object_mut().unwrap().remove("trigger_state");
        let legacy: Session = serde_json::from_value(value).unwrap();
        assert_eq!(legacy.trigger_state.events, 0);
        assert!(legacy.trigger_state.alerts.is_empty());
        assert_eq!(legacy.trigger_state.stall_ms, 60_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn latest_root_for_cwd_skips_child_sessions() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-root-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);

        let mut older_root = Session::new(Path::new("C:/work"));
        older_root.id = "ses_older_root".into();
        older_root.updated_at = 100;
        store.save(&older_root).unwrap();

        let mut newer_root = Session::new(Path::new("C:/work"));
        newer_root.id = "ses_newer_root".into();
        newer_root.updated_at = 200;
        store.save(&newer_root).unwrap();

        let mut child = Session::new_child(&newer_root, Path::new("C:/work"), "explore", "child");
        child.id = "ses_child".into();
        child.updated_at = 300;
        store.save(&child).unwrap();

        let mut other_cwd = Session::new(Path::new("C:/other"));
        other_cwd.id = "ses_other".into();
        other_cwd.updated_at = 400;
        store.save(&other_cwd).unwrap();

        let latest = store.latest_root_for_cwd("C:/work", None).unwrap();
        assert_eq!(latest.id, "ses_newer_root");

        let excluded = store.latest_root_for_cwd("C:/work", Some("ses_newer_root")).unwrap();
        assert_eq!(excluded.id, "ses_older_root");

        assert!(store.latest_root_for_cwd("C:/missing", None).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_and_redo_preserve_exact_order_and_single_exchange_steps() {
        let mut s = Session::new(Path::new("C:/work"));
        s.updated_at = 1;
        s.push(ChatMessage::user("u1"));
        s.push(ChatMessage::assistant("a1", vec![]));
        s.push(ChatMessage::user("u2"));
        s.push(ChatMessage::assistant(
            "a2-calls",
            vec![ToolCall { id: "c1".into(), name: "bash".into(), arguments: "{}".into() }],
        ));
        s.push(ChatMessage::tool("c1", "bash", "ok"));
        s.push(ChatMessage::assistant("a2-done", vec![]));

        let snapshot: Vec<(String, String)> = s
            .messages
            .iter()
            .map(|m| (m.role.clone(), m.content.clone()))
            .collect();

        assert!(s.undo().is_some());
        assert_eq!(s.messages.len(), 2);
        assert!(s.undo().is_some());
        assert!(s.messages.is_empty());
        assert!(s.undo().is_none());

        // Single redo restores ONLY the first exchange in exact chronological order.
        assert!(s.redo().is_some());
        let after_first: Vec<(String, String)> = s
            .messages
            .iter()
            .map(|m| (m.role.clone(), m.content.clone()))
            .collect();
        assert_eq!(
            after_first,
            vec![
                ("user".to_string(), "u1".to_string()),
                ("assistant".to_string(), "a1".to_string()),
            ]
        );

        // Second redo restores the tool-call exchange in exact chronological order.
        assert!(s.redo().is_some());
        let after_second: Vec<(String, String)> = s
            .messages
            .iter()
            .map(|m| (m.role.clone(), m.content.clone()))
            .collect();
        assert_eq!(after_second, snapshot);
        assert!(s.redo().is_none());
        assert!(s.updated_at >= 1);

        // Sending a new message after undo clears redo stacks.
        assert!(s.undo().is_some());
        assert_eq!(s.redo_groups.len(), 1);
        s.push(ChatMessage::user("branch"));
        assert!(s.redo_groups.is_empty());
        assert!(s.redo_stack.is_empty());
        assert!(s.redo().is_none());

        // Compaction clears redo stacks.
        s.push(ChatMessage::assistant("b1", vec![]));
        s.push(ChatMessage::user("u3"));
        s.push(ChatMessage::assistant("a3", vec![]));
        assert!(s.undo().is_some());
        assert_eq!(s.redo_groups.len(), 1);
        let _ = s.compact_with_summary(2, Some("sum"));
        assert!(s.redo_groups.is_empty());
        assert!(s.redo_stack.is_empty());
        assert!(s.redo().is_none());

        // Legacy `redo_stack` fallback restores chronologically.
        let mut legacy = Session::new(Path::new("C:/work"));
        legacy.push(ChatMessage::user("u1"));
        legacy.redo_stack = vec![
            ChatMessage::user("lu"),
            ChatMessage::assistant("la", vec![]),
        ];
        assert!(legacy.redo().is_some());
        let pairs: Vec<(&str, &str)> = legacy
            .messages
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(pairs, vec![("user", "u1"), ("user", "lu"), ("assistant", "la")]);

        // Legacy multi-undo stack (newest-undone exchange first) restores one exchange per redo
        // in exact chronological order.
        let mut legacy_multi = Session::new(Path::new("C:/work"));
        legacy_multi.redo_stack = vec![
            ChatMessage::user("u2"),
            ChatMessage::assistant("a2", vec![]),
            ChatMessage::user("u1"),
            ChatMessage::assistant("a1", vec![]),
        ];
        assert!(legacy_multi.redo().is_some());
        let first: Vec<(&str, &str)> = legacy_multi
            .messages
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(first, vec![("user", "u1"), ("assistant", "a1")]);
        assert!(legacy_multi.redo().is_some());
        let second: Vec<(&str, &str)> = legacy_multi
            .messages
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(
            second,
            vec![
                ("user", "u1"),
                ("assistant", "a1"),
                ("user", "u2"),
                ("assistant", "a2"),
            ]
        );
        assert!(legacy_multi.redo().is_none());
    }

    #[test]
    fn compaction_split_zero_does_not_panic() {
        let mut s = Session::new(Path::new("C:/work"));
        s.push(ChatMessage::user("u1"));
        s.push(ChatMessage::assistant("a1", vec![]));
        assert_eq!(s.compaction_split(0), 0);
        assert_eq!(s.compact_with_summary(0, None), "Nothing to compact.");
        assert_eq!(s.messages.len(), 2);
    }

    #[test]
    fn compaction_split_preserves_assistant_tool_call_pairs_and_avoids_orphans() {
        // 1) Dangling assistant(tool_calls) before a non-tool message must not end the compacted prefix.
        let mut s = Session::new(Path::new("C:/work"));
        s.push(ChatMessage::user("u0"));
        s.push(ChatMessage::assistant(
            "",
            vec![ToolCall {
                id: "call_dangling".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            }],
        ));
        s.push(ChatMessage::user("interrupted"));
        s.push(ChatMessage::assistant("ok", vec![]));
        // keep_last = 2 initially targets index 2 ("interrupted"), right after assistant(tool_calls).
        // Must back up to index 1 so compacted prefix does not end with an orphaned assistant(tool_calls).
        assert_eq!(s.compaction_split(2), 1);

        // 2) Dangling assistant(tool_calls) at index 0 leaves nothing safe to compact.
        let mut s0 = Session::new(Path::new("C:/work"));
        s0.push(ChatMessage::assistant(
            "",
            vec![ToolCall {
                id: "call_0".into(),
                name: "read".into(),
                arguments: "{}".into(),
            }],
        ));
        s0.push(ChatMessage::tool("call_0", "read", "ok"));
        s0.push(ChatMessage::user("next"));
        assert_eq!(s0.compaction_split(2), 0);
        assert_eq!(s0.compaction_split(1), 2);

        // 3) Interleaved non-tool message between assistant(tool_calls) and one of its tool results
        //    must still keep the owning assistant(tool_calls) with all of its tool results.
        let mut interleaved = Session::new(Path::new("C:/work"));
        interleaved.push(ChatMessage::user("u0"));
        interleaved.push(ChatMessage::assistant(
            "",
            vec![
                ToolCall {
                    id: "c1".into(),
                    name: "read".into(),
                    arguments: "{}".into(),
                },
                ToolCall {
                    id: "c2".into(),
                    name: "ls".into(),
                    arguments: "{}".into(),
                },
            ],
        ));
        interleaved.push(ChatMessage::tool("c1", "read", "ok1"));
        interleaved.push(ChatMessage::user("nudge"));
        interleaved.push(ChatMessage::tool("c2", "ls", "ok2"));
        interleaved.push(ChatMessage::assistant("done", vec![]));
        // keep_last = 3 initially lands on index 3 ("nudge"), which would leave tool("c2")
        // orphaned in the kept tail without its assistant(tool_calls) at index 1.
        assert_eq!(interleaved.compaction_split(3), 1);
    }

    #[test]
    fn concurrent_multi_thread_saves_preserve_all_entries_and_no_tmp() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-concurrent-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let threads = 8usize;
        let per_thread = 12usize;
        let handles: Vec<_> = (0..threads)
            .map(|t| {
                let d = dir.clone();
                std::thread::spawn(move || {
                    let store = SessionStore::new(&d);
                    for i in 0..per_thread {
                        let mut s = Session::new(Path::new("C:/work"));
                        s.id = format!("ses_t{t}_{i}");
                        s.push(ChatMessage::user(format!("msg {t}-{i}")));
                        store.save(&s).expect("concurrent save");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread join");
        }
        let store = SessionStore::new(&dir);
        let listed = store.list();
        assert_eq!(listed.len(), threads * per_thread, "lost index entries under concurrency");
        let roots = store.list_root_threads(Some("C:/work/"));
        assert_eq!(roots.len(), threads * per_thread);
        #[cfg(windows)]
        {
            // Windows also normalizes lowercase drive letters and backslashes.
            let win_roots = store.list_root_threads(Some("c:\\work\\"));
            assert_eq!(win_roots.len(), threads * per_thread);
        }
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let path = e.path();
                let ext = path.extension().and_then(|s| s.to_str());
                ext == Some("tmp") || ext == Some("lock")
            })
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp/lock files: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thread_tree_apis_and_lineage_cycle_detection() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-tree-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);

        // Thread "thr_alpha" holds two Depth-0 sessions stacked up-to-down (created_at asc).
        let mut s1 = Session::new_in_thread("C:/work", "thr_alpha");
        s1.id = "ses_s1".into();
        s1.title = "First prompt".into();
        s1.created_at = 10;
        s1.updated_at = 15;

        let mut s2 = Session::new_in_thread(Path::new("C:/work"), "thr_alpha");
        s2.id = "ses_s2".into();
        s2.title = "Second prompt".into();
        s2.created_at = 25;
        s2.updated_at = 50;

        let mut child = Session::new_child(&s1, Path::new("C:/work"), "explore", "child");
        child.id = "ses_child".into();
        child.created_at = 20;
        child.updated_at = 20;

        let mut grandchild = Session::new_child(&child, Path::new("C:/work"), "oracle", "grand");
        grandchild.id = "ses_grand".into();
        grandchild.created_at = 30;
        grandchild.updated_at = 30;

        // Legacy root session with `thread_id: None` forms its own 1-session thread.
        let mut other = Session::new(Path::new("C:/other"));
        other.id = "ses_other".into();
        other.title = "Legacy root".into();
        other.created_at = 40;
        other.updated_at = 40;

        assert_eq!(child.root_id.as_deref(), Some("ses_s1"));
        assert_eq!(child.thread_id.as_deref(), Some("thr_alpha"));
        assert_eq!(grandchild.root_id.as_deref(), Some("ses_s1"));
        assert_eq!(grandchild.thread_id.as_deref(), Some("thr_alpha"));
        assert_eq!(other.effective_thread_id(), "ses_other");

        // Save out of chronological order to ensure sort invariants aren't insertion-order accidents.
        for s in [&s2, &grandchild, &other, &child, &s1] {
            store.save(s).unwrap();
        }

        // Top-bar Threads grouped by effective `thread_id`, sorted by updated_at desc.
        let threads = store.list_threads(None);
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0].thread_id, "thr_alpha");
        assert_eq!(threads[0].title, "First prompt");
        assert_eq!(threads[0].session_count, 2);
        assert_eq!(threads[0].created_at, 10);
        assert_eq!(threads[0].updated_at, 50);
        assert_eq!(threads[0].latest_session_id, "ses_s2");
        assert_eq!(threads[1].thread_id, "ses_other");
        assert_eq!(threads[1].session_count, 1);

        let work_threads = store.list_threads(Some("C:/work/"));
        assert_eq!(work_threads.len(), 1);
        assert_eq!(work_threads[0].thread_id, "thr_alpha");
        #[cfg(windows)]
        {
            assert_eq!(store.list_threads(Some("c:\\work\\")).len(), 1);
        }

        // Depth-0 sessions inside "thr_alpha" MUST be ordered ascending (up-to-down).
        let thread_sessions = store.list_thread_sessions("thr_alpha");
        assert_eq!(
            thread_sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_s1", "ses_s2"]
        );

        let roots = store.list_root_threads(None);
        assert_eq!(
            roots.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_s2", "ses_other", "ses_s1"]
        );
        let work_roots = store.list_root_threads(Some("C:/work"));
        assert_eq!(work_roots.len(), 2);
        #[cfg(windows)]
        {
            assert_eq!(store.list_root_threads(Some("c:\\work")).len(), 2);
        }

        let kids = store.list_children("ses_s1");
        assert_eq!(kids.len(), 1);
        assert_eq!(kids[0].id, "ses_child");

        // list_thread_tree returns descendants ordered by depth asc, created_at asc.
        let tree = store.list_thread_tree("ses_s1");
        assert_eq!(
            tree.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_child", "ses_grand"]
        );

        assert_eq!(store.verify_lineage("ses_s1").unwrap(), 0);
        assert_eq!(store.verify_lineage("ses_child").unwrap(), 1);
        assert_eq!(store.verify_lineage("ses_grand").unwrap(), 2);

        // Corrupt a cycle A -> B -> A and verify rejection.
        let mut cyc_a = Session::new(Path::new("C:/work"));
        cyc_a.id = "ses_ca".into();
        cyc_a.parent_id = Some("ses_cb".into());
        let mut cyc_b = Session::new(Path::new("C:/work"));
        cyc_b.id = "ses_cb".into();
        cyc_b.parent_id = Some("ses_ca".into());
        store.save(&cyc_a).unwrap();
        store.save(&cyc_b).unwrap();
        let err = store.verify_lineage("ses_ca").unwrap_err();
        assert!(err.contains("Cycle detected"), "{err}");

        // delete_thread removes all Depth-0 sessions in "thr_alpha" plus descendants only.
        let deleted = store.delete_thread("thr_alpha").unwrap();
        assert_eq!(deleted, 4);
        assert!(store.load("ses_s1").is_err());
        assert!(store.load("ses_s2").is_err());
        assert!(store.load("ses_child").is_err());
        assert!(store.load("ses_grand").is_err());
        assert!(store.load("ses_other").is_ok());

        // delete_tree removes single node subtree.
        assert_eq!(store.delete_tree("ses_other").unwrap(), 1);
        assert!(store.load("ses_other").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn index_rebuild_skips_session_whose_id_does_not_match_file_stem() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-stem-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let mut good = Session::new(Path::new("C:/work"));
        good.id = "ses_good".into();
        store.save(&good).unwrap();
        let mut forged = Session::new(Path::new("C:/work"));
        forged.id = "../../escaped".into();
        std::fs::write(
            dir.join("ses_forged.json"),
            serde_json::to_string(&forged).unwrap(),
        )
        .unwrap();
        std::fs::remove_file(dir.join("_index.json")).unwrap();
        let roots = store.list_root_threads(None);
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].id, "ses_good");
        let index = store.read_index_raw().unwrap();
        assert!(!index.contains_key("../../escaped"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_traversal_ids_and_mismatched_session_id() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-traversal-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let outside = dir.join("outside.json");
        std::fs::write(&outside, "{}").unwrap();
        let store = SessionStore::new(dir.join("sessions"));
        for bad in ["../outside", "..", "a/b", "a\\b", "_index", "", "bad\u{0007}id"] {
            assert!(store.path_for(bad).is_err(), "accepted traversal session id {bad:?}");
            assert!(store.load(bad).is_err());
        }
        let mut forged = Session::new(Path::new("C:/work"));
        forged.id = "ses_actual".into();
        store.save(&forged).unwrap();
        let mismatched = std::fs::read_to_string(store.path_for("ses_actual").unwrap()).unwrap();
        std::fs::write(store.path_for("ses_alias").unwrap(), &mismatched).unwrap();
        let err = store.load("ses_alias").unwrap_err();
        assert!(err.contains("mismatch"), "expected id mismatch error, got {err}");
        assert!(outside.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_json_file_does_not_force_index_rebuild_every_list() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-corrupt-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let mut good = Session::new(Path::new("C:/work"));
        good.id = "ses_good".into();
        store.save(&good).unwrap();
        std::fs::write(dir.join("bad.json"), "{ not valid json").unwrap();
        assert_eq!(store.list().len(), 1);
        let index_path = dir.join("_index.json");
        let first_mtime = std::fs::metadata(&index_path).unwrap().modified().unwrap();
        let first_len = std::fs::metadata(&index_path).unwrap().len();
        std::thread::sleep(std::time::Duration::from_millis(40));
        for _ in 0..3 {
            assert_eq!(store.list().len(), 1);
        }
        let later_mtime = std::fs::metadata(&index_path).unwrap().modified().unwrap();
        assert_eq!(later_mtime, first_mtime, "corrupt json forced an index rewrite on every list");
        assert_eq!(std::fs::metadata(&index_path).unwrap().len(), first_len);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_on_empty_sessions_dir_does_not_write_index() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-empty-test-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = SessionStore::new(&dir);
        assert!(store.list().is_empty());
        assert!(!dir.join("_index.json").exists(), "read-only list created a session index");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_index_without_thread_fields_auto_rebuilds() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-legacy-idx-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let mut root = Session::new(Path::new("C:/work"));
        root.id = "ses_r".into();
        store.save(&root).unwrap();

        // Overwrite _index.json with a legacy v0 entry lacking thread fields.
        let legacy = serde_json::json!({
            "ses_r": {
                "id": "ses_r",
                "title": "old",
                "cwd": "C:/work",
                "updated_at": 1,
                "messages": 0
            }
        });
        std::fs::write(dir.join("_index.json"), serde_json::to_string(&legacy).unwrap()).unwrap();
        let roots = store.list_root_threads(Some("C:/work"));
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].active_agent, "sisyphus");
        assert_eq!(roots[0].index_version, INDEX_SCHEMA_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn threads_aggregate_linked_projects_harnesses_and_bubble_child_activity() {
        let dir = std::env::temp_dir().join(format!(
            "omo-sessions-schema-v4-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);

        // Trim thread_id in new_in_thread.
        let mut s_moore = Session::new_in_thread("C:/repo-a", "  thr_multi  ");
        s_moore.id = "ses_moore".into();
        s_moore.title = "Cross-repo feature".into();
        s_moore.harness = HarnessKind::Moore;
        s_moore.project_path = Some("C:/repo-a".into());
        s_moore.created_at = 10;
        s_moore.updated_at = 10;
        assert_eq!(s_moore.thread_id.as_deref(), Some("thr_multi"));
        assert!(s_moore.is_orchestrator());

        let mut s_google = Session::new_in_thread("C:/repo-b", "thr_multi");
        s_google.id = "ses_google".into();
        s_google.harness = HarnessKind::Google;
        s_google.project_path = Some("C:/repo-b".into());
        s_google.created_at = 20;
        s_google.updated_at = 20;

        let mut s_anthropic = Session::new_in_thread("C:/repo-a", "thr_multi");
        s_anthropic.id = "ses_anthropic".into();
        s_anthropic.harness = HarnessKind::Anthropic;
        s_anthropic.created_at = 25;
        s_anthropic.updated_at = 25;

        let mut s_codex = Session::new_in_thread("C:/repo-c", "thr_other");
        s_codex.id = "ses_codex".into();
        s_codex.harness = HarnessKind::Codex;
        s_codex.created_at = 30;
        s_codex.updated_at = 60;

        let mut s_opencode = Session::new_in_thread("C:/repo-c", "thr_other");
        s_opencode.id = "ses_opencode".into();
        s_opencode.harness = HarnessKind::OpenCode;
        s_opencode.created_at = 35;
        s_opencode.updated_at = 65;

        // Nested child reply at t=999 bubbles `thr_multi` ABOVE `thr_other` (t=65).
        let mut nested = Session::new_child(&s_moore, Path::new("C:/repo-a"), "explore", "deep");
        nested.id = "ses_nested".into();
        nested.created_at = 999;
        nested.updated_at = 999;
        assert!(!nested.is_orchestrator());
        assert_eq!(nested.harness, HarnessKind::Moore);
        assert_eq!(nested.project_path.as_deref(), Some("C:/repo-a"));

        for s in [&s_moore, &s_google, &s_anthropic, &s_codex, &s_opencode, &nested] {
            store.save(s).unwrap();
        }

        // Verify HarnessKind string conversions and serde round-trips across all 5 variants
        // (including `"open-code"` alias for OpenCode).
        assert_eq!(HarnessKind::from_str_lossy("gemini"), HarnessKind::Google);
        assert_eq!(HarnessKind::from_str_lossy("claude"), HarnessKind::Anthropic);
        assert_eq!(HarnessKind::from_str_lossy("openai"), HarnessKind::Codex);
        assert_eq!(HarnessKind::from_str_lossy("opencode"), HarnessKind::OpenCode);
        assert_eq!(HarnessKind::from_str_lossy("unknown"), HarnessKind::Moore);
        assert_eq!(HarnessKind::OpenCode.as_str(), "opencode");
        for (variant, expected_json) in [
            (HarnessKind::Moore, "\"moore\""),
            (HarnessKind::Google, "\"google\""),
            (HarnessKind::Anthropic, "\"anthropic\""),
            (HarnessKind::Codex, "\"codex\""),
            (HarnessKind::OpenCode, "\"opencode\""),
        ] {
            let encoded = serde_json::to_string(&variant).unwrap();
            assert_eq!(encoded, expected_json);
            let decoded: HarnessKind = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, variant);
        }
        let alias_decoded: HarnessKind = serde_json::from_str("\"open-code\"").unwrap();
        assert_eq!(alias_decoded, HarnessKind::OpenCode);

        // Verify effective_thread_id trims whitespace on Session and SessionNodeSummary.
        let mut ws_sess = Session::new(Path::new("C:/repo-ws"));
        ws_sess.thread_id = Some("  thr_trim  ".into());
        assert_eq!(ws_sess.effective_thread_id(), "thr_trim");
        let ws_node = SessionStore::node_summary_of(&ws_sess);
        assert_eq!(ws_node.effective_thread_id(), "thr_trim");

        let threads = store.list_threads(None);
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0].thread_id, "thr_multi");
        assert_eq!(threads[0].updated_at, 999, "child activity must bubble thread updated_at");
        assert_eq!(threads[0].linked_projects, vec!["C:/repo-a", "C:/repo-b"]);
        assert_eq!(threads[0].session_count, 3);
        assert_eq!(threads[1].thread_id, "thr_other");

        // Multi-project filter matches `thr_multi` under `C:/repo-b`.
        let repo_b = store.list_threads(Some("C:/repo-b"));
        assert_eq!(repo_b.len(), 1);
        assert_eq!(repo_b[0].thread_id, "thr_multi");
        #[cfg(windows)]
        {
            assert_eq!(store.list_threads(Some("c:\\repo-b")).len(), 1);
        }

        // Node summary is_orchestrator matches Session::is_orchestrator.
        let kids = store.list_children("ses_moore");
        assert_eq!(kids.len(), 1);
        assert!(!kids[0].is_orchestrator());
        let roots = store.list_root_threads(Some("C:/repo-a"));
        assert!(roots.iter().all(SessionNodeSummary::is_orchestrator));

        // delete_thread also removes orphaned descendants whose parent_id no longer exists.
        let mut orphan = Session::new(Path::new("C:/repo-a"));
        orphan.id = "ses_orphan_child".into();
        orphan.thread_id = Some("thr_orphan".into());
        orphan.parent_id = Some("ses_gone_parent".into());
        orphan.depth = 1;
        store.save(&orphan).unwrap();
        assert_eq!(store.delete_thread("thr_orphan").unwrap(), 1);
        assert!(store.load("ses_orphan_child").is_err());

        // Empty active_agent with current INDEX_SCHEMA_VERSION must remain valid without rescan loop.
        let mut empty_agent = Session::new(Path::new("C:/repo-d"));
        empty_agent.id = "ses_empty_agent".into();
        empty_agent.active_agent = String::new();
        store.save(&empty_agent).unwrap();
        let listed = store.list_root_threads(Some("C:/repo-d"));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].active_agent, "");
        assert_eq!(listed[0].index_version, INDEX_SCHEMA_VERSION);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
