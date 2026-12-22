//! Session- and tool-agnostic `mailbox_v1` Inbox / Outbox store.
//!
//! Any harness, IDE, CLI, script, or agent session (`turing`, `moorefsm`,
//! `antigravity`, `opencode`, `claude`, `codex`, `cli`, or custom) can drop,
//! inspect, claim, acknowledge, or fail envelopes under `$LANGMATTER_MAILBOX_DIR`
//! (default `~/.langmatter/mailbox/`) without being coupled to an `omo` thread ID
//! or any single tool.

use crate::util;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAILBOX_VERSION: &str = "mailbox_v1";
pub const MAILBOX_DIR_ENV: &str = "LANGMATTER_MAILBOX_DIR";
pub const DEFAULT_TTL_SEC: u64 = 86_400;
const MAX_ID_LEN: usize = 80;
const MAX_POINTERS: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct MailboxParty {
    pub harness: String,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct MailboxTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MailboxKind {
    #[default]
    Task,
    Event,
    Reply,
    Handoff,
    Alert,
}

impl MailboxKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MailboxKind::Task => "task",
            MailboxKind::Event => "event",
            MailboxKind::Reply => "reply",
            MailboxKind::Handoff => "handoff",
            MailboxKind::Alert => "alert",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "event" => MailboxKind::Event,
            "reply" => MailboxKind::Reply,
            "handoff" => MailboxKind::Handoff,
            "alert" => MailboxKind::Alert,
            _ => MailboxKind::Task,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MailboxStatus {
    #[default]
    Queued,
    Claimed,
    Acked,
    Failed,
}

impl MailboxStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            MailboxStatus::Queued => "queued",
            MailboxStatus::Claimed => "claimed",
            MailboxStatus::Acked => "acked",
            MailboxStatus::Failed => "failed",
        }
    }
}

fn default_version() -> String {
    MAILBOX_VERSION.to_string()
}

fn default_ttl() -> u64 {
    DEFAULT_TTL_SEC
}

/// Format Unix seconds as RFC3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`, zero external deps).
pub fn format_utc_iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Howard Hinnant civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MailboxEnvelope {
    #[serde(default = "default_version")]
    pub version: String,
    pub id: String,
    pub created_at: String,
    pub from: MailboxParty,
    #[serde(default)]
    pub to: MailboxTarget,
    #[serde(default)]
    pub kind: MailboxKind,
    #[serde(default)]
    pub topic: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub pointers: Vec<String>,
    #[serde(default)]
    pub status: MailboxStatus,
    #[serde(default = "default_ttl")]
    pub ttl_sec: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
}

impl MailboxEnvelope {
    pub fn new(
        from: MailboxParty,
        to: MailboxTarget,
        kind: MailboxKind,
        topic: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            version: MAILBOX_VERSION.to_string(),
            id: util::unique_id("msg"),
            created_at: format_utc_iso(util::now_unix()),
            from,
            to,
            kind,
            topic: topic.into(),
            reply_to: None,
            body: body.into(),
            pointers: Vec::new(),
            status: MailboxStatus::Queued,
            ttl_sec: DEFAULT_TTL_SEC,
            failure_reason: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MailboxFilter {
    pub harness: Option<String>,
    pub actor: Option<String>,
    pub channel: Option<String>,
    pub session_id: Option<String>,
    pub status: Option<MailboxStatus>,
    pub include_wildcards: bool,
}

impl MailboxFilter {
    pub fn all() -> Self {
        Self {
            include_wildcards: true,
            ..Default::default()
        }
    }

    pub fn for_harness(harness: impl Into<String>) -> Self {
        Self {
            harness: Some(harness.into()),
            include_wildcards: true,
            ..Default::default()
        }
    }

    fn field_matches(want: &Option<String>, actual: &Option<String>, allow_wild: bool) -> bool {
        let Some(w) = want.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != "*") else {
            return true;
        };
        match actual.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => allow_wild,
            Some("*") => allow_wild,
            Some(a) => a.eq_ignore_ascii_case(w),
        }
    }

    pub fn matches(&self, env: &MailboxEnvelope) -> bool {
        if let Some(st) = self.status {
            if env.status != st {
                return false;
            }
        }
        Self::field_matches(&self.harness, &env.to.harness, self.include_wildcards)
            && Self::field_matches(&self.actor, &env.to.actor, self.include_wildcards)
            && Self::field_matches(&self.channel, &env.to.channel, self.include_wildcards)
            && Self::field_matches(&self.session_id, &env.to.session_id, self.include_wildcards)
    }
}

