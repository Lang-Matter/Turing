//! Pure UI state primitives: per-session subagent registry, error/retry lifecycle,
//! stable tool-expansion keys, live streaming segments, and unified `Esc` resolver.

use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSubagent {
    pub id: String,
    pub agent: String,
    pub status: String,
    pub steps: usize,
    pub preview: String,
}

/// Session-scoped registry of in-flight subagents so parallel sessions never
/// leak rows into each other and finishing one session never wipes another's `pending_*` entries.
#[derive(Clone, Debug, Default)]
pub struct LiveSubagentRegistry {
    by_session: HashMap<String, HashMap<String, LiveSubagent>>,
    next_pending_seq: u64,
}

impl LiveSubagentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_pending(&mut self, session_id: &str, agent: String, preview: String) -> String {
        self.next_pending_seq = self.next_pending_seq.wrapping_add(1);
        let id = format!("pending_{}", self.next_pending_seq);
        self.upsert(
            session_id,
            LiveSubagent {
                id: id.clone(),
                agent,
                status: "running".to_string(),
                steps: 0,
                preview,
            },
        );
        id
    }

    pub fn upsert(&mut self, session_id: &str, entry: LiveSubagent) {
        self.by_session
            .entry(session_id.to_string())
            .or_default()
            .insert(entry.id.clone(), entry);
    }

    pub fn session_map(&self, session_id: &str) -> Option<&HashMap<String, LiveSubagent>> {
        self.by_session.get(session_id)
    }

    pub fn get(&self, session_id: &str, run_id: &str) -> Option<&LiveSubagent> {
        self.by_session.get(session_id).and_then(|m| m.get(run_id))
    }

    pub fn has_running(&self, session_id: &str) -> bool {
        self.by_session
            .get(session_id)
            .map(|m| m.values().any(|r| r.status == "running"))
            .unwrap_or(false)
    }

    /// Prune finished IDs and `pending_*` placeholders strictly for `session_id`,
    /// leaving every other session's live subagents untouched.
    pub fn prune_session(&mut self, session_id: &str, finished_ids: &[String]) {
        if let Some(map) = self.by_session.get_mut(session_id) {
            let finished: HashSet<&str> = finished_ids.iter().map(String::as_str).collect();
            map.retain(|k, _| !finished.contains(k.as_str()) && !k.starts_with("pending_"));
            if map.is_empty() {
                self.by_session.remove(session_id);
            }
        }
    }

    pub fn clear_session(&mut self, session_id: &str) {
        self.by_session.remove(session_id);
    }

    pub fn total_count(&self) -> usize {
        self.by_session.values().map(HashMap::len).sum()
    }
}

/// Error banner & retry prompt lifecycle.
/// Invariant: calling `dismiss()` clears BOTH `error` and `failed_prompt`, so the
/// composer never displays a sticky red `Retry` button after dismissal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ErrorBannerState {
    pub error: Option<String>,
    pub failed_prompt: Option<String>,
}

impl ErrorBannerState {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn clear_on_start(&mut self) {
        self.error = None;
        self.failed_prompt = None;
    }

    pub fn record_success_or_stop(&mut self) {
        self.error = None;
        self.failed_prompt = None;
    }

    pub fn record_failure(&mut self, error: String, prompt: Option<String>) {
        self.error = Some(error);
        self.failed_prompt = prompt;
    }

    pub fn dismiss(&mut self) {
        self.error = None;
        self.failed_prompt = None;
    }

    pub fn take_retry_prompt(&mut self) -> Option<String> {
        self.error = None;
        self.failed_prompt.take()
    }

    pub fn show_banner(&self) -> bool {
        self.error.is_some()
    }

    /// Retry is only offered when an active failure has a known prompt.
    pub fn can_retry(&self) -> bool {
        self.error.is_some() && self.failed_prompt.is_some()
    }

    pub fn to_tuple(&self) -> (Option<String>, Option<String>) {
        (self.error.clone(), self.failed_prompt.clone())
    }

    pub fn from_tuple(pair: (Option<String>, Option<String>)) -> Self {
        match pair {
            (Some(err), prompt) => Self {
                error: Some(err),
                failed_prompt: prompt,
            },
            (None, _) => Self::none(),
        }
    }
}

