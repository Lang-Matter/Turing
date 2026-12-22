use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Apply `CREATE_NO_WINDOW` (`0x0800_0000`) on Windows so GUI hosts never flash consoles.
pub fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Construct a `std::process::Command` with `CREATE_NO_WINDOW` applied on Windows.
pub fn hidden_command<S: AsRef<OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    apply_no_window(&mut cmd);
    cmd
}

#[cfg(windows)]
pub(crate) fn replace_file_windows(tmp: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new_file: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = tmp
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to: Vec<u16> = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Write `bytes` atomically to `path` via a unique sibling temp file + `sync_all()` +
/// bounded-retry atomic replace. Always cleans up the temp file on error and never deletes
/// `path` before replacing it.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("create {}: {e}", parent.display()))?;
    let stem = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{stem}.{}.{}.{seq}.tmp",
        std::process::id(),
        now_millis()
    ));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }

    let backoffs_ms = [2u64, 4, 8, 16, 25, 25, 25, 25];
    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..=backoffs_ms.len() {
        #[cfg(windows)]
        let res = replace_file_windows(&tmp, path);
        #[cfg(not(windows))]
        let res = std::fs::rename(&tmp, path);

        match res {
            Ok(()) => return Ok(()),
            Err(e) => {
                #[cfg(windows)]
                let retryable = matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33));
                #[cfg(not(windows))]
                let retryable = false;
                last_err = Some(e);
                if retryable && attempt < backoffs_ms.len() {
                    std::thread::sleep(Duration::from_millis(backoffs_ms[attempt]));
                    continue;
                }
                break;
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!(
        "replace {}: {}",
        path.display(),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown error".to_string())
    ))
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Compact UTC rendering of a unix timestamp: `2026-12-21 05:51:52Z`.
pub fn format_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if mo <= 2 { 1 } else { 0 };
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}Z")
}

/// Truncate a string to at most `max` bytes on a char boundary, appending `…` when cut.
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Truncate to a byte budget on a char boundary.
pub fn truncate_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… [truncated {} bytes]", &s[..end], s.len() - end)
}

/// Stable short id from a timestamp and a counter.
pub fn short_id(prefix: &str, counter: u64) -> String {
    let t = now_unix();
    format!("{prefix}_{t:x}_{counter:x}")
}

/// Process-unique id combining a millisecond timestamp with an atomic sequence.
pub fn unique_id(prefix: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        "{prefix}_{:x}_{:x}_{:x}",
        now_millis(),
        std::process::id(),
        seq
    )
}

/// Slugify a title for file names.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "untitled".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn boundary_before(bytes: &[u8], i: usize) -> bool {
    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
}

fn boundary_before_key(bytes: &[u8], i: usize) -> bool {
    // Allow `_` before credential keywords so `OPENAI_API_KEY=...` / `MY_SECRET=...` match.
    i == 0 || !bytes[i - 1].is_ascii_alphanumeric()
}

fn match_redacted_marker(text: &str, pos: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    for marker in ["[REDACTED]", "<REDACTED>"] {
        if text[pos..].starts_with(marker) {
            let end = pos + marker.len();
            let at_boundary = end == bytes.len()
                || bytes[end].is_ascii_whitespace()
                || matches!(
                    bytes[end],
                    b'"' | b'\'' | b'\\' | b',' | b';' | b'&' | b')' | b']' | b'}' | b'<' | b'>'
                );
            if at_boundary {
                return Some(end);
            }
        }
    }
    None
}

fn skip_unmatched_marker_prefix(text: &str, pos: usize) -> usize {
    for marker in ["[REDACTED]", "<REDACTED>"] {
        if text[pos..].starts_with(marker) {
            return pos + marker.len();
        }
    }
    pos
}

#[derive(Clone, Copy)]
struct QuoteDelim {
    backslashes: usize, // 0 (`"`), 1 (`\"`), or 3 (`\\\"`)
    quote: u8,
}

