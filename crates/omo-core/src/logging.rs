use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
const MAX_TELEMETRY_RING: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
}

struct Inner {
    file: Option<File>,
    path: Option<String>,
    telemetry_file: Option<File>,
    telemetry_path: Option<String>,
    telemetry_bytes_written: u64,
    telemetry_ring: VecDeque<Value>,
    telemetry_total_events: u64,
    telemetry_total_prompt_tokens: u64,
    telemetry_total_completion_tokens: u64,
    telemetry_total_tokens: u64,
    level: Level,
    ring: VecDeque<String>,
    timings: VecDeque<(String, u64)>,
    bytes_written: u64,
    max_bytes: u64,
    telemetry_max_bytes: u64,
    open_error_reported: bool,
}

static STATE: OnceLock<Mutex<Inner>> = OnceLock::new();

fn env_level() -> Level {
    match std::env::var("OMO_LOG").unwrap_or_default().to_ascii_lowercase().as_str() {
        "error" => Level::Error,
        "warn" => Level::Warn,
        "debug" | "trace" => Level::Debug,
        _ => Level::Info,
    }
}

fn state() -> &'static Mutex<Inner> {
    STATE.get_or_init(|| {
        Mutex::new(Inner {
            file: None,
            path: None,
            telemetry_file: None,
            telemetry_path: None,
            telemetry_bytes_written: 0,
            telemetry_ring: VecDeque::new(),
            telemetry_total_events: 0,
            telemetry_total_prompt_tokens: 0,
            telemetry_total_completion_tokens: 0,
            telemetry_total_tokens: 0,
            level: env_level(),
            ring: VecDeque::new(),
            timings: VecDeque::new(),
            bytes_written: 0,
            max_bytes: MAX_LOG_BYTES,
            telemetry_max_bytes: MAX_LOG_BYTES,
            open_error_reported: false,
        })
    })
}

fn lock_recovering<'a, T>(mutex: &'a Mutex<T>) -> MutexGuard<'a, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn lock_state() -> MutexGuard<'static, Inner> {
    lock_recovering(state())
}

fn stamp() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs();
    let ms = now.subsec_millis();
    let base = crate::util::format_unix(secs);
    let base = base.trim_end_matches('Z').replace(' ', "T");
    format!("{base}.{ms:03}Z")
}

fn sanitize_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.chars() {
        if c == '\r' || c == '\n' || c.is_control() {
            pending_space = true;
        } else {
            if pending_space {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                pending_space = false;
            }
            out.push(c);
        }
    }
    if pending_space && !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

fn note_open_error_once(s: &mut Inner, message: &str) {
    if !s.open_error_reported {
        s.open_error_reported = true;
        eprintln!("omo logging warning: {message}");
    }
}

/// Resolve the default log directory: `OMO_CODE_HOME/logs` -> `OMO_HOME/code/logs` ->
/// `$HOME/.omo/code/logs`, matching `OmoPaths::discover`.
pub fn default_log_dir() -> PathBuf {
    if let Some(code) = std::env::var_os("OMO_CODE_HOME") {
        if !code.is_empty() {
            return PathBuf::from(code).join("logs");
        }
    }
    if let Some(home) = std::env::var_os("OMO_HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join("code").join("logs");
        }
    }
    crate::config::home_dir().join(".omo").join("code").join("logs")
}

static INIT: OnceLock<()> = OnceLock::new();

pub fn init() {
    INIT.get_or_init(|| {
        init_in(&default_log_dir());
    });
}

