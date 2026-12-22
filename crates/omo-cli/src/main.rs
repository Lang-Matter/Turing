use omo_agent::app::{AgentEvent, App, SessionPick};
use omo_agent::provider::{ChatResponse, ScriptedProvider};
use omo_core::config;
use omo_core::model;
use omo_core::session::ToolCall;
use omo_core::slash;
use omo_core::{APP_NAME, APP_TAGLINE, APP_VERSION};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

struct Colors {
    enabled: bool,
}

impl Colors {
    fn new() -> Self {
        let enabled = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        Self { enabled }
    }
    fn paint(&self, code: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
    fn cyan(&self, t: &str) -> String { self.paint("36", t) }
    fn green(&self, t: &str) -> String { self.paint("32", t) }
    fn dim(&self, t: &str) -> String { self.paint("2", t) }
    fn red(&self, t: &str) -> String { self.paint("31", t) }
    fn bold(&self, t: &str) -> String { self.paint("1", t) }
}

fn print_banner(app: &App, colors: &Colors) {
    let m = model::only_model();
    println!("{}", colors.bold(&format!("{APP_NAME} {APP_VERSION} — {APP_TAGLINE}")));
    println!(
        "Model: {}  {}",
        colors.cyan(m.display_name),
        colors.dim("(the only model available post-install)")
    );
    println!("Workspace: {}", app.cwd.display());
    println!(
        "{} plugins enabled | {} tools | {} agents | session {}",
        app.plugins.enabled_ids().len(),
        app.plugins.enabled_tools().len(),
        app.agents.len(),
        app.session.id
    );
    println!(
        "Credential: {}",
        colors.dim(&app.credential_label())
    );
    println!("{}", colors.dim("Type a prompt to work, or /help for slash commands. /quit to exit."));
    println!();
}

fn print_events(event: &AgentEvent, colors: &Colors) {
    match event {
        AgentEvent::Status(s) => println!("{}", colors.dim(&format!("  [{s}]"))),
        AgentEvent::AssistantDelta(_) => {}
        AgentEvent::Stopped => println!("{}", colors.dim("  [stopped]")),
        AgentEvent::Assistant(text) => println!("{}\n", colors.green(text)),
        AgentEvent::ToolCall { name, arguments } => {
            println!("{}", colors.cyan(&format!("  -> {name}({})", squeeze(arguments, 140))))
        }
        AgentEvent::ToolResult { name, content } => println!(
            "{}",
            colors.dim(&format!("  <- {name}: {}", squeeze(content, 240)))
        ),
        AgentEvent::Subagent { id, agent, status, steps, preview } => println!(
            "{}",
            colors.cyan(&format!(
                "  [subagent {agent} · {status} · {steps} step(s) · {id}] {}",
                squeeze(preview, 160)
            ))
        ),
        AgentEvent::Compacted { removed, tokens_before, summary } => println!(
            "{}",
            colors.dim(&format!(
                "  [compacted {removed} message(s) · ~{tokens_before} tokens before · {}]",
                squeeze(summary, 160)
            ))
        ),
        AgentEvent::Error(e) => eprintln!("{}", colors.red(&format!("  error: {e}"))),
        AgentEvent::Done { usage, steps } => {
            if usage.total_tokens > 0 {
                println!(
                    "{}",
                    colors.dim(&format!(
                        "  [{} step(s), tokens: {} in / {} out]",
                        steps, usage.prompt_tokens, usage.completion_tokens
                    ))
                );
            }
        }
    }
}

fn squeeze(text: &str, max: usize) -> String {
    let one_line: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let compact = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() > max {
        format!("{}…", compact.chars().take(max).collect::<String>())
    } else {
        compact
    }
}

fn run_agent_prompt(app: &mut App, prompt: &str, colors: &Colors, quiet: bool) -> Result<String, String> {
    let provider = app.provider()?;
    let mut streamed = false;
    let mut callback = |event: AgentEvent| {
        if let AgentEvent::AssistantDelta(d) = &event {
            streamed = true;
            if !quiet {
                use std::io::Write;
                print!("{}", colors.green(d));
                let _ = std::io::stdout().flush();
            }
            return;
        }
        if let AgentEvent::Assistant(_) = &event {
            if streamed {
                streamed = false;
                if !quiet {
                    println!("\n");
                }
                return;
            }
        }
        if !quiet {
            print_events(&event, colors);
        }
    };
    app.run_with_loop(prompt, &provider, &mut callback, None)
}

fn handle_slash(app: &mut App, line: &str, colors: &Colors, quiet: bool) -> Result<bool, String> {
    let outcome = app.handle_slash(line);
    if !quiet {
        for l in &outcome.lines {
            println!("{l}");
        }
    }
    if let Some(prompt) = outcome.agent_prompt {
        let _ = run_agent_prompt(app, &prompt, colors, quiet)?;
    }
    if let Some((agent, prompt)) = outcome.direct_subagent {
        let provider = app.provider()?;
        let mut callback = |event: AgentEvent| {
            if !quiet {
                print_events(&event, colors);
            }
        };
        let text = app.run_direct_subagent(&agent, &prompt, &provider, &mut callback, None)?;
        if !quiet {
            println!("{}\n", colors.green(&text));
        }
    }
    Ok(outcome.quit)
}

fn prompt_line(prompt: &str) -> String {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => String::new(),
        Ok(_) => line.trim().to_string(),
    }
}