fn parse_quote_delim(bytes: &[u8], pos: usize) -> Option<(QuoteDelim, usize)> {
    let mut bs = 0usize;
    while pos + bs < bytes.len() && bytes[pos + bs] == b'\\' {
        bs += 1;
    }
    if !matches!(bs, 0 | 1 | 3) {
        return None;
    }
    let q_pos = pos + bs;
    if q_pos < bytes.len() && matches!(bytes[q_pos], b'"' | b'\'') {
        Some((QuoteDelim { backslashes: bs, quote: bytes[q_pos] }, q_pos + 1))
    } else {
        None
    }
}

fn find_closing_quote(bytes: &[u8], start: usize, delim: QuoteDelim) -> Option<usize> {
    let unit = delim.backslashes + 1;
    let mut j = start;
    while j < bytes.len() {
        if matches!(bytes[j], b'\r' | b'\n') {
            return None;
        }
        if bytes[j] == b'\\' {
            let mut bs = 0usize;
            while j + bs < bytes.len() && bytes[j + bs] == b'\\' {
                bs += 1;
            }
            let after_bs = j + bs;
            if after_bs < bytes.len() && bytes[after_bs] == delim.quote && bs >= delim.backslashes {
                let rem = bs - delim.backslashes;
                if rem % unit == 0 {
                    if (rem / unit) % 2 == 0 {
                        return Some(j + rem);
                    }
                    j = after_bs + 1;
                    continue;
                }
            }
            j = after_bs;
            continue;
        }
        if delim.backslashes == 0 && bytes[j] == delim.quote {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn find_line_end(bytes: &[u8], start: usize) -> usize {
    let mut j = start;
    while j < bytes.len() && !matches!(bytes[j], b'\r' | b'\n') {
        j += 1;
    }
    j
}

fn match_auth_scheme_prefix(bytes: &[u8], start: usize, limit: usize) -> Option<usize> {
    let slice = &bytes[start..limit];
    for scheme in [&b"bearer"[..], &b"basic"[..]] {
        if slice.len() > scheme.len()
            && slice[..scheme.len()].eq_ignore_ascii_case(scheme)
            && matches!(bytes[start + scheme.len()], b' ' | b'\t')
        {
            let mut j = start + scheme.len();
            while j < limit && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < limit {
                return Some(j);
            }
        }
    }
    None
}

fn looks_like_basic_credential(tok: &str) -> bool {
    if !tok
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return false;
    }
    let trimmed = tok.trim_end_matches('=');
    if trimmed.contains('=') || trimmed.is_empty() {
        return false;
    }
    if trimmed.len() < tok.len() && tok.len() >= 4 && tok.len() % 4 == 0 {
        return true;
    }
    let has_digit_or_plus = trimmed.bytes().any(|b| b.is_ascii_digit() || b == b'+');
    let has_slash_and_upper =
        trimmed.contains('/') && trimmed.bytes().any(|b| b.is_ascii_uppercase());
    let upper_after_first = trimmed
        .bytes()
        .skip(1)
        .filter(|b| b.is_ascii_uppercase())
        .count();
    let has_lower = trimmed.bytes().any(|b| b.is_ascii_lowercase());
    tok.len() >= 8
        && (has_digit_or_plus
            || has_slash_and_upper
            || (tok.len() >= 12 && upper_after_first >= 2 && has_lower))
}

fn scan_unquoted_value_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut end = skip_unmatched_marker_prefix(text, start);
    while end < bytes.len()
        && !bytes[end].is_ascii_whitespace()
        && !matches!(
            bytes[end],
            b'"' | b'\'' | b'\\' | b',' | b';' | b'&' | b')' | b']' | b'}' | b'<' | b'>'
        )
    {
        end += 1;
    }
    end
}

fn is_ascii_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+')
}

