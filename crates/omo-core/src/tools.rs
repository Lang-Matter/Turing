use crate::plugins::PluginRegistry;
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

fn simple(name: &'static str, description: &'static str, props: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name,
        description,
        parameters: json!({
            "type": "object",
            "properties": props,
            "required": required,
        }),
    }
}

pub fn tool_specs() -> Vec<ToolSpec> {
    vec![
        simple("read", "Read a file with line numbers. Use offset/limit for large files.", json!({
            "path": {"type": "string", "description": "File path (relative to workspace or absolute)"},
            "offset": {"type": "integer", "description": "1-based first line"},
            "limit": {"type": "integer", "description": "Maximum lines to return"}
        }), &["path"]),
        simple("write", "Write (or overwrite) a file, creating parent directories.", json!({
            "path": {"type": "string"},
            "content": {"type": "string"}
        }), &["path", "content"]),
        simple("edit", "Replace an exact string in a file. old_string must match exactly once unless replace_all is true.", json!({
            "path": {"type": "string"},
            "old_string": {"type": "string"},
            "new_string": {"type": "string"},
            "replace_all": {"type": "boolean"}
        }), &["path", "old_string", "new_string"]),
        simple("bash", "Run a shell command in the workspace and return stdout/stderr.", json!({
            "command": {"type": "string"},
            "timeout_secs": {"type": "integer", "description": "Kill after this many seconds (default 120)"},
            "cwd": {"type": "string", "description": "Optional working directory"}
        }), &["command"]),
        simple("grep", "Search file contents with a regular expression.", json!({
            "pattern": {"type": "string"},
            "path": {"type": "string", "description": "File or directory (default workspace)"},
            "include": {"type": "string", "description": "Optional file extension filter, e.g. rs"},
            "max_results": {"type": "integer"}
        }), &["pattern"]),
        simple("glob", "Find files by glob pattern such as src/**/*.rs.", json!({
            "pattern": {"type": "string"},
            "path": {"type": "string", "description": "Directory to search (default workspace)"}
        }), &["pattern"]),
        simple("ls", "List a directory.", json!({
            "path": {"type": "string"}
        }), &[]),
        simple("todo_write", "Replace the session todo list.", json!({
            "todos": {"type": "array", "items": {"type": "object", "properties": {
                "content": {"type": "string"},
                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]},
                "active_form": {"type": "string"}
            }, "required": ["content", "status"]}}
        }), &["todos"]),
        simple("task", "Delegate a self-contained task to a category worker or named subagent. Available to nested subagents; nesting depth is capped by OMO_SUBAGENT_DEPTH.", json!({
            "prompt": {"type": "string"},
            "agent": {"type": "string", "description": "Named agent or category, e.g. explore | oracle | deep | quick"},
            "description": {"type": "string", "description": "Short 3-5 word label for the child session"},
            "category": {"type": "string", "description": "architect | deep | quick | unspecified-low | unspecified-high | visual-engineering"},
            "subagent_type": {"type": "string", "description": "explore | plan-consultant | omo-native-code-reviewer | ..."},
            "model": {"type": "string", "description": "Optional model override (validated against the locked model)"},
            "sessionID": {"type": "string", "description": "Follow up on an existing child session by id"},
            "load_skills": {"type": "array", "items": {"type": "string"}},
            "run_in_background": {"type": "boolean"}
        }), &["prompt"]),
        simple("call_omo_agent", "Compatibility path to spawn the read-only explore agent. Available to nested subagents.", json!({
            "prompt": {"type": "string"},
            "agent": {"type": "string"},
            "description": {"type": "string"},
            "model": {"type": "string"},
            "sessionID": {"type": "string"},
            "subagent_type": {"type": "string"},
            "run_in_background": {"type": "boolean"}
        }), &["prompt"]),
        simple("background_output", "Read the result of a background task.", json!({
            "task_id": {"type": "string"}
        }), &["task_id"]),
        simple("background_cancel", "Cancel a running background task.", json!({
            "task_id": {"type": "string"}
        }), &["task_id"]),
        simple("skill", "Load a skill's SKILL.md instructions by name.", json!({
            "name": {"type": "string"}
        }), &["name"]),
        simple("skill_mcp", "Call an MCP operation exposed by a loaded skill.", json!({
            "skill": {"type": "string"},
            "operation": {"type": "string"},
            "arguments": {"type": "object"}
        }), &["skill", "operation"]),
        simple("create_goal", "Create or replace the persistent thread goal.", json!({
            "objective": {"type": "string"}
        }), &["objective"]),
        simple("update_goal", "Update the goal status: complete, pause, resume or switch objective.", json!({
            "status": {"type": "string", "enum": ["complete", "pause", "resume", "active"]},
            "note": {"type": "string"},
            "objective": {"type": "string"}
        }), &["status"]),
        simple("get_goal", "Read the current goal, status and audit notes.", json!({}), &[]),
        simple("moore_status", "Inspect the session Moore automaton state, outputs and recent transitions.", json!({}), &[]),
        simple("moore_drive", "Reverse-drive the Moore automaton: freeze, resume, snapshot, rewind, replay.", json!({
            "verb": {"type": "string"},
            "arg": {"type": "string"}
        }), &["verb"]),
        simple("memory_add", "Save a durable memory note.", json!({
            "text": {"type": "string"},
            "tags": {"type": "array", "items": {"type": "string"}}
        }), &["text"]),
        simple("memory_search", "Search durable memory notes.", json!({
            "query": {"type": "string"}
        }), &["query"]),
        simple("memory_list", "List durable memory notes.", json!({}), &[]),
        simple("task_create", "Create a durable task.", json!({
            "subject": {"type": "string"},
            "description": {"type": "string"},
            "blocked_by": {"type": "array", "items": {"type": "string"}}
        }), &["subject"]),
        simple("task_get", "Get a durable task by id.", json!({
            "id": {"type": "string"}
        }), &["id"]),
        simple("task_list", "List durable tasks.", json!({}), &[]),
        simple("task_update", "Update a durable task.", json!({
            "id": {"type": "string"},
            "status": {"type": "string"},
            "description": {"type": "string"}
        }), &["id"]),
        simple("session_list", "List persisted sessions.", json!({
            "cwd": {"type": "string"},
            "limit": {"type": "integer"}
        }), &[]),
        simple("session_read", "Read messages from a persisted session.", json!({
            "session_id": {"type": "string"},
            "limit": {"type": "integer"}
        }), &["session_id"]),
        simple("session_search", "Full-text search across persisted sessions.", json!({
            "query": {"type": "string"},
            "limit": {"type": "integer"}
        }), &["query"]),
        simple("session_info", "Get metadata and statistics for a session.", json!({
            "session_id": {"type": "string"}
        }), &[]),
        simple("lsp_status", "List configured and active language servers.", json!({}), &[]),
        simple("lsp_diagnostics", "Get errors and warnings for a file from its language server.", json!({
            "path": {"type": "string"}
        }), &["path"]),
        simple("lsp_rename", "Rename a symbol across the workspace.", json!({
            "path": {"type": "string"},
            "line": {"type": "integer"},
            "character": {"type": "integer"},
            "new_name": {"type": "string"}
        }), &["path", "line", "character", "new_name"]),
        simple("lsp_find_references", "Find all references to a symbol.", json!({
            "path": {"type": "string"},
            "line": {"type": "integer"},
            "character": {"type": "integer"}
        }), &["path", "line", "character"]),
        simple("lsp_symbols", "List symbols in a file.", json!({
            "path": {"type": "string"}
        }), &["path"]),
        simple("ast_grep_search", "Structural AST search using ast-grep syntax.", json!({
            "pattern": {"type": "string"},
            "path": {"type": "string"}
        }), &["pattern"]),
        simple("ast_grep_replace", "Structural AST rewrite using ast-grep syntax.", json!({
            "pattern": {"type": "string"},
            "rewrite": {"type": "string"},
            "path": {"type": "string"}
        }), &["pattern", "rewrite"]),
        simple("web_fetch", "Fetch a URL and return readable text.", json!({
            "url": {"type": "string"}
        }), &["url"]),
        simple("web_search", "Search the web provider for sources.", json!({
            "query": {"type": "string"}
        }), &["query"]),
        simple("computer", "Drive native desktop applications (screenshots, windows, input).", json!({
            "action": {"type": "string"},
            "x": {"type": "integer"},
            "y": {"type": "integer"},
            "text": {"type": "string"}
        }), &["action"]),
        simple("team_create", "Create a team with a lead and up to eight members.", json!({
            "goal": {"type": "string"},
            "members": {"type": "array", "items": {"type": "string"}}
        }), &["goal"]),
        simple("team_send", "Send a mailbox message to a team member.", json!({
            "member": {"type": "string"},
            "message": {"type": "string"}
        }), &["member", "message"]),
        simple("team_status", "Show team roster, tasks and mailbox state.", json!({}), &[]),
        simple("monitor_start", "Start a watch over a background command or log pattern.", json!({
            "description": {"type": "string"},
            "command": {"type": "string"},
            "filter": {"type": "string"}
        }), &["description", "command"]),
        simple("monitor_status", "Show active monitors.", json!({}), &[]),
        simple("monitor_stop", "Stop a monitor.", json!({
            "id": {"type": "string"}
        }), &["id"]),
        simple("comment_check", "Check a file for unnecessary comments and docstrings.", json!({
            "path": {"type": "string"}
        }), &["path"]),
        simple("openclaw_send", "Send a message through an OpenClaw bridge.", json!({
            "channel": {"type": "string"},
            "message": {"type": "string"}
        }), &["channel", "message"]),
    ]
}

