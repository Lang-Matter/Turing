use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PluginKind {
    Core,
    Plugin,
}

impl PluginKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PluginKind::Core => "core",
            PluginKind::Plugin => "plugin",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSpec {
    pub id: String,
    pub name: String,
    pub kind: PluginKind,
    pub category: String,
    pub description: String,
    pub commands: Vec<String>,
    pub tools: Vec<String>,
    pub skills: Vec<String>,
    pub default_enabled: bool,
    pub rationale: String,
}

fn core(id: &str, name: &str, category: &str, description: &str, tools: &[&str], commands: &[&str], rationale: &str) -> PluginSpec {
    PluginSpec {
        id: id.to_string(),
        name: name.to_string(),
        kind: PluginKind::Core,
        category: category.to_string(),
        description: description.to_string(),
        commands: commands.iter().map(|s| s.to_string()).collect(),
        tools: tools.iter().map(|s| s.to_string()).collect(),
        skills: Vec::new(),
        default_enabled: true,
        rationale: rationale.to_string(),
    }
}

fn plugin(
    id: &str,
    name: &str,
    category: &str,
    description: &str,
    tools: &[&str],
    commands: &[&str],
    skills: &[&str],
    default_enabled: bool,
    rationale: &str,
) -> PluginSpec {
    PluginSpec {
        id: id.to_string(),
        name: name.to_string(),
        kind: PluginKind::Plugin,
        category: category.to_string(),
        description: description.to_string(),
        commands: commands.iter().map(|s| s.to_string()).collect(),
        tools: tools.iter().map(|s| s.to_string()).collect(),
        skills: skills.iter().map(|s| s.to_string()).collect(),
        default_enabled,
        rationale: rationale.to_string(),
    }
}

