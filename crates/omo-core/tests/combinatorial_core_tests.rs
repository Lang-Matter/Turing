use omo_core::agents::{
    builtin_agents, categories, delegatable_agents, display_name, find_agent, AgentMode,
};
use omo_core::config::{
    find_provider, parse_subagent_depth, strip_jsonc, Config, SubagentDepthLimit, PROVIDERS,
};
use omo_core::model::{
    normalize_reasoning, only_model, resolve_model, AVAILABLE_MODELS, REASONING_LEVELS,
};
use omo_core::moore::{MooreMachine, MooreState, ThreadTriggerState};
use omo_core::plugins::{builtin_plugins, PluginKind, PluginRegistry};
use omo_core::slash::{find_spec, help_for, help_lines, parse_slash, suggestions, COMMANDS};
use omo_core::tools::{enabled_tool_specs, tool_definitions_json, tool_specs};
use omo_core::util::{
    edit_distance, format_unix, slugify, truncate_bytes, truncate_chars, unique_id,
};
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvRestore {
    vars: Vec<(&'static str, Option<OsString>)>,
}

impl EnvRestore {
    fn capture(keys: &[&'static str]) -> Self {
        Self {
            vars: keys.iter().map(|k| (*k, std::env::var_os(k))).collect(),
        }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (k, v) in &self.vars {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("omo-core-comb-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn load_isolated_config(dir: &std::path::Path) -> (std::sync::MutexGuard<'static, ()>, EnvRestore, Config) {
    let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let restore = EnvRestore::capture(&["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"]);
    std::env::set_var("OMO_HOME", dir.join("omo-home"));
    std::env::set_var("OMO_CODE_HOME", dir.join("code-home"));
    std::env::set_var("OMO_PLUGINS_DIR", dir.join("plugins"));
    let cfg = Config::load(dir).unwrap();
    (lock, restore, cfg)
}

// ============================================================================
// 1. 73 canonical slash commands + 20 aliases = 93 parametric tests + catalog check
// ============================================================================

macro_rules! slash_command_tests {
    ($(($fn_name:ident, $input:expr, $canonical:expr, $plugin:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let input = $input;
                let canonical = $canonical;
                let expected_plugin = $plugin;

                // Without leading '/' -> parse_slash returns None
                assert!(
                    parse_slash(input).is_none(),
                    "bare '{}' without leading slash must not parse as slash",
                    input
                );

                // With leading '/' -> parses cleanly
                let parsed = parse_slash(&format!("/{input}")).expect("parse with leading slash");
                assert_eq!(parsed.name, input.to_ascii_lowercase());
                assert!(parsed.args.is_empty());
                assert!(parsed.raw_args.is_empty());

                // Uppercase + extra whitespace + quoted args
                let upper_cmd = format!("  /{}   \"a b\"  'c d'  tail  ", input.to_ascii_uppercase());
                let parsed_args = parse_slash(&upper_cmd).expect("parse uppercase with quoted args");
                assert_eq!(parsed_args.name, input.to_ascii_lowercase());
                assert_eq!(parsed_args.args, vec!["a b", "c d", "tail"]);
                assert_eq!(parsed_args.raw_args, "\"a b\"  'c d'  tail");

                // find_spec works with or without '/' and case-insensitively
                let spec = find_spec(input).expect("find_spec bare");
                assert_eq!(spec.name, canonical);
                assert_eq!(spec.plugin, expected_plugin);
                let spec_slash = find_spec(&format!("/{input}")).expect("find_spec with slash");
                assert_eq!(spec_slash.name, canonical);
                let spec_upper = find_spec(&format!("/{}", input.to_ascii_uppercase())).expect("find_spec upper");
                assert_eq!(spec_upper.name, canonical);

                // help_for returns formatted help with plugin attribution
                let help = help_for(input).expect("help_for");
                assert!(help[0].starts_with(&format!("/{canonical}")), "{}", help[0]);
                assert!(
                    help.iter().any(|l| l == &format!("Plugin: {expected_plugin}")),
                    "help missing plugin attribution {expected_plugin}: {help:?}"
                );

                // Plugin attribution matches a real built-in plugin
                let plugins = builtin_plugins();
                assert!(
                    plugins.iter().any(|p| p.id == expected_plugin),
                    "slash /{canonical} attributes unknown plugin {expected_plugin}"
                );
            }
        )*
    };
}

slash_command_tests!(
    // 73 canonical commands
    (slash_cmd_help, "help", "help", "core-slash"),
    (slash_cmd_commands, "commands", "commands", "core-slash"),
    (slash_cmd_status, "status", "status", "core-config"),
    (slash_cmd_doctor, "doctor", "doctor", "core-config"),
    (slash_cmd_model, "model", "model", "core-config"),
    (slash_cmd_models, "models", "models", "core-config"),
    (slash_cmd_agent, "agent", "agent", "core-agent-loop"),
    (slash_cmd_agents, "agents", "agents", "core-agent-loop"),
    (slash_cmd_thinking, "thinking", "thinking", "core-agent-loop"),
    (slash_cmd_efforts, "efforts", "efforts", "core-agent-loop"),
    (slash_cmd_goal, "goal", "goal", "core-goal"),
    (slash_cmd_stop_continuation, "stop-continuation", "stop-continuation", "core-goal"),
    (slash_cmd_refactor, "refactor", "refactor", "plugin-refactor"),
    (slash_cmd_ulw_execute, "ulw-execute", "ulw-execute", "plugin-ulw"),
    (slash_cmd_remove_ai_slops, "remove-ai-slops", "remove-ai-slops", "plugin-remove-ai-slops"),
    (slash_cmd_handoff, "handoff", "handoff", "plugin-handoff"),
    (slash_cmd_hyperplan, "hyperplan", "hyperplan", "plugin-hyperplan"),
    (slash_cmd_init_deep, "init-deep", "init-deep", "plugin-init-deep"),
    (slash_cmd_skill, "skill", "skill", "plugin-skills"),
    (slash_cmd_skills, "skills", "skills", "plugin-skills"),
    (slash_cmd_plugins, "plugins", "plugins", "core-config"),
    (slash_cmd_plugin, "plugin", "plugin", "core-config"),
    (slash_cmd_moore, "moore", "moore", "plugin-moore-automaton"),
    (slash_cmd_computer, "computer", "computer", "plugin-computer-use"),
    (slash_cmd_memory, "memory", "memory", "plugin-memory-kibitzer"),
    (slash_cmd_remember, "remember", "remember", "plugin-memory-kibitzer"),
    (slash_cmd_sessions, "sessions", "sessions", "plugin-session-tools"),
    (slash_cmd_resume, "resume", "resume", "plugin-session-tools"),
    (slash_cmd_new, "new", "new", "core-sessions"),
    (slash_cmd_clear, "clear", "clear", "core-sessions"),
    (slash_cmd_compact, "compact", "compact", "plugin-compaction"),
    (slash_cmd_autocompact, "autocompact", "autocompact", "plugin-compaction"),
    (slash_cmd_autoloop, "autoloop", "autoloop", "core-goal"),
    (slash_cmd_map, "map", "map", "core-tools"),
    (slash_cmd_ultracode, "ultracode", "ultracode", "plugin-ulw"),
    (slash_cmd_mass_ulw, "mass-ulw", "mass-ulw", "plugin-ulw"),
    (slash_cmd_subagent, "subagent", "subagent", "plugin-subagents"),
    (slash_cmd_subagents, "subagents", "subagents", "plugin-subagents"),
    (slash_cmd_logs, "logs", "logs", "plugin-bug-report"),
    (slash_cmd_perf, "perf", "perf", "plugin-bug-report"),
    (slash_cmd_connect, "connect", "connect", "core-config"),
    (slash_cmd_disconnect, "disconnect", "disconnect", "core-config"),
    (slash_cmd_undo, "undo", "undo", "core-sessions"),
    (slash_cmd_redo, "redo", "redo", "core-sessions"),
    (slash_cmd_tasks, "tasks", "tasks", "plugin-tasks"),
    (slash_cmd_tools, "tools", "tools", "core-tools"),
    (slash_cmd_bug, "bug", "bug", "plugin-bug-report"),
    (slash_cmd_theme, "theme", "theme", "core-config"),
    (slash_cmd_version, "version", "version", "core-config"),
    (slash_cmd_init, "init", "init", "plugin-memory-kibitzer"),
    (slash_cmd_recompile, "recompile", "recompile", "plugin-memory-kibitzer"),
    (slash_cmd_memory_repository, "memory-repository", "memory-repository", "plugin-memory-kibitzer"),
    (slash_cmd_sleeptime, "sleeptime", "sleeptime", "plugin-memory-kibitzer"),
    (slash_cmd_reflect, "reflect", "reflect", "plugin-memory-kibitzer"),
    (slash_cmd_dream, "dream", "dream", "plugin-memory-kibitzer"),
    (slash_cmd_facts, "facts", "facts", "plugin-memory-kibitzer"),
    (slash_cmd_agreements, "agreements", "agreements", "plugin-memory-kibitzer"),
    (slash_cmd_memfs, "memfs", "memfs", "plugin-memory-kibitzer"),
    (slash_cmd_palace, "palace", "palace", "plugin-memory-kibitzer"),
    (slash_cmd_people, "people", "people", "plugin-memory-kibitzer"),
    (slash_cmd_search, "search", "search", "plugin-session-tools"),
    (slash_cmd_history, "history", "history", "plugin-session-tools"),
    (slash_cmd_export, "export", "export", "plugin-session-tools"),
    (slash_cmd_feedback, "feedback", "feedback", "plugin-bug-report"),
    (slash_cmd_after, "after", "after", "core-agent-loop"),
    (slash_cmd_btw, "btw", "btw", "core-agent-loop"),
    (slash_cmd_remote, "remote", "remote", "core-config"),
    (slash_cmd_beta, "beta", "beta", "core-config"),
    (slash_cmd_side_panel_diff, "side-panel-diff", "side-panel-diff", "core-tools"),
    (slash_cmd_files, "files", "files", "core-tools"),
    (slash_cmd_task_kill, "task-kill", "task-kill", "plugin-tasks"),
    (slash_cmd_dag, "dag", "dag", "plugin-tasks"),
    (slash_cmd_quit, "quit", "quit", "core-slash"),
    // 20 aliases
    (slash_alias_question, "?", "help", "core-slash"),
    (slash_alias_reasoning, "reasoning", "efforts", "core-agent-loop"),
    (slash_alias_loop, "loop", "goal", "core-goal"),
    (slash_alias_stop, "stop", "stop-continuation", "core-goal"),
    (slash_alias_deslop, "deslop", "remove-ai-slops", "plugin-remove-ai-slops"),
    (slash_alias_automaton, "automaton", "moore", "plugin-moore-automaton"),
    (slash_alias_continue, "continue", "resume", "plugin-session-tools"),
    (slash_alias_compact_auto, "compact-auto", "autocompact", "plugin-compaction"),
    (slash_alias_loop_continuation, "loop-continuation", "autoloop", "core-goal"),
    (slash_alias_codemap, "codemap", "map", "core-tools"),
    (slash_alias_ulw_loop, "ulw-loop", "mass-ulw", "plugin-ulw"),
    (slash_alias_ralph_loop, "ralph-loop", "mass-ulw", "plugin-ulw"),
    (slash_alias_delegate, "delegate", "subagent", "plugin-subagents"),
    (slash_alias_log, "log", "logs", "plugin-bug-report"),
    (slash_alias_timings, "timings", "perf", "plugin-bug-report"),
    (slash_alias_login, "login", "connect", "core-config"),
    (slash_alias_auth, "auth", "connect", "core-config"),
    (slash_alias_diff, "diff", "side-panel-diff", "core-tools"),
    (slash_alias_exit, "exit", "quit", "core-slash"),
    (slash_alias_q, "q", "quit", "core-slash"),
);

#[test]
fn slash_catalog_exact_counts_and_help_lines() {
    assert_eq!(COMMANDS.len(), 73);
    let alias_count: usize = COMMANDS.iter().map(|c| c.aliases.len()).sum();
    assert_eq!(alias_count, 20);
    let unique_names: BTreeSet<&str> = COMMANDS.iter().map(|c| c.name).collect();
    assert_eq!(unique_names.len(), 73);
    let lines = help_lines();
    assert!(lines.len() >= 73 * 2);
    assert!(suggestions("").len() == 73);
}

// ============================================================================
// 2. Typo / Levenshtein suggestion tests = 20 parametric tests
// ============================================================================

macro_rules! slash_typo_tests {
    ($(($fn_name:ident, $typo:expr, $expected:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let typo = $typo;
                let expected = $expected;
                let dist = edit_distance(typo.trim_start_matches('/'), expected);
                assert!(dist <= 2, "typo {typo} -> {expected} distance {dist} > 2");
                let hits = suggestions(typo);
                assert!(
                    hits.iter().any(|c| c.name == expected),
                    "suggestions({typo}) = {:?} did not include {expected}",
                    hits.iter().map(|c| c.name).collect::<Vec<_>>()
                );
            }
        )*
    };
}

slash_typo_tests!(
    (typo_gaol_to_goal, "/gaol", "goal"),
    (typo_hlep_to_help, "/hlep", "help"),
    (typo_modle_to_model, "/modle", "model"),
    (typo_moro_to_moore, "/moro", "moore"),
    (typo_stauts_to_status, "/stauts", "status"),
    (typo_doctr_to_doctor, "/doctr", "doctor"),
    (typo_agnt_to_agent, "/agnt", "agent"),
    (typo_thinkng_to_thinking, "/thinkng", "thinking"),
    (typo_compcat_to_compact, "/compcat", "compact"),
    (typo_resuem_to_resume, "/resuem", "resume"),
    (typo_sesions_to_sessions, "/sesions", "sessions"),
    (typo_memroy_to_memory, "/memroy", "memory"),
    (typo_plguin_to_plugin, "/plguin", "plugin"),
    (typo_refctor_to_refactor, "/refctor", "refactor"),
    (typo_handof_to_handoff, "/handof", "handoff"),
    (typo_bgu_to_bug, "/bgu", "bug"),
    (typo_thme_to_theme, "/thme", "theme"),
    (typo_versin_to_version, "/versin", "version"),
    (typo_quti_to_quit, "/quti", "quit"),
    (typo_tsaks_to_tasks, "/tsaks", "tasks"),
);

// ============================================================================
// 3. 26 built-in agents/categories + aliases + mode policy = 36 tests
// ============================================================================

macro_rules! builtin_agent_tests {
    ($(($fn_name:ident, $id:expr, $kind:expr, $mode:expr, $read_only:expr, $can_delegate:expr, $reasoning:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let _env = EnvRestore::capture(&["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"]);
                let dir = temp_dir("agent");
                std::env::set_var("OMO_HOME", dir.join("home"));
                std::env::set_var("OMO_CODE_HOME", dir.join("code"));
                let cfg = Config::load(&dir).unwrap();
                let agents = builtin_agents(&cfg);

                let by_id = find_agent(&agents, $id).expect("find by id");
                assert_eq!(by_id.id, $id);
                assert_eq!(by_id.kind, $kind);
                assert_eq!(by_id.mode, $mode);
                assert_eq!(by_id.read_only, $read_only);
                assert_eq!(by_id.can_delegate, $can_delegate);
                assert_eq!(by_id.reasoning, $reasoning);
                assert_eq!(by_id.model_id, only_model().id);
                assert_eq!(by_id.model_display, only_model().display_name);
                assert!(!by_id.prompt.trim().is_empty());

                // Lookup by uppercase, @id, and display_name
                assert_eq!(find_agent(&agents, &$id.to_ascii_uppercase()).unwrap().id, $id);
                assert_eq!(find_agent(&agents, &format!("@{}", $id)).unwrap().id, $id);
                assert_eq!(find_agent(&agents, &by_id.name).unwrap().id, $id);
                assert_eq!(display_name(&agents, $id), by_id.name);

                // Config override: reasoning + prompt_append
                let mut ov_cfg = cfg.clone();
                let ov = omo_core::config::AgentOverride {
                    model: None,
                    reasoning: Some("xhigh".to_string()),
                    prompt_append: Some("APPEND_MARKER".to_string()),
                    disable: false,
                };
                if $kind == "category" {
                    ov_cfg.category_overrides.insert($id.to_string(), ov);
                } else {
                    ov_cfg.agent_overrides.insert($id.to_string(), ov);
                }
                let updated = builtin_agents(&ov_cfg);
                let updated_spec = find_agent(&updated, $id).expect("still present");
                assert_eq!(updated_spec.reasoning, "xhigh");
                assert!(updated_spec.prompt.ends_with("APPEND_MARKER"));

                // Config override: disable removes role
                let mut dis_cfg = cfg;
                let dis = omo_core::config::AgentOverride {
                    disable: true,
                    ..Default::default()
                };
                if $kind == "category" {
                    dis_cfg.category_overrides.insert($id.to_string(), dis);
                } else {
                    dis_cfg.agent_overrides.insert($id.to_string(), dis);
                }
                let filtered = builtin_agents(&dis_cfg);
                assert!(filtered.iter().all(|a| a.id != $id));

                let _ = std::fs::remove_dir_all(&dir);
            }
        )*
    };
}

builtin_agent_tests!(
    (agent_sisyphus, "sisyphus", "agent", AgentMode::Primary, false, true, "high"),
    (agent_hephaestus, "hephaestus", "agent", AgentMode::All, false, true, "high"),
    (agent_prometheus, "prometheus", "agent", AgentMode::Primary, true, true, "high"),
    (agent_atlas, "atlas", "agent", AgentMode::Primary, false, true, "high"),
    (agent_sisyphus_junior, "sisyphus-junior", "agent", AgentMode::Subagent, false, false, "high"),
    (agent_metis, "metis", "agent", AgentMode::Subagent, true, false, "high"),
    (agent_momus, "momus", "agent", AgentMode::Subagent, true, false, "high"),
    (agent_athena, "athena", "agent", AgentMode::All, true, true, "high"),
    (agent_oracle, "oracle", "agent", AgentMode::Subagent, true, false, "high"),
    (agent_explore, "explore", "agent", AgentMode::Subagent, true, false, "low"),
    (agent_librarian, "librarian", "agent", AgentMode::Subagent, true, false, "low"),
    (agent_multimodal_looker, "multimodal-looker", "agent", AgentMode::Subagent, true, false, "low"),
    (agent_plan_consultant, "plan-consultant", "agent", AgentMode::Subagent, true, false, "high"),
    (agent_plan_reviewer, "plan-reviewer", "agent", AgentMode::Subagent, true, false, "high"),
    (agent_omo_native_code_reviewer, "omo-native-code-reviewer", "agent", AgentMode::Subagent, true, false, "high"),
    (agent_omo_native_gate_reviewer, "omo-native-gate-reviewer", "agent", AgentMode::Subagent, true, false, "high"),
    (agent_omo_native_qa_executor, "omo-native-qa-executor", "agent", AgentMode::Subagent, true, false, "high"),
    (category_ultrabrain, "ultrabrain", "category", AgentMode::All, false, false, "max"),
    (category_artistry, "artistry", "category", AgentMode::All, false, false, "high"),
    (category_architect, "architect", "category", AgentMode::All, false, true, "high"),
    (category_deep, "deep", "category", AgentMode::All, false, false, "high"),
    (category_quick, "quick", "category", AgentMode::All, false, false, "low"),
    (category_unspecified_low, "unspecified-low", "category", AgentMode::All, false, false, "low"),
    (category_unspecified_high, "unspecified-high", "category", AgentMode::All, false, false, "high"),
    (category_visual_engineering, "visual-engineering", "category", AgentMode::All, false, false, "high"),
    (category_writing, "writing", "category", AgentMode::All, false, false, "medium"),
);

#[test]
fn agent_catalog_has_26_unique_builtins() {
    let dir = temp_dir("agent-count");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let agents = builtin_agents(&cfg);
    assert_eq!(agents.len(), 26);
    assert_eq!(agents.iter().filter(|a| a.kind == "agent").count(), 17);
    assert_eq!(agents.iter().filter(|a| a.kind == "category").count(), 9);
    let ids: BTreeSet<&str> = agents.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids.len(), 26);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_aliases_sisyphus_group() {
    let dir = temp_dir("alias-sisyphus");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let agents = builtin_agents(&cfg);
    for alias in ["main", "build", "omo", "oh-my-openagent", "ultraworker", "@MAIN"] {
        assert_eq!(find_agent(&agents, alias).unwrap().id, "sisyphus", "{alias}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_aliases_planner_executor_hephaestus() {
    let dir = temp_dir("alias-plan");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let agents = builtin_agents(&cfg);
    for (alias, want) in [
        ("hephaestus-deep", "hephaestus"),
        ("deep-agent", "hephaestus"),
        ("plan", "prometheus"),
        ("planner", "prometheus"),
        ("plan-builder", "prometheus"),
        ("execute", "atlas"),
        ("executor", "atlas"),
        ("ulw-execute", "atlas"),
    ] {
        assert_eq!(find_agent(&agents, alias).unwrap().id, want, "{alias}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_aliases_subagents_group() {
    let dir = temp_dir("alias-sub");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let agents = builtin_agents(&cfg);
    for (alias, want) in [
        ("junior", "sisyphus-junior"),
        ("sisyphus-jr", "sisyphus-junior"),
        ("plan-consultant-metus", "metis"),
        ("metis-plan", "metis"),
        ("plan-critic", "momus"),
        ("council", "athena"),
        ("multimodal", "multimodal-looker"),
        ("looker", "multimodal-looker"),
        ("docs", "librarian"),
        ("research", "librarian"),
        ("web", "librarian"),
    ] {
        assert_eq!(find_agent(&agents, alias).unwrap().id, want, "{alias}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_aliases_categories_and_reviewers_group() {
    let dir = temp_dir("alias-cat");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let agents = builtin_agents(&cfg);
    for (alias, want) in [
        ("deep-low", "deep"),
        ("deep-high", "deep"),
        ("fast", "quick"),
        ("visual", "visual-engineering"),
        ("frontend", "visual-engineering"),
        ("design", "visual-engineering"),
        ("low", "unspecified-low"),
        ("high", "unspecified-high"),
        ("brain", "ultrabrain"),
        ("logic", "ultrabrain"),
        ("creative", "artistry"),
        ("docs-writer", "writing"),
        ("writer", "writing"),
        ("reviewer", "omo-native-code-reviewer"),
        ("gate-reviewer", "omo-native-gate-reviewer"),
        ("qa", "omo-native-qa-executor"),
    ] {
        assert_eq!(find_agent(&agents, alias).unwrap().id, want, "{alias}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_find_empty_whitespace_unknown_and_display_fallback() {
    let dir = temp_dir("agent-miss");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let agents = builtin_agents(&cfg);
    assert!(find_agent(&agents, "").is_none());
    assert!(find_agent(&agents, "   ").is_none());
    assert!(find_agent(&agents, "@").is_none());
    assert!(find_agent(&agents, "unknown-role").is_none());
    assert_eq!(display_name(&agents, "unknown-role"), "unknown-role");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_categories_and_delegatable_filters() {
    let dir = temp_dir("agent-filters");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let agents = builtin_agents(&cfg);
    let cats = categories(&agents);
    assert_eq!(cats.len(), 9);
    assert!(cats.iter().all(|c| c.kind == "category" && c.mode == AgentMode::All));
    let del = delegatable_agents(&agents);
    assert_eq!(del.len(), 16);
    assert!(del.iter().all(|a| a.kind == "agent" && a.id != "sisyphus"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_mode_serde_and_as_str() {
    for (mode, label) in [
        (AgentMode::Primary, "primary"),
        (AgentMode::Subagent, "subagent"),
        (AgentMode::All, "all"),
    ] {
        assert_eq!(mode.as_str(), label);
        let json = serde_json::to_string(&mode).unwrap();
        assert_eq!(json, format!("\"{label}\""));
        let decoded: AgentMode = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, mode);
    }
}

#[test]
fn agent_invalid_reasoning_override_falls_back_to_default() {
    let dir = temp_dir("agent-bad-reason");
    let (_lock, _env, mut cfg) = load_isolated_config(&dir);
    cfg.agent_overrides.insert(
        "explore".into(),
        omo_core::config::AgentOverride {
            reasoning: Some("invalid-level".into()),
            ..Default::default()
        },
    );
    let agents = builtin_agents(&cfg);
    assert_eq!(find_agent(&agents, "explore").unwrap().reasoning, "low");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_category_override_does_not_leak_to_agent() {
    let dir = temp_dir("agent-cat-iso");
    let (_lock, _env, mut cfg) = load_isolated_config(&dir);
    cfg.category_overrides.insert(
        "explore".into(),
        omo_core::config::AgentOverride {
            disable: true,
            ..Default::default()
        },
    );
    let agents = builtin_agents(&cfg);
    assert!(find_agent(&agents, "explore").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

// ============================================================================
// 4. Reasoning normalization & single-model lock = 28 tests
// ============================================================================

macro_rules! reasoning_tests {
    ($(($fn_name:ident, $input:expr, $expected:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                assert_eq!(normalize_reasoning($input).unwrap(), $expected);
                assert_eq!(normalize_reasoning(&$input.to_ascii_uppercase()).unwrap(), $expected);
                assert_eq!(normalize_reasoning(&format!("  {}  ", $input)).unwrap(), $expected);
            }
        )*
    };
}

reasoning_tests!(
    (reasoning_canon_off, "off", "off"),
    (reasoning_canon_low, "low", "low"),
    (reasoning_canon_medium, "medium", "medium"),
    (reasoning_canon_high, "high", "high"),
    (reasoning_canon_xhigh, "xhigh", "xhigh"),
    (reasoning_canon_max, "max", "max"),
    (reasoning_syn_none, "none", "off"),
    (reasoning_syn_disabled, "disabled", "off"),
    (reasoning_syn_no, "no", "off"),
    (reasoning_syn_minimal, "minimal", "low"),
    (reasoning_syn_med, "med", "medium"),
    (reasoning_syn_normal, "normal", "medium"),
    (reasoning_syn_very_high_dash, "very-high", "xhigh"),
    (reasoning_syn_veryhigh, "veryhigh", "xhigh"),
    (reasoning_syn_maximum, "maximum", "max"),
    (reasoning_syn_ultra, "ultra", "max"),
);

#[test]
fn reasoning_rejects_invalid_levels() {
    for bad in ["", "   ", "auto", "ludicrous", "super", "123", "extra-high"] {
        let err = normalize_reasoning(bad).unwrap_err();
        assert!(err.contains("Unknown reasoning level"), "{bad}: {err}");
    }
}

#[test]
fn reasoning_catalog_constants_match_locked_model() {
    assert_eq!(REASONING_LEVELS, &["off", "low", "medium", "high", "xhigh", "max"]);
    assert_eq!(only_model().reasoning_levels, REASONING_LEVELS);
    assert_eq!(only_model().default_reasoning, "high");
    assert_eq!(AVAILABLE_MODELS.len(), 1);
}

macro_rules! model_accept_tests {
    ($(($fn_name:ident, $input:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let spec = resolve_model($input).expect("accepted model alias");
                assert_eq!(spec.id, only_model().id);
                assert_eq!(spec.api_model, only_model().api_model);
                let with_at = format!(" @{} ", $input.to_ascii_uppercase());
                let spec2 = resolve_model(&with_at).expect("uppercase/@ alias");
                assert_eq!(spec2.id, only_model().id);
            }
        )*
    };
}

model_accept_tests!(
    (model_accept_empty, ""),
    (model_accept_default, "default"),
    (model_accept_auto, "auto"),
    (model_accept_only, "only"),
    (model_accept_deepseek, "deepseek"),
    (model_accept_display_braces, "DeepSeek: V4.1 Flash 1214 {TEE}"),
    (model_accept_display_colon_tee, "deepseek:v4.1flash1214:tee"),
    (model_accept_canonical_id, "openrouter/deepseek/deepseek-v4.1-flash-1214:tee"),
    (model_accept_api_slug, "deepseek/deepseek-v4.1-flash-1214:tee"),
);

#[test]
fn model_rejects_external_and_non_locked_models() {
    for bad in [
        "gpt-5",
        "openai/gpt-6.3-astra",
        "claude-sonnet",
        "anthropic/claude-opus-5-5",
        "gemini-pro",
        "google/gemini-4-argon",
        "deepseek/deepseek-flash",
        "llama-3.3-70b",
        "mistral-large",
        "qwen-3-coder",
    ] {
        let err = resolve_model(bad).unwrap_err();
        assert!(err.contains("Only one model is available post-install"), "{bad}: {err}");
        assert!(err.contains(bad), "{bad}: {err}");
    }
}

// ============================================================================
// 5. Moore FSM & ThreadTriggerState deterministic eval invariants = 30 tests
// ============================================================================

fn reach_state(target: MooreState) -> MooreMachine {
    let mut m = MooreMachine::new("eval");
    match target {
        MooreState::Idle => {}
        MooreState::Thinking => {
            m.step("prompt");
        }
        MooreState::CallingTool => {
            m.step("prompt");
            m.step("tool_request");
        }
        MooreState::AwaitingTool => {
            m.step("prompt");
            m.step("tool_request");
            m.step("tool_result");
        }
        MooreState::Reviewing => {
            m.step("prompt");
            m.step("review");
        }
        MooreState::Complete => {
            m.step("prompt");
            m.step("goal_complete");
        }
        MooreState::Error => {
            m.step("prompt");
            m.step("error");
        }
        MooreState::Frozen => {
            m.step("freeze");
        }
    }
    assert_eq!(m.state, target);
    m
}

fn expected_stateful_target(st: MooreState, ev: &str) -> (MooreState, bool) {
    // Returns `(target, illegal_noop)` under the explicit Moore transition table.
    match ev {
        "prompt" => (MooreState::Thinking, false),
        "model_request" => match st {
            MooreState::Thinking | MooreState::AwaitingTool => (MooreState::Thinking, false),
            _ => (st, true),
        },
        "tool_request" => match st {
            MooreState::Thinking | MooreState::AwaitingTool => (MooreState::CallingTool, false),
            _ => (st, true),
        },
        "tool_result" => match st {
            MooreState::CallingTool | MooreState::Complete => (MooreState::AwaitingTool, false),
            _ => (st, true),
        },
        "review" => (MooreState::Reviewing, false),
        "turn_completed" => match st {
            MooreState::Thinking | MooreState::Reviewing => (MooreState::Idle, false),
            _ => (st, true),
        },
        "goal_complete" => (MooreState::Complete, false),
        "error" => (MooreState::Error, false),
        "freeze" => (MooreState::Frozen, false),
        _ => (st, true),
    }
}

macro_rules! moore_state_tests {
    ($(($fn_name:ident, $state:expr, $label:expr, $output:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let st = $state;
                assert_eq!(st.as_str(), $label);
                assert_eq!(st.output(), $output);
                assert_eq!(MooreState::parse($label), Some(st));
                assert_eq!(MooreState::parse(&$label.to_ascii_uppercase().replace('_', "-")), Some(st));

                let events = [
                    "prompt",
                    "tool_request",
                    "tool_result",
                    "model_request",
                    "review",
                    "turn_completed",
                    "goal_complete",
                    "error",
                    "freeze",
                ];
                for ev in events {
                    let mut m = reach_state(st);
                    let tr = m.step(ev);
                    assert_eq!(tr.from, st);
                    if st == MooreState::Frozen && ev != "freeze" {
                        assert_eq!(tr.to, MooreState::Frozen);
                        assert!(tr.event.contains("suppressed while frozen"));
                    } else {
                        let (expected, illegal) = expected_stateful_target(st, ev);
                        assert_eq!(tr.to, expected, "{st:?} --{ev}--> {}", tr.to.as_str());
                        if illegal {
                            assert!(
                                tr.diagnostic.as_deref().unwrap_or("").contains("illegal Moore transition"),
                                "expected diagnostic for {st:?} --{ev}-->, got {:?}",
                                tr.diagnostic
                            );
                        } else {
                            assert!(tr.diagnostic.is_none(), "unexpected diagnostic for {st:?} --{ev}-->: {:?}", tr.diagnostic);
                        }
                    }
                    assert_eq!(tr.output, tr.to.output());
                }
            }
        )*
    };
}

moore_state_tests!(
    (moore_state_idle, MooreState::Idle, "idle", "ready"),
    (moore_state_thinking, MooreState::Thinking, "thinking", "reasoning"),
    (moore_state_calling_tool, MooreState::CallingTool, "calling_tool", "tool_call"),
    (moore_state_awaiting_tool, MooreState::AwaitingTool, "awaiting_tool", "tool_result"),
    (moore_state_reviewing, MooreState::Reviewing, "reviewing", "review"),
    (moore_state_complete, MooreState::Complete, "complete", "done"),
    (moore_state_error, MooreState::Error, "error", "error"),
    (moore_state_frozen, MooreState::Frozen, "frozen", "held"),
);

#[test]
fn moore_frozen_suppresses_non_resume_events() {
    let mut m = reach_state(MooreState::Thinking);
    m.drive("freeze", "").unwrap();
    assert!(m.frozen);
    for ev in ["prompt", "tool_request", "tool_result", "review", "goal_complete", "error"] {
        let tr = m.step(ev);
        assert_eq!(tr.to, MooreState::Frozen);
        assert_eq!(tr.output, "held");
        assert!(tr.event.ends_with("(suppressed while frozen)"));
    }
}

#[test]
fn moore_frozen_resume_clears_frozen_and_restores_idle() {
    let mut m = reach_state(MooreState::Frozen);
    assert!(m.frozen);
    let tr = m.step("resume");
    assert_eq!(tr.to, MooreState::Idle);
    assert!(!m.frozen);
    let next = m.step("prompt");
    assert_eq!(next.to, MooreState::Thinking);
}

#[test]
fn moore_repeated_freeze_does_not_mark_suppressed() {
    let mut m = reach_state(MooreState::Frozen);
    let tr = m.step("freeze");
    assert_eq!(tr.to, MooreState::Frozen);
    assert_eq!(tr.event, "freeze");
}

#[test]
fn moore_frozen_survives_snapshot_and_rewind() {
    let mut m = reach_state(MooreState::Thinking);
    m.drive("freeze", "").unwrap();
    let snap = m.snapshot("frozen-pt");
    m.drive("resume", "").unwrap();
    assert!(!m.frozen);
    let msg = m.drive("rewind", "").unwrap();
    assert!(msg.contains("frozen-pt"));
    assert_eq!(m.state, MooreState::Frozen);
    assert!(m.frozen);
    assert_eq!(m.event_count, snap.event_count);
}

#[test]
fn moore_seq_is_strictly_monotonic_across_steps() {
    let mut m = MooreMachine::new("mono");
    let seqs: Vec<u64> = ["prompt", "tool_request", "tool_result", "model_request", "review", "turn_completed"]
        .into_iter()
        .map(|ev| m.step(ev).seq)
        .collect();
    assert_eq!(seqs, vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(m.event_count, 6);
}

#[test]
fn moore_transitions_bounded_at_512() {
    let mut m = MooreMachine::new("bounded");
    for i in 0..600 {
        let ev = if i % 2 == 0 { "prompt" } else { "turn_completed" };
        m.step(ev);
    }
    assert_eq!(m.event_count, 600);
    assert_eq!(m.transitions.len(), 512);
    assert_eq!(m.transitions.first().unwrap().seq, 89);
    assert_eq!(m.transitions.last().unwrap().seq, 600);
}

#[test]
fn moore_unknown_event_preserves_state_and_increments_seq() {
    let mut m = reach_state(MooreState::Reviewing);
    let before = m.event_count;
    let tr = m.step("custom_noop_event");
    assert_eq!(tr.from, MooreState::Reviewing);
    assert_eq!(tr.to, MooreState::Reviewing);
    assert_eq!(tr.seq, before + 1);
}

fn normalized_trace_json(m: &MooreMachine) -> Value {
    let rows: Vec<Value> = m
        .transitions
        .iter()
        .map(|t| {
            serde_json::json!({
                "seq": t.seq,
                "from": t.from.as_str(),
                "to": t.to.as_str(),
                "event": t.event,
                "output": t.output,
            })
        })
        .collect();
    serde_json::json!({
        "id": m.id,
        "state": m.state.as_str(),
        "output": m.state.output(),
        "event_count": m.event_count,
        "frozen": m.frozen,
        "transitions": rows,
    })
}

#[test]
fn moore_eval_deterministic_replay_from_snapshot_matches_fresh_run() {
    let events = ["prompt", "tool_request", "tool_result", "model_request", "review", "turn_completed"];
    let mut m1 = MooreMachine::new("det");
    m1.step("prompt");
    m1.snapshot("cp");
    for ev in &events[1..] {
        m1.step(ev);
    }
    let expected = normalized_trace_json(&m1);

    let mut m2 = MooreMachine::new("det");
    m2.step("prompt");
    m2.snapshot("cp");
    for ev in &events[1..] {
        m2.step(ev);
    }
    // Truncate back to snapshot and replay the suffix events
    m2.drive("rewind", "").unwrap();
    assert_eq!(m2.transitions.len(), 1);
    let suffix_len = events.len() - 1;
    // Rewind drops transitions after snapshot; re-step suffix and compare normalized JSON
    for ev in &events[1..] {
        m2.step(ev);
    }
    assert_eq!(normalized_trace_json(&m2), expected);
    assert_eq!(m2.transitions.len(), 1 + suffix_len);
}

#[test]
fn moore_eval_drive_replay_replays_after_snapshot_index() {
    let mut m = MooreMachine::new("replay");
    m.step("prompt");
    m.step("tool_request");
    let snap = m.snapshot("cp1");
    assert_eq!(snap.history_len, 2);
    assert_eq!(snap.event_count, 2);
    m.step("tool_result");
    m.step("model_request");
    assert_eq!(m.transitions.len(), 4);
    assert_eq!(m.event_count, 4);

    // Replay restarts from the latest snapshot index (calling_tool, len 2) and re-steps
    // only the suffix after it, not the whole history from idle.
    let msg = m.drive("replay", "").unwrap();
    assert!(
        msg.contains("Replayed 2 transition(s) from calling_tool"),
        "{msg}"
    );
    assert_eq!(m.state, MooreState::Thinking);
    assert_eq!(m.transitions.len(), 4);
    assert_eq!(m.event_count, 4);
    assert_eq!(
        m.transitions.iter().map(|t| t.seq).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );

    // Replay is idempotent: repeating it must not grow transitions or event_count.
    for _ in 0..5 {
        let again = m.drive("replay", "").unwrap();
        assert_eq!(again, msg);
        assert_eq!(m.state, MooreState::Thinking);
        assert_eq!(m.transitions.len(), 4);
        assert_eq!(m.event_count, 4);
        assert_eq!(
            m.transitions.iter().map(|t| t.seq).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
    }

    // A newer snapshot moves the replay index forward; only events after it re-step.
    m.step("review");
    let snap2 = m.snapshot("cp2");
    assert_eq!(snap2.history_len, 5);
    m.step("turn_completed");
    assert_eq!(m.transitions.len(), 6);
    assert_eq!(m.event_count, 6);
    let msg2 = m.drive("replay", "").unwrap();
    assert!(
        msg2.contains("Replayed 1 transition(s) from reviewing → idle"),
        "{msg2}"
    );
    assert_eq!(m.state, MooreState::Idle);
    assert_eq!(m.transitions.len(), 6);
    assert_eq!(m.event_count, 6);
    assert_eq!(
        m.transitions.iter().map(|t| t.seq).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
}

#[test]
fn moore_eval_rewind_numeric_steps() {
    let mut m = MooreMachine::new("rw");
    m.step("prompt");
    m.step("tool_request");
    m.step("tool_result");
    let msg = m.drive("rewind", "2").unwrap();
    assert!(msg.contains("Rewound 2 transition(s)"), "{msg}");
    assert_eq!(m.state, MooreState::Thinking);
    assert_eq!(m.event_count, 1);
    assert_eq!(m.transitions.len(), 1);
}

#[test]
fn moore_eval_rewind_beyond_history_resets_to_idle() {
    let mut m = MooreMachine::new("rw-all");
    m.step("prompt");
    m.step("tool_request");
    let msg = m.drive("rewind", "99").unwrap();
    assert!(msg.contains("Rewound 2 transition(s)"), "{msg}");
    assert_eq!(m.state, MooreState::Idle);
    assert_eq!(m.event_count, 0);
    assert!(m.transitions.is_empty());
}

#[test]
fn moore_eval_rewind_zero_steps_is_noop() {
    let mut m = MooreMachine::new("rw-0");
    m.step("prompt");
    let msg = m.drive("rewind", "0").unwrap();
    assert_eq!(msg, "Nothing to rewind.");
    assert_eq!(m.state, MooreState::Thinking);
    assert_eq!(m.event_count, 1);
}

#[test]
fn moore_eval_rewind_without_snapshot_steps_rewind() {
    let mut m = MooreMachine::new("rw-nosnap");
    m.step("prompt");
    let msg = m.drive("rewind", "").unwrap();
    assert!(msg.contains("No snapshot; reset to idle"), "{msg}");
    assert_eq!(m.state, MooreState::Idle);
    assert_eq!(m.event_count, 2);
}

#[test]
fn moore_eval_snapshot_cap_64_and_invalid_verbs() {
    let mut m = MooreMachine::new("snaps");
    for i in 0..70 {
        let snap = m.snapshot(if i == 0 { "" } else { "lbl" });
        assert_eq!(snap.id, (i + 1) as u64);
    }
    assert_eq!(m.snapshots.len(), 64);
    assert_eq!(m.snapshots.first().unwrap().id, 7);
    assert_eq!(m.snapshots.last().unwrap().id, 70);

    let mut empty = MooreMachine::new("empty");
    assert_eq!(empty.drive("replay", "").unwrap(), "No transitions to replay.");
    assert!(empty.drive("invalid_verb", "").is_err());
}

#[test]
fn moore_mermaid_contains_all_states_and_note() {
    let mut m = reach_state(MooreState::CallingTool);
    let diagram = m.mermaid();
    assert!(diagram.starts_with("stateDiagram-v2\n"));
    for st in MooreState::all() {
        assert!(diagram.contains(st.as_str()), "missing {} in mermaid", st.as_str());
    }
    assert!(diagram.contains("note right of calling_tool: current (2)"));
    m.step("goal_complete");
    assert!(m.mermaid().contains("note right of complete: current (3)"));
}

#[test]
fn moore_dot_contains_all_states_and_edges() {
    let m = MooreMachine::new("dot");
    let dot = m.dot();
    assert!(dot.starts_with("digraph moore {\n"));
    for st in MooreState::all() {
        let node = format!("{} [label=\"{} / {}\"];", st.as_str(), st.as_str(), st.output());
        assert!(dot.contains(&node), "missing node {node}");
    }
    assert!(dot.contains("idle -> thinking [label=\"prompt\"];"));
    assert!(dot.contains("frozen -> idle [label=\"resume\"];"));
}

#[test]
fn moore_machine_json_roundtrip() {
    let mut m = reach_state(MooreState::AwaitingTool);
    m.snapshot("mid");
    m.drive("status", "").unwrap();
    let encoded = serde_json::to_string(&m).unwrap();
    let decoded: MooreMachine = serde_json::from_str(&encoded).unwrap();
    assert_eq!(normalized_trace_json(&decoded), normalized_trace_json(&m));
    assert_eq!(decoded.snapshots.len(), 1);
    assert_eq!(decoded.snapshots[0].label, "mid");
}

#[test]
fn moore_thread_trigger_state_json_roundtrip() {
    let mut t = ThreadTriggerState::default();
    t.trigger("prompt", 1000);
    let _ = t.tick(70_000, false);
    let json = serde_json::to_string(&t).unwrap();
    let back: ThreadTriggerState = serde_json::from_str(&json).unwrap();
    assert_eq!(back.events, 1);
    assert_eq!(back.alerts.len(), 1);
    assert_eq!(back.alerts[0].role, "debugger");
}

#[test]
fn watchdog_pending_events_set_and_clear_pending_since() {
    let mut t = ThreadTriggerState::default();
    t.trigger("prompt", 1_000);
    assert_eq!(t.pending_since_ms, Some(1_000));
    t.trigger("tool_request", 2_000);
    assert_eq!(t.pending_since_ms, Some(1_000));
    t.trigger("tool_result", 3_000);
    assert_eq!(t.pending_since_ms, None);
    t.trigger("model_request", 4_000);
    assert_eq!(t.pending_since_ms, Some(4_000));
    t.trigger("turn_completed", 5_000);
    assert_eq!(t.pending_since_ms, None);
}

#[test]
fn watchdog_stall_alert_deduplicates_until_resolved() {
    let mut t = ThreadTriggerState::default();
    t.trigger("prompt", 1_000);
    assert!(t.tick(60_999, false).is_none());
    let first = t.tick(61_000, false).expect("stall alert at threshold");
    assert_eq!(first.role, "debugger");
    assert_eq!(t.open_alerts().len(), 1);

    let second = t.tick(90_000, false).expect("existing open alert returned");
    assert_eq!(second.id, first.id);
    assert_eq!(t.alerts.len(), 1, "must deduplicate identical open alerts");
}

#[test]
fn watchdog_frozen_raises_prod_support_alert_and_deduplicates() {
    let mut t = ThreadTriggerState::default();
    let a1 = t.tick(5_000, true).expect("frozen alert");
    assert_eq!(a1.role, "prod-support");
    let a2 = t.tick(10_000, true).expect("deduped frozen alert");
    assert_eq!(a2.id, a1.id);
    assert_eq!(t.alerts.len(), 1);
}

#[test]
fn watchdog_resolve_clears_open_alerts_and_handles_missing_id() {
    let mut t = ThreadTriggerState::default();
    assert!(!t.resolve("alert-999"));
    t.trigger("thinking", 1_000);
    let a1 = t.tick(65_000, false).unwrap();
    assert_eq!(t.open_alerts().len(), 1);
    assert!(t.resolve(&a1.id));
    assert!(t.open_alerts().is_empty());
    // Resolving allows a new alert if still pending and ticked again
    let a2 = t.tick(70_000, false).unwrap();
    assert_ne!(a2.id, a1.id);
}

// ============================================================================
// 6. Plugins (32) x Tools (48) x Config JSONC & Providers & Depth Env & Util = 38 tests
// ============================================================================

macro_rules! core_plugin_protection_tests {
    ($(($fn_name:ident, $plugin_id:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let dir = temp_dir("core-plug");
                let (_lock, _env, cfg) = load_isolated_config(&dir);
                let mut reg = PluginRegistry::from_config(&cfg);
                let spec = reg.specs.iter().find(|p| p.id == $plugin_id).expect("core plugin exists");
                assert_eq!(spec.kind, PluginKind::Core);
                assert!(reg.is_enabled($plugin_id));
                let err = reg.set_enabled($plugin_id, false).unwrap_err();
                assert!(err.contains("core capability and cannot be disabled"), "{err}");
                assert!(reg.is_enabled($plugin_id));
                let _ = std::fs::remove_dir_all(&dir);
            }
        )*
    };
}

core_plugin_protection_tests!(
    (core_plugin_agent_loop_protected, "core-agent-loop"),
    (core_plugin_tools_protected, "core-tools"),
    (core_plugin_config_protected, "core-config"),
    (core_plugin_slash_protected, "core-slash"),
    (core_plugin_sessions_protected, "core-sessions"),
    (core_plugin_goal_protected, "core-goal"),
);

macro_rules! plugin_toggle_tests {
    ($(($fn_name:ident, $plugin_id:expr, $default_on:expr, $sample_tool:expr, $sample_cmd:expr)),* $(,)?) => {
        $(
            #[test]
            fn $fn_name() {
                let dir = temp_dir("plug-toggle");
                let (_lock, _env, cfg) = load_isolated_config(&dir);
                let mut reg = PluginRegistry::from_config(&cfg);
                assert_eq!(reg.is_enabled($plugin_id), $default_on);
                assert_eq!(reg.is_tool_enabled($sample_tool), $default_on);
                if !$sample_cmd.is_empty() {
                    assert_eq!(reg.is_command_enabled($sample_cmd), $default_on);
                }

                // Flip off then on (or on then off)
                reg.set_enabled($plugin_id, !$default_on).unwrap();
                assert_eq!(reg.is_enabled($plugin_id), !$default_on);
                assert_eq!(reg.is_tool_enabled($sample_tool), !$default_on);
                assert_eq!(
                    enabled_tool_specs(&reg).iter().any(|t| t.name == $sample_tool),
                    !$default_on
                );
                if !$sample_cmd.is_empty() {
                    assert_eq!(reg.is_command_enabled($sample_cmd), !$default_on);
                }

                reg.set_enabled($plugin_id, $default_on).unwrap();
                assert_eq!(reg.is_enabled($plugin_id), $default_on);
                assert_eq!(reg.is_tool_enabled($sample_tool), $default_on);
                let _ = std::fs::remove_dir_all(&dir);
            }
        )*
    };
}

plugin_toggle_tests!(
    (plugin_toggle_web, "plugin-web", true, "web_fetch", ""),
    (plugin_toggle_computer_use, "plugin-computer-use", false, "computer", "/computer"),
    (plugin_toggle_team_mode, "plugin-team-mode", false, "team_create", ""),
    (plugin_toggle_openclaw, "plugin-openclaw", false, "openclaw_send", ""),
    (plugin_toggle_lsp, "plugin-lsp", true, "lsp_diagnostics", ""),
    (plugin_toggle_moore, "plugin-moore-automaton", true, "moore_drive", "/moore"),
);

#[test]
fn plugins_catalog_has_32_unique_builtins_and_48_tools() {
    let plugins = builtin_plugins();
    assert_eq!(plugins.len(), 32);
    assert_eq!(plugins.iter().filter(|p| p.kind == PluginKind::Core).count(), 6);
    assert_eq!(plugins.iter().filter(|p| p.kind == PluginKind::Plugin).count(), 26);
    let ids: BTreeSet<&str> = plugins.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids.len(), 32);

    let tools = tool_specs();
    assert_eq!(tools.len(), 48);
    let tool_names: BTreeSet<&str> = tools.iter().map(|t| t.name).collect();
    assert_eq!(tool_names.len(), 48);
    for p in &plugins {
        for t in &p.tools {
            assert!(tool_names.contains(t.as_str()), "missing tool spec {t}");
        }
    }
}

#[test]
fn plugins_directory_loading_overrides_and_warns_on_bad_json() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture(&["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"]);
    let dir = temp_dir("plug-dir");
    let pdir = dir.join("plugins");
    std::fs::create_dir_all(pdir.join("alpha-custom")).unwrap();
    std::fs::create_dir_all(pdir.join("beta-broken")).unwrap();
    std::fs::write(
        pdir.join("alpha-custom").join("plugin.json"),
        r#"{"id":"plugin-custom-ext","name":"Custom Ext","tools":["ext_tool"],"default_enabled":true}"#,
    )
    .unwrap();
    std::fs::write(pdir.join("beta-broken").join("plugin.json"), "{not valid json").unwrap();

    std::env::set_var("OMO_HOME", dir.join("home"));
    std::env::set_var("OMO_CODE_HOME", dir.join("code"));
    std::env::set_var("OMO_PLUGINS_DIR", &pdir);
    let cfg = Config::load(&dir).unwrap();
    let mut reg = PluginRegistry::from_config(&cfg);
    assert_eq!(reg.loaded_dirs.len(), 1);
    assert_eq!(reg.warnings.len(), 1);
    assert!(reg.is_enabled("plugin-custom-ext"));
    assert!(reg.enabled_tools().contains(&"ext_tool".to_string()));
    assert!(reg.set_enabled("unknown-plugin", true).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tools_all_48_have_valid_json_function_schemas() {
    let dir = temp_dir("tool-schemas");
    let (_lock, _env, cfg) = load_isolated_config(&dir);
    let mut reg = PluginRegistry::from_config(&cfg);
    for id in ["plugin-computer-use", "plugin-team-mode", "plugin-openclaw"] {
        reg.set_enabled(id, true).unwrap();
    }
    let defs = tool_definitions_json(&reg);
    assert_eq!(defs.len(), 48);
    for def in defs {
        assert_eq!(def["type"], "function");
        let f = &def["function"];
        assert!(!f["name"].as_str().unwrap().is_empty());
        assert!(!f["description"].as_str().unwrap().is_empty());
        assert_eq!(f["parameters"]["type"], "object");
        assert!(f["parameters"]["properties"].is_object());
        assert!(f["parameters"]["required"].is_array());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jsonc_strips_line_and_block_comments() {
    let src = "{\n// top\n\"a\": 1, /* inline */ \"b\": /* multi\nline */ 2\n}";
    let v: Value = serde_json::from_str(&strip_jsonc(src)).unwrap();
    assert_eq!(v["a"], 1);
    assert_eq!(v["b"], 2);
}

#[test]
fn jsonc_preserves_comment_tokens_inside_strings() {
    let src = r#"{"url":"https://example.com//path/*kept*/","arr":["a,}", "b//c",],}"#;
    let v: Value = serde_json::from_str(&strip_jsonc(src)).unwrap();
    assert_eq!(v["url"], "https://example.com//path/*kept*/");
    assert_eq!(v["arr"][0], "a,}");
    assert_eq!(v["arr"][1], "b//c");
}

#[test]
fn jsonc_handles_escaped_quotes_and_backslashes_in_strings() {
    let src = r#"{"path":"C:\\dir\\\"quoted\"//kept","ok":true,}"#;
    let v: Value = serde_json::from_str(&strip_jsonc(src)).unwrap();
    assert_eq!(v["path"], r#"C:\dir\"quoted"//kept"#);
    assert_eq!(v["ok"], true);
}

#[test]
fn jsonc_strips_nested_trailing_commas_in_objects_and_arrays() {
    let src = r#"{
        "obj": { "x": [1, 2, 3, ], "y": { "z": true, }, },
        "list": [ { "k": "v", }, ],
    }"#;
    let v: Value = serde_json::from_str(&strip_jsonc(src)).unwrap();
    assert_eq!(v["obj"]["x"].as_array().unwrap().len(), 3);
    assert_eq!(v["obj"]["y"]["z"], true);
    assert_eq!(v["list"][0]["k"], "v");
}

#[test]
fn jsonc_handles_unterminated_block_comment_and_crlf() {
    let src = "{\r\n\"x\": 42,\r\n}/* trailing unterminated";
    let v: Value = serde_json::from_str(&strip_jsonc(src)).unwrap();
    assert_eq!(v["x"], 42);
}

#[test]
fn config_four_file_precedence_merges_in_order() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture(&["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"]);
    let dir = temp_dir("cfg-prec");
    let home = dir.join("home");
    let proj_omo = dir.join("proj").join(".omo");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&proj_omo).unwrap();
    std::env::set_var("OMO_HOME", &home);
    std::env::set_var("OMO_CODE_HOME", dir.join("code"));

    std::fs::write(home.join("omo.jsonc"), r#"{"plugins":{"plugin-web":false,"plugin-lsp":false}}"#).unwrap();
    std::fs::write(home.join("omo.json"), r#"{"plugins":{"plugin-lsp":true}}"#).unwrap();
    std::fs::write(proj_omo.join("omo.jsonc"), r#"{"telemetry":{"enabled":true}}"#).unwrap();
    std::fs::write(proj_omo.join("omo.json"), r#"{"plugins":{"plugin-web":true}}"#).unwrap();

    let cfg = Config::load(&dir.join("proj")).unwrap();
    assert_eq!(cfg.sources.len(), 4);
    assert_eq!(cfg.plugin_default_enabled("plugin-lsp"), Some(true));
    assert_eq!(cfg.plugin_default_enabled("plugin-web"), Some(true));
    assert!(cfg.telemetry_enabled);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_native_section_and_plugin_object_shapes() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture(&["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"]);
    let dir = temp_dir("cfg-native");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("OMO_HOME", &home);
    std::env::set_var("OMO_CODE_HOME", dir.join("code"));
    std::fs::write(
        home.join("omo.jsonc"),
        r#"{
            "[native]": {
                "categories": { "deep": { "reasoningEffort": "max", "promptAppend": "GO" } },
                "agents": { "explore": { "reasoning": "medium" } },
                "plugins": { "plugin-computer-use": { "enabled": true } }
            }
        }"#,
    )
    .unwrap();
    let cfg = Config::load(&dir).unwrap();
    assert_eq!(
        cfg.reasoning,
        only_model().default_reasoning,
        "category overrides must not change global reasoning"
    );
    assert_eq!(cfg.category_overrides["deep"].reasoning.as_deref(), Some("max"));
    assert_eq!(cfg.category_overrides["deep"].prompt_append.as_deref(), Some("GO"));
    assert_eq!(cfg.agent_overrides["explore"].reasoning.as_deref(), Some("medium"));
    assert_eq!(cfg.plugin_default_enabled("plugin-computer-use"), Some(true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_invalid_model_profile_adds_note_and_stays_locked() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture(&["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"]);
    let dir = temp_dir("cfg-model");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("OMO_HOME", &home);
    std::env::set_var("OMO_CODE_HOME", dir.join("code"));
    std::fs::write(home.join("omo.jsonc"), r#"{"model_profile":"openai/gpt-6.3-astra"}"#).unwrap();
    let cfg = Config::load(&dir).unwrap();
    assert_eq!(cfg.model.id, only_model().id);
    assert!(cfg.notes.iter().any(|n| n.contains("locked to")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_malformed_jsonc_records_warning_note_without_failing() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvRestore::capture(&["OMO_HOME", "OMO_CODE_HOME", "OMO_PLUGINS_DIR"]);
    let dir = temp_dir("cfg-badjson");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("OMO_HOME", &home);
    std::env::set_var("OMO_CODE_HOME", dir.join("code"));
    std::fs::write(home.join("omo.jsonc"), "{broken").unwrap();
    let cfg = Config::load(&dir).unwrap();
    assert!(!cfg.telemetry_enabled);
    assert!(cfg.notes.iter().any(|n| n.contains("config warning:")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn provider_aliases_opencode_go() {
    for alias in ["go", "opencode", "opencode-go", "opencodego", "OpenCode Go", "OPENCODE_GO"] {
        let p = find_provider(alias).expect(alias);
        assert_eq!(p.id, "opencode-go");
        assert_eq!(p.env, "OPENCODE_API_KEY");
    }
}

#[test]
fn provider_aliases_opencode_zen() {
    for alias in ["zen", "opencode-zen", "opencodezen", "OpenCode Zen", "OPENCODE_ZEN"] {
        let p = find_provider(alias).expect(alias);
        assert_eq!(p.id, "opencode-zen");
        assert_eq!(p.env, "OPENCODE_API_KEY");
    }
}

#[test]
fn provider_aliases_openrouter() {
    for alias in ["or", "router", "open-router", "openrouter", "Open Router", "OPEN_ROUTER"] {
        let p = find_provider(alias).expect(alias);
        assert_eq!(p.id, "openrouter");
        assert_eq!(p.env, "OPENROUTER_API_KEY");
    }
}

#[test]
fn provider_unknown_returns_none_and_catalog_has_3() {
    assert_eq!(PROVIDERS.len(), 3);
    for bad in ["", "anthropic", "openai", "deepseek", "vertex"] {
        assert!(find_provider(bad).is_none(), "{bad}");
    }
}

#[test]
fn depth_none_and_blank_are_unlimited() {
    assert_eq!(parse_subagent_depth(None), SubagentDepthLimit::Unlimited);
    assert_eq!(parse_subagent_depth(Some("")), SubagentDepthLimit::Unlimited);
    assert_eq!(parse_subagent_depth(Some("   \t ")), SubagentDepthLimit::Unlimited);
}

#[test]
fn depth_named_unlimited_variants() {
    for raw in ["unlimited", "UNLIMITED", "infinity", "Infinity", "inf", "INF", "none", "NONE"] {
        assert_eq!(parse_subagent_depth(Some(raw)), SubagentDepthLimit::Unlimited, "{raw}");
    }
}

#[test]
fn depth_zero_negative_invalid_overflow_are_unlimited() {
    for raw in ["0", "-1", "-99", "abc", "1.5", "99999999999999999999999999"] {
        assert_eq!(parse_subagent_depth(Some(raw)), SubagentDepthLimit::Unlimited, "{raw}");
    }
}

#[test]
fn depth_positive_integers_return_max() {
    for (raw, want) in [("1", 1), ("2", 2), (" 5 ", 5), ("99", 99)] {
        assert_eq!(parse_subagent_depth(Some(raw)), SubagentDepthLimit::Max(want), "{raw}");
    }
}

#[test]
fn util_truncate_chars_ascii_and_multibyte_unicode() {
    assert_eq!(truncate_chars("hello", 5), "hello");
    assert_eq!(truncate_chars("hello world", 5), "hello…");
    let emoji = "🦀🚀✨🔥🎉";
    assert_eq!(truncate_chars(emoji, 3), "🦀🚀✨…");
    assert_eq!(truncate_chars(emoji, 5), emoji);
}

#[test]
fn util_truncate_bytes_respects_utf8_boundaries() {
    let s = "ab🦀cd"; // 1 + 1 + 4 + 1 + 1 = 8 bytes
    assert_eq!(truncate_bytes(s, 8), s);
    let cut = truncate_bytes(s, 4); // falls inside 4-byte emoji (bytes 2..6), backs up to 2
    assert!(cut.starts_with("ab\n… [truncated 6 bytes]"), "{cut}");
    let cut_zero = truncate_bytes("🦀", 2);
    assert!(cut_zero.starts_with("\n… [truncated 4 bytes]"), "{cut_zero}");
}

#[test]
fn util_slugify_edge_cases_and_48_char_cap() {
    assert_eq!(slugify("Hello, World! 123"), "hello-world-123");
    assert_eq!(slugify("---"), "untitled");
    assert_eq!(slugify("🦀🦀"), "untitled");
    let long = "a".repeat(80);
    assert_eq!(slugify(&long).len(), 48);
}

#[test]
fn util_edit_distance_properties_and_unicode() {
    assert_eq!(edit_distance("", ""), 0);
    assert_eq!(edit_distance("abc", ""), 3);
    assert_eq!(edit_distance("", "abc"), 3);
    assert_eq!(edit_distance("goal", "gaol"), 2);
    assert_eq!(edit_distance("kitten", "sitting"), 3);
    assert_eq!(edit_distance("sitting", "kitten"), 3);
    assert_eq!(edit_distance("αβγ", "αδγ"), 1);
}

#[test]
fn util_unique_id_unique_across_threads() {
    let handles: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                (0..250).map(|_| unique_id("t")).collect::<Vec<_>>()
            })
        })
        .collect();
    let mut seen = HashSet::new();
    for h in handles {
        for id in h.join().unwrap() {
            assert!(id.starts_with("t_"));
            assert!(seen.insert(id));
        }
    }
    assert_eq!(seen.len(), 1000);
}

#[test]
fn util_format_unix_epoch_leap_and_modern_dates() {
    assert_eq!(format_unix(0), "1970-01-01 00:00:00Z");
    assert_eq!(format_unix(1_709_164_800), "2024-02-29 00:00:00Z"); // 2024 leap day
    assert_eq!(format_unix(1_797_000_000), "2026-12-11 14:40:00Z");
}