fn rotate_log(path: &Path, s: &mut Inner) {
    // Drop our own handle before rename so Windows never contends with it.
    s.file = None;
    let rotated = path.with_file_name("omo.log.1");
    let _ = std::fs::remove_file(&rotated);
    let rename_res = std::fs::rename(path, &rotated);
    if let Err(e) = &rename_res {
        note_open_error_once(s, &format!("rotate {}: {e}", path.display()));
        // Avoid retrying the rename on every single log line when another process holds
        // the file open (Windows sharing violation); wait for another 5 MB instead.
        s.max_bytes = s.bytes_written.saturating_add(MAX_LOG_BYTES);
    }
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(file) => {
            s.bytes_written = file.metadata().map(|m| m.len()).unwrap_or(0);
            s.file = Some(file);
        }
        Err(e) => {
            s.file = None;
            note_open_error_once(s, &format!("open {}: {e}", path.display()));
        }
    }
}

pub fn init_in(dir: &Path) {
    let create_res = std::fs::create_dir_all(dir);
    let path = dir.join("omo.log");
    if let Ok(md) = std::fs::metadata(&path) {
        if md.len() > MAX_LOG_BYTES {
            let rotated = dir.join("omo.log.1");
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(&path, &rotated);
        }
    }
    let open_res = OpenOptions::new().create(true).append(true).open(&path);
    let telemetry_file_path = dir.join("telemetry.jsonl");
    let dnt = do_not_track_enabled();
    let telemetry_open_res = if dnt {
        None
    } else {
        if let Ok(md) = std::fs::metadata(&telemetry_file_path) {
            if md.len() > MAX_LOG_BYTES {
                let rotated = dir.join("telemetry.jsonl.1");
                let _ = std::fs::remove_file(&rotated);
                let _ = std::fs::rename(&telemetry_file_path, &rotated);
            }
        }
        Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&telemetry_file_path),
        )
    };
    let mut s = lock_state();
    s.open_error_reported = false;
    s.max_bytes = MAX_LOG_BYTES;
    s.telemetry_max_bytes = MAX_LOG_BYTES;
    s.path = Some(path.display().to_string());
    match open_res {
        Ok(file) => {
            s.bytes_written = file.metadata().map(|m| m.len()).unwrap_or(0);
            s.file = Some(file);
        }
        Err(e) => {
            s.file = None;
            s.bytes_written = 0;
            note_open_error_once(&mut s, &format!("open {}: {e}", path.display()));
        }
    }
    match telemetry_open_res {
        Some(Ok(file)) => {
            s.telemetry_path = Some(telemetry_file_path.display().to_string());
            s.telemetry_bytes_written = file.metadata().map(|m| m.len()).unwrap_or(0);
            s.telemetry_file = Some(file);
        }
        Some(Err(e)) => {
            s.telemetry_path = Some(telemetry_file_path.display().to_string());
            s.telemetry_file = None;
            s.telemetry_bytes_written = 0;
            note_open_error_once(
                &mut s,
                &format!("open {}: {e}", telemetry_file_path.display()),
            );
        }
        None => {
            s.telemetry_path = None;
            s.telemetry_file = None;
            s.telemetry_bytes_written = 0;
        }
    }
    if let Err(e) = create_res {
        note_open_error_once(&mut s, &format!("create {}: {e}", dir.display()));
    }
    s.level = env_level();
}

pub fn enabled(level: Level) -> bool {
    level <= lock_state().level
}

pub fn log(level: Level, cat: &str, msg: &str) {
    let mut s = lock_state();
    if level > s.level {
        return;
    }
    let tag = match level {
        Level::Error => "ERROR",
        Level::Warn => "WARN ",
        Level::Info => "INFO ",
        Level::Debug => "DEBUG",
    };
    let clean_cat = crate::util::redact_secrets(&sanitize_line(cat));
    let clean_msg = crate::util::redact_secrets(&sanitize_line(msg));
    let line = format!("{} {} [{}] {}", stamp(), tag, clean_cat, clean_msg);
    if s.ring.len() >= 600 {
        s.ring.pop_front();
    }
    s.ring.push_back(line.clone());
    if s.file.is_some() && s.max_bytes > 0 && s.bytes_written >= s.max_bytes {
        if let Some(path) = s.path.clone() {
            rotate_log(Path::new(&path), &mut s);
        }
    }
    if let Some(f) = s.file.as_mut() {
        match writeln!(f, "{line}") {
            Ok(()) => s.bytes_written = s.bytes_written.saturating_add(line.len() as u64 + 1),
            Err(e) => note_open_error_once(&mut s, &format!("write log: {e}")),
        }
    }
}