fn mask_sensitive_text(text: &str, keys: &[String]) -> String {
    let mut out = text.to_string();
    let mut sorted: Vec<&String> = keys.iter().filter(|k| !k.trim().is_empty()).collect();
    sorted.sort_by(|a, b| b.len().cmp(&a.len()));
    for key in sorted {
        out = out.replace(key.trim(), "[REDACTED]");
    }
    omo_core::util::redact_secrets(&out)
}

fn prepare_eval_command(cmd: &str) -> (String, String, Vec<String>) {
    let Some(parsed) = slash::parse_slash(cmd) else {
        return (cmd.to_string(), cmd.to_string(), Vec::new());
    };
    if !matches!(parsed.name.as_str(), "connect" | "login" | "auth") {
        return (cmd.to_string(), cmd.to_string(), Vec::new());
    }
    match config::parse_provider_args(&parsed.args) {
        Some((info, rest)) => {
            let keys: Vec<String> = rest.to_vec();
            let display = if rest.is_empty() {
                format!("/{} {}", parsed.name, info.id)
            } else {
                format!("/{} {} [REDACTED]", parsed.name, info.id)
            };
            let dispatch = if rest.is_empty() {
                format!("/connect {}", info.id)
            } else if rest.len() == 1 {
                format!("/connect {} {}", info.id, rest[0])
            } else {
                cmd.to_string()
            };
            (display, dispatch, keys)
        }
        None => {
            if parsed.args.len() >= 2 {
                let keys = parsed.args[1..].to_vec();
                let display = format!("/{} {} [REDACTED]", parsed.name, parsed.args[0]);
                (display, cmd.to_string(), keys)
            } else {
                (cmd.to_string(), cmd.to_string(), Vec::new())
            }
        }
    }
}

fn connect_missing_key(args: &[String]) -> bool {
    if args.is_empty() {
        return true;
    }
    matches!(config::parse_provider_args(args), Some((_, rest)) if rest.is_empty())
}

/// Normalize CLI/interactive slash input: trim whitespace and collapse accidental repeated
/// leading slashes (e.g. `//goal` -> `/goal`) so parsing, dispatch and suggestions agree.
fn normalize_slash_input(line: &str) -> String {
    let trimmed = line.trim();
    match trimmed.strip_prefix('/') {
        Some(rest) => {
            let rest = rest.trim_start_matches('/').trim_start();
            if rest.is_empty() {
                "/".to_string()
            } else {
                format!("/{rest}")
            }
        }
        None => trimmed.to_string(),
    }
}

fn handle_connect_interactive(app: &mut App, line: &str, colors: &Colors, quiet: bool) -> Result<bool, String> {
    let normalized = normalize_slash_input(line);
    let Some(parsed) = slash::parse_slash(&normalized) else {
        return handle_slash(app, &normalized, colors, quiet);
    };
    if !connect_missing_key(&parsed.args) {
        return handle_slash(app, &normalized, colors, quiet);
    }
    let outcome = app.handle_slash(&normalized);
    if !quiet {
        for l in &outcome.lines {
            println!("{l}");
        }
    }
    let info = if parsed.args.is_empty() {
        config::find_provider("opencode-go")
    } else {
        config::parse_provider_args(&parsed.args).map(|(info, _)| info)
    };
    let Some(info) = info else {
        return Ok(false);
    };
    let key = prompt_line(&format!("API key for {} (echoed in this terminal): ", info.name));
    if key.trim().is_empty() {
        println!("Connect cancelled — no key entered.");
        return Ok(false);
    }
    handle_slash(app, &format!("/connect {} {}", info.id, key.trim()), colors, quiet)
}

fn repl(app: &mut App, colors: &Colors) -> i32 {
    print_banner(app, colors);
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    loop {
        print!("{} ", colors.cyan("omo>"));
        let _ = stdout.flush();
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => {
                println!();
                break;
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("input error: {e}");
                return 1;
            }
        }
        let trimmed = normalize_slash_input(&line);
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('/') {
            let connect_line = ["/connect", "/login", "/auth"]
                .iter()
                .any(|c| trimmed == *c || trimmed.starts_with(&format!("{c} ")));
            let result = if connect_line {
                handle_connect_interactive(app, &trimmed, colors, false)
            } else {
                handle_slash(app, &trimmed, colors, false)
            };
            match result {
                Ok(true) => break,
                Ok(false) => {}
                Err(e) => eprintln!("{}", colors.red(&format!("error: {e}"))),
            }
        } else {
            if let Err(e) = run_agent_prompt(app, &trimmed, colors, false) {
                eprintln!("{}", colors.red(&format!("error: {e}")));
            }
        }
    }
    0
}

