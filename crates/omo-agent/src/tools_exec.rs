use omo_core::{logging, util};
use regex::Regex;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const SKIP_DIRS: &[&str] = &[
    ".git", "target", "node_modules", "dist", "build", ".venv", "venv", "__pycache__",
    ".next", ".cache", ".rustup", ".cargo", "out",
];

const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

pub fn resolve_path(cwd: &Path, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

fn outside_workspace_allowed() -> bool {
    match std::env::var("OMO_ALLOW_OUTSIDE_WORKSPACE") {
        Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        Err(_) => false,
    }
}

fn canonical_best(path: &Path) -> PathBuf {
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    let mut tail = Vec::new();
    let mut cur = path.to_path_buf();
    while let Some(name) = cur.file_name().map(|n| n.to_os_string()) {
        tail.push(name);
        if !cur.pop() {
            break;
        }
        if let Ok(mut base) = std::fs::canonicalize(&cur) {
            for comp in tail.iter().rev() {
                base.push(comp);
            }
            return base;
        }
    }
    path.to_path_buf()
}

fn normalize_for_compare(p: &Path) -> PathBuf {
    let raw = p.to_string_lossy().replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw).to_string();
    #[cfg(windows)]
    {
        PathBuf::from(raw.to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(raw)
    }
}

fn contained_path(cwd: &Path, path_arg: &str, tool: &str) -> Result<PathBuf, String> {
    let resolved = resolve_path(cwd, path_arg);
    if outside_workspace_allowed() {
        return Ok(resolved);
    }
    let cwd_canon = normalize_for_compare(&canonical_best(cwd));
    let target = normalize_for_compare(&canonical_best(&resolved));
    if target == cwd_canon || target.starts_with(&cwd_canon) {
        Ok(resolved)
    } else {
        Err(format!(
            "{tool}: path '{}' is outside the workspace {} (set OMO_ALLOW_OUTSIDE_WORKSPACE=1 to allow)",
            path_arg,
            cwd.display()
        ))
    }
}

pub fn walk_files(root: &Path, max_files: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= max_files {
            break;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let file_type = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if file_type.is_dir() {
                if !should_skip_dir(&name) && !name.starts_with('.') {
                    stack.push(path);
                }
            } else if file_type.is_file() && out.len() < max_files {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn is_binary(data: &[u8]) -> bool {
    data.iter().take(1024).any(|b| *b == 0)
}

pub fn tool_read(cwd: &Path, args: &Value) -> Result<String, String> {
    let path_arg = args
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or("read: missing 'path'")?;
    let path = contained_path(cwd, path_arg, "read")?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if meta.len() > MAX_READ_BYTES {
        return Err(format!(
            "read {}: file is {} bytes, above the {} MiB limit",
            path.display(),
            meta.len(),
            MAX_READ_BYTES / (1024 * 1024)
        ));
    }
    let file = std::fs::File::open(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(2000).clamp(1, 5000) as usize;
    let mut out = String::new();
    let mut shown = 0usize;
    let mut line_no = 0usize;
    let mut more_lines = 0usize;
    let mut raw = Vec::new();
    loop {
        raw.clear();
        let read = reader
            .read_until(b'\n', &mut raw)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        if raw.ends_with(b"\n") {
            raw.pop();
            if raw.ends_with(b"\r") {
                raw.pop();
            }
        }
        let line = String::from_utf8_lossy(&raw);
        line_no += 1;
        if line_no < offset {
            continue;
        }
        if shown >= limit {
            more_lines += 1;
            continue;
        }
        out.push_str(&format!("{line_no:>5} | {line}\n"));
        shown += 1;
        if out.len() > 60_000 {
            out.push_str("… (output truncated)\n");
            return Ok(out);
        }
    }
    if more_lines > 0 {
        out.push_str(&format!("… ({more_lines} more lines)\n"));
    }
    Ok(out)
}

pub fn tool_write(cwd: &Path, args: &Value) -> Result<String, String> {
    let path_arg = args
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or("write: missing 'path'")?;
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or("write: missing 'content'")?;
    let path = contained_path(cwd, path_arg, "write")?;
    util::atomic_write(&path, content.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(format!(
        "Wrote {} bytes ({} lines) to {}",
        content.len(),
        content.lines().count(),
        path.display()
    ))
}

pub fn tool_edit(cwd: &Path, args: &Value) -> Result<String, String> {
    let path_arg = args
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or("edit: missing 'path'")?;
    let old = args
        .get("old_string")
        .and_then(|v| v.as_str())
        .ok_or("edit: missing 'old_string'")?;
    let new = args
        .get("new_string")
        .and_then(|v| v.as_str())
        .ok_or("edit: missing 'new_string'")?;
    let replace_all = args
        .get("replace_all")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let path = contained_path(cwd, path_arg, "edit")?;
    if old.is_empty() {
        return Err(format!("edit {}: old_string must not be empty", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let count = text.matches(old).count();
    if count == 0 {
        return Err(format!(
            "edit {}: old_string not found (file has {} chars)",
            path.display(),
            text.len()
        ));
    }
    if count > 1 && !replace_all {
        return Err(format!(
            "edit {}: old_string occurs {count} times; pass replace_all=true or provide more context",
            path.display()
        ));
    }
    let updated = if replace_all {
        text.replace(old, new)
    } else {
        text.replacen(old, new, 1)
    };
    util::atomic_write(&path, updated.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(format!(
        "Edited {} ({} replacement{})",
        path.display(),
        if replace_all { count } else { 1 },
        if replace_all && count != 1 { "s" } else { "" }
    ))
}

fn program_basename(program: &str) -> String {
    let trimmed = program.trim().trim_matches('"');
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    base.to_ascii_lowercase()
}

fn shell_args_for_program(program: &str, command: &str) -> Vec<String> {
    let base = program_basename(program);
    if base == "cmd" || base == "cmd.exe" {
        vec!["/C".to_string(), command.to_string()]
    } else if base == "pwsh" || base == "pwsh.exe" || base == "powershell" || base == "powershell.exe" {
        vec!["-NoProfile".to_string(), "-Command".to_string(), command.to_string()]
    } else {
        vec!["-c".to_string(), command.to_string()]
    }
}

#[cfg(windows)]
fn find_bash_on_path() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in ["bash.exe", "bash"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn shell_command(command: &str) -> (String, Vec<String>) {
    if let Ok(shell) = std::env::var("OMO_SHELL") {
        let shell = shell.trim().to_string();
        if !shell.is_empty() {
            let args = shell_args_for_program(&shell, command);
            return (shell, args);
        }
    }
    #[cfg(windows)]
    {
        if let Some(bash) = find_bash_on_path() {
            return (
                bash.display().to_string(),
                shell_args_for_program("bash", command),
            );
        }
        for candidate in [
            r"C:\Program Files\Git\bin\bash.exe",
            r"C:\Program Files (x86)\Git\bin\bash.exe",
        ] {
            if Path::new(candidate).is_file() {
                return (candidate.to_string(), shell_args_for_program("bash", command));
            }
        }
        ("cmd".to_string(), shell_args_for_program("cmd", command))
    }
    #[cfg(not(windows))]
    {
        ("sh".to_string(), shell_args_for_program("sh", command))
    }
}

const MAX_CAPTURE_BYTES: usize = 256 * 1024;

fn spawn_pipe_reader<R>(pipe: Option<R>) -> (Arc<Mutex<Vec<u8>>>, Option<JoinHandle<()>>)
where
    R: Read + Send + 'static,
{
    let captured = Arc::new(Mutex::new(Vec::new()));
    let handle = pipe.map(|mut reader| {
        let sink = Arc::clone(&captured);
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Ok(mut out) = sink.lock() {
                            let room = MAX_CAPTURE_BYTES.saturating_sub(out.len());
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

/// Wait up to `grace` for a pipe reader to reach EOF, then return what it captured so far.
/// A reader still blocked on a pipe held open by a lingering grandchild is detached.
fn collect_captured(
    captured: &Arc<Mutex<Vec<u8>>>,
    handle: Option<JoinHandle<()>>,
    grace: Duration,
) -> Vec<u8> {
    if let Some(handle) = handle {
        let deadline = Instant::now() + grace;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if handle.is_finished() && handle.join().is_err() {
            logging::warn("tools", "bash pipe reader panicked");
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
        if let Err(e) = child.kill() {
            logging::debug("tools", format!("bash kill: {e}"));
        }
        if let Err(e) = child.wait() {
            logging::debug("tools", format!("bash wait after kill: {e}"));
        }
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
        let deadline = Instant::now() + Duration::from_millis(200);
        let mut exited = false;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    exited = true;
                    break;
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => break,
            }
        }
        if !exited {
            unsafe {
                kill(-pid, SIGKILL);
            }
        }
        if let Err(e) = child.kill() {
            logging::debug("tools", format!("bash kill: {e}"));
        }
        if let Err(e) = child.wait() {
            logging::debug("tools", format!("bash wait after kill: {e}"));
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn tool_bash(
    cwd: &Path,
    args: &Value,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
        return Err("Stopped by user.".to_string());
    }
    let command = args
        .get("command")
        .and_then(|v| v.as_str())
        .ok_or("bash: missing 'command'")?;
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(120)
        .clamp(1, 1800);
    let run_cwd = match args.get("cwd").and_then(|v| v.as_str()) {
        Some(p) => contained_path(cwd, p, "bash")?,
        None => cwd.to_path_buf(),
    };
    let (program, shell_args) = shell_command(command);
    let start = Instant::now();
    let mut shell_cmd = util::hidden_command(&program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let base = program_basename(&program);
        if (base == "cmd" || base == "cmd.exe")
            && shell_args.len() == 2
            && shell_args[0].eq_ignore_ascii_case("/C")
        {
            shell_cmd.arg("/C").raw_arg(&shell_args[1]);
        } else {
            shell_cmd.args(&shell_args);
        }
    }
    #[cfg(not(windows))]
    {
        shell_cmd.args(&shell_args);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        shell_cmd.process_group(0);
    }
    for key in [
        "OPENROUTER_API_KEY",
        "OMO_OPENROUTER_API_KEY",
        "OPENCODE_API_KEY",
        "OMO_OPENCODE_API_KEY",
    ] {
        shell_cmd.env_remove(key);
    }
    let mut child = shell_cmd
        .current_dir(&run_cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn shell '{program}': {e}"))?;
    // Drain both pipes on reader threads while waiting: a child that writes more than
    // the pipe buffer would otherwise block on write while we block on try_wait.
    let (stdout_cap, stdout_reader) = spawn_pipe_reader(child.stdout.take());
    let (stderr_cap, stderr_reader) = spawn_pipe_reader(child.stderr.take());
    let mut status = None;
    let mut timed_out = false;
    let mut cancelled = false;
    loop {
        if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
            cancelled = true;
            kill_process_tree(&mut child);
            break;
        }
        match child.try_wait() {
            Ok(Some(s)) => {
                status = Some(s);
                break;
            }
            Ok(None) => {
                if start.elapsed() >= Duration::from_secs(timeout_secs) {
                    timed_out = true;
                    kill_process_tree(&mut child);
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                kill_process_tree(&mut child);
                let _ = collect_captured(&stdout_cap, stdout_reader, Duration::from_millis(150));
                let _ = collect_captured(&stderr_cap, stderr_reader, Duration::from_millis(150));
                return Err(format!("wait for shell: {e}"));
            }
        }
    }
    if cancelled {
        let _ = collect_captured(&stdout_cap, stdout_reader, Duration::from_millis(150));
        let _ = collect_captured(&stderr_cap, stderr_reader, Duration::from_millis(150));
        return Err("Stopped by user.".to_string());
    }
    let grace = if timed_out {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let out = collect_captured(&stdout_cap, stdout_reader, grace);
    let err = collect_captured(&stderr_cap, stderr_reader, grace);
    let stdout_text = String::from_utf8_lossy(&out);
    let stderr_text = String::from_utf8_lossy(&err);
    let mut result = String::new();
    if let Some(s) = status {
        result.push_str(&format!("exit_code: {}\n", s.code().unwrap_or(-1)));
    } else {
        result.push_str(&format!("timed out after {timeout_secs}s (killed)\n"));
    }
    if !stdout_text.trim().is_empty() {
        result.push_str("--- stdout ---\n");
        result.push_str(&util::truncate_bytes(stdout_text.trim_end(), 24_000));
        result.push('\n');
    }
    if !stderr_text.trim().is_empty() {
        result.push_str("--- stderr ---\n");
        result.push_str(&util::truncate_bytes(stderr_text.trim_end(), 12_000));
        result.push('\n');
    }
    logging::slow(
        "tools",
        "bash",
        start.elapsed().as_millis() as u64,
        5_000,
    );
    Ok(result)
}

pub fn tool_grep(cwd: &Path, args: &Value) -> Result<String, String> {
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .ok_or("grep: missing 'pattern'")?;
    let re = Regex::new(pattern).map_err(|e| format!("invalid regex '{pattern}': {e}"))?;
    let root = match args.get("path").and_then(|v| v.as_str()) {
        Some(p) => contained_path(cwd, p, "grep")?,
        None => cwd.to_path_buf(),
    };
    let include = args.get("include").and_then(|v| v.as_str()).map(str::to_string);
    let max_results = args
        .get("max_results")
        .and_then(|v| v.as_u64())
        .unwrap_or(200)
        .clamp(1, 2000) as usize;
    let files = if root.is_file() {
        vec![root.clone()]
    } else {
        walk_files(&root, 20_000)
    };
    let mut matches = Vec::new();
    for file in files {
        if let Some(ext) = &include {
            let ext = ext.trim_start_matches('.');
            let ok = file
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case(ext))
                .unwrap_or(false);
            if !ok {
                continue;
            }
        }
        if std::fs::metadata(&file).map(|m| m.len() > MAX_READ_BYTES).unwrap_or(true) {
            continue;
        }
        let mut handle = match std::fs::File::open(&file) {
            Ok(f) => f,
            Err(_) => continue,
        };
        let mut head = [0u8; 1024];
        let head_len = match handle.read(&mut head) {
            Ok(n) => n,
            Err(_) => continue,
        };
        if is_binary(&head[..head_len]) {
            continue;
        }
        if handle.seek(SeekFrom::Start(0)).is_err() {
            continue;
        }
        let mut reader = BufReader::new(handle);
        let mut buf = Vec::new();
        let mut line_no = 0usize;
        while let Ok(n) = reader.read_until(b'\n', &mut buf) {
            if n == 0 {
                break;
            }
            line_no += 1;
            let text = String::from_utf8_lossy(&buf);
            let line = text.trim_end_matches(['\r', '\n']);
            if re.is_match(line) {
                let rel = file
                    .strip_prefix(&root)
                    .unwrap_or(&file)
                    .to_string_lossy()
                    .replace('\\', "/");
                matches.push(format!(
                    "{}:{}: {}",
                    rel,
                    line_no,
                    util::truncate_chars(line.trim(), 240)
                ));
                if matches.len() >= max_results {
                    break;
                }
            }
            buf.clear();
        }
        if matches.len() >= max_results {
            break;
        }
    }
    if matches.is_empty() {
        Ok("No matches.".to_string())
    } else {
        Ok(matches.join("\n"))
    }
}

fn glob_to_regex(pattern: &str) -> Result<Regex, String> {
    let normalized = pattern.replace('\\', "/");
    let mut re = String::from("^");
    let chars: Vec<char> = normalized.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    if i + 2 < chars.len() && chars[i + 2] == '/' {
                        re.push_str("(?:.*/)?");
                        i += 3;
                    } else {
                        re.push_str(".*");
                        i += 2;
                    }
                    continue;
                }
                re.push_str("[^/]*");
            }
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    Regex::new(&re).map_err(|e| format!("invalid glob '{pattern}': {e}"))
}

pub fn tool_glob(cwd: &Path, args: &Value) -> Result<String, String> {
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .ok_or("glob: missing 'pattern'")?;
    let root = match args.get("path").and_then(|v| v.as_str()) {
        Some(p) => contained_path(cwd, p, "glob")?,
        None => cwd.to_path_buf(),
    };
    let re = glob_to_regex(pattern)?;
    let basename_only = !pattern.contains('/') && !pattern.contains('\\');
    let mut out = Vec::new();
    for file in walk_files(&root, 30_000) {
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if re.is_match(&rel) || (basename_only && re.is_match(&name)) {
            out.push(rel);
            if out.len() >= 500 {
                break;
            }
        }
    }
    if out.is_empty() {
        Ok("No files matched.".to_string())
    } else {
        Ok(out.join("\n"))
    }
}

pub fn tool_ls(cwd: &Path, args: &Value) -> Result<String, String> {
    let path = match args.get("path").and_then(|v| v.as_str()) {
        Some(p) => contained_path(cwd, p, "ls")?,
        None => cwd.to_path_buf(),
    };
    let mut entries: Vec<(String, bool)> = Vec::new();
    for entry in std::fs::read_dir(&path).map_err(|e| format!("ls {}: {e}", path.display()))? {
        let entry = entry.map_err(|e| format!("ls entry: {e}"))?;
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        entries.push((name, is_dir));
    }
    entries.sort();
    let lines: Vec<String> = entries
        .into_iter()
        .map(|(name, is_dir)| if is_dir { format!("{name}/") } else { name })
        .collect();
    Ok(lines.join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FetchUrl {
    scheme: String,
    host: String,
    port: u16,
    path_and_query: String,
}

fn parse_http_url(url: &str) -> Result<FetchUrl, String> {
    let trimmed = url.trim();
    let Some(idx) = trimmed.find("://") else {
        return Err(format!("fetch {url}: missing URL scheme"));
    };
    let scheme = trimmed[..idx].to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "fetch {url}: unsupported URL scheme '{scheme}' (only http and https are allowed)"
        ));
    }
    let rest = &trimmed[idx + 3..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() {
        return Err(format!("fetch {url}: missing host"));
    }
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if host_port.starts_with('[') {
        let close = host_port
            .find(']')
            .ok_or_else(|| format!("fetch {url}: invalid IPv6 host"))?;
        let host = host_port[1..close].to_string();
        let port = match host_port[close + 1..].strip_prefix(':') {
            Some(p) => p.parse::<u16>().map_err(|_| format!("fetch {url}: invalid port"))?,
            None => default_port,
        };
        (host, port)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        let port = p.parse::<u16>().map_err(|_| format!("fetch {url}: invalid port"))?;
        (h.to_string(), port)
    } else {
        (host_port.to_string(), default_port)
    };
    if host.trim().is_empty() {
        return Err(format!("fetch {url}: missing host"));
    }
    let path_and_query = if end < rest.len() {
        let tail = rest[end..].split('#').next().unwrap_or("");
        if tail.is_empty() || tail.starts_with('?') {
            format!("/{tail}")
        } else {
            tail.to_string()
        }
    } else {
        "/".to_string()
    };
    Ok(FetchUrl {
        scheme,
        host: host.trim().to_ascii_lowercase(),
        port,
        path_and_query,
    })
}

fn default_port_for(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

fn format_origin(url: &FetchUrl) -> String {
    let host = if url.host.contains(':') {
        format!("[{}]", url.host)
    } else {
        url.host.clone()
    };
    if url.port == default_port_for(&url.scheme) {
        format!("{}://{host}", url.scheme)
    } else {
        format!("{}://{host}:{}", url.scheme, url.port)
    }
}

fn format_fetch_url(url: &FetchUrl) -> String {
    format!("{}{}", format_origin(url), url.path_and_query)
}

fn is_blocked_v4(v4: Ipv4Addr) -> bool {
    let oct = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || oct[0] == 0
        || (oct[0] == 100 && (oct[1] & 0xc0) == 64)
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_v4(v4);
            }
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xffc0) == 0xfe80
                || (segs[0] & 0xfe00) == 0xfc00
        }
    }
}

fn validate_fetch_url(url: &FetchUrl) -> Result<(), String> {
    if url.scheme != "http" && url.scheme != "https" {
        return Err(format!("fetch blocked: unsupported scheme '{}'", url.scheme));
    }
    let host = url.host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err("fetch blocked: empty host".to_string());
    }
    if host == "localhost" || host.ends_with(".localhost") || host == "localhost.localdomain" {
        return Err(format!("fetch blocked: host '{host}' is loopback"));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_blocked_ip(ip) {
            return Err(format!(
                "fetch blocked: host '{host}' is a loopback/private/link-local/unspecified address"
            ));
        }
        return Ok(());
    }
    let numeric_labels = host.contains('.')
        && host.split('.').all(|part| {
            !part.is_empty()
                && (part.chars().all(|c| c.is_ascii_digit())
                    || (part.starts_with("0x")
                        && part.len() > 2
                        && part[2..].chars().all(|c| c.is_ascii_hexdigit())))
        });
    if numeric_labels {
        return Err(format!("fetch blocked: ambiguous numeric host '{host}'"));
    }
    let addrs = (host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| format!("fetch host '{host}' could not be resolved: {e}"))?;
    let mut any = false;
    for addr in addrs {
        any = true;
        if is_blocked_ip(addr.ip()) {
            return Err(format!(
                "fetch blocked: host '{host}' resolves to blocked address {}",
                addr.ip()
            ));
        }
    }
    if !any {
        return Err(format!("fetch host '{host}' resolved to no addresses"));
    }
    Ok(())
}

fn validate_fetch_target(url: &str) -> Result<FetchUrl, String> {
    let parsed = parse_http_url(url)?;
    validate_fetch_url(&parsed)?;
    Ok(parsed)
}

fn resolve_redirect_url(base: &FetchUrl, location: &str) -> Result<FetchUrl, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("fetch redirect: empty Location header".to_string());
    }
    if loc.contains("://") {
        return parse_http_url(loc);
    }
    let origin = format_origin(base);
    if let Some(rest) = loc.strip_prefix("//") {
        return parse_http_url(&format!("{}://{rest}", base.scheme));
    }
    if loc.starts_with('/') {
        return parse_http_url(&format!("{origin}{loc}"));
    }
    if loc.starts_with('?') {
        let path = base.path_and_query.split('?').next().unwrap_or("/");
        return parse_http_url(&format!("{origin}{path}{loc}"));
    }
    let base_path = base.path_and_query.split('?').next().unwrap_or("/");
    let dir = base_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    parse_http_url(&format!("{origin}{dir}/{loc}"))
}

fn redirect_step(
    current: &FetchUrl,
    status: u16,
    location: Option<&str>,
    redirects: &mut usize,
    original: &str,
) -> Result<Option<FetchUrl>, String> {
    if !(300..400).contains(&status) {
        return Ok(None);
    }
    let location = location.ok_or_else(|| {
        format!(
            "fetch {}: redirect {status} without Location header",
            format_fetch_url(current)
        )
    })?;
    if *redirects >= MAX_REDIRECTS {
        return Err(format!(
            "fetch {original}: too many redirects (limit {MAX_REDIRECTS})"
        ));
    }
    *redirects += 1;
    resolve_redirect_url(current, location).map(Some)
}

pub fn tool_web_fetch(url: &str) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(45))
        .build();
    let mut current = validate_fetch_target(url)?;
    let mut redirects = 0usize;
    loop {
        let current_str = format_fetch_url(&current);
        let response = agent
            .get(&current_str)
            .set("User-Agent", "OhMyOpenCode/5.0 (Rust)")
            .call();
        match response {
            Ok(resp) => {
                let status = resp.status();
                if let Some(next) = redirect_step(
                    &current,
                    status,
                    resp.header("location"),
                    &mut redirects,
                    url,
                )? {
                    validate_fetch_url(&next)?;
                    current = next;
                    continue;
                }
                let body = resp
                    .into_string()
                    .map_err(|e| format!("read {current_str}: {e}"))?;
                let stripped = strip_html(&body);
                return Ok(util::truncate_bytes(&stripped, 14_000));
            }
            Err(ureq::Error::Status(code, resp)) => {
                if let Some(next) = redirect_step(
                    &current,
                    code,
                    resp.header("location"),
                    &mut redirects,
                    url,
                )? {
                    validate_fetch_url(&next)?;
                    current = next;
                    continue;
                }
                let text = resp.into_string().unwrap_or_default();
                return Err(format!(
                    "fetch {current_str}: HTTP {code} {}",
                    util::truncate_chars(text.trim(), 200)
                ));
            }
            Err(other) => return Err(format!("fetch {current_str}: {other}")),
        }
    }
}

fn strip_html(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    let mut skip: Option<&'static str> = None;
    for (i, ch) in html.char_indices() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
                if skip.is_none() {
                    out.push(' ');
                }
            }
            continue;
        }
        if ch == '<' {
            let rest = &lower_bytes[i..];
            if let Some(tag) = skip {
                let close = if tag == "script" {
                    b"</script".as_slice()
                } else {
                    b"</style".as_slice()
                };
                if rest.starts_with(close) {
                    skip = None;
                    in_tag = true;
                }
                continue;
            }
            if rest.starts_with(b"<script") {
                skip = Some("script");
                in_tag = true;
                continue;
            }
            if rest.starts_with(b"<style") {
                skip = Some("style");
                in_tag = true;
                continue;
            }
            in_tag = true;
            continue;
        }
        if skip.is_none() {
            out.push(ch);
        }
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut last_space = false;
    for ch in out.chars() {
        if ch.is_whitespace() {
            if !last_space {
                collapsed.push(' ');
                last_space = true;
            }
        } else {
            collapsed.push(ch);
            last_space = false;
        }
    }
    collapsed.trim().to_string()
}

fn valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(|c| c.is_control())
}

fn skill_candidate(root: &Path, name: &str) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    let candidate = root.join(name).join("SKILL.md");
    let root_canon = std::fs::canonicalize(root).ok()?;
    let cand_canon = std::fs::canonicalize(&candidate).ok()?;
    if cand_canon.starts_with(&root_canon) {
        Some(candidate)
    } else {
        None
    }
}

pub fn find_skill_file(cwd: &Path, name: &str) -> Option<PathBuf> {
    if !valid_skill_name(name) {
        return None;
    }
    let paths = omo_core::config::OmoPaths::discover(cwd);
    let home = omo_core::config::home_dir();
    let mut roots = vec![
        cwd.join(".agents").join("skills"),
        cwd.join(".opencode").join("skills"),
        cwd.join("skills"),
        paths.code_dir.join("skills"),
        home.join(".config").join("opencode").join("skills"),
        paths.agent_dir.join("skills"),
        home.join(".agents").join("skills"),
        home.join(".claude").join("skills"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.join("skills"));
        }
    }
    for root in roots {
        if let Some(hit) = skill_candidate(&root, name) {
            return Some(hit);
        }
    }
    None
}

pub fn tool_skill(cwd: &Path, name: &str) -> Result<String, String> {
    match find_skill_file(cwd, name) {
        Some(path) => {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            Ok(format!("# Loaded skill: {name}\n(source: {})\n\n{}", path.display(), util::truncate_bytes(&text, 20_000)))
        }
        None => Err(format!(
            "skill '{name}' not found. Looked for <name>/SKILL.md under .agents/skills, .opencode/skills, ~/.config/opencode/skills, ~/.omo/agent/skills, ~/.agents/skills, ~/.claude/skills."
        )),
    }
}

pub fn tool_comment_check(cwd: &Path, args: &Value) -> Result<String, String> {
    let path_arg = args
        .get("path")
        .and_then(|v| v.as_str())
        .ok_or("comment_check: missing 'path'")?;
    let path = contained_path(cwd, path_arg, "comment_check")?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut findings = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        let is_comment = t.starts_with("//") || t.starts_with("/*") || t.starts_with('#') || t.starts_with("--");
        if is_comment && t.len() > 12 {
            findings.push(format!("{}:{}: {}", path.display(), i + 1, util::truncate_chars(t, 120)));
        }
    }
    if findings.is_empty() {
        Ok("No long comments found.".to_string())
    } else {
        Ok(format!("{} comment line(s) to review:\n{}", findings.len(), findings.join("\n")))
    }
}

/// Executes the pure file/shell tools. Returns `None` when the tool is stateful and
/// must be handled by the application layer (goal, memory, moore, sessions, ...).
pub fn execute_fs_tool(
    cwd: &Path,
    name: &str,
    args: &Value,
    cancel: Option<&AtomicBool>,
) -> Option<Result<String, String>> {
    match name {
        "read" => Some(tool_read(cwd, args)),
        "write" => Some(tool_write(cwd, args)),
        "edit" => Some(tool_edit(cwd, args)),
        "bash" => Some(tool_bash(cwd, args, cancel)),
        "grep" => Some(tool_grep(cwd, args)),
        "glob" => Some(tool_glob(cwd, args)),
        "ls" => Some(tool_ls(cwd, args)),
        "web_fetch" => match args.get("url").and_then(|v| v.as_str()) {
            Some(url) => Some(tool_web_fetch(url)),
            None => Some(Err("web_fetch: missing 'url'".to_string())),
        },
        "skill" => match args.get("name").and_then(|v| v.as_str()) {
            Some(name) => Some(tool_skill(cwd, name)),
            None => Some(Err("skill: missing 'name'".to_string())),
        },
        "comment_check" => Some(tool_comment_check(cwd, args)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn read_write_edit_round_trip() {
        let dir = std::env::temp_dir().join(format!("omo-tools-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let w = tool_write(&dir, &json!({"path": "src/a.txt", "content": "hello\nworld\n"})).unwrap();
        assert!(w.contains("Wrote 12 bytes"));
        let r = tool_read(&dir, &json!({"path": "src/a.txt"})).unwrap();
        assert!(r.contains("1 | hello"));
        let e = tool_edit(&dir, &json!({"path": "src/a.txt", "old_string": "world", "new_string": "rust"})).unwrap();
        assert!(e.contains("Edited"));
        assert!(tool_edit(&dir, &json!({"path": "src/a.txt", "old_string": "missing", "new_string": "x"})).is_err());
        let g = tool_grep(&dir, &json!({"pattern": "rust", "include": "txt"})).unwrap();
        assert!(g.contains("src/a.txt:2"), "grep output: {g:?}");
        let gl = tool_glob(&dir, &json!({"pattern": "**/*.txt"})).unwrap();
        assert!(gl.contains("src/a.txt"));
        let ls = tool_ls(&dir, &json!({})).unwrap();
        assert!(ls.contains("src/"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bash_captures_output() {
        let dir = std::env::temp_dir();
        let out = tool_bash(&dir, &json!({"command": "echo omo-rust-ok", "timeout_secs": 20}), None).unwrap();
        assert!(out.contains("omo-rust-ok"), "{out}");
        assert!(out.contains("exit_code: 0"));
        let timings = logging::recent_timings(300);
        assert!(
            timings.iter().any(|t| t.starts_with("bash:")),
            "missing fixed bash timing label: {timings:?}"
        );
        assert!(
            !timings.iter().any(|t| t.contains("echo omo-rust-ok")),
            "command leaked into timing label: {timings:?}"
        );
    }

    #[test]
    fn bash_drains_output_larger_than_the_pipe_buffer() {
        let dir = std::env::temp_dir();
        let out = tool_bash(
            &dir,
            &json!({
                "command": "echo large-output-start; yes o | head -c 400000; yes e | head -c 400000 >&2",
                "timeout_secs": 20
            }),
            None,
        )
        .unwrap();
        assert!(out.contains("exit_code: 0"), "{out}");
        assert!(out.contains("large-output-start"), "{out}");
        assert!(out.contains("truncated"), "{out}");
        assert!(out.contains("--- stderr ---"), "{out}");
    }

    #[test]
    fn bash_timeout_kills_the_run_and_returns() {
        let dir = std::env::temp_dir();
        let started = Instant::now();
        let out = tool_bash(&dir, &json!({"command": "sleep 30", "timeout_secs": 1}), None).unwrap();
        assert!(out.contains("timed out after 1s"), "{out}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "tool_bash kept waiting after the timeout"
        );
    }

    #[test]
    fn bash_cancel_kills_process_quickly() {
        let dir = std::env::temp_dir();
        let cancel = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            trigger.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let res = tool_bash(
            &dir,
            &json!({"command": "sleep 30", "timeout_secs": 30}),
            Some(cancel.as_ref()),
        );
        let elapsed = started.elapsed();
        assert_eq!(res, Err("Stopped by user.".to_string()));
        assert!(
            elapsed < Duration::from_millis(2000),
            "bash cancel took too long: {elapsed:?}"
        );
    }

    #[test]
    fn bash_scrubs_provider_api_keys_from_child_env() {
        let _lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let keys = [
            "OPENROUTER_API_KEY",
            "OMO_OPENROUTER_API_KEY",
            "OPENCODE_API_KEY",
            "OMO_OPENCODE_API_KEY",
            "OMO_SHELL",
        ];
        let saved: Vec<(&str, Option<std::ffi::OsString>)> =
            keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
        for k in &keys[..4] {
            std::env::set_var(*k, "omo-test-env-scrub-value");
        }
        #[cfg(unix)]
        let command = {
            std::env::set_var("OMO_SHELL", "sh");
            "echo \"OUT=$OPENROUTER_API_KEY|$OPENCODE_API_KEY|$OMO_OPENROUTER_API_KEY|$OMO_OPENCODE_API_KEY\""
        };
        #[cfg(windows)]
        let command = {
            std::env::set_var("OMO_SHELL", "cmd.exe");
            "echo OUT=%OPENROUTER_API_KEY%^|%OPENCODE_API_KEY%^|%OMO_OPENROUTER_API_KEY%^|%OMO_OPENCODE_API_KEY%"
        };
        let result = tool_bash(
            &std::env::temp_dir(),
            &json!({"command": command, "timeout_secs": 20}),
            None,
        );
        for (k, v) in saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        let out = result.unwrap();
        assert!(!out.contains("omo-test-env-scrub-value"), "provider key leaked: {out}");
        assert!(out.contains("OUT="), "{out}");
    }

    #[test]
    fn strips_html() {
        let html = "<html><head><script>alert(1)</script><style>x{}</style></head><body><h1>Title</h1><p>Hello&nbsp;world</p></body></html>";
        let text = strip_html(html);
        assert!(text.contains("Title"));
        assert!(!text.contains("alert"));
    }

    #[test]
    fn strip_html_is_utf8_safe_and_removes_style_blocks() {
        let html = "<p>café — 日本語</p><style>body{color:red}</style><script>x()</script>";
        assert_eq!(strip_html(html), "café — 日本語");
    }

    #[test]
    fn edit_rejects_empty_old_string() {
        let dir = std::env::temp_dir().join(format!(
            "omo-tools-empty-edit-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        tool_write(&dir, &json!({"path": "a.txt", "content": "abc"})).unwrap();
        let err = tool_edit(
            &dir,
            &json!({"path": "a.txt", "old_string": "", "new_string": "x", "replace_all": true}),
        )
        .unwrap_err();
        assert!(err.contains("must not be empty"), "{err}");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "abc");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_containment_blocks_outside_paths_until_opted_in() {
        let _lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let base = std::env::temp_dir().join(format!(
            "omo-tools-contained-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(base.join("outside.txt"), "outside-secret").unwrap();
        let prev = std::env::var_os("OMO_ALLOW_OUTSIDE_WORKSPACE");
        std::env::remove_var("OMO_ALLOW_OUTSIDE_WORKSPACE");
        let err = tool_read(&ws, &json!({"path": "../outside.txt"})).unwrap_err();
        assert!(err.contains("outside the workspace"), "{err}");
        let abs = base.join("outside.txt").to_string_lossy().to_string();
        let err = tool_read(&ws, &json!({"path": abs})).unwrap_err();
        assert!(err.contains("outside the workspace"), "{err}");
        assert!(tool_write(&ws, &json!({"path": "../escape.txt", "content": "nope"})).is_err());
        assert!(!base.join("escape.txt").exists());
        std::env::set_var("OMO_ALLOW_OUTSIDE_WORKSPACE", "1");
        let ok = tool_read(&ws, &json!({"path": "../outside.txt"})).unwrap();
        assert!(ok.contains("outside-secret"), "{ok}");
        match prev {
            Some(v) => std::env::set_var("OMO_ALLOW_OUTSIDE_WORKSPACE", v),
            None => std::env::remove_var("OMO_ALLOW_OUTSIDE_WORKSPACE"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tool_bash_enforces_workspace_containment_on_cwd() {
        let _lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let base = std::env::temp_dir().join(format!(
            "omo-tools-bash-cwd-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        let sub = ws.join("sub");
        let outside = base.join("outside");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let prev = std::env::var_os("OMO_ALLOW_OUTSIDE_WORKSPACE");
        std::env::remove_var("OMO_ALLOW_OUTSIDE_WORKSPACE");

        // Relative escape rejected.
        let rel_err = tool_bash(
            &ws,
            &json!({"command": "echo hi", "cwd": "../outside", "timeout_secs": 10}),
            None,
        )
        .unwrap_err();
        assert!(rel_err.contains("bash:"), "{rel_err}");
        assert!(rel_err.contains("outside the workspace"), "{rel_err}");

        // Absolute path outside workspace rejected.
        let abs_outside = outside.to_string_lossy().to_string();
        let abs_err = tool_bash(
            &ws,
            &json!({"command": "echo hi", "cwd": abs_outside, "timeout_secs": 10}),
            None,
        )
        .unwrap_err();
        assert!(abs_err.contains("outside the workspace"), "{abs_err}");

        // Subdirectory inside workspace allowed.
        let ok_inside = tool_bash(
            &ws,
            &json!({"command": "echo inside-ok", "cwd": "sub", "timeout_secs": 10}),
            None,
        )
        .unwrap();
        assert!(ok_inside.contains("exit_code: 0"), "{ok_inside}");
        assert!(ok_inside.contains("inside-ok"), "{ok_inside}");

        // Opt-in env allows outside cwd.
        std::env::set_var("OMO_ALLOW_OUTSIDE_WORKSPACE", "1");
        let ok_outside = tool_bash(
            &ws,
            &json!({"command": "echo outside-ok", "cwd": "../outside", "timeout_secs": 10}),
            None,
        )
        .unwrap();
        assert!(ok_outside.contains("exit_code: 0"), "{ok_outside}");
        assert!(ok_outside.contains("outside-ok"), "{ok_outside}");

        match prev {
            Some(v) => std::env::set_var("OMO_ALLOW_OUTSIDE_WORKSPACE", v),
            None => std::env::remove_var("OMO_ALLOW_OUTSIDE_WORKSPACE"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn read_and_grep_enforce_file_size_cap() {
        let dir = std::env::temp_dir().join(format!(
            "omo-tools-size-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.txt");
        let mut content = String::from("needle\n");
        content.push_str(&"a".repeat((MAX_READ_BYTES + 1024) as usize));
        std::fs::write(&big, &content).unwrap();
        let err = tool_read(&dir, &json!({"path": "big.txt"})).unwrap_err();
        assert!(err.contains("limit"), "{err}");
        let grep = tool_grep(&dir, &json!({"pattern": "needle"})).unwrap();
        assert_eq!(grep, "No matches.", "grep must skip files above the size cap: {grep}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn glob_double_star_slash_matches_root_and_nested_only() {
        let any = glob_to_regex("**/foo.rs").unwrap();
        assert!(any.is_match("foo.rs"));
        assert!(any.is_match("a/b/foo.rs"));
        assert!(!any.is_match("barfoo.rs"));
        let txt = glob_to_regex("**/*.txt").unwrap();
        assert!(txt.is_match("a.txt"));
        assert!(txt.is_match("src/a.txt"));
    }

    #[test]
    fn web_fetch_rejects_unsafe_schemes_and_hosts() {
        for bad in [
            "file:///etc/passwd",
            "ftp://example.com/x",
            "data:text/plain,hi",
            "gopher://example.com/",
            "http://127.0.0.1:8080/",
            "http://localhost/x",
            "http://[::1]/x",
            "http://10.1.2.3/",
            "http://172.16.0.1/",
            "http://192.168.1.10/",
            "http://169.254.169.254/latest/meta-data/",
            "http://[fe80::1]/",
            "http://0.0.0.0/",
        ] {
            assert!(tool_web_fetch(bad).is_err(), "web_fetch allowed unsafe URL {bad}");
        }
    }

    #[test]
    fn redirect_validation_rejects_unsafe_targets_and_bounds_redirects() {
        let base = parse_http_url("https://example.com/a/b").unwrap();
        let next = resolve_redirect_url(&base, "https://example.com/c").unwrap();
        assert_eq!(next.host, "example.com");
        assert_eq!(next.path_and_query, "/c");
        let rel = resolve_redirect_url(&base, "/d").unwrap();
        assert_eq!(rel.path_and_query, "/d");
        let proto_rel = resolve_redirect_url(&base, "//127.0.0.1/x").unwrap();
        assert_eq!(proto_rel.host, "127.0.0.1");
        assert!(validate_fetch_url(&proto_rel).is_err());
        let imds = resolve_redirect_url(&base, "http://169.254.169.254/latest").unwrap();
        assert!(validate_fetch_url(&imds).is_err());
        assert!(resolve_redirect_url(&base, "file:///etc/passwd").is_err());
        let mut redirects = 0usize;
        for _ in 0..MAX_REDIRECTS {
            let step = redirect_step(
                &base,
                302,
                Some("https://example.com/next"),
                &mut redirects,
                "https://example.com/start",
            )
            .unwrap();
            assert!(step.is_some());
        }
        let err = redirect_step(
            &base,
            302,
            Some("https://example.com/next"),
            &mut redirects,
            "https://example.com/start",
        )
        .unwrap_err();
        assert!(err.contains("too many redirects"), "{err}");
    }

    #[test]
    fn skill_lookup_rejects_traversal() {
        let base = std::env::temp_dir().join(format!(
            "omo-tools-skill-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let cwd = base.join("ws");
        std::fs::create_dir_all(cwd.join(".agents").join("skills")).unwrap();
        std::fs::create_dir_all(cwd.join(".agents").join("secret")).unwrap();
        std::fs::write(cwd.join(".agents").join("secret").join("SKILL.md"), "secret").unwrap();
        std::fs::create_dir_all(cwd.join(".agents").join("skills").join("good")).unwrap();
        std::fs::write(
            cwd.join(".agents").join("skills").join("good").join("SKILL.md"),
            "good skill",
        )
        .unwrap();
        assert!(find_skill_file(&cwd, "../secret").is_none());
        assert!(find_skill_file(&cwd, "a/b").is_none());
        assert!(find_skill_file(&cwd, "..\\secret").is_none());
        assert!(find_skill_file(&cwd, "good").is_some());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn shell_flags_are_selected_by_basename() {
        assert_eq!(shell_args_for_program("cmd.exe", "echo hi"), vec!["/C", "echo hi"]);
        assert_eq!(
            shell_args_for_program("C:\\Windows\\System32\\cmd.exe", "echo hi"),
            vec!["/C", "echo hi"]
        );
        assert_eq!(shell_args_for_program("cmd", "echo hi"), vec!["/C", "echo hi"]);
        assert_eq!(
            shell_args_for_program("pwsh.exe", "echo hi"),
            vec!["-NoProfile", "-Command", "echo hi"]
        );
        assert_eq!(
            shell_args_for_program("powershell", "echo hi"),
            vec!["-NoProfile", "-Command", "echo hi"]
        );
        assert_eq!(shell_args_for_program("/bin/bash", "echo hi"), vec!["-c", "echo hi"]);
    }

    #[cfg(windows)]
    #[test]
    fn omo_shell_cmd_uses_slash_c_with_raw_arg_preserving_quotes() {
        let _lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev = std::env::var_os("OMO_SHELL");
        std::env::set_var("OMO_SHELL", "cmd.exe");
        let dir = std::env::temp_dir();
        let out = tool_bash(
            &dir,
            &json!({"command": "echo \"quoted-value\"", "timeout_secs": 20}),
            None,
        );
        match prev {
            Some(v) => std::env::set_var("OMO_SHELL", v),
            None => std::env::remove_var("OMO_SHELL"),
        }
        let out = out.unwrap();
        assert!(out.contains("exit_code: 0"), "{out}");
        assert!(out.contains("quoted-value"), "{out}");
    }

    #[cfg(unix)]
    #[test]
    fn bash_timeout_kills_unix_process_group_and_grandchildren() {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let dir = std::env::temp_dir().join(format!(
            "omo-tools-pgid-{}-{}",
            std::process::id(),
            util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("grandchild.pid");
        let cmd = format!(
            "sleep 30 & echo $! > '{}'; wait",
            pid_file.display()
        );
        let out = tool_bash(&dir, &json!({"command": cmd, "timeout_secs": 1}), None).unwrap();
        assert!(out.contains("timed out after 1s"), "{out}");
        let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let alive = unsafe { kill(pid, 0) == 0 };
        assert!(!alive, "grandchild process {pid} survived timeout");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
