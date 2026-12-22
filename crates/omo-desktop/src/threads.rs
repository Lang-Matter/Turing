//! Slack-style nested thread model, harness-agnostic Depth-0 Session Orchestrators,
//! sticky targeted Reply routing, `Session.meta` codec, subagent tree builder, live
//! nested preview parser, and cross-thread search.

use crate::tabs::ThreadMeta;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const META_THREAD_ID: &str = "omo.desktop.thread_id";
pub const META_THREAD_TITLE: &str = "omo.desktop.thread_title";
pub const META_ROOT_ORDER: &str = "omo.desktop.root_order";
pub const META_HARNESS: &str = "omo.desktop.harness";
pub const META_SCHEMA_V: &str = "omo.desktop.thread_meta_v";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessKind {
    Google,
    Anthropic,
    Codex,
    OpenCode,
    Moore,
}

impl HarnessKind {
    pub const ALL: [HarnessKind; 5] = [
        HarnessKind::Google,
        HarnessKind::Anthropic,
        HarnessKind::Codex,
        HarnessKind::OpenCode,
        HarnessKind::Moore,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            HarnessKind::Google => "google",
            HarnessKind::Anthropic => "anthropic",
            HarnessKind::Codex => "codex",
            HarnessKind::OpenCode => "opencode",
            HarnessKind::Moore => "moore",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            HarnessKind::Google => "harness-google",
            HarnessKind::Anthropic => "harness-anthropic",
            HarnessKind::Codex => "harness-codex",
            HarnessKind::OpenCode => "harness-opencode",
            HarnessKind::Moore => "harness-moore",
        }
    }

    /// Single-letter badge rendered on Depth-0 Session Orchestrator headers on the
    /// companion branch `dev-feat-harness-badge-letters` (`G/A/C/O/M`).
    pub fn badge_letter(self) -> &'static str {
        match self {
            HarnessKind::Google => "G",
            HarnessKind::Anthropic => "A",
            HarnessKind::Codex => "C",
            HarnessKind::OpenCode => "O",
            HarnessKind::Moore => "M",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HarnessKind::Google => "Google",
            HarnessKind::Anthropic => "Anthropic",
            HarnessKind::Codex => "Codex",
            HarnessKind::OpenCode => "OpenCode",
            HarnessKind::Moore => "Moore",
        }
    }

    pub fn display_name(self) -> &'static str {
        self.label()
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "google" | "gemini" => HarnessKind::Google,
            "anthropic" | "claude" => HarnessKind::Anthropic,
            "codex" | "openai" => HarnessKind::Codex,
            "opencode" => HarnessKind::OpenCode,
            "moore" | "automaton" => HarnessKind::Moore,
            _ => HarnessKind::Moore,
        }
    }

    pub fn from_meta(meta: &BTreeMap<String, String>) -> Self {
        if let Some(h) = meta.get(META_HARNESS) {
            return Self::from_str_lossy(h);
        }
        if let Some(p) = meta.get("provider").or_else(|| meta.get("connected_provider")) {
            let low = p.to_ascii_lowercase();
            if low.contains("google") || low.contains("gemini") {
                return HarnessKind::Google;
            }
            if low.contains("anthropic") || low.contains("claude") {
                return HarnessKind::Anthropic;
            }
            if low.contains("openai") || low.contains("codex") {
                return HarnessKind::Codex;
            }
            if low.contains("opencode") {
                return HarnessKind::OpenCode;
            }
        }
        HarnessKind::Moore
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionThreadMeta {
    pub thread_id: Option<String>,
    pub thread_title: Option<String>,
    pub root_order: u64,
    pub harness: HarnessKind,
}

pub fn load_session_thread_meta(meta: &BTreeMap<String, String>) -> SessionThreadMeta {
    SessionThreadMeta {
        thread_id: meta.get(META_THREAD_ID).filter(|s| !s.trim().is_empty()).cloned(),
        thread_title: meta.get(META_THREAD_TITLE).filter(|s| !s.trim().is_empty()).cloned(),
        root_order: meta
            .get(META_ROOT_ORDER)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0),
        harness: HarnessKind::from_meta(meta),
    }
}