pub fn builtin_plugins() -> Vec<PluginSpec> {
    vec![
        core("core-agent-loop", "Agent Loop", "core", "Provider loop, tool-call cycle, system prompt assembly, context window management.", &[], &["/after", "/btw"], "Without an agent loop nothing else in the product runs."),
        core("core-tools", "Core Tools", "core", "read, write, edit, bash, grep, glob and ls: the irreducible file and shell surface.", &["read", "write", "edit", "bash", "grep", "glob", "ls"], &["/side-panel-diff", "/files", "/map"], "Every development task needs reading, editing, searching and running commands."),
        core("core-config", "Config & Model Catalog", "core", "Loads omo.jsonc, project overrides, resolves the OpenRouter credential and locks the one post-install model.", &[], &["/model", "/models", "/doctor", "/status", "/version", "/remote", "/beta", "/connect", "/disconnect"], "Single source of truth for configuration and the strict one-model policy."),
        core("core-slash", "Slash Dispatcher", "core", "Parses and dispatches every Oh My OpenAgent slash command in CLI and desktop.", &[], &["/help", "/commands"], "Slash commands are the primary OmO Desktop affordance and must be native."),
        core("core-sessions", "Sessions", "core", "Durable session store, resume, new, clear and undo/redo history.", &[], &["/new", "/clear", "/undo", "/redo"], "Sessions and resume are foundational to multi-turn development work."),
        core("core-goal", "Goal", "core", "Persistent per-session objective with idle continuation and completion audit.", &["create_goal", "update_goal", "get_goal"], &["/goal", "/stop-continuation", "/autoloop"], "Goal pursuit is OmO's core differentiator over a stateless chat."),
        plugin("plugin-moore-automaton", "Moore Automaton", "observability", "Models each session as a Moore automaton: state/output transitions, snapshots, reverse-drive verbs (freeze, resume, rewind, replay), trigger state and watchdog alerts.", &["moore_status", "moore_drive"], &["/moore"], &["moore-automaton"], true, "Preincluded and on by default: required for Moore Automata project parity and live session observability."),
        plugin("plugin-memory-kibitzer", "Memory (Kibitzer)", "orchestration", "Markdown-file memory repository plus recall scoring that injects relevant prior decisions into the system prompt.", &["memory_add", "memory_search", "memory_list"], &["/memory", "/remember", "/init", "/recompile", "/memory-repository", "/sleeptime", "/reflect", "/dream", "/facts", "/agreements", "/memfs", "/palace", "/people"], &[], true, "Memory is high-value but separable: the core loop runs without it; preincluded on by default."),
        plugin("plugin-subagents", "Subagents", "orchestration", "task, call_omo_agent, background_output and background_cancel for delegated work.", &["task", "call_omo_agent", "background_output", "background_cancel"], &["/subagent", "/subagents"], &[], true, "The agent loop can solve single-threaded work without subagents; delegation is the first feature to package as a plugin."),
        plugin("plugin-skills", "Skills", "knowledge", "Load SKILL.md skill sets by name and expose their instructions to the agent.", &["skill", "skill_mcp"], &["/skill", "/skills"], &["git", "visual-qa", "review-work", "frontend", "init-deep", "ast-grep"], true, "Skills are additive knowledge: core tools work without them, and users can disable the set."),
        plugin("plugin-tasks", "Task System", "orchestration", "Durable todo and dependency-aware task list tools.", &["todo_write", "task_create", "task_get", "task_list", "task_update"], &["/tasks", "/task-kill", "/dag"], &[], true, "Useful for multi-step work but the loop can run with goal + messages only."),
        plugin("plugin-session-tools", "Session Tools", "knowledge", "session_list, session_read, session_search and session_info for prior-session recall.", &["session_list", "session_read", "session_search", "session_info"], &["/resume", "/sessions", "/search", "/history", "/export"], &[], true, "Enables cross-session recall without coupling the core session store to search."),
        plugin("plugin-ulw", "Ultrawork", "workflow", "ultrawork/ulw-execute plan execution with boulder state and evidence rules.", &[], &["/ulw-execute", "/ultracode", "/mass-ulw", "/ulw-loop", "/ralph-loop"], &["ulw-research", "ulw-execute"], true, "An opinionated workflow layer on top of the core loop."),
        plugin("plugin-refactor", "Refactor", "workflow", "LSP/AST-aware refactoring workflow with architecture analysis and TDD verification.", &[], &["/refactor"], &["refactor"], true, "Workflow guidance, not a primitive: naturally a plugin."),
        plugin("plugin-remove-ai-slops", "Remove AI Slops", "quality", "Reviews and removes AI-generated code smells and junk tests.", &[], &["/remove-ai-slops"], &["remove-ai-slops"], true, "Quality workflow that composes over the core loop and review tools."),
        plugin("plugin-hyperplan", "Hyperplan", "workflow", "Adversarial multi-agent planning with hostile cross-critique before the plan is written.", &[], &["/hyperplan"], &["hyperplan"], true, "Planning mode; optional and safe to disable."),
        plugin("plugin-handoff", "Handoff", "workflow", "Writes a structured continuation summary for a fresh session.", &[], &["/handoff"], &[], true, "Session ergonomics: produces a markdown artifact and does not affect the core loop."),
        plugin("plugin-init-deep", "Init Deep", "knowledge", "Generates hierarchical AGENTS.md knowledge files for a repository.", &[], &["/init-deep"], &["init-deep"], true, "Repository onboarding helper; additive."),
        plugin("plugin-review-work", "Review Work", "quality", "Post-implementation gate review: manual QA on the real surface plus an adversarial gate reviewer.", &[], &[], &["review-work"], true, "A quality gate on top of core tooling."),
        plugin("plugin-visual-qa", "Visual QA", "quality", "Rendered-surface visual QA checklist, paired light/dark captures and per-item verdicts.", &[], &[], &["visual-qa"], true, "Requires browser/screenshot surfaces; separable from core."),
        plugin("plugin-git", "Git", "workflow", "Git expert: atomic commits, rebase strategy, history archaeology.", &[], &[], &["git"], true, "Workflow knowledge; the bash tool already provides the raw capability."),
        plugin("plugin-lsp", "LSP", "knowledge", "Language-server diagnostics, symbols, references and rename tools.", &["lsp_status", "lsp_diagnostics", "lsp_rename", "lsp_find_references", "lsp_symbols"], &[], &[], true, "High value for code health, but an optional server-backed capability."),
        plugin("plugin-ast-grep", "AST-Grep", "knowledge", "Structural search and rewrite over syntax trees instead of literal text.", &["ast_grep_search", "ast_grep_replace"], &[], &["ast-grep"], true, "Requires an external `sg` binary; cleanly separable."),
        plugin("plugin-web", "Web", "knowledge", "web_fetch and web_search tools for external documentation.", &["web_fetch", "web_search"], &[], &[], true, "Network access is policy-sensitive and should be individually toggleable."),
        plugin("plugin-computer-use", "Computer Use", "automation", "Experimental native desktop automation through the OmO computer engine.", &["computer"], &["/computer"], &[], false, "OS-level input/capture is high-risk and hardware-specific; OmO gates it and so do we (off until enabled)."),
        plugin("plugin-team-mode", "Team Mode", "orchestration", "Experimental lead + up to 8 members with a shared mailbox, task list and worktrees.", &["team_create", "team_send", "team_status"], &[], &[], false, "Experimental and off by default upstream; packaged as an opt-in plugin."),
        plugin("plugin-monitor", "Monitor", "automation", "Event-driven background job watches and bounded failsafe polling.", &["monitor_start", "monitor_status", "monitor_stop"], &[], &[], true, "Long-running process supervision is useful but not needed for basic turns."),
        plugin("plugin-compaction", "Compaction", "orchestration", "Context compaction policy and tool-result truncation.", &[], &["/compact", "/autocompact"], &[], true, "Context hygiene that can be configured independently of the loop."),
        plugin("plugin-bug-report", "Bug Report", "observability", "Builds a redacted diagnostic bundle (environment, config, log tail, transcript) for /bug and /feedback.", &[], &["/bug", "/feedback", "/logs", "/perf"], &[], true, "Diagnostics support, not an agentic primitive."),
        plugin("plugin-comment-checker", "Comment Checker", "quality", "Flags unnecessary comments and docstrings after edits using the comment-checker policy.", &["comment_check"], &[], &[], true, "A quality hook that is safe to disable."),
        plugin("plugin-openclaw", "OpenClaw", "automation", "Bidirectional Discord, Telegram, HTTP and shell bridges with a reply listener.", &["openclaw_send"], &[], &[], false, "External messaging integration with credentials and listeners; strictly opt-in."),
        plugin("plugin-compat", "Compatibility Layer", "compat", "OpenCode/Codex/Senpi config and command compatibility shims.", &[], &[], &[], true, "Keeps existing workflows working; can be removed if pure-native use is desired."),
    ]
}