fn run_selftest() -> i32 {
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut check = |all_ok: &mut bool, name: &str, ok: bool, detail: &str| {
        if ok {
            passed += 1;
            println!("PASS {name}: {detail}");
        } else {
            failed += 1;
            *all_ok = false;
            println!("FAIL {name}: {detail}");
        }
    };
    let mut all_ok = true;
    let tmp = std::env::temp_dir().join(format!("omo-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("AGENTS.md"), "# Test workspace\nVerify on the real surface.\n").unwrap();
    std::env::set_var("OMO_HOME", tmp.join("omo-home"));
    std::env::set_var("OMO_CODE_HOME", tmp.join("code-home"));

    let mut app = match App::new(&tmp) {
        Ok(a) => a,
        Err(e) => {
            println!("FAIL app init: {e}");
            return 1;
        }
    };

    check(
        &mut all_ok,
        "single-model-catalog",
        model::AVAILABLE_MODELS.len() == 1
            && model::only_model().display_name == "DeepSeek: V4.1 Flash 1214 {TEE}"
            && model::resolve_model("openai/gpt-6.3-astra").is_err(),
        &format!("only model exposed: {}", model::only_model().display_name),
    );

    let out = app.handle_slash("/models");
    check(
        &mut all_ok,
        "slash-models",
        out.lines.iter().any(|l| l.contains("DeepSeek: V4.1 Flash 1214 {TEE}"))
            && out.lines.iter().any(|l| l.contains("exactly 1 model")),
        &out.lines.join(" | "),
    );
    let out = app.handle_slash("/model openai/gpt-6.3-astra");
    check(
        &mut all_ok,
        "model-lock-refusal",
        out.lines.join(" ").contains("Only one model is available post-install"),
        &out.lines.join(" "),
    );
    let out = app.handle_slash("/goal ship the Rust port");
    check(
        &mut all_ok,
        "slash-goal",
        app.session.goal.is_active() && out.lines.iter().any(|l| l.contains("Goal set")),
        &app.session.goal.status_line(),
    );
    let _ = app.handle_slash("/goal pause");
    let _ = app.handle_slash("/goal resume");
    check(
        &mut all_ok,
        "slash-goal-pause-resume",
        app.session.goal.is_active() && app.session.goal.iterations == 0,
        &app.session.goal.status_line(),
    );
    let out = app.handle_slash("/thinking high");
    check(
        &mut all_ok,
        "slash-thinking",
        app.session.reasoning == "high" && out.lines.join(" ").contains("high"),
        &app.session.reasoning,
    );
    let out = app.handle_slash("/agents");
    check(
        &mut all_ok,
        "slash-agents",
        agents_line_ok(&out.lines),
        &format!("{} lines", out.lines.len()),
    );
    let out = app.handle_slash("/plugins");
    check(
        &mut all_ok,
        "slash-plugins",
        out.lines.iter().any(|l| l.contains("core-slash"))
            && out.lines.iter().any(|l| l.contains("plugin-moore-automaton")),
        &format!("{} lines", out.lines.len()),
    );
    let _ = app.handle_slash("/plugin disable plugin-web");
    let web_disabled = !app.plugins.is_enabled("plugin-web");
    let _ = app.handle_slash("/plugin enable plugin-web");
    check(
        &mut all_ok,
        "plugin-toggle",
        web_disabled && app.plugins.is_enabled("plugin-web"),
        "plugin-web toggle on/off works and core plugins remain protected",
    );
    let core_refused = app.handle_slash("/plugin disable core-tools");
    check(
        &mut all_ok,
        "core-plugin-protected",
        core_refused.lines.join(" ").contains("cannot be disabled"),
        &core_refused.lines.join(" "),
    );

    let out = app.handle_slash("/moore snapshot selftest");
    let out2 = app.handle_slash("/moore freeze");
    let frozen = app.session.automaton.frozen;
    let out3 = app.handle_slash("/moore resume");
    let out4 = app.handle_slash("/moore rewind");
    check(
        &mut all_ok,
        "moore-reverse-drive",
        out.lines.join(" ").contains("Snapshot #")
            && out2.lines.join(" ").contains("frozen")
            && frozen
            && out3.lines.join(" ").contains("resumed")
            && out4.lines.join(" ").contains("Rewound"),
        &format!("{} / {} / {}", out.lines.join(" "), out3.lines.join(" "), out4.lines.join(" ")),
    );
    let dot = app.handle_slash("/moore dot");
    check(
        &mut all_ok,
        "moore-diagram",
        dot.lines.iter().any(|l| l.contains("stateDiagram-v2")),
        "mermaid + dot diagrams generated",
    );

    let out = app.handle_slash("/remember always verify with cargo test");
    let out2 = app.handle_slash("/memory search cargo");
    check(
        &mut all_ok,
        "memory-remember-search",
        out.lines.join(" ").contains("Remembered")
            && out2.lines.join(" ").contains("match(es)"),
        &out2.lines.join(" "),
    );

    for (cmd, expected) in [
        ("/status", "DeepSeek: V4.1 Flash 1214 {TEE}"),
        ("/doctor", "model lock"),
        ("/tools", "Enabled tools"),
        ("/commands", "goal"),
        ("/help", "slash commands"),
        ("/memory list", "Memory notes"),
        ("/sessions", "Sessions"),
        ("/tasks", "No todos"),
        ("/theme dark", "Theme set"),
        ("/version", "Oh My OpenCode"),
    ] {
        let out = app.handle_slash(cmd);
        check(
            &mut all_ok,
            &format!("slash{}", cmd.replace(['/', ' '], "-")),
            out.lines.iter().any(|l| l.contains(expected)),
            &out.lines.iter().take(2).cloned().collect::<Vec<_>>().join(" | "),
        );
    }

    let out = app.handle_slash("/autoloop status");
    check(
        &mut all_ok,
        "slash-autoloop",
        out.lines.join(" ").contains("Autonomous goal loop"),
        &out.lines.join(" | "),
    );
    let out = app.handle_slash("/autoloop max 3");
    check(
        &mut all_ok,
        "autoloop-max",
        app.goal_max_iterations() == 3 && out.lines.join(" ").contains("cap set to 3"),
        &out.lines.join(" | "),
    );
    let out = app.handle_slash("/autocompact status");
    check(
        &mut all_ok,
        "slash-autocompact",
        out.lines.join(" ").contains("Auto-compaction"),
        &out.lines.join(" | "),
    );
    let out = app.handle_slash("/logs");
    check(
        &mut all_ok,
        "slash-logs",
        out.lines.iter().any(|l| l.contains("Log file:")),
        &out.lines.iter().take(2).cloned().collect::<Vec<_>>().join(" | "),
    );
    let out = app.handle_slash("/perf");
    check(
        &mut all_ok,
        "slash-perf",
        out.lines.join(" ").contains("Session ~"),
        &out.lines.iter().take(2).cloned().collect::<Vec<_>>().join(" | "),
    );
    let out = app.handle_slash("/subagents");
    check(
        &mut all_ok,
        "slash-subagents",
        out.lines.join(" ").contains("No subagent runs"),
        &out.lines.iter().take(2).cloned().collect::<Vec<_>>().join(" | "),
    );
    let out = app.handle_slash("/connect");
    check(
        &mut all_ok,
        "slash-connect-list",
        out.lines.iter().any(|l| l.contains("OpenCode Go") && l.contains("opencode-go")),
        &out.lines.iter().take(2).cloned().collect::<Vec<_>>().join(" | "),
    );
    let out = app.handle_slash("/connect \"OpenCode Go\"");
    check(
        &mut all_ok,
        "slash-connect-select",
        out.lines.join(" ").contains("OpenCode Go selected"),
        &out.lines.join(" | "),
    );
    let out = app.handle_slash("/handoff selftest note");
    let handoff_path = out.lines.iter().find(|l| l.contains("Handoff written to")).cloned().unwrap_or_default();
    check(
        &mut all_ok,
        "slash-handoff",
        handoff_path.contains("Handoff written to") && out.lines.iter().any(|l| l.contains("omo-code --resume")),
        &handoff_path,
    );
    let out = app.handle_slash("/bug selftest");
    check(
        &mut all_ok,
        "slash-bug",
        out.lines.join(" ").contains("Bug report written to"),
        &out.lines.join(" "),
    );
    let unknown = app.handle_slash("/gaol");
    check(
        &mut all_ok,
        "slash-unknown-suggestion",
        unknown.lines.iter().any(|l| l.contains("/goal")),
        &unknown.lines.join(" | "),
    );

    let scripted = ScriptedProvider::new(
        "selftest",
        vec![
            Ok(ChatResponse {
                content: String::new(),
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "write".into(),
                    arguments: r#"{"path":"hello.txt","content":"hello from oh my opencode\n"}"#.into(),
                }],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            }),
            Ok(ChatResponse {
                content: String::new(),
                tool_calls: vec![ToolCall {
                    id: "call_2".into(),
                    name: "create_goal".into(),
                    arguments: r#"{"objective":"finish selftest"}"#.into(),
                }],
                finish_reason: "tool_calls".into(),
                model: model::only_model().api_model.into(),
                ..Default::default()
            }),
            Ok(ChatResponse {
                content: "Wrote hello.txt and set the goal.".into(),
                finish_reason: "stop".into(),
                model: model::only_model().api_model.into(),
                usage: omo_agent::Usage {
                    prompt_tokens: 100,
                    completion_tokens: 20,
                    total_tokens: 120,
                },
                ..Default::default()
            }),
        ],
    );
    let mut events = Vec::new();
    let result = app.run_turn("write a file and set a goal", &scripted, &mut |e| events.push(e));
    let file_content = std::fs::read_to_string(tmp.join("hello.txt")).unwrap_or_default();
    let requests = scripted.requests.lock().unwrap();
    let model_ok = requests.iter().all(|r| r.model.api_model == model::only_model().api_model);
    check(
        &mut all_ok,
        "agent-loop-tools",
        result.as_deref() == Ok("Wrote hello.txt and set the goal.")
            && file_content.contains("hello from oh my opencode")
            && app.session.goal.objective.as_deref() == Some("finish selftest")
            && events.iter().any(|e| matches!(e, AgentEvent::ToolCall { name, .. } if name == "write")),
        &format!("result: {:?}, file bytes: {}, events: {}", result, file_content.len(), events.len()),
    );
    check(
        &mut all_ok,
        "provider-single-model-request",
        model_ok && !requests.is_empty(),
        &format!("{} provider request(s), all using {}", requests.len(), model::only_model().api_model),
    );
    check(
        &mut all_ok,
        "moore-transitions-recorded",
        app.session.automaton.transitions.len() >= 5 && app.session.automaton.event_count >= 5,
        &format!("{} transitions", app.session.automaton.transitions.len()),
    );
    let saved = app.store.load(&app.session.id);
    check(
        &mut all_ok,
        "session-persistence",
        saved.map(|s| s.messages.len() == app.session.messages.len()).unwrap_or(false),
        &format!("session {} persisted with {} messages", app.session.id, app.session.messages.len()),
    );
    let tool_defs = omo_core::tools::enabled_tool_specs(&app.plugins);
    check(
        &mut all_ok,
        "tool-registry",
        tool_defs.iter().any(|t| t.name == "read")
            && tool_defs.iter().any(|t| t.name == "task")
            && tool_defs.iter().any(|t| t.name == "moore_drive"),
        &format!("{} tools enabled", tool_defs.len()),
    );
    let slash_count = slash::COMMANDS.len();
    check(
        &mut all_ok,
        "slash-command-coverage",
        ["goal", "refactor", "ulw-execute", "stop-continuation", "remove-ai-slops", "handoff", "hyperplan", "computer", "init-deep", "thinking", "efforts", "autocompact", "autoloop", "map", "ultracode", "mass-ulw", "subagent", "subagents", "logs", "perf", "connect", "disconnect"]
            .iter()
            .all(|c| slash::find_spec(c).is_some()),
        &format!("{slash_count} slash commands registered"),
    );
    let quit = app.handle_slash("/quit");
    check(&mut all_ok, "slash-quit", quit.quit, "quit flag set");

    let _ = std::fs::remove_dir_all(&tmp);
    println!();
    println!("selftest: {passed} passed, {failed} failed");
    if all_ok { 0 } else { 1 }
}

