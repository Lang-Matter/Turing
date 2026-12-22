use crate::util::edit_distance;

#[derive(Clone, Debug)]
pub struct SlashCommandSpec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub args: &'static str,
    pub summary: &'static str,
    pub plugin: &'static str,
    pub examples: &'static [&'static str],
}

pub const COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec { name: "help", aliases: &["?"], args: "[command]", summary: "List every command or show help for one command", plugin: "core-slash", examples: &["/help", "/help goal"] },
    SlashCommandSpec { name: "commands", aliases: &[], args: "", summary: "List slash commands with owning plugin", plugin: "core-slash", examples: &["/commands"] },
    SlashCommandSpec { name: "status", aliases: &[], args: "", summary: "Show session, model, plugin, tool and Moore state", plugin: "core-config", examples: &["/status"] },
    SlashCommandSpec { name: "doctor", aliases: &[], args: "", summary: "Check config, key, model lock, toolchain and OmO runtime", plugin: "core-config", examples: &["/doctor"] },
    SlashCommandSpec { name: "model", aliases: &[], args: "[model]", summary: "Show the only available model (DeepSeek: V4.1 Flash 1214 {TEE})", plugin: "core-config", examples: &["/model"] },
    SlashCommandSpec { name: "models", aliases: &[], args: "", summary: "List the post-install model catalog (exactly one model)", plugin: "core-config", examples: &["/models"] },
    SlashCommandSpec { name: "agent", aliases: &[], args: "[name]", summary: "Show or switch the active Oh My OpenAgent role (Sisyphus, Hephaestus, Prometheus, Atlas, oracle, explore, category)", plugin: "core-agent-loop", examples: &["/agent", "/agent sisyphus", "/agent hephaestus", "/agent explore"] },
    SlashCommandSpec { name: "agents", aliases: &[], args: "", summary: "List built-in categories and agents", plugin: "core-agent-loop", examples: &["/agents"] },
    SlashCommandSpec { name: "thinking", aliases: &[], args: "[level]", summary: "Show or set reasoning effort (auto, off, low, medium, high, xhigh, max)", plugin: "core-agent-loop", examples: &["/thinking", "/thinking auto", "/thinking high"] },
    SlashCommandSpec { name: "efforts", aliases: &["reasoning"], args: "[level]", summary: "Set reasoning effort directly", plugin: "core-agent-loop", examples: &["/efforts high"] },
    SlashCommandSpec { name: "goal", aliases: &["loop"], args: "[objective|pause|resume|clear|show]", summary: "Set, show, pause, resume or clear the persistent session goal", plugin: "core-goal", examples: &["/goal ship the Rust port", "/goal pause", "/goal resume", "/goal clear"] },
    SlashCommandSpec { name: "stop-continuation", aliases: &["stop"], args: "", summary: "Stop idle continuation: pause goal and clear boulder state", plugin: "core-goal", examples: &["/stop-continuation"] },
    SlashCommandSpec { name: "refactor", aliases: &[], args: "<target> [--scope=file|module|project]", summary: "Run the refactor workflow with LSP/AST analysis and verification", plugin: "plugin-refactor", examples: &["/refactor src/config.rs"] },
    SlashCommandSpec { name: "ulw-execute", aliases: &[], args: "[plan-name] [--worktree <path>] [--make-pr] [--ship]", summary: "Execute a ulw-plan work plan in this session", plugin: "plugin-ulw", examples: &["/ulw-execute rust-port"] },
    SlashCommandSpec { name: "remove-ai-slops", aliases: &["deslop"], args: "[path]", summary: "Find and remove AI-generated code smells and junk tests", plugin: "plugin-remove-ai-slops", examples: &["/remove-ai-slops"] },
    SlashCommandSpec { name: "handoff", aliases: &[], args: "[notes]", summary: "Create a structured handoff summary for a fresh session", plugin: "plugin-handoff", examples: &["/handoff"] },
    SlashCommandSpec { name: "hyperplan", aliases: &[], args: "<goal>", summary: "Run an adversarial multi-agent planning workflow", plugin: "plugin-hyperplan", examples: &["/hyperplan migrate to Rust"] },
    SlashCommandSpec { name: "init-deep", aliases: &[], args: "[--create-new] [--max-depth=N]", summary: "Generate hierarchical AGENTS.md files for the project", plugin: "plugin-init-deep", examples: &["/init-deep"] },
    SlashCommandSpec { name: "skill", aliases: &[], args: "<name>", summary: "Load a skill by name and print/apply its instructions", plugin: "plugin-skills", examples: &["/skill git", "/skill visual-qa"] },
    SlashCommandSpec { name: "skills", aliases: &[], args: "", summary: "List enabled skills and where they load from", plugin: "plugin-skills", examples: &["/skills"] },
    SlashCommandSpec { name: "plugins", aliases: &[], args: "", summary: "List core capabilities and preincluded plugins with on/off state", plugin: "core-config", examples: &["/plugins"] },
    SlashCommandSpec { name: "plugin", aliases: &[], args: "<enable|disable> <id>", summary: "Enable or disable a preincluded plugin", plugin: "core-config", examples: &["/plugin disable plugin-web", "/plugin enable plugin-team-mode"] },
    SlashCommandSpec { name: "moore", aliases: &["automaton"], args: "[status|freeze|resume|rewind|snapshot|replay|dot]", summary: "Inspect or reverse-drive the session Moore automaton", plugin: "plugin-moore-automaton", examples: &["/moore", "/moore snapshot before-refactor", "/moore rewind", "/moore dot"] },
    SlashCommandSpec { name: "computer", aliases: &[], args: "on|off|status|stop|resume", summary: "Control the native computer-use engine", plugin: "plugin-computer-use", examples: &["/computer status", "/computer on"] },
    SlashCommandSpec { name: "memory", aliases: &[], args: "[search <query>|list|add <text>|clear]", summary: "Inspect or search the persistent markdown memory store", plugin: "plugin-memory-kibitzer", examples: &["/memory list", "/memory search moore"] },
    SlashCommandSpec { name: "remember", aliases: &[], args: "<text>", summary: "Save a durable memory note", plugin: "plugin-memory-kibitzer", examples: &["/remember Always verify on the real surface"] },
    SlashCommandSpec { name: "sessions", aliases: &[], args: "", summary: "List persisted sessions for this workspace", plugin: "plugin-session-tools", examples: &["/sessions"] },
    SlashCommandSpec { name: "resume", aliases: &["continue"], args: "[session-id]", summary: "Resume a persisted session", plugin: "plugin-session-tools", examples: &["/resume", "/resume ses_..."] },
    SlashCommandSpec { name: "new", aliases: &[], args: "[title]", summary: "Start a new session", plugin: "core-sessions", examples: &["/new", "/new rust port"] },
    SlashCommandSpec { name: "clear", aliases: &[], args: "", summary: "Clear the current conversation transcript", plugin: "core-sessions", examples: &["/clear"] },
    SlashCommandSpec { name: "compact", aliases: &[], args: "[keep]", summary: "Compact the transcript now with a model-written summary (keeps the latest turns)", plugin: "plugin-compaction", examples: &["/compact", "/compact 12"] },
    SlashCommandSpec { name: "autocompact", aliases: &["compact-auto"], args: "[on|off|threshold <pct>|max-messages <n>|status]", summary: "Configure automatic post-turn context compaction", plugin: "plugin-compaction", examples: &["/autocompact status", "/autocompact threshold 60", "/autocompact off"] },
    SlashCommandSpec { name: "autoloop", aliases: &["loop-continuation"], args: "[on|off|max <n>|status]", summary: "Control autonomous goal-loop continuation between turns", plugin: "core-goal", examples: &["/autoloop status", "/autoloop max 12", "/autoloop off"] },
    SlashCommandSpec { name: "map", aliases: &["codemap"], args: "[path|topic]", summary: "Delegate a read-only explore pass and return a repository map", plugin: "core-tools", examples: &["/map", "/map crates/omo-desktop"] },
    SlashCommandSpec { name: "ultracode", aliases: &[], args: "<task>", summary: "Max-effort Sisyphus orchestration: goal loop, parallel category delegation, deep verification", plugin: "plugin-ulw", examples: &["/ultracode port the planner and prove it with tests"] },
    SlashCommandSpec { name: "mass-ulw", aliases: &["ulw-loop", "ralph-loop"], args: "<task>", summary: "Ralph-style goal loop with DAG waves through Atlas/Sisyphus", plugin: "plugin-ulw", examples: &["/ralph-loop ship the multi-session runtime"] },
    SlashCommandSpec { name: "subagent", aliases: &["delegate"], args: "<agent> <prompt>", summary: "Run a subagent directly with DeepSeek and show it in the Subagents panel", plugin: "plugin-subagents", examples: &["/subagent explore where is auth handled?", "/subagent oracle review the lock design"] },
    SlashCommandSpec { name: "subagents", aliases: &[], args: "", summary: "List subagent runs and the available subagent roles", plugin: "plugin-subagents", examples: &["/subagents"] },
    SlashCommandSpec { name: "logs", aliases: &["log"], args: "[n]", summary: "Show recent diagnostic log lines (also written to ~/.omo/code/logs/omo.log)", plugin: "plugin-bug-report", examples: &["/logs", "/logs 50"] },
    SlashCommandSpec { name: "perf", aliases: &["timings"], args: "", summary: "Show recent operation timings for turns, tools, saves and snapshots", plugin: "plugin-bug-report", examples: &["/perf"] },
    SlashCommandSpec { name: "connect", aliases: &["login", "auth"], args: "[provider] [api-key]", summary: "Connect a provider (OpenCode Go, OpenCode Zen, OpenRouter)", plugin: "core-config", examples: &["/connect", "/connect opencode-go", "/connect \"OpenCode Go\" sk-..."] },
    SlashCommandSpec { name: "disconnect", aliases: &[], args: "<provider>", summary: "Remove a saved provider credential", plugin: "core-config", examples: &["/disconnect opencode-go"] },
    SlashCommandSpec { name: "undo", aliases: &[], args: "", summary: "Remove the last user/assistant exchange", plugin: "core-sessions", examples: &["/undo"] },
    SlashCommandSpec { name: "redo", aliases: &[], args: "", summary: "Restore the last undone exchange", plugin: "core-sessions", examples: &["/redo"] },
    SlashCommandSpec { name: "tasks", aliases: &[], args: "", summary: "Show the current todo/task list", plugin: "plugin-tasks", examples: &["/tasks"] },
    SlashCommandSpec { name: "tools", aliases: &[], args: "", summary: "List tools enabled by the current plugin set", plugin: "core-tools", examples: &["/tools"] },
    SlashCommandSpec { name: "bug", aliases: &[], args: "[note]", summary: "Write a redacted diagnostic report bundle into .omo/reports", plugin: "plugin-bug-report", examples: &["/bug slow turn"] },
    SlashCommandSpec { name: "theme", aliases: &[], args: "[light|dark|system]", summary: "Switch or show the desktop theme", plugin: "core-config", examples: &["/theme dark"] },
    SlashCommandSpec { name: "version", aliases: &[], args: "", summary: "Show the Oh My OpenCode version", plugin: "core-config", examples: &["/version"] },
    SlashCommandSpec { name: "init", aliases: &[], args: "", summary: "Initialize the memory repository and memory store", plugin: "plugin-memory-kibitzer", examples: &["/init"] },
    SlashCommandSpec { name: "recompile", aliases: &[], args: "", summary: "Recompile the memory block into the next system prompt", plugin: "plugin-memory-kibitzer", examples: &["/recompile"] },
    SlashCommandSpec { name: "memory-repository", aliases: &[], args: "[set <url>|unset|status|push]", summary: "Show or configure the push-only memory repository remote", plugin: "plugin-memory-kibitzer", examples: &["/memory-repository status"] },
    SlashCommandSpec { name: "sleeptime", aliases: &[], args: "", summary: "Show resolved sleeptime memory settings for this identity", plugin: "plugin-memory-kibitzer", examples: &["/sleeptime"] },
    SlashCommandSpec { name: "reflect", aliases: &[], args: "[focus]", summary: "Request a memory reflection run and save durable notes", plugin: "plugin-memory-kibitzer", examples: &["/reflect", "/reflect rust port"] },
    SlashCommandSpec { name: "dream", aliases: &[], args: "[focus]", summary: "Request a multi-session memory synthesis run", plugin: "plugin-memory-kibitzer", examples: &["/dream"] },
    SlashCommandSpec { name: "facts", aliases: &[], args: "", summary: "List durable fact notes in memory", plugin: "plugin-memory-kibitzer", examples: &["/facts"] },
    SlashCommandSpec { name: "agreements", aliases: &[], args: "[list|add <text>|drop <id>]", summary: "List, add or drop standing agreements with the agent", plugin: "plugin-memory-kibitzer", examples: &["/agreements", "/agreements add always verify on the real surface"] },
    SlashCommandSpec { name: "memfs", aliases: &[], args: "", summary: "Show memory files on disk with sizes", plugin: "plugin-memory-kibitzer", examples: &["/memfs"] },
    SlashCommandSpec { name: "palace", aliases: &[], args: "", summary: "Summarize the memory store by tag", plugin: "plugin-memory-kibitzer", examples: &["/palace"] },
    SlashCommandSpec { name: "people", aliases: &[], args: "", summary: "List person-tagged memory notes", plugin: "plugin-memory-kibitzer", examples: &["/people"] },
    SlashCommandSpec { name: "search", aliases: &[], args: "<query>", summary: "Search past session transcripts and memory", plugin: "plugin-session-tools", examples: &["/search moore automata"] },
    SlashCommandSpec { name: "history", aliases: &[], args: "[count]", summary: "Show a numbered overview of the current transcript", plugin: "plugin-session-tools", examples: &["/history"] },
    SlashCommandSpec { name: "export", aliases: &[], args: "[path|md|json]", summary: "Export the current session transcript to a file", plugin: "plugin-session-tools", examples: &["/export", "/export md"] },
    SlashCommandSpec { name: "feedback", aliases: &[], args: "[note]", summary: "Write a redacted feedback report bundle", plugin: "plugin-bug-report", examples: &["/feedback"] },
    SlashCommandSpec { name: "after", aliases: &[], args: "<prompt>|show|clear", summary: "Queue an after-turn prompt for the next idle continuation", plugin: "core-agent-loop", examples: &["/after run the full test suite"] },
    SlashCommandSpec { name: "btw", aliases: &[], args: "<note>|show|clear", summary: "Attach a by-the-way note to the session context", plugin: "core-agent-loop", examples: &["/btw prefer small commits"] },
    SlashCommandSpec { name: "remote", aliases: &[], args: "", summary: "Show remote device/session status", plugin: "core-config", examples: &["/remote"] },
    SlashCommandSpec { name: "beta", aliases: &[], args: "", summary: "Show release channel information", plugin: "core-config", examples: &["/beta"] },
    SlashCommandSpec { name: "side-panel-diff", aliases: &["diff"], args: "", summary: "Show the workspace git diff summary", plugin: "core-tools", examples: &["/side-panel-diff", "/diff"] },
    SlashCommandSpec { name: "files", aliases: &[], args: "[limit]", summary: "List workspace files (skipping build and VCS directories)", plugin: "core-tools", examples: &["/files"] },
    SlashCommandSpec { name: "task-kill", aliases: &[], args: "<id>", summary: "Cancel a running background task or mark a durable task deleted", plugin: "plugin-tasks", examples: &["/task-kill bg_1"] },
    SlashCommandSpec { name: "dag", aliases: &[], args: "", summary: "Show todos, durable tasks and background tasks as a dependency overview", plugin: "plugin-tasks", examples: &["/dag"] },
    SlashCommandSpec { name: "inbox", aliases: &["mailbox"], args: "[all|<harness>|claim <id>|ack <id>|fail <id> <reason>]", summary: "Inspect or acknowledge session- and tool-agnostic LangMatter inbox messages", plugin: "core-sessions", examples: &["/inbox", "/inbox moorefsm", "/inbox ack msg_123"] },
    SlashCommandSpec { name: "outbox", aliases: &[], args: "[all|<harness>]", summary: "List sent messages in the session- and tool-agnostic LangMatter outbox", plugin: "core-sessions", examples: &["/outbox"] },
    SlashCommandSpec { name: "mail", aliases: &["send-mail"], args: "<to-harness> [topic ::] <body>", summary: "Send a session- and tool-agnostic mailbox_v1 message to any harness, session, or tool", plugin: "core-sessions", examples: &["/mail moorefsm Sync state :: Check checkout.co"] },
    SlashCommandSpec { name: "quit", aliases: &["exit", "q"], args: "", summary: "Exit the current interface", plugin: "core-slash", examples: &["/quit"] },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSlash {
    pub name: String,
    pub args: Vec<String>,
    pub raw_args: String,
}