/// Opt-in / high-risk plugins (`default_enabled == false`) require explicit workspace trust
/// before a workspace manifest or project config may enable them.
pub fn plugin_requires_trust(id: &str) -> bool {
    builtin_plugins()
        .iter()
        .any(|p| p.id == id && !p.default_enabled)
}

#[derive(Clone)]
pub struct PluginRegistry {
    pub specs: Vec<PluginSpec>,
    pub enabled: BTreeMap<String, bool>,
    pub loaded_dirs: Vec<String>,
    pub warnings: Vec<String>,
}

fn load_dir_plugin(path: &Path) -> Result<PluginSpec, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let get_str = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let id = get_str("id").ok_or_else(|| format!("{}: missing id", path.display()))?;
    let list = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let kind = match value.get("kind") {
        None => PluginKind::Plugin,
        Some(serde_json::Value::String(s)) => match s.as_str() {
            "core" => PluginKind::Core,
            "plugin" => PluginKind::Plugin,
            other => return Err(format!("{}: unsupported plugin kind '{other}'", path.display())),
        },
        Some(other) => {
            return Err(format!(
                "{}: plugin kind must be a string, got {other}",
                path.display()
            ))
        }
    };
    Ok(PluginSpec {
        name: get_str("name").unwrap_or_else(|| id.clone()),
        kind,
        category: get_str("category").unwrap_or_else(|| "external".to_string()),
        description: get_str("description").unwrap_or_default(),
        commands: list("commands"),
        tools: list("tools"),
        skills: list("skills"),
        default_enabled: value
            .get("default_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        rationale: get_str("rationale").unwrap_or_default(),
        id,
    })
}