fn agents_line_ok(lines: &[String]) -> bool {
    let joined = lines.join("\n");
    ["architect", "deep", "quick", "explore", "visual-engineering", "plan-reviewer"]
        .iter()
        .all(|a| joined.contains(a))
}

fn print_usage() {
    println!("{APP_NAME} {APP_VERSION} — {APP_TAGLINE}");
    println!();
    println!("Usage: omo-code [options]");
    println!();
    println!("Options:");
    println!("  -p, --print <prompt>     Send one prompt and print the final answer");
    println!("  --cwd <path>             Workspace directory (default: current directory)");
    println!("  --resume <session-id>    Resume a persisted session before starting");
    println!("  --eval <slash-command>   Run slash commands and print results (repeatable)");
    println!("  --selftest               Run the hermetic end-to-end self test");
    println!("  --doctor                 Print environment and configuration checks");
    println!("  --status                 Print session status");
    println!("  --list-models            List available models (exactly one)");
    println!("  --list-plugins           List core capabilities and preincluded plugins");
    println!("  --list-commands          List slash commands");
    println!("  --list-tools             List enabled tools");
    println!("  --list-agents            List agents and categories");
    println!("  --moore-dot              Print the Moore automaton Mermaid diagram");
    println!("  -v, --version            Print version");
    println!("  -h, --help               Print this help");
}