pub fn parse_slash(input: &str) -> Option<ParsedSlash> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix('/')?;
    if rest.is_empty() {
        return None;
    }
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or_default().to_ascii_lowercase();
    let raw_args = parts.next().unwrap_or_default().trim().to_string();
    let args = tokenize_args(&raw_args);
    Some(ParsedSlash { name, args, raw_args })
}

fn tokenize_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('"') if ch == '\\' && matches!(chars.peek(), Some('"' | '\\')) => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            Some(_) => cur.push(ch),
            None => {
                if ch == '\\' && matches!(chars.peek(), Some('"' | '\'' | '\\')) {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                        started = true;
                    }
                } else if (ch == '"' || ch == '\'') && !started {
                    quote = Some(ch);
                    started = true;
                } else if ch.is_whitespace() {
                    if started {
                        out.push(std::mem::take(&mut cur));
                        started = false;
                    }
                } else {
                    cur.push(ch);
                    started = true;
                }
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

pub fn find_spec(name: &str) -> Option<&'static SlashCommandSpec> {
    let want = name.trim().trim_start_matches('/').to_ascii_lowercase();
    COMMANDS
        .iter()
        .find(|c| c.name == want || c.aliases.iter().any(|a| *a == want))
}

pub fn suggestions(prefix: &str) -> Vec<&'static SlashCommandSpec> {
    let want = prefix.trim().trim_start_matches('/').to_ascii_lowercase();
    if want.is_empty() {
        return COMMANDS.iter().collect();
    }
    let mut scored: Vec<(usize, &'static SlashCommandSpec)> = COMMANDS
        .iter()
        .filter_map(|c| {
            if c.name.starts_with(&want) {
                Some((0, c))
            } else if c.name.contains(&want) {
                Some((1, c))
            } else if edit_distance(&want, c.name) <= 2 {
                Some((2 + edit_distance(&want, c.name), c))
            } else {
                None
            }
        })
        .collect();
    scored.sort_by_key(|(score, c)| (*score, c.name));
    scored.into_iter().map(|(_, c)| c).collect()
}