pub fn is_valid_message_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return false;
    }
    if id == "." || id == ".." || id.contains("..") || id.starts_with('.') {
        return false;
    }
    if id.ends_with('.') || id.ends_with(' ') {
        return false;
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    let stem = id.split('.').next().unwrap_or(id).to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn default_mailbox_dir() -> PathBuf {
    if let Ok(raw) = std::env::var(MAILBOX_DIR_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(".langmatter").join("mailbox");
        }
    }
    std::env::temp_dir().join("langmatter-mailbox")
}

#[derive(Clone, Debug)]
pub struct MailboxStore {
    root: PathBuf,
}

const MAX_ENVELOPE_BYTES: u64 = 1_048_576;

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

struct LockFileGuard(PathBuf);

impl Drop for LockFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl MailboxStore {
    pub fn open_default() -> Self {
        Self::open(default_mailbox_dir())
    }

    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn inbox_dir(&self) -> PathBuf {
        self.root.join("inbox")
    }

    pub fn outbox_dir(&self) -> PathBuf {
        self.root.join("outbox")
    }

    pub fn archive_dir(&self) -> PathBuf {
        self.root.join("archive")
    }

    pub fn deadletter_dir(&self) -> PathBuf {
        self.root.join("deadletter")
    }

    fn ensure_dirs(&self) -> Result<(), String> {
        for dir in [
            self.root.clone(),
            self.inbox_dir(),
            self.outbox_dir(),
            self.archive_dir(),
            self.deadletter_dir(),
        ] {
            if let Ok(meta) = std::fs::symlink_metadata(&dir) {
                if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                    return Err(format!(
                        "mailbox directory {} is a symlink, reparse point, or non-directory",
                        dir.display()
                    ));
                }
            } else {
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("create mailbox dir {}: {e}", dir.display()))?;
            }
        }
        Ok(())
    }

    fn sanitize_opt(opt: Option<String>) -> Option<String> {
        opt.map(|s| util::redact_secrets(s.trim()))
            .filter(|s| !s.is_empty())
    }

    fn sanitize_envelope(mut env: MailboxEnvelope) -> Result<MailboxEnvelope, String> {
        env.version = MAILBOX_VERSION.to_string();
        if env.id.trim().is_empty() {
            env.id = util::unique_id("msg");
        }
        if !is_valid_message_id(&env.id) {
            return Err(format!("invalid mailbox message id '{}'", env.id));
        }
        if env.created_at.trim().is_empty() {
            env.created_at = format_utc_iso(util::now_unix());
        }
        let harness = util::redact_secrets(env.from.harness.trim());
        env.from.harness = if harness.is_empty() { "custom".to_string() } else { harness };
        let actor = util::redact_secrets(env.from.actor.trim());
        env.from.actor = if actor.is_empty() { "anonymous".to_string() } else { actor };
        env.from.session_id = Self::sanitize_opt(env.from.session_id);
        // Never persist raw OS home paths in workspace field.
        env.from.workspace = Self::sanitize_opt(env.from.workspace).map(|w| {
            let p = Path::new(&w);
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| util::redact_secrets(n))
                .filter(|n| !n.is_empty())
                .unwrap_or(w)
        });
        env.to.harness = Self::sanitize_opt(env.to.harness);
        env.to.actor = Self::sanitize_opt(env.to.actor);
        env.to.channel = Self::sanitize_opt(env.to.channel);
        env.to.session_id = Self::sanitize_opt(env.to.session_id);
        env.reply_to = env
            .reply_to
            .take()
            .map(|r| r.trim().to_string())
            .filter(|r| is_valid_message_id(r));
        env.topic = util::redact_secrets(env.topic.trim());
        env.body = util::redact_secrets(env.body.trim());
        env.pointers = env
            .pointers
            .into_iter()
            .take(MAX_POINTERS)
            .map(|p| util::redact_secrets(p.trim()))
            .filter(|p| !p.is_empty())
            .collect();
        env.failure_reason = Self::sanitize_opt(env.failure_reason);
        if env.ttl_sec == 0 {
            env.ttl_sec = DEFAULT_TTL_SEC;
        }
        Ok(env)
    }

    fn write_envelope(path: &Path, env: &MailboxEnvelope) -> Result<(), String> {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if is_symlink_or_reparse(&meta) {
                return Err(format!("refusing to write through symlink {}", path.display()));
            }
        }
        let json = serde_json::to_string_pretty(env)
            .map_err(|e| format!("serialize mailbox envelope: {e}"))?;
        util::atomic_write(path, json.as_bytes())
    }

    fn read_dir_filtered(dir: &Path, filter: &MailboxFilter) -> Vec<MailboxEnvelope> {
        if let Ok(meta) = std::fs::symlink_metadata(dir) {
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                return Vec::new();
            }
        } else {
            return Vec::new();
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() > MAX_ENVELOPE_BYTES {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(env) = serde_json::from_str::<MailboxEnvelope>(&raw) else {
                continue;
            };
            if is_valid_message_id(&env.id) && env.id == stem && filter.matches(&env) {
                items.push(env);
            }
        }
        items.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        items
    }

    /// Persist an envelope atomically into both `outbox/` and `inbox/` so any
    /// harness, session, or tool can immediately consume it from `inbox/` while
    /// preserving the sender's durable record in `outbox/`.
    pub fn send(&self, env: MailboxEnvelope) -> Result<MailboxEnvelope, String> {
        self.ensure_dirs()?;
        let clean = Self::sanitize_envelope(env)?;
        let fname = format!("{}.json", clean.id);
        let outbox_path = self.outbox_dir().join(&fname);
        let inbox_path = self.inbox_dir().join(&fname);
        if outbox_path.exists() || inbox_path.exists() {
            return Err(format!("mailbox message id '{}' already exists", clean.id));
        }
        Self::write_envelope(&outbox_path, &clean)?;
        if let Err(e) = Self::write_envelope(&inbox_path, &clean) {
            let _ = std::fs::remove_file(&outbox_path);
            return Err(e);
        }
        Ok(clean)
    }

    pub fn list_inbox(&self, filter: &MailboxFilter) -> Vec<MailboxEnvelope> {
        Self::read_dir_filtered(&self.inbox_dir(), filter)
    }

    pub fn list_outbox(&self, filter: &MailboxFilter) -> Vec<MailboxEnvelope> {
        Self::read_dir_filtered(&self.outbox_dir(), filter)
    }

    pub fn list_archive(&self, filter: &MailboxFilter) -> Vec<MailboxEnvelope> {
        Self::read_dir_filtered(&self.archive_dir(), filter)
    }

    pub fn unread_count(&self, filter: &MailboxFilter) -> usize {
        self.list_inbox(filter)
            .into_iter()
            .filter(|m| matches!(m.status, MailboxStatus::Queued | MailboxStatus::Claimed))
            .count()
    }

    fn load_inbox_by_id(&self, id: &str) -> Result<(PathBuf, MailboxEnvelope), String> {
        if !is_valid_message_id(id) {
            return Err(format!("invalid mailbox message id '{id}'"));
        }
        let path = self.inbox_dir().join(format!("{id}.json"));
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("message '{id}' not found in inbox: {e}"))?;
        if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() > MAX_ENVELOPE_BYTES {
            return Err(format!("message '{id}' rejected (symlink, non-file, or oversized)"));
        }
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("message '{id}' not found in inbox: {e}"))?;
        let env = serde_json::from_str::<MailboxEnvelope>(&raw)
            .map_err(|e| format!("corrupt message '{id}': {e}"))?;
        if env.id != id {
            return Err(format!(
                "mailbox envelope id '{}' does not match filename '{id}'",
                env.id
            ));
        }
        Ok((path, env))
    }

    fn sync_outbox_status(&self, id: &str, status: MailboxStatus, failure_reason: Option<&str>) {
        if !is_valid_message_id(id) {
            return;
        }
        let out_path = self.outbox_dir().join(format!("{id}.json"));
        let Ok(meta) = std::fs::symlink_metadata(&out_path) else {
            return;
        };
        if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() > MAX_ENVELOPE_BYTES {
            return;
        }
        if let Ok(raw) = std::fs::read_to_string(&out_path) {
            if let Ok(mut out_env) = serde_json::from_str::<MailboxEnvelope>(&raw) {
                if out_env.id == id {
                    out_env.status = status;
                    if let Some(r) = failure_reason {
                        out_env.failure_reason = Some(util::redact_secrets(r));
                    }
                    let _ = Self::write_envelope(&out_path, &out_env);
                }
            }
        }
    }

    pub fn claim(&self, id: &str) -> Result<MailboxEnvelope, String> {
        self.ensure_dirs()?;
        if !is_valid_message_id(id) {
            return Err(format!("invalid mailbox message id '{id}'"));
        }
        let lock_path = self.inbox_dir().join(format!(".{id}.claim.lock"));
        let _lock = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|_| format!("message '{id}' is currently locked by another claimer"))?;
        let _guard = LockFileGuard(lock_path);

        let (path, mut env) = self.load_inbox_by_id(id)?;
        if env.status != MailboxStatus::Queued {
            return Err(format!(
                "message '{id}' is already {} and cannot be claimed",
                env.status.as_str()
            ));
        }
        env.status = MailboxStatus::Claimed;
        Self::write_envelope(&path, &env)?;
        self.sync_outbox_status(id, MailboxStatus::Claimed, None);
        Ok(env)
    }

    pub fn ack(&self, id: &str) -> Result<MailboxEnvelope, String> {
        self.ensure_dirs()?;
        let (inbox_path, mut env) = self.load_inbox_by_id(id)?;
        env.status = MailboxStatus::Acked;
        let archive_path = self.archive_dir().join(format!("{id}.json"));
        Self::write_envelope(&archive_path, &env)?;
        if let Err(e) = std::fs::remove_file(&inbox_path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("remove inbox file {}: {e}", inbox_path.display()));
            }
        }
        self.sync_outbox_status(id, MailboxStatus::Acked, None);
        Ok(env)
    }

    pub fn fail(&self, id: &str, reason: &str) -> Result<MailboxEnvelope, String> {
        self.ensure_dirs()?;
        let (inbox_path, mut env) = self.load_inbox_by_id(id)?;
        let cleaned = util::redact_secrets(reason.trim());
        env.status = MailboxStatus::Failed;
        env.failure_reason = if cleaned.is_empty() {
            None
        } else {
            Some(cleaned.clone())
        };
        let dl_path = self.deadletter_dir().join(format!("{id}.json"));
        Self::write_envelope(&dl_path, &env)?;
        if let Err(e) = std::fs::remove_file(&inbox_path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("remove inbox file {}: {e}", inbox_path.display()));
            }
        }
        self.sync_outbox_status(id, MailboxStatus::Failed, env.failure_reason.as_deref());
        Ok(env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(label: &str) -> (PathBuf, MailboxStore) {
        let dir = std::env::temp_dir().join(format!(
            "omo-mailbox-test-{label}-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = MailboxStore::open(&dir);
        (dir, store)
    }

    #[test]
    fn roundtrip_send_filter_claim_ack_is_session_and_tool_agnostic() {
        let (dir, store) = temp_store("roundtrip");
        let env = MailboxEnvelope::new(
            MailboxParty {
                harness: "turing".into(),
                actor: "sisyphus".into(),
                session_id: None,
                workspace: Some("/repo/app".into()),
            },
            MailboxTarget {
                harness: Some("moorefsm".into()),
                actor: Some("debugger".into()),
                channel: Some("release".into()),
                session_id: None,
            },
            MailboxKind::Task,
            "Verify state transition",
            "Run liveness check on checkout.co",
        );
        let saved = store.send(env).expect("send succeeds");
        assert_eq!(saved.version, MAILBOX_VERSION);
        assert_eq!(saved.status, MailboxStatus::Queued);

        // Visible to moorefsm and wildcard queries, not to unrelated harness filter
        let moore_inbox = store.list_inbox(&MailboxFilter::for_harness("moorefsm"));
        assert_eq!(moore_inbox.len(), 1);
        assert_eq!(moore_inbox[0].id, saved.id);
        let claude_only = store.list_inbox(&MailboxFilter {
            harness: Some("claude".into()),
            include_wildcards: false,
            ..Default::default()
        });
        assert!(claude_only.is_empty());

        // Claim updates inbox + outbox
        let claimed = store.claim(&saved.id).expect("claim");
        assert_eq!(claimed.status, MailboxStatus::Claimed);
        assert_eq!(store.list_outbox(&MailboxFilter::all())[0].status, MailboxStatus::Claimed);

        // Ack moves inbox -> archive and syncs outbox
        let acked = store.ack(&saved.id).expect("ack");
        assert_eq!(acked.status, MailboxStatus::Acked);
        assert!(store.list_inbox(&MailboxFilter::all()).is_empty());
        assert_eq!(store.list_archive(&MailboxFilter::all()).len(), 1);
        assert_eq!(store.list_outbox(&MailboxFilter::all())[0].status, MailboxStatus::Acked);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn send_redacts_secrets_before_persisting() {
        let (dir, store) = temp_store("redact");
        let fake_key = format!("sk-or-v1-{}", "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6");
        let env = MailboxEnvelope::new(
            MailboxParty {
                harness: "cli".into(),
                actor: "script".into(),
                session_id: None,
                workspace: None,
            },
            MailboxTarget::default(),
            MailboxKind::Alert,
            format!("Leak test {fake_key}"),
            format!("Authorization: Bearer {fake_key}"),
        );
        let saved = store.send(env).expect("send");
        assert!(!saved.topic.contains(&fake_key));
        assert!(!saved.body.contains(&fake_key));
        let disk = std::fs::read_to_string(store.inbox_dir().join(format!("{}.json", saved.id)))
            .expect("read disk");
        assert!(!disk.contains(&fake_key));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_traversal_and_reserved_windows_ids() {
        assert!(!is_valid_message_id(""));
        assert!(!is_valid_message_id("../evil"));
        assert!(!is_valid_message_id("a/b"));
        assert!(!is_valid_message_id("a\\b"));
        assert!(!is_valid_message_id("foo:bar"));
        assert!(!is_valid_message_id("CON"));
        assert!(!is_valid_message_id("nul.json"));
        assert!(!is_valid_message_id("trailing."));
        assert!(is_valid_message_id("msg_1797890000_ab12"));

        let (dir, store) = temp_store("invalid_id");
        let mut env = MailboxEnvelope::new(
            MailboxParty {
                harness: "cli".into(),
                actor: "u".into(),
                session_id: None,
                workspace: None,
            },
            MailboxTarget::default(),
            MailboxKind::Event,
            "t",
            "b",
        );
        env.id = "../escape".into();
        assert!(store.send(env).is_err());
        assert!(store.claim("../escape").is_err());
        assert!(store.ack("CON").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fail_moves_envelope_to_deadletter_and_records_reason() {
        let (dir, store) = temp_store("deadletter");
        let env = MailboxEnvelope::new(
            MailboxParty {
                harness: "moorefsm".into(),
                actor: "watcher".into(),
                session_id: None,
                workspace: None,
            },
            MailboxTarget::default(),
            MailboxKind::Event,
            "Gate failed",
            "Build check failed",
        );
        let saved = store.send(env).expect("send");
        let failed = store.fail(&saved.id, "timed out waiting").expect("fail");
        assert_eq!(failed.status, MailboxStatus::Failed);
        assert_eq!(failed.failure_reason.as_deref(), Some("timed out waiting"));
        assert!(store.list_inbox(&MailboxFilter::all()).is_empty());
        assert!(store.deadletter_dir().join(format!("{}.json", saved.id)).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_double_claim_duplicate_id_and_mismatched_filename_stem() {
        let (dir, store) = temp_store("hardening");
        let env = MailboxEnvelope::new(
            MailboxParty {
                harness: "turing".into(),
                actor: "sisyphus".into(),
                session_id: None,
                workspace: Some(r"C:\Users\secret-user\Projects\repo-name".into()),
            },
            MailboxTarget::default(),
            MailboxKind::Task,
            "Dedup test",
            "Body",
        );
        let saved = store.send(env.clone()).expect("first send ok");
        // Workspace basename only — never persists full home path
        assert_eq!(saved.from.workspace.as_deref(), Some("repo-name"));
        // Duplicate explicit ID rejected
        let mut dup = env;
        dup.id = saved.id.clone();
        assert!(store.send(dup).is_err());
        // Double claim rejected
        assert!(store.claim(&saved.id).is_ok());
        assert!(store.claim(&saved.id).is_err());
        // Mismatched filename stem vs env.id ignored on list & rejected on claim
        let mut spoof = saved.clone();
        spoof.id = "msg_spoofed_target".into();
        let spoof_json = serde_json::to_string_pretty(&spoof).unwrap();
        std::fs::write(store.inbox_dir().join("msg_real_file.json"), spoof_json).unwrap();
        assert!(!store
            .list_inbox(&MailboxFilter::all())
            .iter()
            .any(|m| m.id == "msg_spoofed_target"));
        assert!(store.claim("msg_real_file").is_err());
        assert!(!is_valid_message_id(".hidden"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