pub fn error(cat: &str, msg: impl AsRef<str>) {
    log(Level::Error, cat, msg.as_ref());
}

pub fn warn(cat: &str, msg: impl AsRef<str>) {
    log(Level::Warn, cat, msg.as_ref());
}

pub fn info(cat: &str, msg: impl AsRef<str>) {
    log(Level::Info, cat, msg.as_ref());
}

pub fn debug(cat: &str, msg: impl AsRef<str>) {
    log(Level::Debug, cat, msg.as_ref());
}

pub fn timed(cat: &str, label: &str, ms: u64) {
    {
        let mut s = lock_state();
        if s.timings.len() >= 240 {
            s.timings.pop_front();
        }
        s.timings.push_back((label.to_string(), ms));
    }
    debug(cat, format!("{label} took {ms}ms"));
}

pub fn slow(cat: &str, label: &str, ms: u64, threshold_ms: u64) {
    timed(cat, label, ms);
    if ms >= threshold_ms {
        warn(cat, format!("SLOW {label}: {ms}ms (threshold {threshold_ms}ms)"));
    }
}

pub fn recent(n: usize) -> Vec<String> {
    let s = lock_state();
    let len = s.ring.len();
    s.ring.iter().skip(len.saturating_sub(n)).cloned().collect()
}

pub fn recent_timings(n: usize) -> Vec<String> {
    let s = lock_state();
    let len = s.timings.len();
    s.timings
        .iter()
        .skip(len.saturating_sub(n))
        .map(|(label, ms)| format!("{label}: {ms}ms"))
        .collect()
}

pub fn log_path() -> Option<String> {
    lock_state().path.clone()
}

pub fn telemetry_path() -> Option<String> {
    lock_state().telemetry_path.clone()
}