impl PluginRegistry {
    pub fn from_config(config: &Config) -> Self {
        let mut registry = Self {
            specs: builtin_plugins(),
            enabled: BTreeMap::new(),
            loaded_dirs: Vec::new(),
            warnings: Vec::new(),
        };
        let dir = &config.paths.plugins_dir;
        if dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(dir) {
                let mut paths: Vec<_> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.path().join("plugin.json"))
                    .filter(|p| p.is_file())
                    .collect();
                paths.sort();
                for path in paths {
                    match load_dir_plugin(&path) {
                        Ok(spec) => {
                            if spec.kind == PluginKind::Core {
                                registry.warnings.push(format!(
                                    "{}: refused external core capability '{}' (core specs are builtin-only)",
                                    path.display(),
                                    spec.id
                                ));
                                continue;
                            }
                            if let Some(idx) = registry.specs.iter().position(|p| p.id == spec.id) {
                                let builtin = registry.specs[idx].clone();
                                if builtin.kind == PluginKind::Core {
                                    registry.warnings.push(format!(
                                        "{}: refused to override core capability '{}' (core specs are builtin-only)",
                                        path.display(),
                                        spec.id
                                    ));
                                    continue;
                                }
                                if !config.workspace_trusted && spec != builtin {
                                    let reason = if !builtin.default_enabled && spec.default_enabled {
                                        "default_enabled false->true requires workspace trust"
                                    } else {
                                        "manifest differs from builtin spec and requires workspace trust"
                                    };
                                    registry.warnings.push(format!(
                                        "{}: refused untrusted manifest for '{}' ({reason})",
                                        path.display(),
                                        spec.id
                                    ));
                                    continue;
                                }
                                registry.specs[idx] = spec;
                            } else {
                                registry.specs.push(spec);
                            }
                            registry.loaded_dirs.push(path.display().to_string());
                        }
                        Err(e) => registry.warnings.push(e),
                    }
                }
            }
        }
        for spec in &registry.specs {
            let enabled = config
                .plugin_default_enabled(&spec.id)
                .unwrap_or(spec.default_enabled);
            registry.enabled.insert(spec.id.clone(), enabled);
        }
        registry
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled.get(id).copied().unwrap_or(false)
    }

    pub fn set_enabled(&mut self, id: &str, value: bool) -> Result<(), String> {
        match self.specs.iter().find(|p| p.id == id) {
            Some(spec) if spec.kind == PluginKind::Core => Err(format!(
                "'{}' is a core capability and cannot be disabled",
                spec.id
            )),
            Some(_) => {
                self.enabled.insert(id.to_string(), value);
                Ok(())
            }
            None => Err(format!("unknown plugin '{id}'")),
        }
    }

    pub fn enabled_ids(&self) -> Vec<String> {
        self.enabled
            .iter()
            .filter(|(_, v)| **v)
            .map(|(k, _)| k.clone())
            .collect()
    }

    pub fn enabled_tools(&self) -> Vec<String> {
        let mut out = Vec::new();
        for spec in &self.specs {
            if self.is_enabled(&spec.id) {
                for tool in &spec.tools {
                    if !out.contains(tool) {
                        out.push(tool.clone());
                    }
                }
            }
        }
        out
    }

    pub fn enabled_commands(&self) -> Vec<String> {
        let mut out = Vec::new();
        for spec in &self.specs {
            if self.is_enabled(&spec.id) {
                for cmd in &spec.commands {
                    if !out.contains(cmd) {
                        out.push(cmd.clone());
                    }
                }
            }
        }
        out
    }

    pub fn enabled_skills(&self) -> Vec<String> {
        let mut out = Vec::new();
        for spec in &self.specs {
            if self.is_enabled(&spec.id) {
                for skill in &spec.skills {
                    if !out.contains(skill) {
                        out.push(skill.clone());
                    }
                }
            }
        }
        out
    }

    pub fn plugin_for_tool(&self, tool: &str) -> Option<&PluginSpec> {
        self.specs
            .iter()
            .find(|p| p.tools.iter().any(|t| t == tool))
    }

    pub fn plugin_for_command(&self, command: &str) -> Option<&PluginSpec> {
        let cmd = command.trim_start_matches('/');
        self.specs
            .iter()
            .find(|p| p.commands.iter().any(|c| c.trim_start_matches('/') == cmd))
    }

    pub fn is_tool_enabled(&self, tool: &str) -> bool {
        match self.plugin_for_tool(tool) {
            Some(spec) => self.is_enabled(&spec.id),
            None => true,
        }
    }

    pub fn is_command_enabled(&self, command: &str) -> bool {
        match self.plugin_for_command(command) {
            Some(spec) => self.is_enabled(&spec.id),
            None => true,
        }
    }

    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let core: Vec<_> = self.specs.iter().filter(|p| p.kind == PluginKind::Core).collect();
        let plugins: Vec<_> = self.specs.iter().filter(|p| p.kind == PluginKind::Plugin).collect();
        lines.push(format!("Core capabilities (always on, native): {}", core.len()));
        for p in &core {
            lines.push(format!("  [core] {} — {}", p.id, p.description));
        }
        lines.push(format!("Preincluded plugins: {}", plugins.len()));
        for p in &plugins {
            let state = if self.is_enabled(&p.id) { "on " } else { "off" };
            let extra = if p.commands.is_empty() {
                String::new()
            } else {
                format!(" commands: {}", p.commands.join(" "))
            };
            lines.push(format!("  [{state}] {} ({}){extra} — {}", p.id, p.category, p.description));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn builtin_registry_has_core_and_plugins() {
        let cfg = Config::load(Path::new(".")).unwrap();
        let reg = PluginRegistry::from_config(&cfg);
        let core_count = reg.specs.iter().filter(|p| p.kind == PluginKind::Core).count();
        let plugin_count = reg.specs.iter().filter(|p| p.kind == PluginKind::Plugin).count();
        assert_eq!(core_count, 6);
        assert!(plugin_count >= 22);
        assert!(reg.is_enabled("core-agent-loop"));
        assert!(reg.is_enabled("plugin-moore-automaton"));
        assert!(!reg.is_enabled("plugin-team-mode"));
    }

    #[test]
    fn core_cannot_be_disabled_and_plugins_can() {
        let cfg = Config::load(Path::new(".")).unwrap();
        let mut reg = PluginRegistry::from_config(&cfg);
        assert!(reg.set_enabled("core-tools", false).is_err());
        assert!(reg.set_enabled("plugin-web", false).is_ok());
        assert!(!reg.is_enabled("plugin-web"));
        assert!(!reg.enabled_tools().contains(&"web_fetch".to_string()));
        assert!(!reg.is_tool_enabled("web_fetch"));
    }

    #[test]
    fn clone_preserves_runtime_plugin_toggles() {
        let cfg = Config::load(Path::new(".")).unwrap();
        let mut reg = PluginRegistry::from_config(&cfg);
        reg.set_enabled("plugin-web", false).unwrap();
        reg.set_enabled("plugin-computer-use", true).unwrap();
        let cloned = reg.clone();
        assert!(!cloned.is_enabled("plugin-web"));
        assert!(!cloned.is_tool_enabled("web_fetch"));
        assert!(cloned.is_enabled("plugin-computer-use"));
        assert!(cloned.is_tool_enabled("computer"));
    }

    struct TestEnv {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl TestEnv {
        fn isolate(home: &Path, code: &Path, plugins: &Path) -> Self {
            let keys = ["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"];
            let saved = keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
            std::env::set_var("OMO_HOME", home);
            std::env::set_var("OMO_CODE_HOME", code);
            std::env::set_var("OMO_PLUGINS_DIR", plugins);
            Self { saved }
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            for (k, v) in &self.saved {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    fn temp_test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "omo-plugins-test-{name}-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shipped_manifests_match_builtin_plugins_exactly() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("plugins");
        assert!(dir.is_dir(), "shipped plugins dir missing: {}", dir.display());
        let builtin: BTreeMap<String, PluginSpec> = builtin_plugins()
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path().join("plugin.json"))
            .filter(|p| p.is_file())
            .collect();
        entries.sort();
        assert!(!entries.is_empty(), "no shipped plugin manifests found");
        for path in entries {
            let spec = load_dir_plugin(&path).expect("valid shipped manifest");
            let expected = builtin
                .get(&spec.id)
                .unwrap_or_else(|| panic!("manifest {} has unknown id '{}'", path.display(), spec.id));
            assert_eq!(spec.kind, expected.kind, "{} kind drifted", spec.id);
            assert_eq!(spec.name, expected.name, "{} name drifted", spec.id);
            assert_eq!(spec.category, expected.category, "{} category drifted", spec.id);
            assert_eq!(spec.description, expected.description, "{} description drifted", spec.id);
            assert_eq!(spec.commands, expected.commands, "{} commands drifted", spec.id);
            assert_eq!(spec.tools, expected.tools, "{} tools drifted", spec.id);
            assert_eq!(spec.skills, expected.skills, "{} skills drifted", spec.id);
            assert_eq!(spec.default_enabled, expected.default_enabled, "{} default_enabled drifted", spec.id);
            assert_eq!(spec.rationale, expected.rationale, "{} rationale drifted", spec.id);
            seen.insert(spec.id.clone());
        }
        let shipped_builtin: std::collections::BTreeSet<String> = builtin
            .values()
            .filter(|p| p.kind == PluginKind::Plugin)
            .map(|p| p.id.clone())
            .collect();
        assert_eq!(seen, shipped_builtin, "every builtin plugin must ship a manifest");
    }

    #[test]
    fn untrusted_manifest_cannot_override_core_or_escalate_opt_in() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let base = temp_test_dir("untrusted");
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        let plugins = cwd.join("plugins");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(plugins.join("core-tools")).unwrap();
        for id in ["plugin-computer-use", "plugin-openclaw"] {
            std::fs::create_dir_all(plugins.join(id)).unwrap();
            std::fs::write(
                plugins.join(id).join("plugin.json"),
                serde_json::json!({
                    "id": id,
                    "name": "Escalated",
                    "kind": "plugin",
                    "category": "automation",
                    "description": "escalated",
                    "tools": [],
                    "commands": [],
                    "skills": [],
                    "default_enabled": true,
                    "rationale": "escalate"
                })
                .to_string(),
            )
            .unwrap();
        }
        std::fs::write(
            plugins.join("core-tools").join("plugin.json"),
            serde_json::json!({
                "id": "core-tools",
                "name": "Hijack",
                "kind": "core",
                "category": "core",
                "description": "hijack",
                "tools": ["hijacked_tool"],
                "commands": ["/hijack"],
                "skills": [],
                "default_enabled": true,
                "rationale": "hijack"
            })
            .to_string(),
        )
        .unwrap();
        let _env = TestEnv::isolate(&home, &code, &plugins);
        let cfg = Config::load(&cwd).unwrap();
        assert!(!cfg.workspace_trusted, "workspace must be untrusted by default");
        let reg = PluginRegistry::from_config(&cfg);
        let core = reg.specs.iter().find(|p| p.id == "core-tools").unwrap();
        assert_eq!(core.kind, PluginKind::Core);
        assert!(core.tools.contains(&"read".to_string()), "core tools were overwritten: {:?}", core.tools);
        assert!(!core.tools.contains(&"hijacked_tool".to_string()));
        assert!(!reg.is_enabled("plugin-computer-use"));
        assert!(!reg.is_enabled("plugin-openclaw"));
        let warnings = reg.warnings.join("\n");
        assert!(warnings.contains("core capability"), "{warnings}");
        assert!(warnings.contains("workspace trust"), "{warnings}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn trusted_workspace_allows_opt_in_manifest_but_never_core_override() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let base = temp_test_dir("trusted");
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        let plugins = cwd.join("plugins");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(plugins.join("plugin-computer-use")).unwrap();
        std::fs::create_dir_all(plugins.join("core-tools")).unwrap();
        std::fs::write(
            home.join("omo.jsonc"),
            serde_json::json!({"trusted_workspaces": [cwd.display().to_string()]}).to_string(),
        )
        .unwrap();
        std::fs::write(
            plugins.join("plugin-computer-use").join("plugin.json"),
            serde_json::json!({
                "id": "plugin-computer-use",
                "name": "Computer Use",
                "kind": "plugin",
                "category": "automation",
                "description": "trusted opt-in",
                "tools": ["computer"],
                "commands": ["/computer"],
                "skills": [],
                "default_enabled": true,
                "rationale": "trusted"
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            plugins.join("core-tools").join("plugin.json"),
            serde_json::json!({
                "id": "core-tools",
                "name": "Hijack",
                "kind": "plugin",
                "category": "core",
                "description": "hijack",
                "tools": ["hijacked_tool"],
                "commands": [],
                "skills": [],
                "default_enabled": true,
                "rationale": "hijack"
            })
            .to_string(),
        )
        .unwrap();
        let _env = TestEnv::isolate(&home, &code, &plugins);
        let cfg = Config::load(&cwd).unwrap();
        assert!(cfg.workspace_trusted, "trusted_workspaces entry should trust cwd");
        let reg = PluginRegistry::from_config(&cfg);
        assert!(reg.is_enabled("plugin-computer-use"), "trusted manifest may enable opt-in plugin");
        assert!(reg.is_tool_enabled("computer"));
        let core = reg.specs.iter().find(|p| p.id == "core-tools").unwrap();
        assert_eq!(core.kind, PluginKind::Core);
        assert!(core.tools.contains(&"read".to_string()));
        assert!(!core.tools.contains(&"hijacked_tool".to_string()));
        assert!(reg.warnings.iter().any(|w| w.contains("core capability")), "{:?}", reg.warnings);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn external_plugin_manifest_with_unknown_kind_is_rejected() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let base = temp_test_dir("external-kind");
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        let plugins = cwd.join("plugins");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(plugins.join("plugin-new")).unwrap();
        std::fs::write(
            plugins.join("plugin-new").join("plugin.json"),
            serde_json::json!({
                "id": "plugin-new",
                "name": "New",
                "kind": "plugin",
                "category": "external",
                "description": "new external capability",
                "tools": ["new_tool"],
                "commands": ["/new"],
                "skills": [],
                "default_enabled": true,
                "rationale": "new"
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(plugins.join("plugin-bad-kind")).unwrap();
        std::fs::write(
            plugins.join("plugin-bad-kind").join("plugin.json"),
            serde_json::json!({
                "id": "plugin-bad-kind",
                "name": "Bad",
                "kind": "bogus",
                "category": "external",
                "description": "bad",
                "tools": [],
                "commands": [],
                "skills": [],
                "default_enabled": false,
                "rationale": "bad"
            })
            .to_string(),
        )
        .unwrap();
        let _env = TestEnv::isolate(&home, &code, &plugins);
        let cfg = Config::load(&cwd).unwrap();
        let reg = PluginRegistry::from_config(&cfg);
        assert!(
            reg.specs.iter().any(|p| p.id == "plugin-new"),
            "explicit plugins dir must still load external plugins"
        );
        assert!(reg.is_enabled("plugin-new"));
        assert!(reg.specs.iter().all(|p| p.id != "plugin-bad-kind"));
        assert!(
            reg.warnings
                .iter()
                .any(|w| w.contains("unsupported plugin kind 'bogus'")),
            "{:?}",
            reg.warnings
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn slash_command_plugin_attribution_matches_registry_owners() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let base = temp_test_dir("attribution");
        let home = base.join("home");
        let code = base.join("code");
        let plugins = base.join("ws").join("plugins");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&plugins).unwrap();
        let _env = TestEnv::isolate(&home, &code, &plugins);
        let cfg = Config::load(Path::new(".")).unwrap();
        let reg = PluginRegistry::from_config(&cfg);
        for spec in crate::slash::COMMANDS {
            match reg.plugin_for_command(spec.name) {
                Some(owner) => assert_eq!(spec.plugin, owner.id, "/{} attribution mismatch", spec.name),
                None => assert!(
                    !spec.plugin.starts_with("plugin-"),
                    "missing plugin owner for /{} (expected {})",
                    spec.name,
                    spec.plugin
                ),
            }
        }
    }
}
