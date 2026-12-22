use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_omo-code")
}

fn unique_base(tag: &str) -> PathBuf {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("omo-cli-it-{tag}-{}-{ms}", std::process::id()))
}

struct Sandbox {
    base: PathBuf,
    home: PathBuf,
    code: PathBuf,
    ws: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        let base = unique_base(tag);
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("omo-home");
        let code = base.join("code-home");
        let ws = base.join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&code).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        Self { base, home, code, ws }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(bin());
        cmd.arg("--cwd")
            .arg(&self.ws)
            .env("OMO_HOME", &self.home)
            .env("OMO_CODE_HOME", &self.code)
            .env("OMO_PLUGINS_DIR", self.base.join("plugins"))
            .env("NO_COLOR", "1")
            .env_remove("OPENROUTER_API_KEY")
            .env_remove("OMO_OPENROUTER_API_KEY")
            .env_remove("OPENCODE_API_KEY")
            .env_remove("OMO_OPENCODE_API_KEY");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("run omo-code")
    }

    fn json_in_sessions(&self) -> Vec<PathBuf> {
        let dir = self.code.join("sessions");
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                if entry.path().extension().and_then(|e| e.to_str()) == Some("json") {
                    out.push(entry.path());
                }
            }
        }
        out
    }

    fn auth_json(&self) -> serde_json::Value {
        let path = self.home.join("agent").join("auth.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| serde_json::json!({}))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn read_only_cli_invocations_write_zero_session_files() {
    for args in [
        vec!["--list-models"],
        vec!["--doctor"],
        vec!["--status"],
        vec!["--eval", "/help"],
    ] {
        let sandbox = Sandbox::new("readonly");
        let out = sandbox.run(&args);
        assert!(
            out.status.success(),
            "{args:?} failed: status={:?} stderr={}",
            out.status,
            stderr_of(&out)
        );
        let files = sandbox.json_in_sessions();
        assert!(
            files.is_empty(),
            "{args:?} created session files: {files:?}"
        );
        let sessions = sandbox.code.join("sessions");
        if sessions.is_dir() {
            assert!(
                !sessions.join("_index.json").exists(),
                "{args:?} created a session index"
            );
        }
    }
}

#[test]
fn eval_connect_masks_key_canonicalizes_provider_and_rejects_extra_args() {
    let sandbox = Sandbox::new("connect");
    let out = sandbox.run(&["--eval", "/connect OpenCode Go sk-secret-12345"]);
    let stdout = stdout_of(&out);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    assert!(
        !stdout.contains("sk-secret-12345"),
        "eval printed raw API key: {stdout}"
    );
    assert!(stdout.contains("REDACTED"), "{stdout}");
    assert_eq!(sandbox.auth_json()["opencode-go"]["key"], "sk-secret-12345");

    let out = sandbox.run(&["--eval", "/connect OpenCode Zen sk-zen-12345"]);
    let stdout = stdout_of(&out);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    assert!(!stdout.contains("sk-zen-12345"), "{stdout}");
    assert_eq!(sandbox.auth_json()["opencode-zen"]["key"], "sk-zen-12345");
    assert_eq!(sandbox.auth_json()["opencode-go"]["key"], "sk-secret-12345");

    let out = sandbox.run(&[
        "--eval",
        "/connect openrouter sk-test-123 http://127.0.0.1:9999/v1",
    ]);
    let stdout = stdout_of(&out);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    assert!(stdout.contains("Usage: /connect openrouter"), "{stdout}");
    assert!(!stdout.contains("sk-test-123"), "{stdout}");
    assert!(sandbox.auth_json().get("openrouter").is_none());

    let out = sandbox.run(&["--eval", "/connect bogus sk-unknown-12345"]);
    let stdout = stdout_of(&out);
    assert!(!stdout.contains("sk-unknown-12345"), "{stdout}");
}

#[test]
fn selftest_sets_omo_home_and_does_not_write_to_fake_host_home() {
    let sandbox = Sandbox::new("selftest");
    let fake_home = sandbox.base.join("fake-user-home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let out = sandbox
        .command()
        .arg("--selftest")
        .env("HOME", &fake_home)
        .env("USERPROFILE", &fake_home)
        .output()
        .expect("run selftest");
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "selftest failed:\n{stdout}\n{stderr}");
    assert!(
        stdout
            .lines()
            .any(|l| l.starts_with("selftest:") && l.contains("0 failed")),
        "{stdout}"
    );
    assert!(
        !fake_home.join(".omo").exists(),
        "selftest bypassed OMO_HOME and wrote to the host home: {:?}",
        fake_home.join(".omo")
    );
}

#[test]
fn interactive_repl_connect_prompts_and_dispatches_canonical_provider() {
    use std::io::Write;
    use std::process::Stdio;
    let sandbox = Sandbox::new("repl");
    let mut child = sandbox
        .command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn omo-code repl");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        stdin
            .write_all(b"/connect \"OpenCode Go\"\nsk-interactive-12345\n/quit\n")
            .unwrap();
        stdin.flush().unwrap();
    }
    let out = child.wait_with_output().expect("wait repl");
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(
        out.status.success(),
        "interactive connect failed: stdout={stdout} stderr={stderr}"
    );
    assert!(
        !stdout.contains("sk-interactive-12345"),
        "interactive connect echoed the API key: {stdout}"
    );
    assert_eq!(
        sandbox.auth_json()["opencode-go"]["key"],
        "sk-interactive-12345"
    );
}

#[test]
fn eval_executes_direct_subagent_instead_of_dropping_it() {
    let sandbox = Sandbox::new("subagent");
    let out = sandbox.run(&["--eval", "/subagent explore hello world"]);
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(
        stdout.contains("Subagent explore"),
        "direct subagent was not dispatched: stdout={stdout} stderr={stderr}"
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "direct_subagent execution should attempt provider resolution and surface the error: stdout={stdout} stderr={stderr}"
    );
    assert!(stderr.contains("error:"), "stderr={stderr}");
    let sessions = sandbox.json_in_sessions();
    let _ = sessions;
}