fn dnt_value_enabled(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Returns true when `DO_NOT_TRACK` opts out of tracking (zero local or remote telemetry).
pub fn do_not_track_enabled() -> bool {
    std::env::var_os("DO_NOT_TRACK")
        .map(|v| dnt_value_enabled(&v.to_string_lossy()))
        .unwrap_or(false)
}

fn redact_json_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(crate::util::redact_secrets(&sanitize_line(s))),
        Value::Array(items) => Value::Array(items.iter().map(redact_json_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, val)| (k.clone(), redact_json_value(val)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn rotate_telemetry(path: &Path, s: &mut Inner) {
    // Drop our own handle before rename so Windows never contends with it.
    s.telemetry_file = None;
    let rotated = path.with_file_name("telemetry.jsonl.1");
    let _ = std::fs::remove_file(&rotated);
    if let Err(e) = std::fs::rename(path, &rotated) {
        note_open_error_once(s, &format!("rotate {}: {e}", path.display()));
        // Back off independently from omo.log when another process holds telemetry.jsonl open.
        s.telemetry_max_bytes = s.telemetry_bytes_written.saturating_add(MAX_LOG_BYTES);
    }
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(file) => {
            s.telemetry_bytes_written = file.metadata().map(|m| m.len()).unwrap_or(0);
            s.telemetry_file = Some(file);
        }
        Err(e) => {
            s.telemetry_file = None;
            note_open_error_once(s, &format!("open {}: {e}", path.display()));
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetrySummary {
    pub path: Option<String>,
    pub total_events: u64,
    pub total_prompt_tokens: u64,
    pub total_completion_tokens: u64,
    pub total_tokens: u64,
    pub do_not_track: bool,
    pub remote_upload: bool,
}

impl TelemetrySummary {
    pub fn summary_line(&self) -> String {
        format!(
            "events={} tokens={} (in={} out={}) dnt={} remote_upload={}",
            self.total_events,
            self.total_tokens,
            self.total_prompt_tokens,
            self.total_completion_tokens,
            self.do_not_track,
            self.remote_upload
        )
    }
}

/// Record a local-only, secret-redacted JSONL telemetry event.
/// Short-circuits when `DO_NOT_TRACK` is enabled: nothing is buffered, counted, or written.
/// Otherwise stamps `remote_upload: false` and `do_not_track: false`; performs zero network IO.
pub fn record_telemetry(event: &str, payload: Value) {
    if do_not_track_enabled() {
        return;
    }
    let clean_event = crate::util::redact_secrets(&sanitize_line(event));
    let mut obj = serde_json::Map::new();
    obj.insert("ts".to_string(), json!(stamp()));
    obj.insert("event".to_string(), json!(clean_event));
    obj.insert("do_not_track".to_string(), json!(false));
    obj.insert("remote_upload".to_string(), json!(false));
    let redacted = redact_json_value(&payload);
    if let Value::Object(map) = redacted {
        for (k, v) in map {
            if k == "remote_upload" || k == "do_not_track" || k == "ts" || k == "event" {
                continue;
            }
            obj.insert(k, v);
        }
    } else if !redacted.is_null() {
        obj.insert("data".to_string(), redacted);
    }
    let prompt_toks = obj.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
    let completion_toks = obj
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total_toks = obj.get("total_tokens").and_then(Value::as_u64).unwrap_or(0);
    let record = Value::Object(obj);
    let line = serde_json::to_string(&record).unwrap_or_default();

    let mut s = lock_state();
    s.telemetry_total_events = s.telemetry_total_events.saturating_add(1);
    s.telemetry_total_prompt_tokens = s.telemetry_total_prompt_tokens.saturating_add(prompt_toks);
    s.telemetry_total_completion_tokens = s
        .telemetry_total_completion_tokens
        .saturating_add(completion_toks);
    s.telemetry_total_tokens = s.telemetry_total_tokens.saturating_add(total_toks);
    if s.telemetry_ring.len() >= MAX_TELEMETRY_RING {
        s.telemetry_ring.pop_front();
    }
    s.telemetry_ring.push_back(record);
    if s.telemetry_file.is_some()
        && s.telemetry_max_bytes > 0
        && s.telemetry_bytes_written >= s.telemetry_max_bytes
    {
        if let Some(path) = s.telemetry_path.clone() {
            rotate_telemetry(Path::new(&path), &mut s);
        }
    }
    if let Some(f) = s.telemetry_file.as_mut() {
        match writeln!(f, "{line}") {
            Ok(()) => {
                s.telemetry_bytes_written = s
                    .telemetry_bytes_written
                    .saturating_add(line.len() as u64 + 1);
            }
            Err(e) => note_open_error_once(&mut s, &format!("write telemetry: {e}")),
        }
    }
}

pub fn recent_telemetry(n: usize) -> Vec<Value> {
    let s = lock_state();
    let len = s.telemetry_ring.len();
    s.telemetry_ring
        .iter()
        .skip(len.saturating_sub(n))
        .cloned()
        .collect()
}

pub fn telemetry_summary() -> TelemetrySummary {
    let s = lock_state();
    TelemetrySummary {
        path: s.telemetry_path.clone(),
        total_events: s.telemetry_total_events,
        total_prompt_tokens: s.telemetry_total_prompt_tokens,
        total_completion_tokens: s.telemetry_total_completion_tokens,
        total_tokens: s.telemetry_total_tokens,
        do_not_track: do_not_track_enabled(),
        remote_upload: false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LatencyPercentiles {
    pub label: String,
    pub count: usize,
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
}

fn quantile(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (pct * sorted.len() + 99) / 100;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

/// Bounded (last 240 samples) latency distribution grouped by low-cardinality label.
pub fn latency_percentiles() -> Vec<LatencyPercentiles> {
    let s = lock_state();
    let mut by_label: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for (label, ms) in &s.timings {
        by_label.entry(label.clone()).or_default().push(*ms);
    }
    by_label
        .into_iter()
        .map(|(label, mut vals)| {
            vals.sort_unstable();
            LatencyPercentiles {
                count: vals.len(),
                p50: quantile(&vals, 50),
                p95: quantile(&vals, 95),
                p99: quantile(&vals, 99),
                label,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    static LOCK: Mutex<()> = Mutex::new(());

    fn fresh_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "omo-log-test-{}-{}-{}",
            tag,
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    struct DntGuard {
        prev: Option<OsString>,
    }

    impl DntGuard {
        fn set(value: Option<&str>) -> Self {
            let prev = std::env::var_os("DO_NOT_TRACK");
            match value {
                Some(v) => std::env::set_var("DO_NOT_TRACK", v),
                None => std::env::remove_var("DO_NOT_TRACK"),
            }
            Self { prev }
        }
    }

    impl Drop for DntGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => std::env::set_var("DO_NOT_TRACK", v),
                None => std::env::remove_var("DO_NOT_TRACK"),
            }
        }
    }

    #[test]
    fn ring_and_timings_capture_entries() {
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = fresh_dir("ring");
        init_in(&dir);
        info("test", "hello-ring");
        timed("test", "unit-op", 12);
        let lines = recent(50);
        assert!(lines.iter().any(|l| l.contains("hello-ring")));
        let timings = recent_timings(50);
        assert!(timings.iter().any(|t| t.contains("unit-op: 12ms")));
        let text = std::fs::read_to_string(dir.join("omo.log")).unwrap_or_default();
        assert!(text.contains("hello-ring"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poisoned_mutex_recovery_does_not_poison_global_logger_state() {
        let local = Mutex::new(0u32);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = local.lock().expect("lock local mutex");
            panic!("poison the local test mutex on purpose");
        }));
        assert!(outcome.is_err());
        assert!(local.is_poisoned());
        *lock_recovering(&local) = 42;
        assert_eq!(*lock_recovering(&local), 42);
        assert!(
            !state().is_poisoned(),
            "logging tests must never leave the process-global logger mutex poisoned"
        );
    }

    #[test]
    fn default_log_dir_honors_omo_code_home_and_omo_home() {
        let _guard = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev_code = std::env::var_os("OMO_CODE_HOME");
        let prev_home = std::env::var_os("OMO_HOME");
        let base = fresh_dir("env");
        let code = base.join("code-home");
        let home = base.join("home");
        std::env::set_var("OMO_CODE_HOME", &code);
        std::env::set_var("OMO_HOME", &home);
        assert_eq!(default_log_dir(), code.join("logs"));
        std::env::remove_var("OMO_CODE_HOME");
        assert_eq!(default_log_dir(), home.join("code").join("logs"));
        match prev_code {
            Some(v) => std::env::set_var("OMO_CODE_HOME", v),
            None => std::env::remove_var("OMO_CODE_HOME"),
        }
        match prev_home {
            Some(v) => std::env::set_var("OMO_HOME", v),
            None => std::env::remove_var("OMO_HOME"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn writes_single_iso_timestamp_strips_controls_and_redacts() {
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = fresh_dir("format");
        init_in(&dir);
        info("test", "first line\r\nFAKE-LINE sk-secret-123456");
        let text = std::fs::read_to_string(dir.join("omo.log")).unwrap_or_default();
        // Concurrent unit tests (e.g. hooks::tests) share the global logger file; scope assertions to our entry.
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("first line") || l.contains("FAKE-LINE"))
            .collect();
        assert_eq!(lines.len(), 1, "control characters must not inject log lines: {lines:?}");
        let line = lines[0];
        let ts = line.split_whitespace().next().unwrap_or_default();
        assert_eq!(ts.len(), 24, "timestamp should be YYYY-MM-DDTHH:MM:SS.mmmZ: {ts}");
        assert_eq!(ts.matches('T').count(), 1, "timestamp doubled: {ts}");
        assert_eq!(ts.matches('Z').count(), 1, "timestamp doubled: {ts}");
        assert!(ts.ends_with('Z'), "{ts}");
        assert!(line.contains("first line FAKE-LINE"), "{line}");
        assert!(!line.contains("sk-secret-123456"), "{line}");
        assert!(line.contains("REDACTED"), "{line}");
        assert!(!line.contains('\r'), "{line}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_mid_session_when_threshold_is_crossed() {
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = fresh_dir("rotate");
        init_in(&dir);
        {
            let mut s = lock_state();
            s.max_bytes = 512;
        }
        for i in 0..40 {
            info("test", format!("rotation-entry-{i:03} {}", "x".repeat(60)));
        }
        let rotated = dir.join("omo.log.1");
        assert!(rotated.is_file(), "mid-session rotation did not create omo.log.1");
        assert!(std::fs::metadata(&rotated).map(|m| m.len()).unwrap_or(0) >= 512);
        let active = std::fs::metadata(dir.join("omo.log")).map(|m| m.len()).unwrap_or(0);
        assert!(active < 1024, "active log did not reset after rotation: {active}");
        {
            let mut s = lock_state();
            s.max_bytes = MAX_LOG_BYTES;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn latency_percentiles_are_bounded_and_quantile_accurate() {
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        {
            let mut s = lock_state();
            s.timings.clear();
        }
        for v in 1..=100u64 {
            timed("test", "op", v);
        }
        let summary = latency_percentiles();
        let op = summary.iter().find(|s| s.label == "op").expect("op label");
        assert_eq!(op.count, 100);
        assert_eq!(op.p50, 50);
        assert_eq!(op.p95, 95);
        assert_eq!(op.p99, 99);
        for _ in 0..300 {
            timed("test", "cap-op", 7);
        }
        let summary = latency_percentiles();
        let capped = summary.iter().find(|s| s.label == "cap-op").expect("cap-op label");
        assert!(capped.count <= 240, "timing ring must stay bounded: {}", capped.count);
        let total: usize = summary.iter().map(|s| s.count).sum();
        assert!(total <= 240, "timing ring total must stay bounded: {total}");
        let _ = recent(1);
    }

    #[test]
    fn do_not_track_truth_table_covers_opt_out_and_tracking_values() {
        for value in ["1", "true", "TRUE", " True ", "yes", "YES", "on", " ON "] {
            assert!(dnt_value_enabled(value), "expected opt-out for {value:?}");
        }
        for value in [
            "", "   ", "0", "false", "no", "off", "2", "enabled", "truthy", "y", "n",
            "1.0",
        ] {
            assert!(!dnt_value_enabled(value), "expected tracking allowed for {value:?}");
        }
    }

    #[test]
    fn do_not_track_enabled_reads_trimmed_env_and_unset_is_false() {
        let _env = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        {
            let _dnt = DntGuard::set(Some(" TRUE "));
            assert!(do_not_track_enabled());
        }
        {
            let _dnt = DntGuard::set(None);
            assert!(!do_not_track_enabled());
        }
        {
            let _dnt = DntGuard::set(Some("0"));
            assert!(!do_not_track_enabled());
        }
    }

    #[test]
    fn jsonl_telemetry_redacts_secrets_when_tracking_enabled() {
        let _env = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _dnt = DntGuard::set(Some("0"));
        let dir = fresh_dir("telemetry");
        init_in(&dir);
        let before = telemetry_summary().total_tokens;
        record_telemetry(
            "turn_complete",
            json!({
                "session_id": "ses_tel",
                "prompt_tokens": 11,
                "completion_tokens": 7,
                "total_tokens": 18,
                "note": "key sk-secret-telemetry-9999",
                "remote_upload": true,
            }),
        );
        let text = std::fs::read_to_string(dir.join("telemetry.jsonl")).unwrap();
        let parsed: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("valid jsonl"))
            .collect();
        let event = parsed
            .iter()
            .find(|v| v["session_id"] == "ses_tel")
            .expect("recorded telemetry event");
        assert_eq!(event["event"], "turn_complete");
        assert_eq!(event["do_not_track"], false);
        assert_eq!(event["remote_upload"], false, "remote_upload must never be spoofed");
        assert_eq!(event["total_tokens"], 18);
        let serialized = serde_json::to_string(event).unwrap();
        assert!(!serialized.contains("sk-secret-telemetry-9999"), "{serialized}");
        assert!(serialized.contains("REDACTED"), "{serialized}");
        let summary = telemetry_summary();
        assert!(!summary.do_not_track);
        assert!(!summary.remote_upload);
        assert_eq!(summary.path, Some(dir.join("telemetry.jsonl").display().to_string()));
        assert!(summary.total_tokens >= before + 18);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_telemetry_short_circuits_under_do_not_track() {
        let _env = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _dnt = DntGuard::set(Some("1"));
        let dir = fresh_dir("dnt-short-circuit");
        init_in(&dir);
        assert!(
            !dir.join("telemetry.jsonl").exists(),
            "init_in must not create telemetry.jsonl when DO_NOT_TRACK is enabled"
        );
        let before = {
            let s = lock_state();
            (
                s.telemetry_total_events,
                s.telemetry_total_tokens,
                s.telemetry_ring.len(),
            )
        };
        record_telemetry(
            "turn_complete",
            json!({
                "session_id": "ses_dnt",
                "prompt_tokens": 11,
                "completion_tokens": 7,
                "total_tokens": 18,
            }),
        );
        let after = {
            let s = lock_state();
            (
                s.telemetry_total_events,
                s.telemetry_total_tokens,
                s.telemetry_ring.len(),
            )
        };
        assert_eq!(
            after, before,
            "DO_NOT_TRACK must not record events or grow telemetry counters/ring"
        );
        assert!(
            !dir.join("telemetry.jsonl").exists(),
            "DO_NOT_TRACK must not create telemetry.jsonl"
        );
        assert!(
            telemetry_path().is_none(),
            "DO_NOT_TRACK must not arm telemetry path: {:?}",
            telemetry_path()
        );
        let summary = telemetry_summary();
        assert!(summary.do_not_track);
        assert!(!summary.remote_upload);
        assert_eq!(summary.total_events, before.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn do_not_track_leaves_existing_telemetry_file_untouched() {
        let _env = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _dnt = DntGuard::set(Some("1"));
        let dir = fresh_dir("dnt-existing");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("telemetry.jsonl");
        let original = "{\"event\":\"preexisting\"}\n";
        std::fs::write(&path, original).unwrap();
        init_in(&dir);
        record_telemetry("evt", json!({"total_tokens": 42}));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original,
            "DO_NOT_TRACK must not modify an existing telemetry file"
        );
        assert!(telemetry_path().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telemetry_rotates_mid_session_and_uncreatable_dir_falls_back_cleanly() {
        let _env = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _dnt = DntGuard::set(Some("0"));
        let dir = fresh_dir("tel-rotate");
        init_in(&dir);
        {
            let mut s = lock_state();
            s.telemetry_max_bytes = 512;
        }
        for i in 0..20 {
            record_telemetry("evt", json!({"i": i, "pad": "y".repeat(60)}));
        }
        let rotated = dir.join("telemetry.jsonl.1");
        assert!(rotated.is_file(), "telemetry rotation did not create telemetry.jsonl.1");
        assert!(std::fs::metadata(&rotated).map(|m| m.len()).unwrap_or(0) >= 512);
        let active = std::fs::metadata(dir.join("telemetry.jsonl")).map(|m| m.len()).unwrap_or(0);
        assert!(active < 1024, "active telemetry.jsonl did not reset after rotation: {active}");

        // Place a non-empty directory at telemetry.jsonl.1 so rename fails portably on Windows + Linux.
        let _ = std::fs::remove_file(&rotated);
        std::fs::create_dir_all(rotated.join("busy")).unwrap();
        std::fs::write(rotated.join("busy").join("keep"), b"x").unwrap();
        {
            let mut s = lock_state();
            s.open_error_reported = false;
            s.telemetry_bytes_written = 1024;
            s.telemetry_max_bytes = 512;
            s.max_bytes = 777;
        }
        record_telemetry("locked_evt", json!({"pad": "z".repeat(30)}));
        {
            let s = lock_state();
            assert!(
                s.open_error_reported,
                "rotate_telemetry swallowed rename failure instead of reporting it"
            );
            assert!(
                s.telemetry_max_bytes > 1024,
                "rotate_telemetry must back off after rename failure: {}",
                s.telemetry_max_bytes
            );
            assert_eq!(
                s.max_bytes, 777,
                "log max_bytes must stay decoupled from telemetry rotation backoff"
            );
        }

        // Uncreatable directory (parent path is a regular file) must not panic and keeps ring working.
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"file").unwrap();
        let before = telemetry_summary().total_events;
        init_in(&blocker.join("nested"));
        assert!(lock_state().file.is_none());
        assert!(lock_state().telemetry_file.is_none());
        info("test", "ring-survives-bad-dir");
        record_telemetry("ring_evt", json!({"ok": true}));
        assert!(recent(20).iter().any(|l| l.contains("ring-survives-bad-dir")));
        assert!(telemetry_summary().total_events > before);

        {
            let mut s = lock_state();
            s.max_bytes = MAX_LOG_BYTES;
            s.telemetry_max_bytes = MAX_LOG_BYTES;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_in_rotates_oversized_telemetry_on_startup() {
        let _env = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _dnt = DntGuard::set(Some("0"));
        let dir = fresh_dir("tel-startup-rotate");
        std::fs::create_dir_all(&dir).unwrap();
        let telemetry_file = dir.join("telemetry.jsonl");
        let oversized = usize::try_from(MAX_LOG_BYTES).expect("MAX_LOG_BYTES fits usize") + 16;
        std::fs::write(&telemetry_file, vec![b'x'; oversized]).unwrap();
        init_in(&dir);
        let rotated = dir.join("telemetry.jsonl.1");
        assert!(rotated.is_file(), "startup rotation did not create telemetry.jsonl.1");
        assert!(std::fs::metadata(&rotated).map(|m| m.len()).unwrap_or(0) > MAX_LOG_BYTES);
        let active = std::fs::metadata(&telemetry_file).map(|m| m.len()).unwrap_or(u64::MAX);
        assert!(
            active < 1024,
            "active telemetry.jsonl did not reset after startup rotation: {active}"
        );
        assert_eq!(telemetry_path(), Some(telemetry_file.display().to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telemetry_ring_is_bounded_to_max_telemetry_ring() {
        let _env = crate::util::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _dnt = DntGuard::set(Some("0"));
        let dir = fresh_dir("tel-ring-cap");
        init_in(&dir);
        let before_events = telemetry_summary().total_events;
        {
            let mut s = lock_state();
            s.telemetry_ring.clear();
        }
        let pushes = MAX_TELEMETRY_RING + 15;
        for i in 0..pushes {
            record_telemetry("ring_cap", json!({"i": i}));
        }
        let ring = recent_telemetry(MAX_TELEMETRY_RING * 2);
        assert_eq!(ring.len(), MAX_TELEMETRY_RING, "telemetry ring must stay bounded");
        let expected_events = u64::try_from(pushes).expect("pushes fits u64");
        assert!(
            telemetry_summary().total_events >= before_events + expected_events,
            "telemetry counters must account for every recorded event"
        );
        assert!(
            ring.iter().any(|v| v["i"] == json!(pushes - 1)),
            "most recent telemetry event must be retained"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