pub fn enabled_tool_specs(registry: &PluginRegistry) -> Vec<ToolSpec> {
    tool_specs()
        .into_iter()
        .filter(|t| registry.is_tool_enabled(t.name))
        .collect()
}

pub fn tool_definitions_json(registry: &PluginRegistry) -> Vec<Value> {
    enabled_tool_specs(registry)
        .into_iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::path::Path;

    #[test]
    fn every_plugin_tool_has_a_spec() {
        let specs = tool_specs();
        let names: Vec<&str> = specs.iter().map(|t| t.name).collect();
        for tool in crate::plugins::builtin_plugins().iter().flat_map(|p| p.tools.iter()) {
            assert!(names.contains(&tool.as_str()), "missing tool spec for {tool}");
        }
    }

    #[test]
    fn registry_gates_tool_specs() {
        let cfg = Config::load(Path::new(".")).unwrap();
        let mut reg = PluginRegistry::from_config(&cfg);
        assert!(enabled_tool_specs(&reg).iter().any(|t| t.name == "read"));
        assert!(enabled_tool_specs(&reg).iter().all(|t| t.name != "computer"));
        reg.set_enabled("plugin-computer-use", true).unwrap();
        assert!(enabled_tool_specs(&reg).iter().any(|t| t.name == "computer"));
        reg.set_enabled("plugin-web", false).unwrap();
        assert!(enabled_tool_specs(&reg).iter().all(|t| t.name != "web_fetch"));
    }

    #[test]
    fn task_schema_accepts_opencode_aliases() {
        let specs = tool_specs();
        let task = specs.iter().find(|t| t.name == "task").unwrap();
        let props = task.parameters["properties"].as_object().unwrap();
        for key in [
            "agent",
            "description",
            "prompt",
            "model",
            "sessionID",
            "category",
            "subagent_type",
            "load_skills",
            "run_in_background",
        ] {
            assert!(props.contains_key(key), "task schema missing {key}");
        }
        let required: Vec<&str> = task.parameters["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(required, vec!["prompt"]);
    }
}
