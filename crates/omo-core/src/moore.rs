use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MooreState {
    Idle,
    Thinking,
    CallingTool,
    AwaitingTool,
    Reviewing,
    Complete,
    Error,
    Frozen,
}

impl MooreState {
    pub fn all() -> [MooreState; 8] {
        [
            MooreState::Idle,
            MooreState::Thinking,
            MooreState::CallingTool,
            MooreState::AwaitingTool,
            MooreState::Reviewing,
            MooreState::Complete,
            MooreState::Error,
            MooreState::Frozen,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            MooreState::Idle => "idle",
            MooreState::Thinking => "thinking",
            MooreState::CallingTool => "calling_tool",
            MooreState::AwaitingTool => "awaiting_tool",
            MooreState::Reviewing => "reviewing",
            MooreState::Complete => "complete",
            MooreState::Error => "error",
            MooreState::Frozen => "frozen",
        }
    }

    pub fn parse(s: &str) -> Option<MooreState> {
        let want = s.trim().to_ascii_lowercase().replace('-', "_");
        MooreState::all().into_iter().find(|st| st.as_str() == want)
    }

    /// Moore output label emitted for every state (observability contract).
    pub fn output(&self) -> &'static str {
        match self {
            MooreState::Idle => "ready",
            MooreState::Thinking => "reasoning",
            MooreState::CallingTool => "tool_call",
            MooreState::AwaitingTool => "tool_result",
            MooreState::Reviewing => "review",
            MooreState::Complete => "done",
            MooreState::Error => "error",
            MooreState::Frozen => "held",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transition {
    pub seq: u64,
    pub at: u64,
    pub from: MooreState,
    pub to: MooreState,
    pub event: String,
    pub output: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub parent_seq: Option<u64>,
    #[serde(default)]
    pub subagent_run_id: Option<String>,
    #[serde(default)]
    pub diagnostic: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: u64,
    pub label: String,
    pub state: MooreState,
    #[serde(default)]
    pub frozen: bool,
    pub event_count: u64,
    pub history_len: usize,
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MooreMachine {
    pub id: String,
    pub state: MooreState,
    pub event_count: u64,
    pub transitions: Vec<Transition>,
    pub snapshots: Vec<Snapshot>,
    pub frozen: bool,
    pub reverse_log: Vec<String>,
    next_snapshot: u64,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub parent_seq: Option<u64>,
    #[serde(default)]
    pub subagent_run_id: Option<String>,
}

const MAX_TRANSITIONS: usize = 512;

/// Canonical transition edges shared by `mermaid()` and `dot()` so exports cannot drift.
const DIAGRAM_EDGES: &[(MooreState, MooreState, &str)] = &[
    (MooreState::Idle, MooreState::Thinking, "prompt"),
    (MooreState::Thinking, MooreState::CallingTool, "tool_request"),
    (MooreState::CallingTool, MooreState::AwaitingTool, "tool_result"),
    (MooreState::AwaitingTool, MooreState::Thinking, "model_request"),
    (MooreState::Thinking, MooreState::Idle, "turn_completed"),
    (MooreState::Thinking, MooreState::Reviewing, "review"),
    (MooreState::Reviewing, MooreState::Idle, "turn_completed"),
    (MooreState::Thinking, MooreState::Complete, "goal_complete"),
    (MooreState::Complete, MooreState::Thinking, "prompt"),
    (MooreState::Thinking, MooreState::Error, "error"),
    (MooreState::Error, MooreState::Thinking, "prompt"),
    (MooreState::Idle, MooreState::Frozen, "freeze"),
    (MooreState::Frozen, MooreState::Idle, "resume"),
];

fn canonical_event(event: &str) -> String {
    event.trim().to_ascii_lowercase().replace('-', "_")
}

impl MooreMachine {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            state: MooreState::Idle,
            event_count: 0,
            transitions: Vec::new(),
            snapshots: Vec::new(),
            frozen: false,
            reverse_log: Vec::new(),
            next_snapshot: 1,
            thread_id: None,
            parent_session_id: None,
            parent_seq: None,
            subagent_run_id: None,
        }
    }

    /// Attach causal lineage context stamped onto every following transition.
    pub fn set_lineage(
        &mut self,
        thread_id: Option<String>,
        parent_session_id: Option<String>,
        parent_seq: Option<u64>,
        subagent_run_id: Option<String>,
    ) {
        self.thread_id = thread_id;
        self.parent_session_id = parent_session_id;
        self.parent_seq = parent_seq;
        self.subagent_run_id = subagent_run_id;
    }

    /// Explicit Moore transition function `δ(current, event) -> next`.
    /// Legal transitions come from the state-by-state table below; anything else is an
    /// error diagnostic (callers record it as a no-op rather than teleporting states).
    pub fn target_for(&self, current: MooreState, event: &str) -> Result<MooreState, String> {
        let e = canonical_event(event);
        let next = match current {
            MooreState::Frozen => match e.as_str() {
                "freeze" => Some(MooreState::Frozen),
                "resume" | "unfreeze" => Some(MooreState::Idle),
                _ => None,
            },
            state => match e.as_str() {
                "freeze" => Some(MooreState::Frozen),
                "prompt" | "prompt_submitted" | "new_prompt" | "thinking" => {
                    Some(MooreState::Thinking)
                }
                "model_request" => match state {
                    MooreState::Thinking | MooreState::AwaitingTool => Some(MooreState::Thinking),
                    _ => None,
                },
                "tool_request" | "tool_requested" | "tool_call" => match state {
                    MooreState::Thinking | MooreState::AwaitingTool => Some(MooreState::CallingTool),
                    _ => None,
                },
                "tool_result" | "tool_completed" | "tool_complete" => match state {
                    // Complete is reached mid-tool when `update_goal` completes the goal.
                    MooreState::CallingTool | MooreState::Complete => Some(MooreState::AwaitingTool),
                    _ => None,
                },
                "review" | "review_started" | "review_done" | "compacted" => {
                    Some(MooreState::Reviewing)
                }
                "turn_completed" => match state {
                    MooreState::Thinking | MooreState::Reviewing => Some(MooreState::Idle),
                    _ => None,
                },
                "idle" | "rewind" | "replay" => Some(MooreState::Idle),
                "goal_complete" | "complete" => Some(MooreState::Complete),
                "error" | "error_occurred" => Some(MooreState::Error),
                _ => None,
            },
        };
        match next {
            Some(next) => Ok(next),
            None => Err(format!(
                "illegal Moore transition {} --{}--> (no entry in transition table); state unchanged",
                current.as_str(),
                e
            )),
        }
    }

    pub fn step(&mut self, event: &str) -> Transition {
        let from = self.state;
        let event_norm = event.trim().to_string();
        let canon = canonical_event(&event_norm);
        let suppressed = self.frozen && !matches!(canon.as_str(), "resume" | "unfreeze" | "freeze");
        let (to, diagnostic) = if suppressed {
            (
                MooreState::Frozen,
                Some(format!("suppressed while frozen: frozen blocks '{}'", canon)),
            )
        } else {
            match self.target_for(from, &event_norm) {
                Ok(next) => (next, None),
                Err(diag) => (from, Some(diag)),
            }
        };
        self.state = to;
        // Keep `frozen` synchronized with the Frozen state across every transition path.
        self.frozen = to == MooreState::Frozen;
        self.event_count += 1;
        let recorded_event = if suppressed {
            format!("{event_norm} (suppressed while frozen)")
        } else {
            event_norm
        };
        let tr = Transition {
            seq: self.event_count,
            at: crate::util::now_unix(),
            from,
            to,
            event: recorded_event,
            output: to.output().to_string(),
            thread_id: self.thread_id.clone(),
            parent_session_id: self.parent_session_id.clone(),
            parent_seq: self.parent_seq,
            subagent_run_id: self.subagent_run_id.clone(),
            diagnostic,
        };
        self.transitions.push(tr.clone());
        if self.transitions.len() > MAX_TRANSITIONS {
            let drain = self.transitions.len() - MAX_TRANSITIONS;
            self.transitions.drain(0..drain);
        }
        tr
    }

    pub fn snapshot(&mut self, label: &str) -> Snapshot {
        let snap = Snapshot {
            id: self.next_snapshot,
            label: if label.trim().is_empty() {
                format!("snapshot-{}", self.next_snapshot)
            } else {
                label.trim().to_string()
            },
            state: self.state,
            frozen: self.frozen,
            event_count: self.event_count,
            history_len: self.transitions.len(),
            at: crate::util::now_unix(),
        };
        self.next_snapshot += 1;
        self.snapshots.push(snap.clone());
        if self.snapshots.len() > 64 {
            self.snapshots.remove(0);
        }
        snap
    }

    pub fn drive(&mut self, verb: &str, arg: &str) -> Result<String, String> {
        let v = verb.trim().to_ascii_lowercase();
        let result = match v.as_str() {
            "" | "status" => Ok(self.summary()),
            "freeze" | "stop" => {
                let tr = self.step("freeze");
                Ok(format!("Moore automaton frozen at {} (seq {}).", tr.to.as_str(), tr.seq))
            }
            "resume" | "unfreeze" => {
                let tr = self.step("resume");
                Ok(format!("Moore automaton resumed → {} (seq {}).", tr.to.as_str(), tr.seq))
            }
            "snapshot" | "snap" => {
                let snap = self.snapshot(arg);
                Ok(format!(
                    "Snapshot #{} '{}' saved at state {} (event {}).",
                    snap.id, snap.label, snap.state.as_str(), snap.event_count
                ))
            }
            "rewind" => {
                if let Ok(steps) = arg.trim().parse::<usize>() {
                    let steps = steps.min(self.transitions.len());
                    if steps == 0 {
                        Ok("Nothing to rewind.".to_string())
                    } else {
                        for _ in 0..steps {
                            self.transitions.pop();
                        }
                        self.event_count = self.event_count.saturating_sub(steps as u64);
                        if let Some(last) = self.transitions.last() {
                            self.state = last.to;
                        } else {
                            self.state = MooreState::Idle;
                        }
                        self.frozen = self.state == MooreState::Frozen;
                        Ok(format!("Rewound {} transition(s) → {}.", steps, self.state.as_str()))
                    }
                } else if let Some(snap) = self.snapshots.last().cloned() {
                    self.state = snap.state;
                    self.frozen = snap.frozen || snap.state == MooreState::Frozen;
                    self.event_count = snap.event_count;
                    self.transitions.truncate(snap.history_len);
                    let restored_len = self.transitions.len();
                    debug_assert!(restored_len <= snap.history_len);
                    Ok(format!(
                        "Rewound to snapshot #{} '{}' at state {} (event {}).",
                        snap.id, snap.label, snap.state.as_str(), snap.event_count
                    ))
                } else {
                    let tr = self.step("rewind");
                    Ok(format!("No snapshot; reset to {} (seq {}).", tr.to.as_str(), tr.seq))
                }
            }
            "replay" => {
                let events: Vec<String> = self.transitions.iter().map(|t| t.event.clone()).collect();
                if events.is_empty() {
                    Ok("No transitions to replay.".to_string())
                } else {
                    let (start_state, start_len, start_events) = self
                        .snapshots
                        .last()
                        .map(|s| (s.state, s.history_len.min(events.len()), s.event_count))
                        .unwrap_or((MooreState::Idle, 0, 0));
                    self.state = start_state;
                    self.frozen = start_state == MooreState::Frozen;
                    self.transitions.truncate(start_len);
                    self.event_count = start_events;
                    let mut replayed = 0usize;
                    for ev in &events[start_len..] {
                        let mut clean = ev.as_str();
                        while let Some(s) = clean.strip_suffix(" (suppressed while frozen)") {
                            clean = s;
                        }
                        self.step(clean);
                        replayed += 1;
                    }
                    Ok(format!(
                        "Replayed {} transition(s) from {} → {}.",
                        replayed,
                        start_state.as_str(),
                        self.state.as_str()
                    ))
                }
            }
            _ => Err(format!(
                "Unknown Moore drive verb '{}'. Use status, freeze, resume, snapshot, rewind, replay.",
                verb
            )),
        };
        if let Ok(msg) = &result {
            self.reverse_log.push(format!("{}: {}", v, msg));
            if self.reverse_log.len() > 32 {
                self.reverse_log.remove(0);
            }
        }
        result
    }

    pub fn recent(&self, n: usize) -> Vec<&Transition> {
        let skip = self.transitions.len().saturating_sub(n);
        self.transitions.iter().skip(skip).collect()
    }

    pub fn summary(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Moore automaton {} | state={} output={} | events={} | frozen={} | snapshots={}",
            self.id,
            self.state.as_str(),
            self.state.output(),
            self.event_count,
            self.frozen,
            self.snapshots.len()
        ));
        for t in self.recent(6) {
            lines.push(format!(
                "  #{:<4} {} --{}--> {} ({})",
                t.seq, t.from.as_str(), t.event, t.to.as_str(), t.output
            ));
        }
        lines.join("\n")
    }

    /// Mermaid state diagram of the canonical Moore machine plus the current state note.
    pub fn mermaid(&self) -> String {
        let mut out = String::new();
        out.push_str("stateDiagram-v2\n");
        out.push_str("    [*] --> idle\n");
        for (from, to, event) in DIAGRAM_EDGES {
            out.push_str(&format!(
                "    {} --> {}: {} / {}\n",
                from.as_str(),
                to.as_str(),
                event,
                to.output()
            ));
        }
        out.push_str(&format!("    note right of {}: current ({})\n", self.state.as_str(), self.event_count));
        out
    }

    pub fn dot(&self) -> String {
        let mut out = String::from("digraph moore {\n  rankdir=LR;\n");
        for s in MooreState::all() {
            out.push_str(&format!(
                "  {} [label=\"{} / {}\"];\n",
                s.as_str(),
                s.as_str(),
                s.output()
            ));
        }
        for (from, to, event) in DIAGRAM_EDGES {
            out.push_str(&format!(
                "  {} -> {} [label=\"{}\"];\n",
                from.as_str(),
                to.as_str(),
                event
            ));
        }
        out.push_str("}\n");
        out
    }

    /// Deterministic SHA-256 digest over `(state, frozen, transitions[seq, from, event, to,
    /// parent_session_id, parent_seq])`, aligned with `moore-automata-evals` conformance.
    pub fn state_digest_hex(&self) -> String {
        let mut buf = String::new();
        buf.push_str("state=");
        buf.push_str(self.state.as_str());
        buf.push('\n');
        buf.push_str("frozen=");
        buf.push_str(if self.frozen { "true" } else { "false" });
        buf.push('\n');
        for t in &self.transitions {
            let event = serde_json::to_string(&t.event).unwrap_or_else(|_| "\"\"".to_string());
            let parent = serde_json::to_string(&t.parent_session_id).unwrap_or_else(|_| "null".to_string());
            let parent_seq = t.parent_seq.map(|s| s.to_string()).unwrap_or_else(|| "null".to_string());
            buf.push_str(&format!(
                "{}|{}|{}|{}|{}|{}\n",
                t.seq,
                t.from.as_str(),
                event,
                t.to.as_str(),
                parent,
                parent_seq
            ));
        }
        sha256(buf.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SupportAlert {
    pub id: String,
    pub role: String,
    pub message: String,
    pub created_at_ms: u64,
    pub resolved: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadTriggerState {
    pub events: u64,
    pub last_event_at_ms: u64,
    pub pending_since_ms: Option<u64>,
    pub stall_ms: u64,
    pub poll_ms: u64,
    pub last_tick_at_ms: u64,
    pub alerts: Vec<SupportAlert>,
}

impl Default for ThreadTriggerState {
    fn default() -> Self {
        Self {
            events: 0,
            last_event_at_ms: 0,
            pending_since_ms: None,
            stall_ms: 60_000,
            poll_ms: 30_000,
            last_tick_at_ms: 0,
            alerts: Vec::new(),
        }
    }
}

impl ThreadTriggerState {
    pub fn trigger(&mut self, kind: &str, now_ms: u64) {
        self.events += 1;
        self.last_event_at_ms = now_ms;
        let k = kind.to_ascii_lowercase();
        if matches!(k.as_str(), "prompt" | "tool_request" | "model_request" | "thinking") {
            if self.pending_since_ms.is_none() {
                self.pending_since_ms = Some(now_ms);
            }
        }
        if matches!(
            k.as_str(),
            "turn_completed" | "tool_result" | "idle" | "goal_complete" | "error" | "resume"
        ) {
            self.pending_since_ms = None;
            self.resolve_role("debugger");
        }
        if matches!(k.as_str(), "resume" | "unfreeze") {
            self.resolve_role("prod-support");
        }
    }

    fn push_alert(&mut self, role: &str, message: &str, now_ms: u64) {
        if self.alerts.iter().any(|a| !a.resolved && a.role == role && a.message == message) {
            return;
        }
        self.alerts.push(SupportAlert {
            id: format!("alert-{}", self.alerts.len() + 1),
            role: role.to_string(),
            message: message.to_string(),
            created_at_ms: now_ms,
            resolved: false,
        });
    }

    fn resolve_role(&mut self, role: &str) -> bool {
        let mut changed = false;
        for alert in self.alerts.iter_mut() {
            if !alert.resolved && alert.role == role {
                alert.resolved = true;
                changed = true;
            }
        }
        changed
    }

    /// Failsafe watchdog tick: raises specialist alerts for stalled or stuck threads and
    /// resolves them once the pending window or frozen state recovers.
    pub fn tick(&mut self, now_ms: u64, frozen: bool) -> Option<SupportAlert> {
        self.last_tick_at_ms = now_ms;
        let stalled = self
            .pending_since_ms
            .map(|since| now_ms.saturating_sub(since) >= self.stall_ms)
            .unwrap_or(false);
        if stalled {
            self.push_alert(
                "debugger",
                "Thread pending beyond stall threshold; inspect the in-flight tool or provider call.",
                now_ms,
            );
        } else {
            self.resolve_role("debugger");
        }
        if frozen {
            self.push_alert("prod-support", "Automaton is frozen; a human or resume command must release it.", now_ms);
        } else {
            self.resolve_role("prod-support");
        }
        self.alerts.iter().rev().find(|a| !a.resolved).cloned()
    }

    pub fn resolve(&mut self, id: &str) -> bool {
        if let Some(alert) = self.alerts.iter_mut().find(|a| a.id == id) {
            alert.resolved = true;
            return true;
        }
        false
    }

    pub fn open_alerts(&self) -> Vec<&SupportAlert> {
        self.alerts.iter().filter(|a| !a.resolved).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_a_full_turn_cycle() {
        let mut m = MooreMachine::new("ses_test");
        assert_eq!(m.state, MooreState::Idle);
        assert_eq!(m.step("prompt").to, MooreState::Thinking);
        assert_eq!(m.step("tool_request").to, MooreState::CallingTool);
        assert_eq!(m.step("tool_result").to, MooreState::AwaitingTool);
        assert_eq!(m.step("model_request").to, MooreState::Thinking);
        assert_eq!(m.step("turn_completed").to, MooreState::Idle);
        assert_eq!(m.event_count, 5);
        assert_eq!(m.state.output(), "ready");
        assert!(m.mermaid().contains("stateDiagram-v2"));
        assert!(m.dot().contains("digraph moore"));
    }

    #[test]
    fn reverse_drive_freeze_snapshot_rewind_replay() {
        let mut m = MooreMachine::new("ses_test");
        m.step("prompt");
        let snap = m.snapshot("before-tools");
        m.step("tool_request");
        assert!(m.drive("freeze", "").unwrap().contains("frozen"));
        assert_eq!(m.step("prompt").to, MooreState::Frozen);
        assert!(m.drive("resume", "").unwrap().contains("resumed"));
        let rewound = m.drive("rewind", "").unwrap();
        assert!(rewound.contains("before-tools"), "{rewound}");
        assert_eq!(m.state, MooreState::Thinking);
        assert_eq!(m.event_count, snap.event_count);
        assert!(m.drive("replay", "").is_ok());
        assert!(m.drive("bogus", "").is_err());
    }

    #[test]
    fn watchdog_raises_and_resolves_alerts() {
        let mut t = ThreadTriggerState::default();
        t.trigger("prompt", 1_000);
        assert!(t.tick(2_000, false).is_none());
        let alert = t.tick(70_000, false).expect("stall alert");
        assert_eq!(alert.role, "debugger");
        assert!(t.resolve(&alert.id));
        assert!(t.tick(80_000, true).is_some());
    }

    #[test]
    fn replay_strips_suppressed_while_frozen_suffix() {
        let mut m = MooreMachine::new("ses_replay");
        m.step("freeze");
        m.step("prompt");
        assert_eq!(m.state, MooreState::Frozen);
        assert_eq!(
            m.transitions.last().unwrap().event,
            "prompt (suppressed while frozen)"
        );
        m.drive("replay", "").unwrap();
        let last = m.transitions.last().unwrap();
        assert_eq!(
            last.event, "prompt (suppressed while frozen)",
            "replay must not double-append suppressed suffix"
        );
        assert_eq!(last.to, MooreState::Frozen);

        // Also verify replaying a clean stripped event when unfrozen transitions properly.
        let mut m3 = MooreMachine::new("ses_replay_clean");
        m3.step("prompt");
        m3.snapshot("base");
        m3.transitions.push(Transition {
            seq: 2,
            at: 0,
            from: MooreState::Thinking,
            to: MooreState::Thinking,
            event: "turn_completed (suppressed while frozen)".to_string(),
            output: "reasoning".to_string(),
            thread_id: None,
            parent_session_id: None,
            parent_seq: None,
            subagent_run_id: None,
            diagnostic: None,
        });
        m3.drive("replay", "").unwrap();
        assert_eq!(m3.transitions.last().unwrap().event, "turn_completed");
        assert_eq!(m3.state, MooreState::Idle);

        // Legacy double-suffixed events self-heal on replay.
        let mut m4 = MooreMachine::new("ses_replay_double");
        m4.step("prompt");
        m4.snapshot("base");
        m4.transitions.push(Transition {
            seq: 2,
            at: 0,
            from: MooreState::Thinking,
            to: MooreState::Thinking,
            event: "turn_completed (suppressed while frozen) (suppressed while frozen)".to_string(),
            output: "reasoning".to_string(),
            thread_id: None,
            parent_session_id: None,
            parent_seq: None,
            subagent_run_id: None,
            diagnostic: None,
        });
        m4.drive("replay", "").unwrap();
        assert_eq!(m4.transitions.last().unwrap().event, "turn_completed");
        assert_eq!(m4.state, MooreState::Idle);

        // Repeated replay must not duplicate transitions or inflate event_count.
        let mut m5 = MooreMachine::new("ses_replay_idempotent");
        m5.step("prompt");
        m5.step("tool_request");
        m5.snapshot("base");
        m5.step("tool_result");
        let len_before = m5.transitions.len();
        let count_before = m5.event_count;
        m5.drive("replay", "").unwrap();
        assert_eq!(m5.transitions.len(), len_before);
        assert_eq!(m5.event_count, count_before);
        m5.drive("replay", "").unwrap();
        assert_eq!(m5.transitions.len(), len_before);
        assert_eq!(m5.event_count, count_before);

        // Numeric rewind restores `frozen` from the resulting state.
        let mut m6 = MooreMachine::new("ses_rewind_frozen");
        m6.step("freeze");
        assert!(m6.frozen);
        m6.drive("rewind", "1").unwrap();
        assert_eq!(m6.state, MooreState::Idle);
        assert!(!m6.frozen, "numeric rewind must clear frozen when state is no longer Frozen");
    }

    #[test]
    fn moore_target_for_is_stateful_and_rejects_illegal_jumps() {
        let m = MooreMachine::new("target");
        assert_eq!(m.target_for(MooreState::Idle, "prompt").unwrap(), MooreState::Thinking);
        assert_eq!(m.target_for(MooreState::Thinking, "tool_request").unwrap(), MooreState::CallingTool);
        assert_eq!(m.target_for(MooreState::CallingTool, "tool_result").unwrap(), MooreState::AwaitingTool);
        assert_eq!(m.target_for(MooreState::AwaitingTool, "model_request").unwrap(), MooreState::Thinking);
        assert_eq!(m.target_for(MooreState::Reviewing, "turn_completed").unwrap(), MooreState::Idle);
        assert_eq!(m.target_for(MooreState::Complete, "prompt").unwrap(), MooreState::Thinking);
        assert_eq!(m.target_for(MooreState::Error, "prompt").unwrap(), MooreState::Thinking);
        assert_eq!(m.target_for(MooreState::Frozen, "resume").unwrap(), MooreState::Idle);
        assert_eq!(m.target_for(MooreState::Frozen, "freeze").unwrap(), MooreState::Frozen);
        assert!(m.target_for(MooreState::Idle, "tool_result").is_err());
        assert!(m.target_for(MooreState::Idle, "tool_request").is_err());
        assert!(m.target_for(MooreState::Complete, "model_request").is_err());
        assert!(m.target_for(MooreState::Thinking, "tool_result").is_err());
        assert!(m.target_for(MooreState::Idle, "resume").is_err());
        assert!(m.target_for(MooreState::Frozen, "prompt").is_err());
        assert!(m.target_for(MooreState::Idle, "totally_unknown").is_err());
    }

    #[test]
    fn moore_illegal_step_is_noop_with_diagnostic() {
        let mut idle = MooreMachine::new("idle-illegal");
        let tr = idle.step("tool_result");
        assert_eq!(tr.from, MooreState::Idle);
        assert_eq!(tr.to, MooreState::Idle);
        assert_eq!(tr.output, "ready");
        assert!(
            tr.diagnostic.as_deref().unwrap_or("").contains("illegal Moore transition"),
            "missing diagnostic: {:?}",
            tr.diagnostic
        );
        assert_eq!(idle.state, MooreState::Idle);
        assert_eq!(idle.event_count, 1);
        assert!(
            idle.transitions
                .iter()
                .all(|t| !(t.from == MooreState::Idle && t.to == MooreState::AwaitingTool)),
            "illegal Idle --tool_result--> AwaitingTool teleported"
        );

        let mut complete = MooreMachine::new("complete-illegal");
        complete.step("prompt");
        complete.step("goal_complete");
        assert_eq!(complete.state, MooreState::Complete);
        let tr = complete.step("model_request");
        assert_eq!(tr.to, MooreState::Complete);
        assert!(tr.diagnostic.is_some());
        assert!(
            complete
                .transitions
                .iter()
                .all(|t| !(t.from == MooreState::Complete && t.to == MooreState::Thinking && t.event == "model_request")),
            "illegal Complete --model_request--> Thinking teleported"
        );
    }

    #[test]
    fn moore_compacted_and_review_events_enter_reviewing() {
        for ev in ["compacted", "review", "review_started", "review_done"] {
            let mut m = MooreMachine::new("review-src");
            m.step("prompt");
            let tr = m.step(ev);
            assert_eq!(tr.to, MooreState::Reviewing, "{ev}");
            assert!(tr.diagnostic.is_none(), "{ev}: {:?}", tr.diagnostic);
            assert_eq!(m.state, MooreState::Reviewing);
            assert_eq!(m.step("prompt").to, MooreState::Thinking);
            assert_eq!(m.step("turn_completed").to, MooreState::Idle);
        }
        // Production compaction sequence leaves Reviewing reachable from Idle after a turn.
        let mut m = MooreMachine::new("compacted-idle");
        m.step("prompt");
        m.step("turn_completed");
        assert_eq!(m.state, MooreState::Idle);
        assert_eq!(m.step("compacted").to, MooreState::Reviewing);
    }

    #[test]
    fn moore_numeric_rewind_resyncs_frozen_across_freeze_unfreeze() {
        let mut m = MooreMachine::new("rw-freeze");
        m.step("freeze"); // 1 Frozen
        m.step("resume"); // 2 Idle
        m.step("prompt"); // 3 Thinking
        m.drive("rewind", "2").unwrap();
        assert_eq!(
            (m.state, m.frozen, m.transitions.len(), m.event_count),
            (MooreState::Frozen, true, 1, 1)
        );
        m.drive("rewind", "1").unwrap();
        assert_eq!(
            (m.state, m.frozen, m.transitions.len(), m.event_count),
            (MooreState::Idle, false, 0, 0)
        );

        let mut m2 = MooreMachine::new("rw-unfreeze");
        m2.step("prompt"); // 1 Thinking
        m2.step("freeze"); // 2 Frozen
        m2.step("prompt"); // 3 Frozen suppressed
        m2.step("resume"); // 4 Idle
        assert_eq!(m2.state, MooreState::Idle);
        m2.drive("rewind", "3").unwrap();
        assert_eq!(
            (m2.state, m2.frozen, m2.transitions.len(), m2.event_count),
            (MooreState::Thinking, false, 1, 1)
        );
    }

    #[test]
    fn moore_snapshot_rewind_restores_exact_state_frozen_len_and_count() {
        let mut m = MooreMachine::new("snap-exact");
        m.step("prompt"); // 1 Thinking
        let snap = m.snapshot("thinking");
        assert!(!snap.frozen);
        m.step("freeze"); // 2 Frozen
        let frozen_snap = m.snapshot("frozen");
        assert!(frozen_snap.frozen);
        m.step("resume"); // 3 Idle
        m.step("prompt"); // 4 Thinking
        m.step("tool_request"); // 5 CallingTool
        let msg = m.drive("rewind", "").unwrap();
        assert!(msg.contains("frozen"), "{msg}");
        assert_eq!(
            (m.state, m.frozen, m.transitions.len(), m.event_count),
            (
                MooreState::Frozen,
                true,
                frozen_snap.history_len,
                frozen_snap.event_count
            )
        );
        assert_eq!(m.transitions.last().unwrap().seq, frozen_snap.event_count);

        // Rewind again to the earlier unfrozen snapshot to prove frozen clears too.
        m.snapshots.pop();
        m.drive("rewind", "").unwrap();
        assert_eq!(
            (m.state, m.frozen, m.transitions.len(), m.event_count),
            (snap.state, false, snap.history_len, snap.event_count)
        );
    }

    #[test]
    fn moore_snapshot_rewind_history_len_is_restored_after_truncate() {
        let mut m = MooreMachine::new("snap-len");
        m.step("prompt");
        m.step("tool_request");
        let snap = m.snapshot("two");
        assert_eq!(snap.history_len, 2);
        m.step("tool_result");
        m.step("model_request");
        m.step("turn_completed");
        assert_eq!(m.transitions.len(), 5);
        m.drive("rewind", "").unwrap();
        assert_eq!(m.transitions.len(), snap.history_len);
        assert_eq!(m.event_count, snap.event_count);
        assert_eq!(m.state, MooreState::CallingTool);
        assert_eq!(m.transitions.last().map(|t| t.seq), Some(2));
    }

    #[test]
    fn moore_dot_and_mermaid_edge_sets_match_and_include_thinking_error() {
        use std::collections::BTreeSet;
        let m = MooreMachine::new("edges");
        let mut mermaid_edges: BTreeSet<(String, String, String)> = BTreeSet::new();
        for line in m.mermaid().lines() {
            let line = line.trim();
            if let Some((from, rest)) = line.split_once(" --> ") {
                if let Some((to, label)) = rest.split_once(": ") {
                    let event = label.split(" / ").next().unwrap_or("").trim().to_string();
                    mermaid_edges.insert((from.trim().to_string(), to.trim().to_string(), event));
                }
            }
        }
        let mut dot_edges: BTreeSet<(String, String, String)> = BTreeSet::new();
        for line in m.dot().lines() {
            let line = line.trim();
            if let Some((from, rest)) = line.split_once(" -> ") {
                if let Some((to, label)) = rest.split_once(" [label=\"") {
                    let event = label.split('"').next().unwrap_or("").to_string();
                    dot_edges.insert((from.trim().to_string(), to.trim().to_string(), event));
                }
            }
        }
        assert_eq!(mermaid_edges, dot_edges, "mermaid and dot edge sets drifted");
        assert_eq!(mermaid_edges.len(), 13);
        assert!(
            mermaid_edges.contains(&("thinking".into(), "error".into(), "error".into())),
            "thinking -> error edge missing"
        );
        assert!(m.dot().contains("thinking -> error [label=\"error\"];"));
        assert!(m.mermaid().contains("thinking --> error: error / error"));
    }

    #[test]
    fn moore_digest_sha256_vectors_and_determinism() {
        let hex = |bytes: [u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let mut a = MooreMachine::new("det");
        let mut b = MooreMachine::new("det");
        for ev in ["prompt", "tool_request", "tool_result", "model_request", "turn_completed"] {
            a.step(ev);
            b.step(ev);
        }
        assert_eq!(a.state_digest_hex(), b.state_digest_hex());
        assert_eq!(a.state_digest_hex().len(), 64);
        b.step("prompt");
        assert_ne!(a.state_digest_hex(), b.state_digest_hex());
    }

    #[test]
    fn moore_digest_stable_across_roundtrip_replay_and_tracks_lineage() {
        let mut m = MooreMachine::new("digest");
        m.set_lineage(Some("thr_1".into()), Some("ses_parent".into()), Some(7), Some("sub_1".into()));
        m.step("prompt");
        m.step("tool_request");
        m.snapshot("cp");
        m.step("tool_result");
        let before = m.state_digest_hex();
        let json = serde_json::to_string(&m).unwrap();
        let decoded: MooreMachine = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.state_digest_hex(), before);
        m.drive("replay", "").unwrap();
        assert_eq!(m.state_digest_hex(), before);

        let mut plain = MooreMachine::new("digest");
        plain.step("prompt");
        plain.step("tool_request");
        plain.snapshot("cp");
        plain.step("tool_result");
        assert_ne!(plain.state_digest_hex(), before, "lineage parent fields must affect digest");
    }

    #[test]
    fn moore_transition_lineage_defaults_for_legacy_json_and_roundtrips() {
        let legacy = r#"{"seq":1,"at":0,"from":"idle","to":"thinking","event":"prompt","output":"reasoning"}"#;
        let tr: Transition = serde_json::from_str(legacy).unwrap();
        assert!(tr.thread_id.is_none());
        assert!(tr.parent_session_id.is_none());
        assert!(tr.parent_seq.is_none());
        assert!(tr.subagent_run_id.is_none());
        assert!(tr.diagnostic.is_none());

        let mut m = MooreMachine::new("lin");
        m.set_lineage(Some("thr_x".into()), Some("ses_parent".into()), Some(42), Some("sub_x".into()));
        let stepped = m.step("prompt");
        assert_eq!(stepped.thread_id.as_deref(), Some("thr_x"));
        assert_eq!(stepped.parent_session_id.as_deref(), Some("ses_parent"));
        assert_eq!(stepped.parent_seq, Some(42));
        assert_eq!(stepped.subagent_run_id.as_deref(), Some("sub_x"));
        let encoded = serde_json::to_string(&stepped).unwrap();
        let back: Transition = serde_json::from_str(&encoded).unwrap();
        assert_eq!(back.parent_session_id.as_deref(), Some("ses_parent"));
        assert_eq!(back.parent_seq, Some(42));
        assert_eq!(back.subagent_run_id.as_deref(), Some("sub_x"));
    }

    #[test]
    fn moore_watchdog_tick_auto_clears_stall_and_frozen_alerts() {
        let mut t = ThreadTriggerState::default();
        t.trigger("prompt", 1_000);
        let alert = t.tick(61_000, false).expect("stall alert");
        assert_eq!(alert.role, "debugger");
        assert_eq!(t.open_alerts().len(), 1);
        t.trigger("tool_result", 62_000);
        assert!(t.open_alerts().is_empty(), "healthy trigger must resolve debugger alert");
        assert!(t.tick(200_000, false).is_none());

        let frozen_alert = t.tick(200_001, true).expect("frozen alert");
        assert_eq!(frozen_alert.role, "prod-support");
        assert_eq!(t.open_alerts().len(), 1);
        let healed = t.tick(200_002, false);
        assert!(healed.is_none(), "unfrozen tick must auto-clear prod-support alert");
        assert!(t.open_alerts().is_empty());
        t.trigger("resume", 200_003);
        assert!(t.open_alerts().is_empty());
    }
}
