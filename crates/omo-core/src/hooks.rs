use crate::{logging, util};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 5_000;
pub const MIN_HOOK_TIMEOUT_MS: u64 = 10;
pub const MAX_HOOK_TIMEOUT_MS: u64 = 60_000;
pub const MAX_HOOK_OUTPUT_BYTES: usize = 16 * 1024;
pub const MAX_HOOK_RECORDS: usize = 100;

const SCRUBBED_SECRET_ENVS: &[&str] = &[
    "OPENROUTER_API_KEY",
    "OMO_OPENROUTER_API_KEY",
    "OPENCODE_API_KEY",
    "OMO_OPENCODE_API_KEY",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HookEvent {
    SessionStart,
    PreToolUse,
    PostToolUse,
    Stop,
}

impl HookEvent {
    pub fn as_str(&self) -> &'static str {
        match self {
            HookEvent::SessionStart => "SessionStart",
            HookEvent::PreToolUse => "PreToolUse",
            HookEvent::PostToolUse => "PostToolUse",
            HookEvent::Stop => "Stop",
        }
    }

    pub fn default_fail_open(&self) -> bool {
        !matches!(self, HookEvent::PreToolUse)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookRule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub matcher: Option<String>,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub fail_open: Option<bool>,
}

impl HookRule {
    pub fn display_name(&self, index: usize) -> String {
        if let Some(name) = self.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return name.to_string();
        }
        let base = self
            .command
            .trim()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("hook");
        if base.is_empty() {
            format!("hook-{index}")
        } else {
            format!("{base}#{index}")
        }
    }

    pub fn effective_timeout_ms(&self) -> u64 {
        self.timeout_ms
            .unwrap_or(DEFAULT_HOOK_TIMEOUT_MS)
            .clamp(MIN_HOOK_TIMEOUT_MS, MAX_HOOK_TIMEOUT_MS)
    }

    pub fn effective_fail_open(&self, event: HookEvent) -> bool {
        self.fail_open.unwrap_or_else(|| event.default_fail_open())
    }

    pub fn matches(&self, event: HookEvent, tool_name: Option<&str>) -> bool {
        let Some(raw) = self.matcher.as_deref() else {
            return true;
        };
        let pattern = raw.trim();
        if pattern.is_empty() || pattern == "*" {
            return true;
        }
        let target = tool_name.unwrap_or_else(|| event.as_str());
        pattern
            .split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .any(|part| glob_match(part, target))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksConfig {
    #[serde(default, rename = "SessionStart", alias = "session_start", alias = "sessionStart")]
    pub session_start: Vec<HookRule>,
    #[serde(default, rename = "PreToolUse", alias = "pre_tool_use", alias = "preToolUse")]
    pub pre_tool_use: Vec<HookRule>,
    #[serde(default, rename = "PostToolUse", alias = "post_tool_use", alias = "postToolUse")]
    pub post_tool_use: Vec<HookRule>,
    #[serde(default, rename = "Stop", alias = "stop")]
    pub stop: Vec<HookRule>,
}

impl HooksConfig {
    pub fn rules_for(&self, event: HookEvent) -> &[HookRule] {
        match event {
            HookEvent::SessionStart => &self.session_start,
            HookEvent::PreToolUse => &self.pre_tool_use,
            HookEvent::PostToolUse => &self.post_tool_use,
            HookEvent::Stop => &self.stop,
        }
    }

    pub fn rule_count(&self) -> usize {
        self.session_start.len()
            + self.pre_tool_use.len()
            + self.post_tool_use.len()
            + self.stop.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rule_count() == 0
    }

    pub fn merge_from(&mut self, mut other: HooksConfig) {
        self.session_start.append(&mut other.session_start);
        self.pre_tool_use.append(&mut other.pre_tool_use);
        self.post_tool_use.append(&mut other.post_tool_use);
        self.stop.append(&mut other.stop);
    }

    pub fn push_rule(&mut self, event: HookEvent, rule: HookRule) {
        match event {
            HookEvent::SessionStart => self.session_start.push(rule),
            HookEvent::PreToolUse => self.pre_tool_use.push(rule),
            HookEvent::PostToolUse => self.post_tool_use.push(rule),
            HookEvent::Stop => self.stop.push(rule),
        }
    }
}

/// Extract lifecycle hooks from a parsed `omo.jsonc` root value.
/// Checks both `raw["[native]"]["hooks"]` / `raw["native"]["hooks"]` and top-level `raw["hooks"]`.
pub fn parse_hooks_from_config(raw: &Value) -> (HooksConfig, Vec<String>) {
    let mut out = HooksConfig::default();
    let mut notes = Vec::new();
    let mut views: Vec<&Value> = Vec::new();
    if let Some(native) = raw.get("[native]").or_else(|| raw.get("native")) {
        views.push(native);
    }
    views.push(raw);

    for view in views {
        let Some(hooks_val) = view.get("hooks") else {
            continue;
        };
        if hooks_val.is_null() {
            continue;
        }
        match serde_json::from_value::<HooksConfig>(hooks_val.clone()) {
            Ok(parsed) => out.merge_from(parsed),
            Err(e) => notes.push(format!("config warning: invalid hooks block: {e}")),
        }
    }
    (out, notes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookOutcome {
    Allowed,
    Blocked,
    FailedFailOpen,
    TimedOut,
    SpawnError,
}

impl HookOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            HookOutcome::Allowed => "allowed",
            HookOutcome::Blocked => "blocked",
            HookOutcome::FailedFailOpen => "failed_fail_open",
            HookOutcome::TimedOut => "timed_out",
            HookOutcome::SpawnError => "spawn_error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookExecutionRecord {
    pub event: HookEvent,
    pub rule_name: String,
    pub matcher: Option<String>,
    pub tool_name: Option<String>,
    pub session_id: String,
    pub exit_code: Option<i32>,
    pub outcome: HookOutcome,
    pub blocked: bool,
    pub fail_open: bool,
    pub duration_ms: u64,
    pub reason: String,
    pub at_unix: u64,
}

#[derive(Clone, Debug, Default)]
pub struct HookLog {
    records: VecDeque<HookExecutionRecord>,
    pub total_runs: u64,
    pub total_allowed: u64,
    pub total_blocked: u64,
    pub total_failed: u64,
}

impl HookLog {
    pub fn record(&mut self, rec: HookExecutionRecord) {
        self.total_runs = self.total_runs.saturating_add(1);
        match rec.outcome {
            HookOutcome::Allowed => self.total_allowed = self.total_allowed.saturating_add(1),
            HookOutcome::Blocked => self.total_blocked = self.total_blocked.saturating_add(1),
            HookOutcome::FailedFailOpen => self.total_failed = self.total_failed.saturating_add(1),
            HookOutcome::TimedOut | HookOutcome::SpawnError => {
                self.total_failed = self.total_failed.saturating_add(1);
                if rec.blocked {
                    self.total_blocked = self.total_blocked.saturating_add(1);
                }
            }
        }
        if self.records.len() >= MAX_HOOK_RECORDS {
            self.records.pop_front();
        }
        self.records.push_back(rec);
    }

    pub fn extend(&mut self, recs: impl IntoIterator<Item = HookExecutionRecord>) {
        for rec in recs {
            self.record(rec);
        }
    }

    pub fn recent(&self, n: usize) -> Vec<HookExecutionRecord> {
        let len = self.records.len();
        self.records
            .iter()
            .skip(len.saturating_sub(n))
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn clear(&mut self) {
        self.records.clear();
        self.total_runs = 0;
        self.total_allowed = 0;
        self.total_blocked = 0;
        self.total_failed = 0;
    }

    pub fn summary_line(&self) -> String {
        format!(
            "runs={} allowed={} blocked={} failed={}",
            self.total_runs, self.total_allowed, self.total_blocked, self.total_failed
        )
    }
}

pub struct HookContext<'a> {
    pub event: HookEvent,
    pub session_id: &'a str,
    pub thread_id: &'a str,
    pub agent: &'a str,
    pub cwd: &'a Path,
    pub tool_name: Option<&'a str>,
    pub tool_input: Option<&'a Value>,
    pub tool_output: Option<&'a str>,
    pub tool_ok: Option<bool>,
    pub stop_reason: Option<&'a str>,
}

#[derive(Clone, Debug, Default)]
pub struct HookRunResult {
    pub blocked: bool,
    pub block_reason: Option<String>,
    pub records: Vec<HookExecutionRecord>,
}

/// Match `pattern` against `target` supporting `*` (any sequence) and `?` (single char).
/// Iterative linear-backtracking matcher (safe against regex ReDoS).
pub fn glob_match(pattern: &str, target: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = target.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn spawn_pipe_reader<R>(pipe: Option<R>) -> (Arc<Mutex<Vec<u8>>>, Option<JoinHandle<()>>)
where
    R: Read + Send + 'static,
{
    let captured = Arc::new(Mutex::new(Vec::new()));
    let handle = pipe.map(|mut reader| {
        let sink = Arc::clone(&captured);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Ok(mut out) = sink.lock() {
                            let room = MAX_HOOK_OUTPUT_BYTES.saturating_sub(out.len());
                            if room > 0 {
                                out.extend_from_slice(&buf[..n.min(room)]);
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        })
    });
    (captured, handle)
}

fn collect_captured(
    captured: &Arc<Mutex<Vec<u8>>>,
    handle: Option<JoinHandle<()>>,
    grace: Duration,
) -> Vec<u8> {
    if let Some(handle) = handle {
        let deadline = Instant::now() + grace;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
    captured.lock().map(|g| g.clone()).unwrap_or_default()
}

fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let pid = child.id().to_string();
        let _ = util::hidden_command("taskkill")
            .args(["/F", "/T", "/PID", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = child.kill();
        let _ = child.wait();
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const SIGTERM: i32 = 15;
        const SIGKILL: i32 = 9;
        let pid = child.id() as i32;
        unsafe {
            kill(-pid, SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_millis(150);
        let mut exited = false;
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) => {
                    exited = true;
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break,
            }
        }
        if !exited {
            unsafe {
                kill(-pid, SIGKILL);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn sanitize_reason(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let redacted = util::redact_secrets(trimmed);
    let single_line = redacted
        .replace('\r', " ")
        .replace('\n', " | ");
    util::truncate_chars(&single_line, 400)
}

fn build_stdin_payload(ctx: &HookContext<'_>) -> Vec<u8> {
    let mut obj = serde_json::Map::new();
    obj.insert("event".to_string(), json!(ctx.event.as_str()));
    obj.insert("session_id".to_string(), json!(ctx.session_id));
    obj.insert("thread_id".to_string(), json!(ctx.thread_id));
    obj.insert("agent".to_string(), json!(ctx.agent));
    obj.insert("cwd".to_string(), json!(ctx.cwd.display().to_string()));
    if let Some(tool) = ctx.tool_name {
        obj.insert("tool_name".to_string(), json!(tool));
    }
    if let Some(input) = ctx.tool_input {
        let preview = util::truncate_bytes(&util::redact_secrets(&input.to_string()), 4_096);
        obj.insert("tool_input_preview".to_string(), json!(preview));
        obj.insert("tool_input".to_string(), redact_value(input));
    }
    if let Some(output) = ctx.tool_output {
        obj.insert(
            "tool_output".to_string(),
            json!(util::truncate_bytes(&util::redact_secrets(output), 4_096)),
        );
    }
    if let Some(ok) = ctx.tool_ok {
        obj.insert("tool_ok".to_string(), json!(ok));
    }
    if let Some(reason) = ctx.stop_reason {
        obj.insert(
            "stop_reason".to_string(),
            json!(util::truncate_chars(&util::redact_secrets(reason), 400)),
        );
    }
    let mut bytes = serde_json::to_vec(&Value::Object(obj)).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

fn redact_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(util::redact_secrets(s)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, val)| (k.clone(), redact_value(val)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn execute_rule(rule: &HookRule, index: usize, ctx: &HookContext<'_>) -> HookExecutionRecord {
    let t0 = Instant::now();
    let rule_name = rule.display_name(index);
    let fail_open = rule.effective_fail_open(ctx.event);
    let timeout_ms = rule.effective_timeout_ms();
    let at_unix = util::now_unix();
    let make_record = |exit_code: Option<i32>,
                       outcome: HookOutcome,
                       blocked: bool,
                       duration_ms: u64,
                       reason: String| {
        HookExecutionRecord {
            event: ctx.event,
            rule_name: rule_name.clone(),
            matcher: rule.matcher.clone(),
            tool_name: ctx.tool_name.map(str::to_string),
            session_id: ctx.session_id.to_string(),
            exit_code,
            outcome,
            blocked,
            fail_open,
            duration_ms,
            reason,
            at_unix,
        }
    };

    if rule.command.trim().is_empty() {
        let reason = "hook command is empty".to_string();
        return make_record(None, HookOutcome::SpawnError, !fail_open, 0, reason);
    }

    let mut cmd = util::hidden_command(&rule.command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let base = rule
            .command
            .trim()
            .trim_matches('"')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if (base == "cmd" || base == "cmd.exe")
            && rule.args.len() == 2
            && rule.args[0].eq_ignore_ascii_case("/c")
        {
            cmd.arg("/C").raw_arg(&rule.args[1]);
        } else {
            cmd.args(&rule.args);
        }
    }
    #[cfg(not(windows))]
    {
        cmd.args(&rule.args);
    }
    cmd.current_dir(ctx.cwd)
        .env("OMO_HOOK_EVENT", ctx.event.as_str())
        .env("OMO_SESSION_ID", ctx.session_id)
        .env("OMO_THREAD_ID", ctx.thread_id)
        .env("OMO_TOOL_NAME", ctx.tool_name.unwrap_or(""))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in SCRUBBED_SECRET_ENVS {
        cmd.env_remove(key);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let reason = sanitize_reason(&format!("failed to spawn '{}': {e}", rule.command));
            return make_record(
                None,
                HookOutcome::SpawnError,
                !fail_open,
                t0.elapsed().as_millis() as u64,
                reason,
            );
        }
    };

    let payload = build_stdin_payload(ctx);
    let stdin_writer = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&payload);
            let _ = stdin.flush();
        })
    });
    let (stdout_cap, stdout_reader) = spawn_pipe_reader(child.stdout.take());
    let (stderr_cap, stderr_reader) = spawn_pipe_reader(child.stderr.take());

    let deadline = t0 + Duration::from_millis(timeout_ms);
    let mut exit_status = None;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_status = Some(status);
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_process_tree(&mut child);
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                kill_process_tree(&mut child);
                let _ = collect_captured(&stdout_cap, stdout_reader, Duration::from_millis(100));
                let _ = collect_captured(&stderr_cap, stderr_reader, Duration::from_millis(100));
                let _ = stdin_writer.map(|h| h.join());
                let reason = sanitize_reason(&format!("wait failed: {e}"));
                return make_record(
                    None,
                    HookOutcome::SpawnError,
                    !fail_open,
                    t0.elapsed().as_millis() as u64,
                    reason,
                );
            }
        }
    }

    let grace = if timed_out {
        Duration::from_millis(100)
    } else {
        Duration::from_millis(500)
    };
    let out = collect_captured(&stdout_cap, stdout_reader, grace);
    let err = collect_captured(&stderr_cap, stderr_reader, grace);
    if let Some(writer) = stdin_writer {
        let w_deadline = Instant::now() + Duration::from_millis(100);
        while !writer.is_finished() && Instant::now() < w_deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if writer.is_finished() {
            let _ = writer.join();
        }
    }
    let duration_ms = t0.elapsed().as_millis() as u64;
    let stdout_text = String::from_utf8_lossy(&out);
    let stderr_text = String::from_utf8_lossy(&err);

    if timed_out {
        let reason = format!("hook timed out after {timeout_ms}ms");
        return make_record(None, HookOutcome::TimedOut, !fail_open, duration_ms, reason);
    }

    let status = exit_status.expect("exit status set when not timed out");
    let code = status.code();
    if status.success() {
        let reason = sanitize_reason(&stdout_text);
        return make_record(code, HookOutcome::Allowed, false, duration_ms, reason);
    }

    let detail = if !stderr_text.trim().is_empty() {
        sanitize_reason(&stderr_text)
    } else if !stdout_text.trim().is_empty() {
        sanitize_reason(&stdout_text)
    } else {
        format!("exit code {}", code.unwrap_or(-1))
    };
    let outcome = if fail_open {
        HookOutcome::FailedFailOpen
    } else {
        HookOutcome::Blocked
    };
    make_record(code, outcome, !fail_open, duration_ms, detail)
}

fn format_block_message(ctx: &HookContext<'_>, rec: &HookExecutionRecord) -> String {
    let target = ctx
        .tool_name
        .map(|t| format!("Tool '{t}'"))
        .unwrap_or_else(|| format!("Event '{}'", ctx.event.as_str()));
    let cause = match rec.outcome {
        HookOutcome::TimedOut => "timed out".to_string(),
        HookOutcome::SpawnError => "spawn error".to_string(),
        _ => format!("exit {}", rec.exit_code.unwrap_or(-1)),
    };
    if rec.reason.is_empty() {
        format!(
            "{target} blocked by {} hook '{}' ({cause}).",
            ctx.event.as_str(),
            rec.rule_name
        )
    } else {
        format!(
            "{target} blocked by {} hook '{}' ({cause}): {}",
            ctx.event.as_str(),
            rec.rule_name,
            rec.reason
        )
    }
}

/// Run all matching lifecycle hooks for `ctx`.
/// On `PreToolUse` (or any rule with `fail_open: false`), stops at the first blocking failure
/// and returns `blocked = true` with a structured, secret-redacted `block_reason`.
pub fn run_hooks(config: &HooksConfig, ctx: &HookContext<'_>) -> HookRunResult {
    let mut result = HookRunResult::default();
    let rules = config.rules_for(ctx.event);
    for (idx, rule) in rules.iter().enumerate() {
        if !rule.matches(ctx.event, ctx.tool_name) {
            continue;
        }
        let rec = execute_rule(rule, idx, ctx);
        let msg = format!(
            "event={} rule={} tool={} outcome={} blocked={} exit={:?} ms={} reason={}",
            rec.event.as_str(),
            rec.rule_name,
            rec.tool_name.as_deref().unwrap_or("-"),
            rec.outcome.as_str(),
            rec.blocked,
            rec.exit_code,
            rec.duration_ms,
            rec.reason
        );
        if rec.outcome == HookOutcome::Allowed {
            logging::info("hooks", msg);
        } else {
            logging::warn("hooks", msg);
        }
        logging::timed("hooks", &format!("hook.{}", rec.event.as_str()), rec.duration_ms);
        logging::record_telemetry(
            "hook_execution",
            json!({
                "hook_event": rec.event.as_str(),
                "rule_name": rec.rule_name,
                "matcher": rec.matcher,
                "tool_name": rec.tool_name,
                "session_id": rec.session_id,
                "exit_code": rec.exit_code,
                "outcome": rec.outcome.as_str(),
                "blocked": rec.blocked,
                "fail_open": rec.fail_open,
                "duration_ms": rec.duration_ms,
                "reason": rec.reason,
            }),
        );
        let should_block = rec.blocked;
        let block_reason = should_block.then(|| format_block_message(ctx, &rec));
        result.records.push(rec);
        if should_block {
            result.blocked = true;
            result.block_reason = block_reason;
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell_rule(
        name: &str,
        matcher: Option<&str>,
        script: &str,
        timeout_ms: Option<u64>,
        fail_open: Option<bool>,
    ) -> HookRule {
        #[cfg(windows)]
        let (command, args) = (
            "cmd".to_string(),
            vec!["/C".to_string(), script.to_string()],
        );
        #[cfg(not(windows))]
        let (command, args) = (
            "sh".to_string(),
            vec!["-c".to_string(), script.to_string()],
        );
        HookRule {
            name: Some(name.to_string()),
            matcher: matcher.map(str::to_string),
            command,
            args,
            timeout_ms,
            fail_open,
        }
    }

    #[test]
    fn glob_match_and_alternation_filter_correctly() {
        assert!(glob_match("bash", "bash"));
        assert!(!glob_match("bash", "read"));
        assert!(glob_match("mcp_*", "mcp_search"));
        assert!(!glob_match("mcp_*", "bash"));
        assert!(glob_match("tool_?", "tool_1"));
        assert!(!glob_match("tool_?", "tool_12"));

        let rule = HookRule {
            name: Some("writers".into()),
            matcher: Some("write|edit|mcp_*".into()),
            command: "true".into(),
            ..Default::default()
        };
        assert!(rule.matches(HookEvent::PreToolUse, Some("write")));
        assert!(rule.matches(HookEvent::PreToolUse, Some("edit")));
        assert!(rule.matches(HookEvent::PreToolUse, Some("mcp_foo")));
        assert!(!rule.matches(HookEvent::PreToolUse, Some("read")));

        let catch_all = HookRule {
            matcher: None,
            command: "true".into(),
            ..Default::default()
        };
        assert!(catch_all.matches(HookEvent::SessionStart, None));
        assert!(catch_all.matches(HookEvent::PreToolUse, Some("bash")));
    }

    #[test]
    fn pre_tool_use_allows_on_zero_and_blocks_on_nonzero() {
        let dir = std::env::temp_dir();
        let mut cfg = HooksConfig::default();
        cfg.push_rule(
            HookEvent::PreToolUse,
            shell_rule("allow-read", Some("read"), "echo ok-allow", None, None),
        );
        let allow_ctx = HookContext {
            event: HookEvent::PreToolUse,
            session_id: "ses_1",
            thread_id: "thr_1",
            agent: "sisyphus",
            cwd: &dir,
            tool_name: Some("read"),
            tool_input: Some(&json!({"path": "a.txt"})),
            tool_output: None,
            tool_ok: None,
            stop_reason: None,
        };
        let allow = run_hooks(&cfg, &allow_ctx);
        assert!(!allow.blocked);
        assert_eq!(allow.records.len(), 1);
        assert_eq!(allow.records[0].outcome, HookOutcome::Allowed);
        assert_eq!(allow.records[0].exit_code, Some(0));

        let mut block_cfg = HooksConfig::default();
        #[cfg(windows)]
        let block_script = "echo blocked-by-policy 1>&2 & exit /b 2";
        #[cfg(not(windows))]
        let block_script = "echo blocked-by-policy >&2; exit 2";
        block_cfg.push_rule(
            HookEvent::PreToolUse,
            shell_rule("deny-bash", Some("bash"), block_script, None, None),
        );
        let block_ctx = HookContext {
            event: HookEvent::PreToolUse,
            session_id: "ses_1",
            thread_id: "thr_1",
            agent: "sisyphus",
            cwd: &dir,
            tool_name: Some("bash"),
            tool_input: Some(&json!({"command": "echo hi"})),
            tool_output: None,
            tool_ok: None,
            stop_reason: None,
        };
        let blocked = run_hooks(&block_cfg, &block_ctx);
        assert!(blocked.blocked, "PreToolUse must fail-closed by default");
        let msg = blocked.block_reason.expect("block reason");
        assert!(msg.contains("deny-bash"), "{msg}");
        assert!(msg.contains("blocked-by-policy"), "{msg}");
        assert!(msg.contains("exit 2"), "{msg}");
        assert_eq!(blocked.records[0].outcome, HookOutcome::Blocked);
    }

    #[test]
    fn hook_receives_env_vars_and_scrubs_provider_secrets() {
        let _lock = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let prev = std::env::var_os("OPENROUTER_API_KEY");
        std::env::set_var("OPENROUTER_API_KEY", "sk-must-not-leak-to-hook");
        #[cfg(windows)]
        let script = "echo EVT=%OMO_HOOK_EVENT% SID=%OMO_SESSION_ID% TOOL=%OMO_TOOL_NAME% KEY=%OPENROUTER_API_KEY%";
        #[cfg(not(windows))]
        let script = "echo EVT=$OMO_HOOK_EVENT SID=$OMO_SESSION_ID TOOL=$OMO_TOOL_NAME KEY=$OPENROUTER_API_KEY";
        let mut cfg = HooksConfig::default();
        cfg.push_rule(
            HookEvent::PreToolUse,
            shell_rule("env-check", Some("write"), script, None, None),
        );
        let ctx = HookContext {
            event: HookEvent::PreToolUse,
            session_id: "ses_env_42",
            thread_id: "thr_env_7",
            agent: "sisyphus",
            cwd: &std::env::temp_dir(),
            tool_name: Some("write"),
            tool_input: Some(&json!({"path": "f.txt"})),
            tool_output: None,
            tool_ok: None,
            stop_reason: None,
        };
        let res = run_hooks(&cfg, &ctx);
        match prev {
            Some(v) => std::env::set_var("OPENROUTER_API_KEY", v),
            None => std::env::remove_var("OPENROUTER_API_KEY"),
        }
        assert!(!res.blocked);
        let reason = &res.records[0].reason;
        assert!(reason.contains("EVT=PreToolUse"), "{reason}");
        assert!(reason.contains("SID=ses_env_42"), "{reason}");
        assert!(reason.contains("TOOL=write"), "{reason}");
        assert!(!reason.contains("sk-must-not-leak-to-hook"), "{reason}");
    }

    #[test]
    fn spawn_failure_and_timeout_fail_closed_on_pre_tool_use() {
        let dir = std::env::temp_dir();
        let mut spawn_cfg = HooksConfig::default();
        spawn_cfg.push_rule(
            HookEvent::PreToolUse,
            HookRule {
                name: Some("missing-bin".into()),
                matcher: None,
                command: "omo-nonexistent-hook-binary-xyz".into(),
                args: Vec::new(),
                timeout_ms: Some(1000),
                fail_open: None,
            },
        );
        let ctx = HookContext {
            event: HookEvent::PreToolUse,
            session_id: "ses_t",
            thread_id: "thr_t",
            agent: "sisyphus",
            cwd: &dir,
            tool_name: Some("bash"),
            tool_input: None,
            tool_output: None,
            tool_ok: None,
            stop_reason: None,
        };
        let spawn_res = run_hooks(&spawn_cfg, &ctx);
        assert!(spawn_res.blocked);
        assert_eq!(spawn_res.records[0].outcome, HookOutcome::SpawnError);

        #[cfg(windows)]
        let sleep_script = "ping -n 6 127.0.0.1 >nul";
        #[cfg(not(windows))]
        let sleep_script = "sleep 5";
        let mut to_cfg = HooksConfig::default();
        to_cfg.push_rule(
            HookEvent::PreToolUse,
            shell_rule("slow-hook", Some("bash"), sleep_script, Some(150), None),
        );
        let start = Instant::now();
        let to_res = run_hooks(&to_cfg, &ctx);
        assert!(to_res.blocked);
        assert_eq!(to_res.records[0].outcome, HookOutcome::TimedOut);
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "hook timeout waited too long: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn fail_open_records_failure_without_blocking() {
        #[cfg(windows)]
        let script = "echo nonfatal 1>&2 & exit /b 3";
        #[cfg(not(windows))]
        let script = "echo nonfatal >&2; exit 3";
        let mut cfg = HooksConfig::default();
        cfg.push_rule(
            HookEvent::PreToolUse,
            shell_rule("warn-only", Some("read"), script, None, Some(true)),
        );
        let ctx = HookContext {
            event: HookEvent::PreToolUse,
            session_id: "ses_fo",
            thread_id: "thr_fo",
            agent: "sisyphus",
            cwd: &std::env::temp_dir(),
            tool_name: Some("read"),
            tool_input: None,
            tool_output: None,
            tool_ok: None,
            stop_reason: None,
        };
        let res = run_hooks(&cfg, &ctx);
        assert!(!res.blocked);
        assert_eq!(res.records[0].outcome, HookOutcome::FailedFailOpen);
        assert_eq!(res.records[0].exit_code, Some(3));
        assert!(res.records[0].reason.contains("nonfatal"));
    }

    #[test]
    fn hook_log_ring_buffer_caps_records_and_keeps_totals() {
        let mut log = HookLog::default();
        for i in 0..(MAX_HOOK_RECORDS + 25) {
            log.record(HookExecutionRecord {
                event: HookEvent::PreToolUse,
                rule_name: format!("r{i}"),
                matcher: None,
                tool_name: Some("read".into()),
                session_id: "s".into(),
                exit_code: Some(0),
                outcome: HookOutcome::Allowed,
                blocked: false,
                fail_open: false,
                duration_ms: 1,
                reason: String::new(),
                at_unix: 0,
            });
        }
        assert_eq!(log.len(), MAX_HOOK_RECORDS);
        assert_eq!(log.total_runs, (MAX_HOOK_RECORDS + 25) as u64);
        assert_eq!(log.total_allowed, (MAX_HOOK_RECORDS + 25) as u64);
        assert_eq!(log.recent(1)[0].rule_name, format!("r{}", MAX_HOOK_RECORDS + 24));
    }

    #[test]
    fn parse_hooks_accepts_pascal_and_snake_case_keys() {
        let v = json!({
            "[native]": {
                "hooks": {
                    "PreToolUse": [
                        {"name": "p1", "matcher": "bash", "command": "echo", "args": ["ok"]}
                    ]
                }
            },
            "hooks": {
                "session_start": [
                    {"name": "s1", "command": "echo"}
                ],
                "Stop": [
                    {"name": "st1", "command": "echo", "fail_open": false}
                ]
            }
        });
        let (cfg, notes) = parse_hooks_from_config(&v);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(cfg.pre_tool_use.len(), 1);
        assert_eq!(cfg.pre_tool_use[0].name.as_deref(), Some("p1"));
        assert_eq!(cfg.session_start.len(), 1);
        assert_eq!(cfg.stop.len(), 1);
        assert_eq!(cfg.stop[0].fail_open, Some(false));
    }

    #[test]
    fn oversized_stdout_and_stderr_do_not_deadlock() {
        #[cfg(windows)]
        let script = "powershell -NoProfile -Command \"$s='A'*131072; [Console]::Out.Write($s); [Console]::Error.Write($s)\"";
        #[cfg(not(windows))]
        let script = "awk 'BEGIN{s=\"\"; for(i=0;i<1024;i++) s=s \"A\"; for(i=0;i<128;i++){print s; print s > \"/dev/stderr\"}}'";
        let mut cfg = HooksConfig::default();
        cfg.push_rule(
            HookEvent::PreToolUse,
            shell_rule("flood", Some("bash"), script, Some(10_000), None),
        );
        let ctx = HookContext {
            event: HookEvent::PreToolUse,
            session_id: "ses_flood",
            thread_id: "thr_flood",
            agent: "sisyphus",
            cwd: &std::env::temp_dir(),
            tool_name: Some("bash"),
            tool_input: Some(&json!({"command": "echo hi"})),
            tool_output: None,
            tool_ok: None,
            stop_reason: None,
        };
        let start = Instant::now();
        let res = run_hooks(&cfg, &ctx);
        assert!(!res.blocked, "flood hook failed: {:?}", res.records);
        assert_eq!(res.records[0].outcome, HookOutcome::Allowed);
        assert!(start.elapsed() < Duration::from_secs(9), "flood hook stalled: {:?}", start.elapsed());
        assert!(res.records[0].reason.len() <= 500, "reason was not bounded: {}", res.records[0].reason.len());
    }

    #[test]
    fn empty_null_and_non_json_hook_stdout_follow_exit_code_contract() {
        for (name, stdout_cmd) in [
            ("empty", ""),
            ("null", "echo null"),
            ("nonjson", "echo not-json-at-all"),
        ] {
            #[cfg(windows)]
            let allow_script = if stdout_cmd.is_empty() {
                "exit /b 0".to_string()
            } else {
                format!("{stdout_cmd} & exit /b 0")
            };
            #[cfg(not(windows))]
            let allow_script = if stdout_cmd.is_empty() {
                "exit 0".to_string()
            } else {
                format!("{stdout_cmd}; exit 0")
            };
            let mut allow_cfg = HooksConfig::default();
            allow_cfg.push_rule(
                HookEvent::PreToolUse,
                shell_rule(name, Some("read"), &allow_script, None, None),
            );
            let ctx = HookContext {
                event: HookEvent::PreToolUse,
                session_id: "ses_stdout",
                thread_id: "thr_stdout",
                agent: "sisyphus",
                cwd: &std::env::temp_dir(),
                tool_name: Some("read"),
                tool_input: None,
                tool_output: None,
                tool_ok: None,
                stop_reason: None,
            };
            let ok = run_hooks(&allow_cfg, &ctx);
            assert!(!ok.blocked, "{name} exit 0 must allow");
            assert_eq!(ok.records[0].outcome, HookOutcome::Allowed);

            #[cfg(windows)]
            let block_script = if stdout_cmd.is_empty() {
                "exit /b 2".to_string()
            } else {
                format!("{stdout_cmd} & exit /b 2")
            };
            #[cfg(not(windows))]
            let block_script = if stdout_cmd.is_empty() {
                "exit 2".to_string()
            } else {
                format!("{stdout_cmd}; exit 2")
            };
            let mut block_cfg = HooksConfig::default();
            block_cfg.push_rule(
                HookEvent::PreToolUse,
                shell_rule(name, Some("read"), &block_script, None, None),
            );
            let denied = run_hooks(&block_cfg, &ctx);
            assert!(denied.blocked, "{name} exit 2 must fail-closed");
            assert_eq!(denied.records[0].outcome, HookOutcome::Blocked);
            assert!(!denied.records[0].reason.is_empty());
        }
    }

    #[test]
    fn secrets_straddling_truncation_boundaries_are_redacted_before_truncation() {
        // A JWT requires all three dot-separated segments to match; truncating before
        // redacting cuts off the third segment and leaks the header+payload prefix.
        let jwt = format!(
            "{}.{}.{}",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "eyJzdWIiOiJzZWNyZXRfdXNlciJ9",
            "sig_tail_99999999"
        );
        let leak_fragment = "eyJhbGciOiJIUzI1Ni";

        // 1) sanitize_reason (400-char boundary)
        let reason_raw = format!("{} {jwt}", "a".repeat(380));
        let sanitized = sanitize_reason(&reason_raw);
        assert!(
            !sanitized.contains(leak_fragment),
            "sanitize_reason leaked truncated JWT fragment: {sanitized}"
        );
        assert!(
            sanitized.contains("[REDACTED]"),
            "sanitize_reason should contain redaction marker: {sanitized}"
        );

        // 2) build_stdin_payload: tool_input_preview (4096 bytes), tool_output (4096 bytes),
        //    stop_reason (400 chars)
        let pad_4k = "b".repeat(4070);
        let tool_input = json!({"payload": format!("{pad_4k} {jwt}")});
        let tool_output = format!("{} {jwt}", "c".repeat(4075));
        let stop_reason = format!("{} {jwt}", "d".repeat(380));
        let dir = std::env::temp_dir();
        let ctx = HookContext {
            event: HookEvent::PostToolUse,
            session_id: "ses_redact_boundary",
            thread_id: "thr_redact_boundary",
            agent: "sisyphus",
            cwd: &dir,
            tool_name: Some("bash"),
            tool_input: Some(&tool_input),
            tool_output: Some(&tool_output),
            tool_ok: Some(true),
            stop_reason: Some(&stop_reason),
        };
        let payload_bytes = build_stdin_payload(&ctx);
        let parsed: Value = serde_json::from_slice(&payload_bytes).expect("valid payload json");

        let preview = parsed["tool_input_preview"].as_str().unwrap();
        assert!(
            !preview.contains(leak_fragment),
            "tool_input_preview leaked truncated JWT fragment: {preview}"
        );
        assert!(preview.contains("[REDACTED]"), "{preview}");

        let out = parsed["tool_output"].as_str().unwrap();
        assert!(
            !out.contains(leak_fragment),
            "tool_output leaked truncated JWT fragment: {out}"
        );
        assert!(out.contains("[REDACTED]"), "{out}");

        let stop = parsed["stop_reason"].as_str().unwrap();
        assert!(
            !stop.contains(leak_fragment),
            "stop_reason leaked truncated JWT fragment: {stop}"
        );
        assert!(stop.contains("[REDACTED]"), "{stop}");
    }
}