fn mask_home_paths(input: &str) -> String {
    let mut candidates: Vec<String> = Vec::new();
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(raw) = std::env::var(key) {
            let trimmed = raw.trim().trim_end_matches(['/', '\\']);
            if trimmed.len() >= 4 {
                candidates.push(trimmed.to_string());
                let forward = trimmed.replace('\\', "/");
                let back = trimmed.replace('/', "\\");
                for variant in [forward, back] {
                    if variant != trimmed {
                        candidates.push(variant);
                    }
                }
            }
        }
    }
    let home = crate::config::home_dir().display().to_string();
    let home = home.trim_end_matches(['/', '\\']);
    if home.len() >= 4 {
        candidates.push(home.to_string());
    }
    candidates.sort_by(|a, b| b.len().cmp(&a.len()));
    candidates.dedup();
    let mut text = input.to_string();
    for candidate in candidates {
        if candidate.is_empty() {
            continue;
        }
        text = text.replace(&candidate, "<HOME>");
        let lower = candidate.to_ascii_lowercase();
        if lower != candidate && text.to_ascii_lowercase().contains(&lower) {
            // Replace case-insensitively without disturbing non-ASCII text.
            let mut out = String::with_capacity(text.len());
            let hay = text.to_ascii_lowercase();
            let mut pos = 0usize;
            while let Some(found) = hay[pos..].find(&lower) {
                let start = pos + found;
                out.push_str(&text[pos..start]);
                out.push_str("<HOME>");
                pos = start + lower.len();
            }
            out.push_str(&text[pos..]);
            text = out;
        }
    }
    text
}