pub fn help_lines() -> Vec<String> {
    let mut lines = Vec::new();
    lines.push("Oh My OpenCode slash commands".to_string());
    for c in COMMANDS {
        let aliases = if c.aliases.is_empty() {
            String::new()
        } else {
            format!(" (aliases: {})", c.aliases.join(", "))
        };
        lines.push(format!(
            "  /{:<18} {:<52} [{}]{}",
            c.name,
            format!("{} {}", c.args, "").trim(),
            c.plugin,
            aliases
        ));
        lines.push(format!("      {}", c.summary));
    }
    lines
}

pub fn help_for(name: &str) -> Option<Vec<String>> {
    let spec = find_spec(name)?;
    let mut lines = vec![
        format!("/{} {}", spec.name, spec.args),
        spec.summary.to_string(),
        format!("Plugin: {}", spec.plugin),
    ];
    if !spec.aliases.is_empty() {
        lines.push(format!("Aliases: {}", spec.aliases.join(", ")));
    }
    if !spec.examples.is_empty() {
        lines.push("Examples:".to_string());
        for ex in spec.examples {
            lines.push(format!("  {ex}"));
        }
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands_and_quotes() {
        let p = parse_slash("/goal \"ship the rust port\" high").unwrap();
        assert_eq!(p.name, "goal");
        assert_eq!(p.args, vec!["ship the rust port", "high"]);
        assert!(parse_slash("hello").is_none());
        assert!(parse_slash("/").is_none());
        let q = parse_slash("/exit").unwrap();
        assert_eq!(find_spec(&q.name).unwrap().name, "quit");
    }

    #[test]
    fn preserves_apostrophes_escapes_and_empty_quoted_args() {
        let p = parse_slash("/goal fix don't break \"quoted arg\"").unwrap();
        assert_eq!(p.args, vec!["fix", "don't", "break", "quoted arg"]);
        let esc = parse_slash("/goal say \"hi\"").unwrap();
        assert_eq!(esc.args, vec!["say", "hi"]);
        let empty = parse_slash("/goal \"\" after").unwrap();
        assert_eq!(empty.args, vec!["", "after"]);
        let sub = parse_slash("/subagent \"Sisyphus - ultraworker\" hi").unwrap();
        assert_eq!(sub.name, "subagent");
        assert_eq!(sub.args, vec!["Sisyphus - ultraworker", "hi"]);
    }

    #[test]
    fn covers_all_omo_desktop_commands() {
        for required in [
            "goal", "refactor", "ulw-execute", "stop-continuation", "remove-ai-slops",
            "handoff", "hyperplan", "thinking", "efforts", "model", "agent", "computer",
            "init-deep", "moore", "memory", "sessions", "resume", "help", "bug", "plugin",
        ] {
            assert!(find_spec(required).is_some(), "missing slash command /{required}");
        }
    }

    #[test]
    fn suggests_typos() {
        let s = suggestions("/gaol");
        assert!(s.iter().any(|c| c.name == "goal"));
        assert!(!suggestions("/go").is_empty());
    }
}