pub fn save_session_thread_meta(
    meta: &mut BTreeMap<String, String>,
    thread_id: &str,
    thread_title: &str,
    root_order: u64,
    harness: HarnessKind,
) {
    meta.insert(META_THREAD_ID.to_string(), thread_id.to_string());
    meta.insert(META_THREAD_TITLE.to_string(), thread_title.to_string());
    meta.insert(META_ROOT_ORDER.to_string(), root_order.to_string());
    meta.insert(META_HARNESS.to_string(), harness.as_str().to_string());
    meta.insert(META_SCHEMA_V.to_string(), "1".to_string());
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyTarget {
    pub thread_id: String,
    pub session_id: String,
    pub subagent_id: Option<String>,
    pub depth: usize,
    pub role_label: String,
    pub chain_path: Vec<String>,
}

impl ReplyTarget {
    pub fn display_label(&self) -> String {
        if self.chain_path.is_empty() {
            return self.role_label.clone();
        }
        self.chain_path.join(" › ")
    }

    pub fn short_cue(&self) -> String {
        let label = self.chain_path.last().map(String::as_str).unwrap_or(self.role_label.as_str());
        if self.depth >= 2 {
            format!("↳ via {}", self.chain_path.first().map(String::as_str).unwrap_or(label))
        } else {
            format!("↳ {label}")
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptimisticReply {
    pub id: String,
    pub session_id: String,
    pub subagent_id: Option<String>,
    pub role_label: String,
    pub prompt: String,
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerRoute {
    Noop,
    RunSlash {
        session_id: String,
        cmd: String,
    },
    RunInCurrentBlank {
        session_id: String,
        prompt: String,
    },
    SpawnNewDepth0Session {
        thread_id: String,
        prompt: String,
    },
    ReplyToSession {
        session_id: String,
        prompt: String,
        queue: bool,
    },
    ReplyToSubagent {
        root_session_id: String,
        child_session_id: String,
        agent: String,
        prompt: String,
        queue: bool,
    },
    ReplyViaRootHandoff {
        root_session_id: String,
        chain_path: Vec<String>,
        prompt: String,
        queue: bool,
    },
}

/// Global slash commands always target the active session per the Issue #18 truth table
/// (`/new`, `/resume`, `/connect`, `/help`). Scoped commands target `target_or_active`.
pub fn is_global_slash_command(cmd: &str) -> bool {
    let token = cmd.trim().split_whitespace().next().unwrap_or("");
    matches!(
        token,
        "/new"
            | "/resume"
            | "/continue"
            | "/connect"
            | "/login"
            | "/auth"
            | "/help"
            | "/inbox"
            | "/mailbox"
            | "/outbox"
            | "/mail"
            | "/send-mail"
    )
}

/// Resolve which session a slash command should execute against: global commands stay on
/// the active session, scoped commands honor the sticky `ReplyTarget` session when set.
pub fn slash_target_session(
    active_session_id: &str,
    reply_target: Option<&ReplyTarget>,
    cmd: &str,
) -> String {
    if is_global_slash_command(cmd) {
        active_session_id.to_string()
    } else {
        reply_target
            .map(|r| r.session_id.clone())
            .unwrap_or_else(|| active_session_id.to_string())
    }
}

/// Typed follow-up queued behind a running Depth-0 session turn.
/// Queued subagent replies stay typed so they are dispatched as `SubagentFollowUp`
/// instead of degrading into a literal `/subagent ...` model prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueuedFollowUp {
    Prompt(String),
    SubagentFollowUp {
        child_session_id: String,
        agent: String,
        prompt: String,
    },
}

impl QueuedFollowUp {
    pub fn display_label(&self) -> String {
        match self {
            QueuedFollowUp::Prompt(prompt) => prompt.clone(),
            QueuedFollowUp::SubagentFollowUp { agent, prompt, .. } => {
                format!("→ {agent}: {prompt}")
            }
        }
    }
}

/// Convert a queueing composer route into the typed follow-up stored on `RunState`.
pub fn queued_follow_up_for_route(route: &ComposerRoute) -> Option<QueuedFollowUp> {
    match route {
        ComposerRoute::ReplyToSession { prompt, queue: true, .. } => {
            Some(QueuedFollowUp::Prompt(prompt.clone()))
        }
        ComposerRoute::ReplyToSubagent {
            child_session_id,
            agent,
            prompt,
            queue: true,
            ..
        } => Some(QueuedFollowUp::SubagentFollowUp {
            child_session_id: child_session_id.clone(),
            agent: agent.clone(),
            prompt: prompt.clone(),
        }),
        ComposerRoute::ReplyViaRootHandoff {
            chain_path,
            prompt,
            queue: true,
            ..
        } => Some(QueuedFollowUp::Prompt(format_handoff_prompt(chain_path, prompt))),
        _ => None,
    }
}

/// Deterministic composer routing function implementing all Issue #18 directives:
/// - Empty input -> `Noop`.
/// - Slash commands -> ALWAYS target active/targeted session (never spawn blank).
///   Global commands (`/new`, `/resume`, `/connect`, `/help`) target the active session;
///   scoped commands target `target_or_active`.
/// - `reply_target == None` + single blank idle Depth-0 Session -> `RunInCurrentBlank`.
/// - `reply_target == None` + non-empty/running Thread -> `SpawnNewDepth0Session` (parallel!).
/// - `reply_target == Some(depth == 0)` -> `ReplyToSession`.
/// - `reply_target == Some(depth == 1)` (non-primary with child session id) -> `ReplyToSubagent`.
/// - `reply_target == Some(depth >= 2)` or Primary role -> `ReplyViaRootHandoff`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_composer_route(
    input: &str,
    active_thread_id: &str,
    active_session_id: &str,
    single_blank_idle: bool,
    reply_target: Option<&ReplyTarget>,
    target_running: bool,
    target_child_session_id: Option<&str>,
    target_is_primary: bool,
) -> ComposerRoute {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return ComposerRoute::Noop;
    }
    if trimmed.starts_with('/') {
        let target_sid = slash_target_session(active_session_id, reply_target, trimmed);
        return ComposerRoute::RunSlash {
            session_id: target_sid,
            cmd: trimmed.to_string(),
        };
    }

    match reply_target {
        None => {
            if single_blank_idle {
                ComposerRoute::RunInCurrentBlank {
                    session_id: active_session_id.to_string(),
                    prompt: trimmed.to_string(),
                }
            } else {
                ComposerRoute::SpawnNewDepth0Session {
                    thread_id: active_thread_id.to_string(),
                    prompt: trimmed.to_string(),
                }
            }
        }
        Some(rt) => {
            if rt.subagent_id.is_none() || rt.depth == 0 {
                ComposerRoute::ReplyToSession {
                    session_id: rt.session_id.clone(),
                    prompt: trimmed.to_string(),
                    queue: target_running,
                }
            } else if rt.depth == 1 && !target_is_primary {
                if let Some(child_sid) = target_child_session_id.filter(|s| !s.trim().is_empty()) {
                    ComposerRoute::ReplyToSubagent {
                        root_session_id: rt.session_id.clone(),
                        child_session_id: child_sid.to_string(),
                        agent: rt.role_label.clone(),
                        prompt: trimmed.to_string(),
                        queue: target_running,
                    }
                } else {
                    ComposerRoute::ReplyViaRootHandoff {
                        root_session_id: rt.session_id.clone(),
                        chain_path: rt.chain_path.clone(),
                        prompt: trimmed.to_string(),
                        queue: target_running,
                    }
                }
            } else {
                ComposerRoute::ReplyViaRootHandoff {
                    root_session_id: rt.session_id.clone(),
                    chain_path: rt.chain_path.clone(),
                    prompt: trimmed.to_string(),
                    queue: target_running,
                }
            }
        }
    }
}

/// Format a root-handoff prompt concisely when replying to Depth >= 2 or Primary nodes.
pub fn format_handoff_prompt(chain_path: &[String], prompt: &str) -> String {
    if chain_path.is_empty() {
        return prompt.to_string();
    }
    format!(
        "[Follow-up targeting {}]\n\n{}",
        chain_path.join(" → "),
        prompt
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentInput {
    pub id: String,
    pub session_id: String,
    pub parent_id: String,
    pub agent: String,
    pub kind: String,
    pub status: String,
    pub steps: usize,
    pub duration_ms: u64,
    pub read_only: bool,
    pub depth: usize,
    pub prompt: String,
    pub result: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentNode {
    pub id: String,
    pub session_id: String,
    pub parent_id: String,
    pub agent: String,
    pub kind: String,
    pub status: String,
    pub steps: usize,
    pub duration_ms: u64,
    pub read_only: bool,
    pub depth: usize,
    pub prompt: String,
    pub result: String,
    pub children: Vec<SubagentNode>,
}

/// Build a cycle-safe, orphan-tolerant subagent tree ordered by original insertion order.
/// Matches `r.parent_id` against both `r.id` and `r.session_id` so Depth 1 -> Depth 2+
/// grandchild runs (whose `parent_id` is the parent's child `session_id`) nest properly.
pub fn build_subagent_tree(runs: &[SubagentInput]) -> Vec<SubagentNode> {
    let ids: HashSet<&str> = runs.iter().map(|r| r.id.as_str()).collect();
    let mut session_to_id: HashMap<&str, &str> = HashMap::new();
    for r in runs {
        if !r.session_id.is_empty() {
            session_to_id
                .entry(r.session_id.as_str())
                .or_insert(r.id.as_str());
        }
    }
    let mut children_map: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut roots: Vec<usize> = Vec::new();

    for (idx, r) in runs.iter().enumerate() {
        let resolved_parent = if r.parent_id.is_empty() {
            None
        } else if ids.contains(r.parent_id.as_str()) {
            Some(r.parent_id.as_str())
        } else {
            session_to_id.get(r.parent_id.as_str()).copied()
        };
        match resolved_parent {
            Some(pid) if pid != r.id.as_str() => {
                children_map.entry(pid).or_default().push(idx);
            }
            _ => {
                roots.push(idx);
            }
        }
    }

    let mut visited = HashSet::new();
    let mut out = Vec::new();
    for root_idx in roots {
        if let Some(node) = build_node(runs, root_idx, &children_map, &mut visited, 1) {
            out.push(node);
        }
    }
    // Recover any remaining nodes trapped in a pure cycle as fallback roots.
    for idx in 0..runs.len() {
        if !visited.contains(&idx) {
            if let Some(node) = build_node(runs, idx, &children_map, &mut visited, 1) {
                out.push(node);
            }
        }
    }
    out
}

/// Flatten a subagent tree into `(node, chain_path)` entries in pre-order traversal,
/// carrying the real ancestor chain from `root_label` down to each node's agent role.
pub fn flatten_subagent_tree_with_chains<'a>(
    nodes: &'a [SubagentNode],
    root_label: &str,
) -> Vec<(&'a SubagentNode, Vec<String>)> {
    fn walk<'a>(
        nodes: &'a [SubagentNode],
        ancestors: &[String],
        out: &mut Vec<(&'a SubagentNode, Vec<String>)>,
    ) {
        for node in nodes {
            let mut chain = ancestors.to_vec();
            chain.push(node.agent.clone());
            out.push((node, chain.clone()));
            walk(&node.children, &chain, out);
        }
    }
    let mut out = Vec::new();
    let root_chain = if root_label.is_empty() {
        Vec::new()
    } else {
        vec![root_label.to_string()]
    };
    walk(nodes, &root_chain, &mut out);
    out
}

fn build_node(
    runs: &[SubagentInput],
    idx: usize,
    children_map: &HashMap<&str, Vec<usize>>,
    visited: &mut HashSet<usize>,
    depth_fallback: usize,
) -> Option<SubagentNode> {
    if !visited.insert(idx) {
        return None;
    }
    let r = &runs[idx];
    let node_depth = if r.depth > 0 { r.depth } else { depth_fallback };
    let mut kids = Vec::new();
    if let Some(child_indices) = children_map.get(r.id.as_str()) {
        for &ci in child_indices {
            if let Some(cnode) = build_node(runs, ci, children_map, visited, node_depth + 1) {
                kids.push(cnode);
            }
        }
    }
    Some(SubagentNode {
        id: r.id.clone(),
        session_id: r.session_id.clone(),
        parent_id: r.parent_id.clone(),
        agent: r.agent.clone(),
        kind: r.kind.clone(),
        status: r.status.clone(),
        steps: r.steps,
        duration_ms: r.duration_ms,
        read_only: r.read_only,
        depth: node_depth,
        prompt: r.prompt.clone(),
        result: r.result.clone(),
        children: kids,
    })
}

/// Parse nested streaming preview lines emitted by `omo-agent/src/app_tools.rs:479-485`:
/// `"[<agent>/<id>] <status> (<steps>): <preview>"`.
pub fn parse_nested_subagent_preview(
    parent_id: &str,
    text: &str,
) -> Option<SubagentInput> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('[')?;
    let close_bracket = rest.find(']')?;
    let header = &rest[..close_bracket];
    let slash = header.find('/')?;
    let agent = header[..slash].trim();
    let id = header[slash + 1..].trim();
    if agent.is_empty() || id.is_empty() {
        return None;
    }
    let after_bracket = rest[close_bracket + 1..].trim_start();
    let open_paren = after_bracket.find('(')?;
    let status = after_bracket[..open_paren].trim();
    if status.is_empty() {
        return None;
    }
    let after_paren = &after_bracket[open_paren + 1..];
    let close_paren = after_paren.find(')')?;
    let steps = after_paren[..close_paren].trim().parse::<usize>().ok()?;
    let tail = after_paren[close_paren + 1..].trim_start();
    let preview = tail.strip_prefix(':').unwrap_or(tail).trim();
    Some(SubagentInput {
        id: id.to_string(),
        session_id: String::new(),
        parent_id: parent_id.to_string(),
        agent: agent.to_string(),
        kind: "live".to_string(),
        status: status.to_string(),
        steps,
        duration_ms: 0,
        read_only: false,
        depth: 2,
        prompt: preview.to_string(),
        result: preview.to_string(),
    })
}

/// Compute Slack-rail horizontal indentation px capped at Depth 4 (`64px`) on desktop
/// and Depth 2 (`28px`) on mobile (`< 460px`).
pub fn effective_indent_px(depth: usize, viewport_w: f32) -> f32 {
    if depth == 0 {
        return 0.0;
    }
    if viewport_w < 460.0 {
        (depth.min(2) as f32) * 14.0
    } else {
        (depth.min(4) as f32) * 16.0
    }
}

pub fn max_visual_depth(viewport_w: f32) -> usize {
    if viewport_w < 460.0 { 2 } else { 4 }
}

/// Off-render-loop cache of parsed `SubagentNode` trees keyed by `(session_id, updated_at)`.
#[derive(Default)]
pub struct ThreadTreeCache {
    entries: HashMap<String, (u64, Vec<SubagentNode>)>,
}

impl ThreadTreeCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_if_fresh(&self, session_id: &str, updated_at: u64) -> Option<&[SubagentNode]> {
        let (ts, nodes) = self.entries.get(session_id)?;
        if *ts == updated_at {
            Some(nodes.as_slice())
        } else {
            None
        }
    }

    pub fn insert(&mut self, session_id: String, updated_at: u64, nodes: Vec<SubagentNode>) {
        self.entries.insert(session_id, (updated_at, nodes));
    }

    pub fn invalidate(&mut self, session_id: &str) {
        self.entries.remove(session_id);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSessionItem {
    pub id: String,
    pub thread_id: String,
    pub thread_title: String,
    pub title: String,
    pub harness: HarnessKind,
    pub running: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSubagentItem {
    pub id: String,
    pub session_id: String,
    pub thread_id: String,
    pub thread_title: String,
    pub agent: String,
    pub status: String,
    pub depth: usize,
    pub chain_path: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchHit {
    Thread {
        thread_id: String,
        title: String,
        subtitle: String,
        open: bool,
    },
    Session {
        thread_id: String,
        session_id: String,
        title: String,
        in_thread: String,
        harness: HarnessKind,
        running: bool,
    },
    Subagent {
        thread_id: String,
        session_id: String,
        subagent_id: String,
        agent: String,
        in_thread: String,
        status: String,
        depth: usize,
        chain_path: Vec<String>,
    },
}

pub fn search_workspace(
    query: &str,
    threads: &[ThreadMeta],
    sessions: &[SearchSessionItem],
    subagents: &[SearchSubagentItem],
) -> Vec<SearchHit> {
    let q = query.trim().to_ascii_lowercase();
    let mut hits = Vec::new();

    for t in threads {
        let proj_str = t.linked_projects.join(" · ");
        if q.is_empty()
            || t.title.to_ascii_lowercase().contains(&q)
            || t.id.to_ascii_lowercase().contains(&q)
            || proj_str.to_ascii_lowercase().contains(&q)
        {
            hits.push(SearchHit::Thread {
                thread_id: t.id.clone(),
                title: t.title.clone(),
                subtitle: if proj_str.is_empty() {
                    if t.open { "Open thread".into() } else { "Closed thread (reopen)".into() }
                } else {
                    proj_str
                },
                open: t.open,
            });
        }
    }

    for s in sessions {
        if q.is_empty()
            || s.title.to_ascii_lowercase().contains(&q)
            || s.id.to_ascii_lowercase().contains(&q)
            || s.harness.label().to_ascii_lowercase().contains(&q)
            || s.thread_title.to_ascii_lowercase().contains(&q)
        {
            hits.push(SearchHit::Session {
                thread_id: s.thread_id.clone(),
                session_id: s.id.clone(),
                title: s.title.clone(),
                in_thread: s.thread_title.clone(),
                harness: s.harness,
                running: s.running,
            });
        }
    }

    if !q.is_empty() {
        for sa in subagents {
            if sa.agent.to_ascii_lowercase().contains(&q)
                || sa.id.to_ascii_lowercase().contains(&q)
                || sa.status.to_ascii_lowercase().contains(&q)
            {
                let chain_path = if sa.chain_path.is_empty() {
                    vec![sa.agent.clone()]
                } else {
                    sa.chain_path.clone()
                };
                hits.push(SearchHit::Subagent {
                    thread_id: sa.thread_id.clone(),
                    session_id: sa.session_id.clone(),
                    subagent_id: sa.id.clone(),
                    agent: sa.agent.clone(),
                    in_thread: sa.thread_title.clone(),
                    status: sa.status.clone(),
                    depth: sa.depth.max(1),
                    chain_path,
                });
            }
        }
    }

    hits
}
