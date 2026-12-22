use omo_core::session::{Session, SessionStore};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_omo-code")
}

fn fresh_sandbox(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("omo-cli-e2e-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(dir.join("omo-home")).unwrap();
    std::fs::create_dir_all(dir.join("code-home")).unwrap();
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    dir
}

fn run_cli(sandbox: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("OMO_HOME", sandbox.join("omo-home"))
        .env("OMO_CODE_HOME", sandbox.join("code-home"))
        .env("OMO_PLUGINS_DIR", sandbox.join("plugins"))
        .env("USERPROFILE", sandbox)
        .env("HOME", sandbox)
        .env("NO_COLOR", "1")
        .env_remove("OPENROUTER_API_KEY")
        .env_remove("OMO_OPENROUTER_API_KEY")
        .env_remove("OPENCODE_API_KEY")
        .env_remove("OMO_OPENCODE_API_KEY");
    cmd.output().expect("spawn omo-code")
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

#[test]
fn cli_help_long() {
    let sb = fresh_sandbox("help-long");
    let out = run_cli(&sb, &["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("Usage: omo-code [options]"), "{s}");
    assert!(s.contains("--list-models"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_help_short() {
    let sb = fresh_sandbox("help-short");
    let out = run_cli(&sb, &["-h"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout_str(&out).contains("Usage: omo-code [options]"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_version_long() {
    let sb = fresh_sandbox("ver-long");
    let out = run_cli(&sb, &["--version"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("Oh My OpenCode"), "{s}");
    assert!(s.contains("DeepSeek: V4.1 Flash 1214 {TEE}"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_version_short() {
    let sb = fresh_sandbox("ver-short");
    let out = run_cli(&sb, &["-v"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout_str(&out).contains("Oh My OpenCode"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_doctor() {
    let sb = fresh_sandbox("doctor");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--doctor"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("PASS model lock"), "{s}");
    assert!(s.contains("plugins"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_status() {
    let sb = fresh_sandbox("status");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--status"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("DeepSeek: V4.1 Flash 1214 {TEE}"), "{s}");
    assert!(s.contains("Moore: state="), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_list_models() {
    let sb = fresh_sandbox("list-models");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--list-models"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("DeepSeek: V4.1 Flash 1214 {TEE}"), "{s}");
    assert!(s.contains("exactly 1 model"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_list_plugins() {
    let sb = fresh_sandbox("list-plugins");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--list-plugins"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("core-slash"), "{s}");
    assert!(s.contains("plugin-moore-automaton"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_list_commands() {
    let sb = fresh_sandbox("list-cmds");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--list-commands"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("/goal"), "{s}");
    assert!(s.contains("/moore"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_list_tools() {
    let sb = fresh_sandbox("list-tools");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--list-tools"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("Enabled tools:"), "{s}");
    assert!(s.contains("moore_drive"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_list_agents() {
    let sb = fresh_sandbox("list-agents");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--list-agents"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("@sisyphus"), "{s}");
    assert!(s.contains("@explore"), "{s}");
    assert!(s.contains("@ultrabrain"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_moore_dot() {
    let sb = fresh_sandbox("moore-dot");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--moore-dot"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("stateDiagram-v2"), "{s}");
    assert!(s.contains("digraph moore"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_eval_help() {
    let sb = fresh_sandbox("eval-help");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--eval", "/help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout_str(&out).contains("slash commands"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_eval_models() {
    let sb = fresh_sandbox("eval-models");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--eval", "/models"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout_str(&out).contains("DeepSeek: V4.1 Flash 1214 {TEE}"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_eval_agents() {
    let sb = fresh_sandbox("eval-agents");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--eval", "/agents"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout_str(&out).contains("@visual-engineering"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_eval_moore_status() {
    let sb = fresh_sandbox("eval-moore");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--eval", "/moore status"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout_str(&out).contains("Moore automaton"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_eval_unknown_gaol_exits_1() {
    let sb = fresh_sandbox("eval-gaol");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--eval", "/gaol"]);
    assert_eq!(out.status.code(), Some(1));
    let s = stdout_str(&out);
    assert!(s.contains("Unknown command /gaol"), "{s}");
    assert!(s.contains("/goal"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_cwd_missing_value_exits_2() {
    let sb = fresh_sandbox("miss-cwd");
    let out = run_cli(&sb, &["--cwd"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("--cwd requires a path"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_p_missing_value_exits_2() {
    let sb = fresh_sandbox("miss-p");
    let out = run_cli(&sb, &["-p"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("--print requires a prompt"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_print_missing_value_exits_2() {
    let sb = fresh_sandbox("miss-print");
    let out = run_cli(&sb, &["--print"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("--print requires a prompt"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_eval_missing_value_exits_2() {
    let sb = fresh_sandbox("miss-eval");
    let out = run_cli(&sb, &["--eval"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("--eval requires a slash command"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_resume_missing_value_exits_2() {
    let sb = fresh_sandbox("miss-resume");
    let out = run_cli(&sb, &["--resume"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("--resume requires a session id"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_unknown_long_flag_exits_2() {
    let sb = fresh_sandbox("unk-long");
    let out = run_cli(&sb, &["--nope"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("Unknown option: --nope"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_unknown_short_flag_exits_2() {
    let sb = fresh_sandbox("unk-short");
    let out = run_cli(&sb, &["-z"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("Unknown option: -z"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_extra_positional_arg_exits_2() {
    let sb = fresh_sandbox("extra-pos");
    let out = run_cli(&sb, &["first", "second"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("Unknown option: second"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_resume_nonexistent_reports_not_found_and_starts_new() {
    let sb = fresh_sandbox("resume-missing");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--resume", "nonexistent", "--status"]);
    assert_eq!(out.status.code(), Some(0));
    let s = stdout_str(&out);
    assert!(s.contains("Session 'nonexistent' was not found"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_resume_subagent_session_exits_1() {
    let sb = fresh_sandbox("resume-child");
    let store = SessionStore::new(sb.join("code-home").join("sessions"));
    let parent = Session::new(&sb);
    let child = Session::new_child(&parent, &sb, "explore", "child");
    let child_id = child.id.clone();
    store.save(&parent).unwrap();
    store.save(&child).unwrap();

    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--resume", &child_id]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_str(&out).contains("Cannot resume subagent session"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_print_without_api_key_exits_1() {
    let sb = fresh_sandbox("print-nokey");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "-p", "hello"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_str(&out).contains("error:"));
    let _ = std::fs::remove_dir_all(&sb);
}

#[test]
fn cli_eval_normalizes_whitespace_and_repeated_leading_slashes() {
    let sb = fresh_sandbox("eval-normalize");
    let cwd = sb.display().to_string();
    let out = run_cli(&sb, &["--cwd", &cwd, "--eval", "  ///models  "]);
    assert_eq!(out.status.code(), Some(0), "stderr={}", stderr_str(&out));
    let s = stdout_str(&out);
    assert!(s.contains("DeepSeek: V4.1 Flash 1214 {TEE}"), "{s}");
    let _ = std::fs::remove_dir_all(&sb);
}