/// Stable identifier for tool result expansion state that survives `/compact`,
/// `/undo`, and `/clear` message index shifts.
pub fn tool_node_key(
    session_id: &str,
    tool_call_id: Option<&str>,
    at: u64,
    name: &str,
    occurrence: usize,
) -> String {
    if let Some(id) = tool_call_id.filter(|s| !s.is_empty()) {
        format!("{session_id}:tc:{id}")
    } else {
        format!("{session_id}:at:{at}:{name}:{occurrence}")
    }
}

/// Ordered live streaming segments so tool calls never erase prior streamed prose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveSegment {
    Thinking(String),
    Text(String),
    Tool { name: String, output: String },
}

pub fn append_live_text(segments: &mut Vec<LiveSegment>, delta: &str) {
    if delta.is_empty() {
        return;
    }
    if let Some(LiveSegment::Text(buf)) = segments.last_mut() {
        buf.push_str(delta);
    } else {
        segments.push(LiveSegment::Text(delta.to_string()));
    }
}

pub fn set_live_assistant_text(segments: &mut Vec<LiveSegment>, text: String) {
    if text.is_empty() {
        return;
    }
    if let Some(LiveSegment::Text(buf)) = segments.last_mut() {
        *buf = text;
    } else {
        segments.push(LiveSegment::Text(text));
    }
}

pub fn push_live_tool_call(segments: &mut Vec<LiveSegment>, name: String) {
    segments.push(LiveSegment::Tool {
        name,
        output: String::new(),
    });
}

pub fn finish_live_tool_result(segments: &mut [LiveSegment], name: &str, output: String) {
    for seg in segments.iter_mut().rev() {
        if let LiveSegment::Tool { name: n, output: o } = seg {
            if n == name && o.is_empty() {
                *o = output;
                return;
            }
        }
    }
    if let Some(LiveSegment::Tool { output: o, .. }) = segments.iter_mut().rev().next() {
        *o = output;
    }
}

pub fn joined_live_text(segments: &[LiveSegment]) -> String {
    let mut out = String::new();
    for seg in segments {
        if let LiveSegment::Text(t) = seg {
            if !t.trim().is_empty() {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(t.trim());
            }
        }
    }
    out
}

/// Unified 8-level `Esc` precedence snapshot matching Issue #18's stated order.
///
/// Levels:
/// 1. `pending_confirm` (confirm dialog)
/// 2. `connect_modal` (provider connect modal)
/// 3. `help_or_diagram` (`show_help` / `show_diagram`)
/// 4. `menus` (app / session / agent / overflow / tab-context menus)
/// 5. `search_palette` (Ctrl+K search palette; also covers the narrow right-panel drawer)
/// 6. `slash_popup_open` (slash autocomplete popup)
/// 7. `running` (stop the active turn)
/// 8. `has_reply_target` (clear sticky reply target when idle)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EscSnapshot {
    pub pending_confirm: bool,
    pub connect_modal: bool,
    pub help_or_diagram: bool,
    pub menus: bool,
    pub search_palette: bool,
    pub slash_popup_open: bool,
    pub running: bool,
    pub has_reply_target: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscAction {
    None,
    CloseConfirm,
    CloseConnect,
    CloseHelpOrDiagram,
    CloseMenus,
    CloseSearch,
    DismissSlashPopup,
    StopRun,
    ClearReply,
}

/// Resolve the single highest-priority `Esc` action in the exact 8-level order
/// stated by Issue #18:
/// `confirm -> connect -> help/diagram -> menus -> search -> slash -> stop -> clear reply`.
///
/// `StopRun` is strictly before `ClearReply`: while a turn runs, `Esc` stops it instead of
/// dropping the sticky reply target.
pub fn resolve_esc(s: EscSnapshot) -> EscAction {
    if s.pending_confirm {
        EscAction::CloseConfirm
    } else if s.connect_modal {
        EscAction::CloseConnect
    } else if s.help_or_diagram {
        EscAction::CloseHelpOrDiagram
    } else if s.menus {
        EscAction::CloseMenus
    } else if s.search_palette {
        EscAction::CloseSearch
    } else if s.slash_popup_open {
        EscAction::DismissSlashPopup
    } else if s.running {
        EscAction::StopRun
    } else if s.has_reply_target {
        EscAction::ClearReply
    } else {
        EscAction::None
    }
}