/// Redact secret-looking tokens and host home paths from free-form text. Used by
/// `/bug`, `/feedback`, logging, and CLI command masking so credentials never reach
/// reports, log files, or stdout.
pub fn redact_secrets(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let text = mask_home_paths(input);
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    'scan: while i < bytes.len() {
        if boundary_before(bytes, i) {
            // `Bearer <token>` and base64-like `Basic <token>` (also handles escaped JSON quotes).
            if i + 6 <= bytes.len()
                && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
                && (i + 6 == bytes.len() || !(bytes[i + 6].is_ascii_alphanumeric() || bytes[i + 6] == b'_'))
            {
                let mut j = i + 6;
                while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                if j > i + 6 && j < bytes.len() {
                    if let Some(end) = match_redacted_marker(&text, j) {
                        out.push_str(&text[i..end]);
                        i = end;
                        continue;
                    }
                    let start = j;
                    let end = scan_unquoted_value_end(&text, start);
                    if end > start {
                        out.push_str("Bearer [REDACTED]");
                        i = end;
                        continue;
                    }
                }
            }
            if i + 5 <= bytes.len()
                && bytes[i..i + 5].eq_ignore_ascii_case(b"basic")
                && (i + 5 == bytes.len() || !(bytes[i + 5].is_ascii_alphanumeric() || bytes[i + 5] == b'_'))
            {
                let mut j = i + 5;
                while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                if j > i + 5 && j < bytes.len() {
                    if let Some(end) = match_redacted_marker(&text, j) {
                        out.push_str(&text[i..end]);
                        i = end;
                        continue;
                    }
                    let start = j;
                    let end = scan_unquoted_value_end(&text, start);
                    if end > start
                        && (skip_unmatched_marker_prefix(&text, start) > start
                            || looks_like_basic_credential(&text[start..end]))
                    {
                        out.push_str("Basic [REDACTED]");
                        i = end;
                        continue;
                    }
                }
            }
            // JWT: three dot-separated base64url segments starting with `eyJ`.
            if bytes[i..].starts_with(b"eyJ") {
                let mut j = i;
                while j < bytes.len() && is_ascii_token_byte(bytes[j]) {
                    j += 1;
                }
                let token = &text[i..j];
                let dots = token.matches('.').count();
                let segments_ok = token.split('.').count() == 3 && token.split('.').all(|s| !s.is_empty());
                if dots == 2 && segments_ok && token.len() >= 16 {
                    out.push_str("[REDACTED]");
                    i = j;
                    continue;
                }
            }
            // Provider token prefixes.
            let prefixes = ["github_pat_", "ghp_", "gho_", "AIza", "AKIA", "sk-"];
            let mut matched = false;
            for prefix in prefixes {
                if bytes[i..].starts_with(prefix.as_bytes()) {
                    let mut j = i + prefix.len();
                    while j < bytes.len() && is_ascii_token_byte(bytes[j]) {
                        j += 1;
                    }
                    if j >= i + prefix.len() + 4 {
                        out.push_str(prefix);
                        out.push_str("[REDACTED]");
                        i = j;
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                continue;
            }
        }
        // Env-prefixed / bare credential assignments, quoted/multiline/escaped JSON, and auth headers.
        if boundary_before_key(bytes, i) {
            const KEYWORDS: &[(&str, bool)] = &[
                ("proxy-authorization", true),
                ("authorization", true),
                ("access_token", false),
                ("client_secret", false),
                ("auth_token", false),
                ("secret_key", false),
                ("api_token", false),
                ("api_key", false),
                ("api-key", false),
                ("apikey", false),
                ("password", false),
                ("passwd", false),
                ("secret", false),
                ("token", false),
            ];
            for &(kw, require_auth_scheme) in KEYWORDS {
                if i + kw.len() <= bytes.len()
                    && bytes[i..i + kw.len()].eq_ignore_ascii_case(kw.as_bytes())
                    && (i + kw.len() == bytes.len()
                        || !(bytes[i + kw.len()].is_ascii_alphanumeric() || bytes[i + kw.len()] == b'_'))
                {
                    let (key_quoted, mut j) = match parse_quote_delim(bytes, i + kw.len()) {
                        Some((_, after)) => (true, after),
                        None => (false, i + kw.len()),
                    };
                    while j < bytes.len()
                        && (matches!(bytes[j], b' ' | b'\t')
                            || (key_quoted && bytes[j].is_ascii_whitespace()))
                    {
                        j += 1;
                    }
                    if j < bytes.len() && (bytes[j] == b'=' || bytes[j] == b':') {
                        let sep = bytes[j];
                        j += 1;
                        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                            j += 1;
                        }
                        // Allow multiline JSON whitespace before a quoted value without crossing
                        // newlines into unquoted prose.
                        let mut val_delim = parse_quote_delim(bytes, j);
                        if val_delim.is_none() && j < bytes.len() && matches!(bytes[j], b'\r' | b'\n') {
                            let mut k = j;
                            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                                k += 1;
                            }
                            if let Some(d) = parse_quote_delim(bytes, k) {
                                j = k;
                                val_delim = Some(d);
                            }
                        }
                        if let Some((delim, val_start)) = val_delim {
                            let end = find_closing_quote(bytes, val_start, delim)
                                .unwrap_or_else(|| find_line_end(bytes, val_start));
                            if end > val_start {
                                if let Some(tok_start) =
                                    match_auth_scheme_prefix(bytes, val_start, end)
                                {
                                    if match_redacted_marker(&text, tok_start) == Some(end) {
                                        out.push_str(&text[i..end]);
                                    } else {
                                        out.push_str(&text[i..tok_start]);
                                        out.push_str("[REDACTED]");
                                    }
                                    i = end;
                                    continue 'scan;
                                }
                                if !require_auth_scheme {
                                    if match_redacted_marker(&text, val_start) == Some(end) {
                                        out.push_str(&text[i..end]);
                                    } else {
                                        out.push_str(&text[i..val_start]);
                                        out.push_str("[REDACTED]");
                                    }
                                    i = end;
                                    continue 'scan;
                                }
                            }
                        } else {
                            let val_start = j;
                            if let Some(tok_start) =
                                match_auth_scheme_prefix(bytes, val_start, bytes.len())
                            {
                                if let Some((tok_delim, inner_start)) =
                                    parse_quote_delim(bytes, tok_start)
                                {
                                    let inner_end =
                                        find_closing_quote(bytes, inner_start, tok_delim)
                                            .unwrap_or_else(|| find_line_end(bytes, inner_start));
                                    if inner_end > inner_start {
                                        if match_redacted_marker(&text, inner_start)
                                            == Some(inner_end)
                                        {
                                            out.push_str(&text[i..inner_end]);
                                        } else {
                                            out.push_str(&text[i..inner_start]);
                                            out.push_str("[REDACTED]");
                                        }
                                        i = inner_end;
                                        continue 'scan;
                                    }
                                } else {
                                    let tok_end = scan_unquoted_value_end(&text, tok_start);
                                    if tok_end > tok_start {
                                        if match_redacted_marker(&text, tok_start) == Some(tok_end)
                                        {
                                            out.push_str(&text[i..tok_end]);
                                        } else {
                                            out.push_str(&text[i..tok_start]);
                                            out.push_str("[REDACTED]");
                                        }
                                        i = tok_end;
                                        continue 'scan;
                                    }
                                }
                            }
                            if !require_auth_scheme {
                                if val_start < bytes.len() {
                                    if let Some(end) = match_redacted_marker(&text, val_start) {
                                        out.push_str(&text[i..end]);
                                        i = end;
                                        continue 'scan;
                                    }
                                }
                                let end = scan_unquoted_value_end(&text, val_start);
                                if end > val_start {
                                    let val = &text[val_start..end];
                                    let preserve_literal = sep == b':'
                                        && matches!(val, "null" | "true" | "false" | "set" | "unset");
                                    if preserve_literal {
                                        out.push_str(&text[i..end]);
                                    } else {
                                        out.push_str(&text[i..val_start]);
                                        out.push_str("[REDACTED]");
                                    }
                                    i = end;
                                    continue 'scan;
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Simple Levenshtein distance for command suggestions.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secret_patterns_and_home_paths() {
        let _lock = TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        let aws = concat!("AKIA", "ABCDEFGHIJKLMNOP");
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        let sample = format!(
            "key sk-secret-123 and sk-or-v1-ABCDEF gh ghp_ABCDEFGHIJKLMNOP gho_ABCDEFGHIJKLMNOP github_pat_ABCDEFGH AIzaSyABCDEFGHIJK {aws} Bearer abc.def.ghi api_key=supersecret jwt {jwt} home {home}/x"
        );
        let out = redact_secrets(&sample);
        for secret in [
            "sk-secret-123",
            "sk-or-v1-ABCDEF",
            "ghp_ABCDEFGHIJKLMNOP",
            "gho_ABCDEFGHIJKLMNOP",
            "github_pat_ABCDEFGH",
            "AIzaSyABCDEFGHIJK",
            aws,
            "abc.def.ghi",
            "supersecret",
            jwt,
        ] {
            assert!(!out.contains(secret), "{secret} leaked in {out}");
        }
        assert!(out.contains("REDACTED"), "{out}");
        assert_eq!(
            redact_secrets("sk-secret-123 api_key=supersecret"),
            "sk-[REDACTED] api_key=[REDACTED]"
        );
        assert_eq!(redact_secrets("api_key=supersecret"), "api_key=[REDACTED]");
        assert_eq!(redact_secrets("Bearer token-at-eof"), "Bearer [REDACTED]");
        if home.len() >= 4 {
            assert!(!out.contains(&home), "home path leaked: {out}");
            assert!(out.contains("<HOME>"), "{out}");
        }
    }

    #[test]
    fn redacts_ordinary_text_without_corruption() {
        let text = "normal output: café — 日本語 without secrets";
        assert_eq!(redact_secrets(text), text);
    }

    #[test]
    fn formats_dates() {
        assert_eq!(format_unix(0), "1970-01-01 00:00:00Z");
        assert_eq!(format_unix(1_797_000_000), "2026-12-11 14:40:00Z");
    }

    #[test]
    fn slugs_and_distances() {
        assert_eq!(slugify("My New Session!"), "my-new-session");
        assert_eq!(slugify(""), "untitled");
        assert_eq!(edit_distance("goal", "gaol"), 2);
    }

    #[test]
    fn unique_ids_do_not_collide_within_process() {
        let mut ids = std::collections::HashSet::new();
        for _ in 0..1000 {
            let id = unique_id("ses");
            assert!(id.starts_with("ses_"), "{id}");
            assert!(ids.insert(id.clone()), "duplicate id {id}");
        }
    }

    #[test]
    fn hidden_command_runs_without_error() {
        #[cfg(windows)]
        let mut cmd = hidden_command("cmd");
        #[cfg(windows)]
        cmd.args(["/C", "echo", "omo-hidden-ok"]);
        #[cfg(not(windows))]
        let mut cmd = hidden_command("echo");
        #[cfg(not(windows))]
        cmd.arg("omo-hidden-ok");
        let out = cmd.output().expect("hidden_command output");
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("omo-hidden-ok"));
    }

    #[test]
    fn atomic_write_creates_overwrites_and_leaves_no_tmp() {
        let dir = std::env::temp_dir().join(format!(
            "omo-atomic-write-test-{}-{}",
            std::process::id(),
            now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.json");
        atomic_write(&path, b"{\"v\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"v\":1}");
        atomic_write(&path, b"{\"v\":2}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"v\":2}");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redacts_env_prefixed_non_prefixed_and_escaped_json_secrets() {
        let _lock = TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let cases = [
            ("api_key=rawkey123", "rawkey123"),
            ("password=pw_super_secret", "pw_super_secret"),
            ("passwd=passwd_val_9", "passwd_val_9"),
            ("secret=shh_val_88", "shh_val_88"),
            ("secret_key=skval_77", "skval_77"),
            ("token=tok_val_66", "tok_val_66"),
            ("access_token=acctok_55", "acctok_55"),
            ("auth_token=authtok_44", "authtok_44"),
            ("client_secret=clisec_33", "clisec_33"),
            ("OPENAI_API_KEY=raw_openai_val", "raw_openai_val"),
            ("OPENROUTER_API_KEY=raw_openrouter_val", "raw_openrouter_val"),
            ("OPENCODE_API_KEY=raw_opencode_val", "raw_opencode_val"),
            ("MY_SECRET=raw_env_secret", "raw_env_secret"),
            ("DB_PASSWORD=raw_db_pass", "raw_db_pass"),
            ("api_key=\"quoted_secret\"", "quoted_secret"),
            ("{\"api_key\":\"json_secret_1\"}", "json_secret_1"),
            ("{\"password\": \"json_pw_2\", \"token\": \"json_tok_3\"}", "json_pw_2"),
            ("{\"password\": \"json_pw_2\", \"token\": \"json_tok_3\"}", "json_tok_3"),
            (r#"{\"api_key\":\"escaped_json_secret\"}"#, "escaped_json_secret"),
            (r#"{\"Authorization\":\"Bearer esc.jwt.tok\"}"#, "esc.jwt.tok"),
        ];
        for (input, secret) in cases {
            let out = redact_secrets(input);
            assert!(!out.contains(secret), "{secret} leaked in {out:?} (from {input:?})");
            assert!(out.contains("[REDACTED]"), "missing [REDACTED] in {out:?}");
            assert_eq!(
                redact_secrets(&out),
                out,
                "redact_secrets must be idempotent for {out:?}"
            );
        }
        // Preserve non-secret fields and ordinary JSON/status output.
        for safe in [
            r#"{"prompt_tokens":11,"completion_tokens":7,"total_tokens":18,"max_tokens":8192}"#,
            r#"{"token":null,"token_count":5,"tokens":3}"#,
            "INFO env OPENROUTER_API_KEY: set",
            "INFO env OPENCODE_API_KEY: unset",
            "api_key=[REDACTED]",
            "Bearer [REDACTED]",
            "sk-[REDACTED]",
        ] {
            assert_eq!(redact_secrets(safe), safe, "corrupted safe text: {safe:?}");
        }
        // Escaped JSON quotes stay intact.
        assert_eq!(
            redact_secrets(r#"{\"api_key\":\"escaped_json_secret\"}"#),
            r#"{\"api_key\":\"[REDACTED]\"}"#
        );
    }

    #[test]
    fn redacts_bearer_basic_fields_multiword_escaped_multiline_and_marker_boundaries() {
        let _lock = TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let leak_cases = [
            (r#"{"token": "Bearer mysecret123"}"#, "mysecret123"),
            (r#"{"access_token": "Bearer rawtok123"}"#, "rawtok123"),
            (r#"{"auth_token": "Bearer rawtok123"}"#, "rawtok123"),
            ("token=Bearer rawtok123", "rawtok123"),
            ("auth_token=Basic dXNlcjpwYXNz", "dXNlcjpwYXNz"),
            (r#"{"auth_token": "Basic dXNlcjpwYXNz"}"#, "dXNlcjpwYXNz"),
            ("Authorization: Basic dXNlcjpwYXNz", "dXNlcjpwYXNz"),
            (r#"{"Authorization": "Basic dXNlcjpwYXNz"}"#, "dXNlcjpwYXNz"),
            (r#"password="correct horse battery staple""#, "battery"),
            (r#"password="correct horse battery staple""#, "staple"),
            (r#"{"password": "my secret pass"}"#, "my secret pass"),
            (r#"password="p@ss w0rd!""#, "w0rd"),
            (r#"{"api_key": "a\"b"}"#, r#"\"b"#),
            ("api_key=[REDACTED]real_secret", "real_secret"),
            ("api_key=<REDACTED>real_secret", "real_secret"),
            ("Bearer [REDACTED]real_secret", "real_secret"),
            ("Basic [REDACTED]real_secret", "real_secret"),
            ("Basic <REDACTED>real_secret", "real_secret"),
            (r#"token=Bearer "rawtok123""#, "rawtok123"),
            (r#"auth_token=Basic "dXNlcjpwYXNz""#, "dXNlcjpwYXNz"),
            (r#"Authorization: Bearer "rawtok123""#, "rawtok123"),
            (r#"{"api_key": "[REDACTED] real_secret"}"#, "real_secret"),
            (r#"{"api_key": "Bearer [REDACTED] real_secret"}"#, "real_secret"),
            (r#"{\\\"api_key\\\":\\\"double_escaped\\\"}"#, "double_escaped"),
            (
                r#"{\\\"api_key\\\":\\\"a\\\\\\\"b\\\"}"#,
                r#"a\\\\\\\"b"#,
            ),
            ("{\"api_key\":\n  \"multiline_secret\"}", "multiline_secret"),
            (r#"{"token": "set"}"#, "\"set\""),
        ];
        for (input, secret) in leak_cases {
            let out = redact_secrets(input);
            assert!(
                !out.contains(secret),
                "{secret:?} leaked in {out:?} (from {input:?})"
            );
            assert!(out.contains("[REDACTED]"), "missing [REDACTED] in {out:?}");
            assert_eq!(
                redact_secrets(&out),
                out,
                "redact_secrets must be idempotent for {out:?} (from {input:?})"
            );
        }
        assert_eq!(
            redact_secrets(r#"{"api_key": "Bearer [REDACTED]"}"#),
            r#"{"api_key": "Bearer [REDACTED]"}"#
        );
        assert_eq!(
            redact_secrets(r#"{"api_key": "a\"b"}"#),
            r#"{"api_key": "[REDACTED]"}"#
        );
        assert_eq!(
            redact_secrets(r#"{"token": "Bearer mysecret123"}"#),
            r#"{"token": "Bearer [REDACTED]"}"#
        );
        assert_eq!(
            redact_secrets(r#"{"password": "my secret pass"}"#),
            r#"{"password": "[REDACTED]"}"#
        );
        assert_eq!(
            redact_secrets(r#"password="correct horse battery staple""#),
            r#"password="[REDACTED]""#
        );
        assert_eq!(
            redact_secrets(r#"{\\\"api_key\\\":\\\"double_escaped\\\"}"#),
            r#"{\\\"api_key\\\":\\\"[REDACTED]\\\"}"#
        );
        assert_eq!(
            redact_secrets("{\"api_key\":\n  \"multiline_secret\"}"),
            "{\"api_key\":\n  \"[REDACTED]\"}"
        );
        // Safe non-secret prose must not be corrupted.
        for safe in [
            "Basic Authentication is required",
            "Basic TypeScript",
            "Basic JavaScript",
            "Basic PostgreSQL",
            "Basic WebSocket",
            "Basic PowerShell",
            "Basic read/write",
            "Basic input/output",
            "Basic foo=bar",
            "basic usage: omo --help",
            "Authorization: required",
            "token:\nNext paragraph stays intact",
            r#"token=Bearer "[REDACTED]""#,
            "Basic [REDACTED]",
        ] {
            assert_eq!(redact_secrets(safe), safe, "corrupted safe text: {safe:?}");
        }
    }
}