fn main() {
    let colors = Colors::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut print_prompt: Option<String> = None;
    let mut eval_cmds: Vec<String> = Vec::new();
    let mut resume_id: Option<String> = None;
    let mut selftest = false;
    let mut action: Option<&str> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_usage();
                return;
            }
            "-v" | "--version" => {
                println!("{APP_NAME} {APP_VERSION} ({}) — model {}", APP_TAGLINE, model::only_model().display_name);
                return;
            }
            "--selftest" => {
                selftest = true;
                i += 1;
            }
            "--cwd" => {
                if let Some(v) = args.get(i + 1) {
                    cwd = PathBuf::from(v);
                    i += 2;
                } else {
                    eprintln!("--cwd requires a path");
                    std::process::exit(2);
                }
            }
            "-p" | "--print" => {
                if let Some(v) = args.get(i + 1) {
                    print_prompt = Some(v.clone());
                    i += 2;
                } else {
                    eprintln!("--print requires a prompt");
                    std::process::exit(2);
                }
            }
            "--eval" => {
                if let Some(v) = args.get(i + 1) {
                    eval_cmds.push(v.clone());
                    i += 2;
                } else {
                    eprintln!("--eval requires a slash command");
                    std::process::exit(2);
                }
            }
            "--resume" => {
                if let Some(v) = args.get(i + 1) {
                    resume_id = Some(v.clone());
                    i += 2;
                } else {
                    eprintln!("--resume requires a session id");
                    std::process::exit(2);
                }
            }
            "--doctor" => {
                action = Some("doctor");
                i += 1;
            }
            "--status" => {
                action = Some("status");
                i += 1;
            }
            "--list-models" => {
                action = Some("models");
                i += 1;
            }
            "--list-plugins" => {
                action = Some("plugins");
                i += 1;
            }
            "--list-commands" => {
                action = Some("commands");
                i += 1;
            }
            "--list-tools" => {
                action = Some("tools");
                i += 1;
            }
            "--list-agents" => {
                action = Some("agents");
                i += 1;
            }
            "--moore-dot" => {
                action = Some("moore");
                i += 1;
            }
            other => {
                if !other.starts_with('-') && print_prompt.is_none() {
                    print_prompt = Some(other.to_string());
                    i += 1;
                } else {
                    eprintln!("Unknown option: {other}. Run omo-code --help.");
                    std::process::exit(2);
                }
            }
        }
    }

    if selftest {
        std::process::exit(run_selftest());
    }

    let opened = match &resume_id {
        Some(id) => App::open(&cwd, SessionPick::Id(id)),
        None => App::new(&cwd),
    };
    let mut app = match opened {
        Ok(a) => a,
        Err(e) => {
            eprintln!("failed to initialise Oh My OpenCode: {e}");
            std::process::exit(1);
        }
    };
    if let Some(id) = &resume_id {
        if &app.session.id == id {
            println!("Resumed session {} ({} messages)", app.session.id, app.session.messages.len());
        } else {
            println!("Session '{id}' was not found — starting a new session.");
        }
    }

    if let Some(cmd) = action {
        let slash_cmd = match cmd {
            "models" => "/models".to_string(),
            "plugins" => "/plugins".to_string(),
            "commands" => "/commands".to_string(),
            "tools" => "/tools".to_string(),
            "agents" => "/agents".to_string(),
            "doctor" => "/doctor".to_string(),
            "status" => "/status".to_string(),
            "moore" => "/moore dot".to_string(),
            other => format!("/{other}"),
        };
        let outcome = app.handle_slash(&slash_cmd);
        for l in outcome.lines {
            println!("{l}");
        }
        return;
    }

    if !eval_cmds.is_empty() {
        let mut code = 0;
        for cmd in eval_cmds {
            let cmd = normalize_slash_input(&cmd);
            let (display, dispatch, keys) = prepare_eval_command(&cmd);
            println!("{}", colors.bold(&format!("> {display}")));
            let outcome = app.handle_slash(&dispatch);
            for l in &outcome.lines {
                println!("{}", mask_sensitive_text(l, &keys));
            }
            if outcome.lines.iter().any(|l| l.starts_with("Unknown command")) {
                code = 1;
            }
            if let Some(prompt) = outcome.agent_prompt {
                match run_agent_prompt(&mut app, &prompt, &colors, false) {
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("{}", colors.red(&format!("error: {e}")));
                        code = 1;
                    }
                }
            }
            if let Some((agent, prompt)) = outcome.direct_subagent {
                match app.provider() {
                    Ok(provider) => {
                        let mut callback = |event: AgentEvent| {
                            print_events(&event, &colors);
                        };
                        match app.run_direct_subagent(&agent, &prompt, &provider, &mut callback, None) {
                            Ok(text) => println!("{}\n", colors.green(&mask_sensitive_text(&text, &keys))),
                            Err(e) => {
                                eprintln!("{}", colors.red(&format!("error: {}", mask_sensitive_text(&e, &keys))));
                                code = 1;
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("{}", colors.red(&format!("error: {}", mask_sensitive_text(&e, &keys))));
                        code = 1;
                    }
                }
            }
            if outcome.quit {
                break;
            }
        }
        std::process::exit(code);
    }

    if let Some(prompt) = print_prompt {
        match run_agent_prompt(&mut app, &prompt, &colors, true) {
            Ok(text) => {
                println!("{text}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("{}", colors.red(&format!("error: {e}")));
                std::process::exit(1);
            }
        }
    }

    std::process::exit(repl(&mut app, &colors));
}

#[cfg(test)]
mod tests {
    use super::*;
    use omo_agent::Usage;
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        vars: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvGuard {
        fn isolate(dir: &std::path::Path) -> Self {
            let keys = [
                "OMO_HOME",
                "OMO_CODE_HOME",
                "OMO_PLUGINS_DIR",
                "OPENROUTER_API_KEY",
                "OMO_OPENROUTER_API_KEY",
                "OPENCODE_API_KEY",
                "OMO_OPENCODE_API_KEY",
                "USERPROFILE",
                "HOME",
            ];
            let vars = keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
            std::env::set_var("OMO_HOME", dir.join("omo-home"));
            std::env::set_var("OMO_CODE_HOME", dir.join("code-home"));
            std::env::set_var("OMO_PLUGINS_DIR", dir.join("plugins"));
            std::env::set_var("USERPROFILE", dir);
            std::env::set_var("HOME", dir);
            std::env::remove_var("OPENROUTER_API_KEY");
            std::env::remove_var("OMO_OPENROUTER_API_KEY");
            std::env::remove_var("OPENCODE_API_KEY");
            std::env::remove_var("OMO_OPENCODE_API_KEY");
            Self { vars }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, v) in &self.vars {
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    fn fresh_dir(tag: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("omo-cli-unit-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn colors_disabled_returns_plain_text() {
        let c = Colors { enabled: false };
        assert_eq!(c.paint("36", "hello"), "hello");
        assert_eq!(c.cyan("a"), "a");
        assert_eq!(c.green("b"), "b");
        assert_eq!(c.dim("c"), "c");
        assert_eq!(c.red("d"), "d");
        assert_eq!(c.bold("e"), "e");
    }

    #[test]
    fn colors_enabled_wraps_ansi_codes() {
        let c = Colors { enabled: true };
        assert_eq!(c.paint("36", "hi"), "\x1b[36mhi\x1b[0m");
    }

    #[test]
    fn colors_helpers_cyan_green_dim_red_bold() {
        let c = Colors { enabled: true };
        assert_eq!(c.cyan("x"), "\x1b[36mx\x1b[0m");
        assert_eq!(c.green("x"), "\x1b[32mx\x1b[0m");
        assert_eq!(c.dim("x"), "\x1b[2mx\x1b[0m");
        assert_eq!(c.red("x"), "\x1b[31mx\x1b[0m");
        assert_eq!(c.bold("x"), "\x1b[1mx\x1b[0m");
    }

    #[test]
    fn colors_empty_string_handling() {
        let off = Colors { enabled: false };
        let on = Colors { enabled: true };
        assert_eq!(off.cyan(""), "");
        assert_eq!(on.cyan(""), "\x1b[36m\x1b[0m");
    }

    #[test]
    fn squeeze_empty_and_whitespace_only() {
        assert_eq!(squeeze("", 10), "");
        assert_eq!(squeeze("   \t\n\r  ", 10), "");
    }

    #[test]
    fn squeeze_collapses_spaces_tabs_and_newlines() {
        assert_eq!(squeeze("a   b\t\tc\nd", 50), "a b c d");
    }

    #[test]
    fn squeeze_handles_crlf_line_endings() {
        assert_eq!(squeeze("line1\r\n\r\n  line2\r\n", 50), "line1 line2");
    }

    #[test]
    fn squeeze_unicode_boundaries_no_panic() {
        let s = "🦀🚀✨🔥🎉";
        assert_eq!(squeeze(s, 3), "🦀🚀✨…");
        assert_eq!(squeeze(s, 5), s);
    }

    #[test]
    fn squeeze_exact_max_not_truncated() {
        assert_eq!(squeeze("abcdef", 6), "abcdef");
    }

    #[test]
    fn squeeze_exceeding_max_appends_ellipsis() {
        assert_eq!(squeeze("abcdefg", 6), "abcdef…");
        assert_eq!(squeeze("abc", 0), "…");
    }

    #[test]
    fn connect_missing_key_empty_args() {
        assert!(connect_missing_key(&[]));
    }

    #[test]
    fn connect_missing_key_single_known_providers() {
        for p in [
            "opencode-go",
            "opencode-zen",
            "openrouter",
            "go",
            "zen",
            "or",
            "opencode",
            "opencodego",
            "opencodezen",
        ] {
            assert!(connect_missing_key(&[p.to_string()]), "{p}");
        }
    }

    #[test]
    fn connect_missing_key_single_unknown_returns_false() {
        assert!(!connect_missing_key(&["anthropic".to_string()]));
        assert!(!connect_missing_key(&["sk-123".to_string()]));
    }

    #[test]
    fn connect_missing_key_two_word_provider_names() {
        assert!(connect_missing_key(&["OpenCode".into(), "Go".into()]));
        assert!(connect_missing_key(&["OpenCode".into(), "Zen".into()]));
        assert!(connect_missing_key(&["Open".into(), "Router".into()]));
        assert!(!connect_missing_key(&["Unknown".into(), "Provider".into()]));
    }

    #[test]
    fn connect_missing_key_provider_plus_key_returns_false() {
        assert!(!connect_missing_key(&["opencode-go".into(), "sk-123".into()]));
        assert!(!connect_missing_key(&["openrouter".into(), "sk-or-1".into()]));
    }

    #[test]
    fn connect_missing_key_three_plus_args_returns_false() {
        assert!(!connect_missing_key(&["OpenCode".into(), "Go".into(), "sk-123".into()]));
        assert!(!connect_missing_key(&["a".into(), "b".into(), "c".into(), "d".into()]));
    }

    #[test]
    fn agents_line_ok_all_required_present() {
        let lines = vec![
            "architect deep quick".to_string(),
            "explore visual-engineering plan-reviewer".to_string(),
        ];
        assert!(agents_line_ok(&lines));
    }

    #[test]
    fn agents_line_ok_empty_is_false() {
        assert!(!agents_line_ok(&[]));
        assert!(!agents_line_ok(&["".to_string()]));
    }

    #[test]
    fn agents_line_ok_missing_single_required_is_false() {
        let full = ["architect", "deep", "quick", "explore", "visual-engineering", "plan-reviewer"];
        for omit in full {
            let subset: Vec<String> = full
                .iter()
                .filter(|x| **x != omit)
                .map(|s| s.to_string())
                .collect();
            assert!(!agents_line_ok(&subset), "should fail when omitting {omit}");
        }
    }

    #[test]
    fn agents_line_ok_accepts_full_app_agents_output() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = fresh_dir("agents-ok");
        let _env = EnvGuard::isolate(&dir);
        let mut app = App::open(&dir, SessionPick::Blank).unwrap();
        let out = app.handle_slash("/agents");
        assert!(agents_line_ok(&out.lines));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn print_events_status_delta_stopped_assistant() {
        let c = Colors { enabled: false };
        print_events(&AgentEvent::Status("working".into()), &c);
        print_events(&AgentEvent::AssistantDelta("chunk".into()), &c);
        print_events(&AgentEvent::Stopped, &c);
        print_events(&AgentEvent::Assistant("final answer".into()), &c);
    }

    #[test]
    fn print_events_tool_call_and_tool_result_squeeze() {
        let c = Colors { enabled: true };
        print_events(
            &AgentEvent::ToolCall {
                name: "read".into(),
                arguments: "a\n\rb".repeat(100),
            },
            &c,
        );
        print_events(
            &AgentEvent::ToolResult {
                name: "read".into(),
                content: "ok\r\n".repeat(100),
            },
            &c,
        );
    }

    #[test]
    fn print_events_subagent_and_compacted() {
        let c = Colors { enabled: false };
        print_events(
            &AgentEvent::Subagent {
                id: "sub_1".into(),
                agent: "explore".into(),
                status: "completed".into(),
                steps: 2,
                preview: "found files\nline2".into(),
            },
            &c,
        );
        print_events(
            &AgentEvent::Compacted {
                removed: 6,
                tokens_before: 1200,
                summary: "summary\ntext".into(),
            },
            &c,
        );
    }

    #[test]
    fn print_events_error_and_done_token_variants() {
        let c = Colors { enabled: false };
        print_events(&AgentEvent::Error("boom".into()), &c);
        print_events(
            &AgentEvent::Done {
                usage: Usage { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
                steps: 1,
            },
            &c,
        );
        print_events(
            &AgentEvent::Done {
                usage: Usage { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
                steps: 2,
            },
            &c,
        );
    }

    #[test]
    fn handle_slash_version_and_quit_outcomes() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = fresh_dir("hs-vq");
        let _env = EnvGuard::isolate(&dir);
        let mut app = App::open(&dir, SessionPick::Blank).unwrap();
        let c = Colors { enabled: false };
        assert_eq!(handle_slash(&mut app, "/version", &c, true).unwrap(), false);
        assert_eq!(handle_slash(&mut app, "/quit", &c, true).unwrap(), true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_slash_unknown_command_and_non_slash() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = fresh_dir("hs-unk");
        let _env = EnvGuard::isolate(&dir);
        let mut app = App::open(&dir, SessionPick::Blank).unwrap();
        let c = Colors { enabled: false };
        assert_eq!(handle_slash(&mut app, "/gaol", &c, true).unwrap(), false);
        assert_eq!(handle_slash(&mut app, "plain text", &c, true).unwrap(), false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_slash_quiet_and_non_quiet_modes() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = fresh_dir("hs-quiet");
        let _env = EnvGuard::isolate(&dir);
        let mut app = App::open(&dir, SessionPick::Blank).unwrap();
        let c = Colors { enabled: false };
        assert_eq!(handle_slash(&mut app, "/models", &c, false).unwrap(), false);
        assert_eq!(handle_slash(&mut app, "/status", &c, true).unwrap(), false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_slash_direct_subagent_without_key_returns_err() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = fresh_dir("hs-sub");
        let _env = EnvGuard::isolate(&dir);
        let mut app = App::open(&dir, SessionPick::Blank).unwrap();
        let c = Colors { enabled: false };
        let err = handle_slash(&mut app, "/subagent explore find files", &c, true).unwrap_err();
        assert!(!err.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_slash_input_trims_and_collapses_repeated_slashes() {
        assert_eq!(normalize_slash_input("  /goal ship  "), "/goal ship");
        assert_eq!(normalize_slash_input("//goal ship"), "/goal ship");
        assert_eq!(normalize_slash_input("///goal ship"), "/goal ship");
        assert_eq!(normalize_slash_input("/   goal ship"), "/goal ship");
        assert_eq!(normalize_slash_input("///   "), "/");
        assert_eq!(normalize_slash_input("  plain text  "), "plain text");
    }
}

