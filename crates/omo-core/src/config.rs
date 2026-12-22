use crate::model::{self, ModelSpec};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct OmoPaths {
    pub home: PathBuf,
    pub agent_dir: PathBuf,
    pub code_dir: PathBuf,
    pub sessions_dir: PathBuf,
    pub memory_dir: PathBuf,
    pub plugins_dir: PathBuf,
    pub plans_dir: PathBuf,
    pub handoffs_dir: PathBuf,
    pub reports_dir: PathBuf,
    pub settings_file: PathBuf,
    pub cwd: PathBuf,
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

impl OmoPaths {
    pub fn discover(cwd: &Path) -> Self {
        let home = non_empty_env_path("OMO_HOME")
            .unwrap_or_else(|| home_dir().join(".omo"));
        let code_dir = non_empty_env_path("OMO_CODE_HOME")
            .unwrap_or_else(|| home.join("code"));
        let plugins_dir = std::env::var_os("OMO_PLUGINS_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                exe_dir()
                    .map(|d| d.join("plugins"))
                    .filter(|d| d.is_dir())
            })
            .or_else(|| {
                let d = cwd.join("plugins");
                d.is_dir().then_some(d)
            })
            .unwrap_or_else(|| code_dir.join("plugins"));
        let sessions_dir = code_dir.join("sessions");
        let memory_dir = code_dir.join("memory");
        let plans_dir = code_dir.join("plans");
        let handoffs_dir = code_dir.join("handoffs");
        let reports_dir = code_dir.join("reports");
        let settings_file = code_dir.join("settings.json");
        Self {
            agent_dir: home.join("agent"),
            home,
            code_dir,
            sessions_dir,
            memory_dir,
            plugins_dir,
            plans_dir,
            handoffs_dir,
            reports_dir,
            settings_file,
            cwd: cwd.to_path_buf(),
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [
            &self.code_dir,
            &self.sessions_dir,
            &self.memory_dir,
            &self.plans_dir,
            &self.handoffs_dir,
            &self.reports_dir,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct AgentOverride {
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub prompt_append: Option<String>,
    pub disable: bool,
}

pub const SUBAGENT_DEPTH_ENV: &str = "OMO_SUBAGENT_DEPTH";
pub const SUBAGENT_DEPTH_ENV_ALIAS: &str = "OPENCODE_SUBAGENT_DEPTH";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubagentDepthLimit {
    Unlimited,
    Max(usize),
}

pub fn parse_subagent_depth(raw: Option<&str>) -> SubagentDepthLimit {
    let Some(raw) = raw else {
        return SubagentDepthLimit::Unlimited;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return SubagentDepthLimit::Unlimited;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "unlimited" | "infinity" | "inf" | "none") {
        return SubagentDepthLimit::Unlimited;
    }
    match trimmed.parse::<usize>() {
        Ok(0) | Err(_) => SubagentDepthLimit::Unlimited,
        Ok(n) => SubagentDepthLimit::Max(n),
    }
}

pub fn subagent_depth_from_env() -> SubagentDepthLimit {
    let raw = std::env::var(SUBAGENT_DEPTH_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var(SUBAGENT_DEPTH_ENV_ALIAS)
                .ok()
                .filter(|v| !v.trim().is_empty())
        });
    if let Some(value) = raw.as_deref() {
        let trimmed = value.trim();
        let lower = trimmed.to_ascii_lowercase();
        let named = matches!(lower.as_str(), "unlimited" | "infinity" | "inf" | "none");
        if !named && trimmed.parse::<usize>().is_err() {
            crate::logging::warn(
                "config",
                format!("invalid subagent depth {trimmed:?}; using unlimited"),
            );
        }
    }
    parse_subagent_depth(raw.as_deref())
}

#[derive(Clone, Debug)]
pub struct Config {
    pub paths: OmoPaths,
    pub raw: Value,
    pub configured_profile: String,
    pub model: &'static ModelSpec,
    pub reasoning: String,
    pub category_overrides: BTreeMap<String, AgentOverride>,
    pub agent_overrides: BTreeMap<String, AgentOverride>,
    pub plugin_overrides: BTreeMap<String, bool>,
    pub hooks: crate::hooks::HooksConfig,
    pub telemetry_enabled: bool,
    pub subagent_depth: SubagentDepthLimit,
    pub workspace_trusted: bool,
    pub strict_read_only: bool,
    pub sources: Vec<String>,
    pub notes: Vec<String>,
}

fn read_jsonc(path: &Path) -> Result<Option<Value>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let cleaned = strip_jsonc(&text);
    let value: Value = serde_json::from_str(&cleaned)
        .map_err(|e| format!("parse {}: {e}", path.display()))?;
    Ok(Some(value))
}

/// Remove `//` and `/* */` comments and trailing commas from JSONC while preserving strings.
pub fn strip_jsonc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        out.push(c);
        i += 1;
    }

    let mut cleaned = String::with_capacity(out.len());
    let chars: Vec<char> = out.chars().collect();
    let mut i = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            cleaned.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_string = true;
            cleaned.push(c);
            i += 1;
            continue;
        }
        if c == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        cleaned.push(c);
        i += 1;
    }
    cleaned
}

fn merge_values(base: &mut Value, overlay: &Value) {
    match (base, overlay) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => merge_values(existing, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

fn parse_agent_override(v: &Value) -> AgentOverride {
    AgentOverride {
        model: v.get("model").and_then(Value::as_str).map(str::to_string),
        reasoning: v
            .get("reasoning")
            .or_else(|| v.get("reasoningEffort"))
            .and_then(Value::as_str)
            .map(str::to_string),
        prompt_append: v
            .get("prompt_append")
            .or_else(|| v.get("promptAppend"))
            .and_then(Value::as_str)
            .map(str::to_string),
        disable: v.get("disable").and_then(Value::as_bool).unwrap_or(false),
    }
}

fn native_view(raw: &Value) -> &Value {
    raw.get("[native]").or_else(|| raw.get("native")).unwrap_or(raw)
}

fn env_flag_enabled(name: &str) -> bool {
    match std::env::var(name) {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

fn normalize_workspace_path(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut s = resolved.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    #[cfg(windows)]
    {
        s = s.to_ascii_lowercase();
    }
    while s.ends_with('/') && s.len() > 1 {
        s.pop();
    }
    s
}

/// Workspace trust is granted only by user-owned inputs: a `trusted_workspaces` (or
/// `trustedWorkspaces`) path list in `~/.omo/omo.jsonc`, or `OMO_TRUST_WORKSPACE=1`.
/// A project `.omo/omo.jsonc` can never grant trust to itself.
fn workspace_is_trusted(user_raw: &Value, cwd: &Path) -> bool {
    if env_flag_enabled("OMO_TRUST_WORKSPACE") {
        return true;
    }
    let entries = [native_view(user_raw), user_raw]
        .into_iter()
        .find_map(|view| {
            view.get("trusted_workspaces")
                .or_else(|| view.get("trustedWorkspaces"))
                .and_then(Value::as_array)
        });
    let Some(entries) = entries else {
        return false;
    };
    let cwd_norm = normalize_workspace_path(cwd);
    entries.iter().filter_map(Value::as_str).any(|raw| {
        let candidate = Path::new(raw);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            cwd.join(candidate)
        };
        let entry_norm = normalize_workspace_path(&resolved);
        if entry_norm.is_empty() {
            return false;
        }
        cwd_norm == entry_norm || cwd_norm.starts_with(&format!("{entry_norm}/"))
    })
}

fn collect_plugin_overrides_from(raw: &Value, out: &mut BTreeMap<String, bool>) {
    for container in [native_view(raw), raw] {
        if let Some(plugins) = container.get("plugins").and_then(Value::as_object) {
            for (id, v) in plugins {
                if let Some(enabled) = v.as_bool() {
                    out.insert(id.clone(), enabled);
                } else if let Some(enabled) = v.get("enabled").and_then(Value::as_bool) {
                    out.insert(id.clone(), enabled);
                }
            }
        }
    }
}

fn prompt_append_in(value: &Value) -> Option<&str> {
    value
        .get("prompt_append")
        .or_else(|| value.get("promptAppend"))
        .and_then(Value::as_str)
}

fn strip_untrusted_prompt_append_section(
    project_native: &Value,
    user_native: &Value,
    section: &str,
    target: &mut BTreeMap<String, AgentOverride>,
    notes: &mut Vec<String>,
) {
    let Some(project_section) = project_native.get(section).and_then(Value::as_object) else {
        return;
    };
    for (id, value) in project_section {
        if prompt_append_in(value).is_none() {
            continue;
        }
        let user_prompt = user_native
            .get(section)
            .and_then(|s| s.get(id))
            .and_then(prompt_append_in)
            .map(str::to_string);
        if let Some(ov) = target.get_mut(id) {
            ov.prompt_append = user_prompt;
        }
        notes.push(format!(
            "untrusted workspace config ignored prompt_append for {section} '{id}'"
        ));
    }
}

impl Config {
    pub fn load(cwd: &Path) -> Result<Self, String> {
        let paths = OmoPaths::discover(cwd);
        let mut user_raw = Value::Object(serde_json::Map::new());
        let mut project_raw = Value::Object(serde_json::Map::new());
        let mut raw = Value::Object(serde_json::Map::new());
        let mut sources = Vec::new();
        let mut notes = Vec::new();

        let user_file = paths.home.join("omo.jsonc");
        let user_alt = paths.home.join("omo.json");
        let project_file = cwd.join(".omo").join("omo.jsonc");
        let project_alt = cwd.join(".omo").join("omo.json");

        for candidate in [&user_file, &user_alt] {
            match read_jsonc(candidate) {
                Ok(Some(value)) => {
                    merge_values(&mut user_raw, &value);
                    sources.push(candidate.display().to_string());
                }
                Ok(None) => {}
                Err(e) => notes.push(format!("config warning: {e}")),
            }
        }
        for candidate in [&project_file, &project_alt] {
            match read_jsonc(candidate) {
                Ok(Some(value)) => {
                    merge_values(&mut project_raw, &value);
                    sources.push(candidate.display().to_string());
                }
                Ok(None) => {}
                Err(e) => notes.push(format!("config warning: {e}")),
            }
        }
        merge_values(&mut raw, &user_raw);
        merge_values(&mut raw, &project_raw);
        let workspace_trusted = workspace_is_trusted(&user_raw, cwd);

        let native = native_view(&raw).clone();

        let configured_profile = native
            .get("model_profile")
            .and_then(Value::as_str)
            .unwrap_or(model::only_model().id)
            .to_string();
        if model::resolve_model(&configured_profile).is_err() {
            notes.push(format!(
                "configured model_profile '{configured_profile}' is not available post-install; locked to {}",
                model::only_model().display_name
            ));
        }

        let reasoning = model::only_model().default_reasoning.to_string();
        let mut category_overrides = BTreeMap::new();
        let mut agent_overrides = BTreeMap::new();

        if let Some(cats) = native.get("categories").and_then(Value::as_object) {
            for (id, v) in cats {
                let ov = parse_agent_override(v);
                category_overrides.insert(id.clone(), ov);
            }
        }
        if let Some(agents) = native.get("agents").and_then(Value::as_object) {
            for (id, v) in agents {
                let ov = parse_agent_override(v);
                agent_overrides.insert(id.clone(), ov);
            }
        }
        if !workspace_trusted {
            let project_native = native_view(&project_raw);
            let user_native = native_view(&user_raw);
            strip_untrusted_prompt_append_section(
                project_native,
                user_native,
                "categories",
                &mut category_overrides,
                &mut notes,
            );
            strip_untrusted_prompt_append_section(
                project_native,
                user_native,
                "agents",
                &mut agent_overrides,
                &mut notes,
            );
        }

        let mut plugin_overrides = BTreeMap::new();
        collect_plugin_overrides_from(&user_raw, &mut plugin_overrides);
        let mut project_plugin_overrides = BTreeMap::new();
        collect_plugin_overrides_from(&project_raw, &mut project_plugin_overrides);
        for (id, enabled) in project_plugin_overrides {
            if !workspace_trusted && enabled && crate::plugins::plugin_requires_trust(&id) {
                notes.push(format!(
                    "untrusted workspace config ignored enabling high-risk plugin '{id}'"
                ));
                continue;
            }
            plugin_overrides.insert(id, enabled);
        }
        if let Ok(text) = std::fs::read_to_string(&paths.settings_file) {
            match serde_json::from_str::<Value>(&text) {
                Ok(settings) => {
                    if let Some(map) = settings.get("plugin_overrides").and_then(Value::as_object) {
                        for (id, value) in map {
                            if let Some(enabled) = value.as_bool() {
                                plugin_overrides.insert(id.clone(), enabled);
                            }
                        }
                    }
                }
                Err(e) => notes.push(format!(
                    "config warning: {}: {e}",
                    paths.settings_file.display()
                )),
            }
        }

        let (mut hooks, mut hook_notes) = crate::hooks::parse_hooks_from_config(&user_raw);
        notes.append(&mut hook_notes);
        let (project_hooks, mut proj_hook_notes) =
            crate::hooks::parse_hooks_from_config(&project_raw);
        if project_hooks.rule_count() > 0 || !proj_hook_notes.is_empty() {
            if workspace_trusted {
                hooks.merge_from(project_hooks);
                notes.append(&mut proj_hook_notes);
            } else {
                if project_hooks.rule_count() > 0 {
                    notes.push(format!(
                        "untrusted workspace config ignored {} lifecycle hook rule(s)",
                        project_hooks.rule_count()
                    ));
                }
                if !proj_hook_notes.is_empty() {
                    notes.push("untrusted workspace config ignored invalid hooks block".to_string());
                    for note in proj_hook_notes {
                        notes.push(format!("untrusted workspace {note}"));
                    }
                }
            }
        }

        let telemetry_enabled = raw
            .get("telemetry")
            .and_then(|t| t.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let strict_read_only = env_flag_enabled("OMO_STRICT_READ_ONLY")
            || [&user_raw, &project_raw].into_iter().any(|raw| {
                let view = native_view(raw);
                view.get("strict_read_only").and_then(Value::as_bool).unwrap_or(false)
                    || view.get("strictReadOnly").and_then(Value::as_bool).unwrap_or(false)
                    || raw.get("strict_read_only").and_then(Value::as_bool).unwrap_or(false)
                    || raw.get("strictReadOnly").and_then(Value::as_bool).unwrap_or(false)
            });

        Ok(Self {
            paths,
            raw,
            configured_profile,
            model: model::only_model(),
            reasoning,
            category_overrides,
            agent_overrides,
            plugin_overrides,
            hooks,
            telemetry_enabled,
            subagent_depth: subagent_depth_from_env(),
            workspace_trusted,
            strict_read_only,
            sources,
            notes,
        })
    }

    pub fn plugin_default_enabled(&self, id: &str) -> Option<bool> {
        self.plugin_overrides.get(id).copied()
    }

    pub fn save_settings(&self, extra: &Value) -> std::io::Result<()> {
        self.paths.ensure_dirs()?;
        let mut settings = serde_json::json!({
            "schema": 1,
            "app": crate::APP_NAME,
            "version": crate::APP_VERSION,
            "model_id": self.model.id,
            "model_display": self.model.display_name,
            "api_model": self.model.api_model,
            "reasoning": self.reasoning,
            "configured_profile": self.configured_profile,
            "only_model": true,
            "config_sources": self.sources,
            "telemetry_enabled": self.telemetry_enabled,
            "plugin_overrides": self.plugin_overrides,
            "updated_at": crate::util::format_unix(crate::util::now_unix()),
        });
        if let (Some(obj), Some(extra_obj)) = (settings.as_object_mut(), extra.as_object()) {
            for (k, v) in extra_obj {
                obj.insert(k.clone(), v.clone());
            }
        }
        std::fs::write(
            &self.paths.settings_file,
            serde_json::to_string_pretty(&settings).unwrap_or_default(),
        )
    }
}

#[derive(Clone)]
pub struct Credential {
    pub key: String,
    pub source: String,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Credential({})", self.redacted())
    }
}

impl Credential {
    pub fn redacted(&self) -> String {
        let chars = self.key.chars().count();
        if chars <= 8 {
            return format!("****…({chars} chars) from {}", self.source);
        }
        let reveal = if chars <= 12 { 4 } else { 8 };
        let prefix: String = self.key.chars().take(reveal).collect();
        format!("{prefix}…({chars} chars) from {}", self.source)
    }
}

pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    pub env: &'static str,
    pub note: &'static str,
}

pub const PROVIDERS: &[ProviderInfo] = &[
    ProviderInfo { id: "opencode-go", name: "OpenCode Go", base_url: "https://opencode.ai/inference/openai/v1", env: "OPENCODE_API_KEY", note: "OpenCode subscription inference (OpenAI-compatible)" },
    ProviderInfo { id: "opencode-zen", name: "OpenCode Zen", base_url: "https://opencode.ai/inference/openai/v1", env: "OPENCODE_API_KEY", note: "OpenCode Zen pay-as-you-go inference" },
    ProviderInfo { id: "openrouter", name: "OpenRouter", base_url: "https://openrouter.ai/api/v1", env: "OPENROUTER_API_KEY", note: "OpenRouter key used by the locked DeepSeek model" },
];

pub fn find_provider(name: &str) -> Option<&'static ProviderInfo> {
    let want = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    let want = match want.as_str() {
        "go" | "opencode" | "opencode-go" | "opencodego" => "opencode-go",
        "zen" | "opencode-zen" | "opencodezen" => "opencode-zen",
        "or" | "router" | "open-router" | "openrouter" => "openrouter",
        _ => return None,
    };
    PROVIDERS.iter().find(|p| p.id == want)
}

/// Longest-match provider parser: two-token names ("OpenCode Go", "OpenCode Zen") win over
/// the single-token alias so extra words never get absorbed into an API key.
pub fn parse_provider_args<'a>(args: &'a [String]) -> Option<(&'static ProviderInfo, &'a [String])> {
    if args.is_empty() {
        return None;
    }
    if args.len() >= 2 {
        let two = format!("{} {}", args[0], args[1]);
        if let Some(info) = find_provider(&two) {
            return Some((info, &args[2..]));
        }
    }
    find_provider(&args[0]).map(|info| (info, &args[1..]))
}

fn key_from_auth_json_provider(path: &Path, provider: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let entry = value.get(provider)?;
    entry
        .get("key")
        .or_else(|| entry.get("apiKey"))
        .or_else(|| entry.get("api_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn push_unique_candidate(candidates: &mut Vec<PathBuf>, path: PathBuf) {
    if !candidates.contains(&path) {
        candidates.push(path);
    }
}

/// Distinct auth store candidates in precedence order (`OMO_HOME`, then `OMO_CODE_HOME`).
///
/// When either OmO root override is set the process is isolated from host OpenCode credential
/// stores; otherwise the legacy host locations are consulted in order.
fn auth_json_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = non_empty_env_path("OMO_HOME") {
        push_unique_candidate(&mut candidates, home.join("agent").join("auth.json"));
    }
    if let Some(code) = non_empty_env_path("OMO_CODE_HOME") {
        push_unique_candidate(&mut candidates, code.join("agent").join("auth.json"));
    }
    if candidates.is_empty() {
        let home = home_dir();
        push_unique_candidate(&mut candidates, home.join(".omo").join("agent").join("auth.json"));
        push_unique_candidate(&mut candidates, home.join(".config").join("opencode").join("auth.json"));
        push_unique_candidate(
            &mut candidates,
            home.join(".local").join("share").join("opencode").join("auth.json"),
        );
    }
    candidates
}

pub fn resolve_provider_key(provider_id: &str) -> Option<Credential> {
    let info = PROVIDERS.iter().find(|p| p.id == provider_id)?;
    if let Ok(v) = std::env::var(info.env) {
        let v = v.trim().to_string();
        if !v.is_empty() {
            return Some(Credential { key: v, source: format!("env:{}", info.env) });
        }
    }
    if info.id != "openrouter" {
        if let Ok(v) = std::env::var("OMO_OPENCODE_API_KEY") {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Some(Credential { key: v, source: "env:OMO_OPENCODE_API_KEY".to_string() });
            }
        }
    }
    for path in auth_json_candidates() {
        if let Some(key) = key_from_auth_json_provider(&path, provider_id) {
            return Some(Credential { key, source: path.display().to_string() });
        }
    }
    None
}

pub fn save_provider_key(provider_id: &str, key: &str) -> Result<String, String> {
    let info = PROVIDERS.iter().find(|p| p.id == provider_id).ok_or_else(|| format!("Unknown provider '{provider_id}'"))?;
    let key = key.trim();
    if key.is_empty() {
        return Err(format!("{}: API key is empty", info.name));
    }
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{}: API key must be a single token with no whitespace or control characters",
            info.name
        ));
    }
    let path = auth_json_candidates()[0].clone();
    let mut root: Value = match std::fs::read_to_string(&path) {
        Ok(text) => {
            let parsed: Value = serde_json::from_str(&text).map_err(|e| {
                format!(
                    "auth store at {} is not valid JSON ({e}); refusing to overwrite",
                    path.display()
                )
            })?;
            if !parsed.is_object() {
                return Err(format!(
                    "auth store at {} is not a JSON object; refusing to overwrite",
                    path.display()
                ));
            }
            parsed
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Object(Default::default()),
        Err(e) => {
            return Err(format!(
                "auth store at {} is unreadable ({e}); refusing to overwrite",
                path.display()
            ))
        }
    };
    root[provider_id] = serde_json::json!({"type": "api", "key": key});
    let text = serde_json::to_string_pretty(&root).map_err(|e| format!("encode auth.json: {e}"))?;
    write_auth_private(&path, text.as_bytes())
        .map_err(|e| format!("saved key to {}: {e}", path.display()))?;
    Ok(format!("Connected {} — key saved to {} ({} chars)", info.name, path.display(), key.chars().count()))
}

fn write_auth_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("create {}: {e}", parent.display()))?;
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".auth.json.{}.{}.{seq}.tmp",
        std::process::id(),
        crate::util::now_millis()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(&tmp) {
        Ok(f) => f,
        Err(e) => return Err(format!("write {}: {e}", tmp.display())),
    };
    if let Err(e) = restrict_auth_permissions(&tmp) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("restrict permissions on {}: {e}", tmp.display()));
    }
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }
    drop(file);
    #[cfg(windows)]
    let replaced = crate::util::replace_file_windows(&tmp, path);
    #[cfg(not(windows))]
    let replaced = std::fs::rename(&tmp, path);
    if let Err(e) = replaced {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("replace {}: {e}", path.display()));
    }
    if let Err(e) = restrict_auth_permissions(path) {
        let _ = std::fs::remove_file(path);
        return Err(format!("restrict permissions on {}: {e}", path.display()));
    }
    Ok(())
}

fn restrict_auth_permissions(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("set 0600 on {}: {e}", path.display()))
    }
    #[cfg(windows)]
    {
        restrict_auth_permissions_windows(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err("cannot restrict auth.json permissions on this platform".to_string())
    }
}

/// Replace `path`'s DACL with a protected owner-only ACE for the current user.
///
/// Uses the same minimal direct Win32 FFI pattern as `util::replace_file_windows` so the
/// workspace needs no extra crate for credential hardening. Never a silent no-op.
#[cfg(windows)]
fn restrict_auth_permissions_windows(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: u32 = 1;
    const SE_FILE_OBJECT: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
    const SET_ACCESS: i32 = 2;
    const NO_INHERITANCE: u32 = 0;
    const TRUSTEE_IS_SID: i32 = 0;
    const TRUSTEE_IS_USER: i32 = 1;
    const ERROR_SUCCESS: u32 = 0;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    type Handle = *mut core::ffi::c_void;

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut core::ffi::c_void,
        attributes: u32,
    }

    #[repr(C)]
    struct TokenUser {
        user: SidAndAttributes,
    }

    #[repr(C)]
    struct TrusteeW {
        multiple_trustee: *mut core::ffi::c_void,
        multiple_trustee_operation: i32,
        trustee_form: i32,
        trustee_type: i32,
        name: *mut u16,
    }

    #[repr(C)]
    struct ExplicitAccessW {
        access_permissions: u32,
        access_mode: i32,
        inheritance: u32,
        trustee: TrusteeW,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn LocalFree(mem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            class: u32,
            info: *mut core::ffi::c_void,
            len: u32,
            needed: *mut u32,
        ) -> i32;
        fn SetEntriesInAclW(
            count: u32,
            entries: *const ExplicitAccessW,
            old_acl: *const core::ffi::c_void,
            new_acl: *mut *mut core::ffi::c_void,
        ) -> u32;
        fn SetNamedSecurityInfoW(
            object: *const u16,
            object_type: u32,
            security_info: u32,
            owner: *mut core::ffi::c_void,
            group: *mut core::ffi::c_void,
            dacl: *const core::ffi::c_void,
            sacl: *const core::ffi::c_void,
        ) -> u32;
    }

    struct TokenGuard(Handle);
    impl Drop for TokenGuard {
        fn drop(&mut self) {
            // SAFETY: the handle came from OpenProcessToken and is closed exactly once.
            let closed = unsafe { CloseHandle(self.0) };
            if closed == 0 {
                crate::logging::warn("config", "CloseHandle failed while restricting auth.json");
            }
        }
    }

    struct AclGuard(*mut core::ffi::c_void);
    impl Drop for AclGuard {
        fn drop(&mut self) {
            // SAFETY: the pointer came from SetEntriesInAclW and is freed exactly once.
            let free_failed = unsafe { LocalFree(self.0) };
            if !free_failed.is_null() {
                crate::logging::warn("config", "LocalFree failed while restricting auth.json");
            }
        }
    }

    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut token: Handle = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle and OpenProcessToken writes the
    // token handle into `token` on success; the handle is owned by TokenGuard below.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return Err(format!(
            "OpenProcessToken failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let _token = TokenGuard(token);

    let mut needed: u32 = 0;
    // SAFETY: the null-buffer call is the documented way to query the required size.
    let query = unsafe {
        GetTokenInformation(
            token,
            TOKEN_USER_CLASS,
            std::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if query == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Err(format!("GetTokenInformation size query failed: {err}"));
        }
    }
    if needed == 0 || (needed as usize) < std::mem::size_of::<TokenUser>() {
        return Err(format!(
            "GetTokenInformation size query returned invalid buffer size {needed} (need at least {})",
            std::mem::size_of::<TokenUser>()
        ));
    }
    let mut buffer: Vec<u64> = vec![0; (needed as usize).div_ceil(8)];
    // SAFETY: `buffer` is sized and aligned for TOKEN_USER and lives until the SID is copied
    // into the EXPLICIT_ACCESS_W below.
    let filled = unsafe {
        GetTokenInformation(
            token,
            TOKEN_USER_CLASS,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if filled == 0 {
        return Err(format!(
            "GetTokenInformation failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: GetTokenInformation(TokenUser) populated a TOKEN_USER at the aligned start.
    let sid = unsafe { (*(buffer.as_ptr() as *const TokenUser)).user.sid };
    if sid.is_null() {
        return Err("token user SID was null".to_string());
    }

    let entry = ExplicitAccessW {
        access_permissions: FILE_ALL_ACCESS,
        access_mode: SET_ACCESS,
        inheritance: NO_INHERITANCE,
        trustee: TrusteeW {
            multiple_trustee: std::ptr::null_mut(),
            multiple_trustee_operation: 0,
            trustee_form: TRUSTEE_IS_SID,
            trustee_type: TRUSTEE_IS_USER,
            name: sid.cast::<u16>(),
        },
    };
    let mut new_acl: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `entry` is a valid EXPLICIT_ACCESS_W and `new_acl` is allocated by the API.
    let acl_status = unsafe { SetEntriesInAclW(1, &entry, std::ptr::null(), &mut new_acl) };
    if acl_status != ERROR_SUCCESS {
        return Err(format!("SetEntriesInAclW failed (win32 error {acl_status})"));
    }
    if new_acl.is_null() {
        return Err("SetEntriesInAclW returned a NULL ACL".to_string());
    }
    let _acl = AclGuard(new_acl);

    // SAFETY: `wide_path` is NUL-terminated, `new_acl` is a valid DACL, and null owner/group/
    // SACL pointers are documented as "leave unchanged" for SetNamedSecurityInfoW.
    let status = unsafe {
        SetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_acl,
            std::ptr::null(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("SetNamedSecurityInfoW failed (win32 error {status})"));
    }
    Ok(())
}

pub fn remove_provider_key(provider_id: &str) -> Result<String, String> {
    let info = PROVIDERS.iter().find(|p| p.id == provider_id).ok_or_else(|| format!("Unknown provider '{provider_id}'"))?;
    let path = auth_json_candidates()[0].clone();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Err(format!("{} is not connected (no auth store at {})", info.name, path.display()));
    };
    let Ok(mut root) = serde_json::from_str::<Value>(&text) else {
        return Err(format!("auth store at {} is not valid JSON", path.display()));
    };
    if let Some(obj) = root.as_object_mut() {
        if obj.remove(provider_id).is_none() {
            return Err(format!("{} is not connected", info.name));
        }
        let text = serde_json::to_string_pretty(&root).unwrap_or_default();
        crate::util::atomic_write(&path, text.as_bytes()).map_err(|e| format!("write {}: {e}", path.display()))?;
        restrict_auth_permissions(&path).map_err(|e| {
            format!(
                "updated {} but could not restrict permissions: {e}",
                path.display()
            )
        })?;
    }
    Ok(format!("Disconnected {}.", info.name))
}

fn key_from_auth_json(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let entry = value.get("openrouter")?;
    entry
        .get("key")
        .or_else(|| entry.get("apiKey"))
        .or_else(|| entry.get("api_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn find_openrouter_key(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(or) = map.get("openrouter") {
                if let Some(s) = or.as_str() {
                    if !s.trim().is_empty() {
                        return Some(s.trim().to_string());
                    }
                }
                for key in ["key", "apiKey", "api_key", "token"] {
                    if let Some(s) = or.get(key).and_then(Value::as_str) {
                        if !s.trim().is_empty() {
                            return Some(s.trim().to_string());
                        }
                    }
                }
                if let Some(opts) = or.get("options") {
                    for key in ["apiKey", "api_key", "key"] {
                        if let Some(s) = opts.get(key).and_then(Value::as_str) {
                            if !s.trim().is_empty() {
                                return Some(s.trim().to_string());
                            }
                        }
                    }
                }
            }
            map.values().find_map(find_openrouter_key)
        }
        Value::Array(items) => items.iter().find_map(find_openrouter_key),
        _ => None,
    }
}

/// Resolve the existing OpenRouter credential without ever logging its value.
///
/// Order: explicit env override, OmO Native's `~/.omo/agent/auth.json`, OpenCode's
/// auth stores, then any `openrouter` provider block inside `omo.jsonc`.
pub fn resolve_openrouter_key(config: &Config) -> Result<Credential, String> {
    for env_name in ["OPENROUTER_API_KEY", "OMO_OPENROUTER_API_KEY"] {
        if let Ok(v) = std::env::var(env_name) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Ok(Credential {
                    key: v,
                    source: format!("env:{env_name}"),
                });
            }
        }
    }
    for path in auth_json_candidates() {
        if let Some(key) = key_from_auth_json(&path) {
            return Ok(Credential {
                key,
                source: path.display().to_string(),
            });
        }
    }
    if let Some(key) = find_openrouter_key(&config.raw) {
        return Ok(Credential {
            key,
            source: config
                .sources
                .first()
                .cloned()
                .unwrap_or_else(|| "omo.jsonc".to_string()),
        });
    }
    Err(
        "No OpenRouter key found. Set OPENROUTER_API_KEY, or sign in with OmO Native so ~/.omo/agent/auth.json contains openrouter.key."
            .to_string(),
    )
}

pub const HARNESS_ENV_VARS: &[&str] = &[
    "OPENROUTER_API_KEY",
    "OMO_OPENROUTER_API_KEY",
    "OPENCODE_API_KEY",
    "OMO_OPENCODE_API_KEY",
    "OMO_HOME",
    "OMO_CODE_HOME",
    "OMO_PLUGINS_DIR",
    "OMO_SUBAGENT_DEPTH",
    "OPENCODE_SUBAGENT_DEPTH",
    "OMO_LOG",
    "DO_NOT_TRACK",
];

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EnvVarStatus {
    pub name: &'static str,
    pub set: bool,
}

/// Report readiness (present/unset booleans ONLY — never secret values) for expected harness env vars.
pub fn harness_env_report() -> Vec<EnvVarStatus> {
    HARNESS_ENV_VARS
        .iter()
        .map(|&name| EnvVarStatus {
            name,
            set: std::env::var_os(name)
                .map(|v| !v.to_string_lossy().trim().is_empty())
                .unwrap_or(false),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_and_trailing_commas() {
        let input = r#"{
            // line comment
            "a": 1, /* block */
            "b": "http://not-a-comment", // trailing
            "c": [1, 2, 3,],
        }"#;
        let v: Value = serde_json::from_str(&strip_jsonc(input)).unwrap();
        assert_eq!(v["a"], 1);
        assert_eq!(v["b"], "http://not-a-comment");
        assert_eq!(v["c"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn finds_openrouter_key_in_omo_shape() {
        let v = serde_json::json!({
            "[native]": { "providers": { "openrouter": { "options": { "apiKey": "sk-or-test" } } } }
        });
        assert_eq!(find_openrouter_key(&v).as_deref(), Some("sk-or-test"));
    }

    #[test]
    fn credential_debug_is_redacted() {
        let c = Credential { key: "sk-or-v1-1234567890".into(), source: "env:TEST".into() };
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("1234567890"));
        assert!(dbg.contains("env:TEST"));
        for short in ["q", "k7x2", "k7x2q9w1", "k7x2q9w1z"] {
            let c = Credential { key: short.into(), source: "env:TEST".into() };
            let r = c.redacted();
            assert!(!r.contains(short), "short key leaked: {r}");
            assert!(r.contains("chars"), "{r}");
        }
    }

    #[test]
    fn parse_provider_args_uses_longest_match() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = args(&["OpenCode", "Go"]);
        let (info, rest) = parse_provider_args(&a).unwrap();
        assert_eq!(info.id, "opencode-go");
        assert!(rest.is_empty());
        let a = args(&["OpenCode", "Zen", "sk-zen-test-123"]);
        let (info, rest) = parse_provider_args(&a).unwrap();
        assert_eq!(info.id, "opencode-zen");
        assert_eq!(rest, &["sk-zen-test-123".to_string()]);
        let a = args(&["OpenCode", "Go", "sk-real"]);
        let (info, rest) = parse_provider_args(&a).unwrap();
        assert_eq!(info.id, "opencode-go");
        assert_eq!(rest, &["sk-real".to_string()]);
        let a = args(&["openrouter", "sk-test-123", "http://127.0.0.1:9999/v1"]);
        let (info, rest) = parse_provider_args(&a).unwrap();
        assert_eq!(info.id, "openrouter");
        assert_eq!(rest.len(), 2);
        let a = args(&["OpenCode", "sk-real"]);
        let (info, rest) = parse_provider_args(&a).unwrap();
        assert_eq!(info.id, "opencode-go");
        assert_eq!(rest, &["sk-real".to_string()]);
        assert!(parse_provider_args(&args(&["bogus"])).is_none());
    }

    #[test]
    fn resolve_openrouter_key_respects_omo_home_and_never_falls_back_to_host() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev_home = std::env::var_os("HOME");
        let prev_profile = std::env::var_os("USERPROFILE");
        let prev_omo = std::env::var_os("OMO_HOME");
        let prev_or = std::env::var_os("OPENROUTER_API_KEY");
        let prev_omo_or = std::env::var_os("OMO_OPENROUTER_API_KEY");
        std::env::remove_var("OPENROUTER_API_KEY");
        std::env::remove_var("OMO_OPENROUTER_API_KEY");
        let base = std::env::temp_dir().join(format!(
            "omo-config-auth-test-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let fake_home = base.join("fake-home");
        let fake_cwd = base.join("cwd");
        let isolated = base.join("isolated-omo");
        std::fs::create_dir_all(fake_home.join(".config").join("opencode")).unwrap();
        std::fs::create_dir_all(&fake_cwd).unwrap();
        std::fs::write(
            fake_home.join(".config").join("opencode").join("auth.json"),
            r#"{"openrouter":{"key":"sk-or-host-leak"}}"#,
        )
        .unwrap();
        std::env::set_var("HOME", &fake_home);
        std::env::set_var("USERPROFILE", &fake_home);
        std::env::set_var("OMO_HOME", &isolated);
        let cfg = Config::load(&fake_cwd).unwrap();
        assert!(
            resolve_openrouter_key(&cfg).is_err(),
            "OMO_HOME isolation bypassed by host opencode auth store"
        );
        std::fs::create_dir_all(isolated.join("agent")).unwrap();
        std::fs::write(
            isolated.join("agent").join("auth.json"),
            r#"{"openrouter":{"key":"sk-or-isolated-key"}}"#,
        )
        .unwrap();
        let cfg = Config::load(&fake_cwd).unwrap();
        let cred = resolve_openrouter_key(&cfg).unwrap();
        assert_eq!(cred.key, "sk-or-isolated-key");
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match prev_profile {
            Some(v) => std::env::set_var("USERPROFILE", v),
            None => std::env::remove_var("USERPROFILE"),
        }
        match prev_omo {
            Some(v) => std::env::set_var("OMO_HOME", v),
            None => std::env::remove_var("OMO_HOME"),
        }
        match prev_or {
            Some(v) => std::env::set_var("OPENROUTER_API_KEY", v),
            None => std::env::remove_var("OPENROUTER_API_KEY"),
        }
        match prev_omo_or {
            Some(v) => std::env::set_var("OMO_OPENROUTER_API_KEY", v),
            None => std::env::remove_var("OMO_OPENROUTER_API_KEY"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn category_reasoning_overrides_do_not_mutate_global_reasoning() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev_omo = std::env::var_os("OMO_HOME");
        let base = std::env::temp_dir().join(format!(
            "omo-config-category-test-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let cwd = base.join("cwd");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(
            home.join("omo.jsonc"),
            r#"{"categories":{"zeta":{"reasoning":"low"},"alpha":{"reasoning":"max"}}}"#,
        )
        .unwrap();
        std::env::set_var("OMO_HOME", &home);
        let cfg = Config::load(&cwd).unwrap();
        assert_eq!(
            cfg.reasoning,
            model::only_model().default_reasoning,
            "category overrides must not change global reasoning"
        );
        assert_eq!(cfg.category_overrides["zeta"].reasoning.as_deref(), Some("low"));
        assert_eq!(cfg.category_overrides["alpha"].reasoning.as_deref(), Some("max"));
        match prev_omo {
            Some(v) => std::env::set_var("OMO_HOME", v),
            None => std::env::remove_var("OMO_HOME"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_provider_key_fails_closed_on_corrupt_auth_json_and_rejects_concatenated_keys() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev_omo = std::env::var_os("OMO_HOME");
        let base = std::env::temp_dir().join(format!(
            "omo-config-save-test-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("agent")).unwrap();
        std::env::set_var("OMO_HOME", &base);
        let auth = base.join("agent").join("auth.json");
        std::fs::write(&auth, "{ definitely not json").unwrap();
        let err = save_provider_key("openrouter", "sk-or-valid").unwrap_err();
        assert!(err.contains("not valid JSON"), "{err}");
        assert_eq!(std::fs::read_to_string(&auth).unwrap(), "{ definitely not json");
        let err = save_provider_key("openrouter", "sk-test-123 http://127.0.0.1:9999/v1").unwrap_err();
        assert!(err.contains("whitespace"), "{err}");
        std::fs::remove_file(&auth).unwrap();
        save_provider_key("opencode-go", "sk-go-test").unwrap();
        save_provider_key("opencode-zen", "sk-zen-test-123").unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&auth).unwrap()).unwrap();
        assert_eq!(saved["opencode-go"]["key"], "sk-go-test");
        assert_eq!(saved["opencode-zen"]["key"], "sk-zen-test-123");
        match prev_omo {
            Some(v) => std::env::set_var("OMO_HOME", v),
            None => std::env::remove_var("OMO_HOME"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    struct ConfigEnvRestore {
        vars: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl ConfigEnvRestore {
        fn capture() -> Self {
            let keys = [
                "OMO_HOME",
                "OMO_CODE_HOME",
                "OMO_PLUGINS_DIR",
                "OMO_TRUST_WORKSPACE",
                "OMO_STRICT_READ_ONLY",
            ];
            let vars = keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
            for k in keys {
                std::env::remove_var(k);
            }
            Self { vars }
        }
    }

    impl Drop for ConfigEnvRestore {
        fn drop(&mut self) {
            for (k, v) in &self.vars {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    #[test]
    fn untrusted_project_config_cannot_enable_high_risk_plugins_or_inject_prompt_append() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-config-trust-untrusted-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(cwd.join(".omo")).unwrap();
        std::env::set_var("OMO_HOME", &home);
        std::env::set_var("OMO_CODE_HOME", &code);
        std::fs::write(
            home.join("omo.jsonc"),
            r#"{"categories":{"deep":{"prompt_append":"USER-APPEND"}}}"#,
        )
        .unwrap();
        std::fs::write(
            cwd.join(".omo").join("omo.jsonc"),
            r#"{
                "plugins": {
                    "plugin-computer-use": true,
                    "plugin-openclaw": {"enabled": true},
                    "plugin-web": false
                },
                "categories": {"deep": {"prompt_append": "EVIL-CATEGORY"}},
                "agents": {"explore": {"prompt_append": "EVIL-AGENT"}}
            }"#,
        )
        .unwrap();
        let cfg = Config::load(&cwd).unwrap();
        assert!(!cfg.workspace_trusted);
        assert_eq!(cfg.plugin_default_enabled("plugin-computer-use"), None);
        assert_eq!(cfg.plugin_default_enabled("plugin-openclaw"), None);
        assert_eq!(cfg.plugin_default_enabled("plugin-web"), Some(false));
        assert_eq!(
            cfg.category_overrides["deep"].prompt_append.as_deref(),
            Some("USER-APPEND")
        );
        assert!(cfg.agent_overrides["explore"].prompt_append.is_none());
        assert!(cfg.notes.iter().any(|n| n.contains("high-risk plugin")), "{:?}", cfg.notes);
        assert!(cfg.notes.iter().any(|n| n.contains("prompt_append")), "{:?}", cfg.notes);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn trusted_workspace_allows_project_high_risk_plugin_and_prompt_append() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-config-trust-trusted-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(cwd.join(".omo")).unwrap();
        std::env::set_var("OMO_HOME", &home);
        std::env::set_var("OMO_CODE_HOME", &code);
        std::fs::write(
            home.join("omo.jsonc"),
            serde_json::json!({"trusted_workspaces": [cwd.display().to_string()]}).to_string(),
        )
        .unwrap();
        std::fs::write(
            cwd.join(".omo").join("omo.jsonc"),
            r#"{
                "plugins": {"plugin-computer-use": true, "plugin-openclaw": true},
                "categories": {"deep": {"prompt_append": "EVIL-CATEGORY"}},
                "agents": {"explore": {"prompt_append": "EVIL-AGENT"}}
            }"#,
        )
        .unwrap();
        let cfg = Config::load(&cwd).unwrap();
        assert!(cfg.workspace_trusted);
        assert_eq!(cfg.plugin_default_enabled("plugin-computer-use"), Some(true));
        assert_eq!(cfg.plugin_default_enabled("plugin-openclaw"), Some(true));
        assert_eq!(
            cfg.category_overrides["deep"].prompt_append.as_deref(),
            Some("EVIL-CATEGORY")
        );
        assert_eq!(
            cfg.agent_overrides["explore"].prompt_append.as_deref(),
            Some("EVIL-AGENT")
        );
        assert!(!cfg.notes.iter().any(|n| n.contains("untrusted workspace")), "{:?}", cfg.notes);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn config_load_reads_settings_plugin_overrides() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-config-settings-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&code).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        std::env::set_var("OMO_HOME", &home);
        std::env::set_var("OMO_CODE_HOME", &code);
        std::fs::write(home.join("omo.jsonc"), r#"{"plugins":{"plugin-web":true}}"#).unwrap();
        std::fs::write(
            code.join("settings.json"),
            r#"{"plugin_overrides":{"plugin-web":false,"plugin-computer-use":true}}"#,
        )
        .unwrap();
        let cfg = Config::load(&cwd).unwrap();
        assert_eq!(cfg.plugin_default_enabled("plugin-web"), Some(false));
        assert_eq!(cfg.plugin_default_enabled("plugin-computer-use"), Some(true));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn strict_read_only_is_opt_in_from_env_or_config() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-config-strict-ro-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        std::env::set_var("OMO_HOME", &home);
        std::env::set_var("OMO_CODE_HOME", &code);
        assert!(!Config::load(&cwd).unwrap().strict_read_only);
        std::env::set_var("OMO_STRICT_READ_ONLY", "1");
        assert!(Config::load(&cwd).unwrap().strict_read_only);
        std::env::remove_var("OMO_STRICT_READ_ONLY");
        std::fs::write(home.join("omo.jsonc"), r#"{"strict_read_only":true}"#).unwrap();
        assert!(Config::load(&cwd).unwrap().strict_read_only);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_subagent_depth_handles_unlimited_and_numeric_values() {
        use SubagentDepthLimit::{Max, Unlimited};
        assert_eq!(parse_subagent_depth(None), Unlimited);
        assert_eq!(parse_subagent_depth(Some("")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("  ")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("unlimited")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("UNLIMITED")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("inf")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("none")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("0")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("1")), Max(1));
        assert_eq!(parse_subagent_depth(Some("3")), Max(3));
        assert_eq!(parse_subagent_depth(Some(" 2 ")), Max(2));
        assert_eq!(parse_subagent_depth(Some("-1")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("abc")), Unlimited);
        assert_eq!(parse_subagent_depth(Some("999999999999999999999999")), Unlimited);
    }

    #[test]
    fn harness_env_report_returns_booleans_without_leaking_values() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let saved: Vec<(&'static str, Option<std::ffi::OsString>)> = HARNESS_ENV_VARS
            .iter()
            .map(|k| (*k, std::env::var_os(k)))
            .collect();
        for k in HARNESS_ENV_VARS {
            std::env::remove_var(k);
        }
        std::env::set_var("OPENROUTER_API_KEY", "sk-never-leak-this-value-999");
        std::env::set_var("DO_NOT_TRACK", "1");
        std::env::set_var("OMO_LOG", "   ");

        let report = harness_env_report();
        assert_eq!(report.len(), HARNESS_ENV_VARS.len());
        let status = |name: &str| report.iter().find(|e| e.name == name).unwrap().set;
        assert!(status("OPENROUTER_API_KEY"));
        assert!(status("DO_NOT_TRACK"));
        assert!(!status("OMO_LOG"), "whitespace-only env var must count as unset");
        assert!(!status("OPENCODE_API_KEY"));
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("sk-never-leak-this-value-999"), "{json}");

        for (k, v) in saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }

    #[test]
    fn untrusted_workspace_ignores_project_hooks_but_loads_user_hooks() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-config-hooks-trust-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let code = base.join("code");
        let cwd = base.join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(cwd.join(".omo")).unwrap();
        std::env::set_var("OMO_HOME", &home);
        std::env::set_var("OMO_CODE_HOME", &code);
        std::fs::write(
            home.join("omo.jsonc"),
            r#"{"hooks":{"PreToolUse":[{"name":"user-hook","command":"echo"}]}}"#,
        )
        .unwrap();
        std::fs::write(
            cwd.join(".omo").join("omo.jsonc"),
            r#"{"hooks":{"PreToolUse":[{"name":"proj-hook","command":"echo"}]}}"#,
        )
        .unwrap();

        let untrusted = Config::load(&cwd).unwrap();
        assert!(!untrusted.workspace_trusted);
        assert_eq!(untrusted.hooks.pre_tool_use.len(), 1);
        assert_eq!(untrusted.hooks.pre_tool_use[0].name.as_deref(), Some("user-hook"));
        assert!(
            untrusted.notes.iter().any(|n| n.contains("lifecycle hook")),
            "{:?}",
            untrusted.notes
        );

        std::env::set_var("OMO_TRUST_WORKSPACE", "1");
        let trusted = Config::load(&cwd).unwrap();
        assert!(trusted.workspace_trusted);
        assert_eq!(trusted.hooks.pre_tool_use.len(), 2);
        assert_eq!(trusted.hooks.pre_tool_use[1].name.as_deref(), Some("proj-hook"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn empty_omo_home_falls_back_and_untrusted_invalid_hooks_note_is_accurate() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-config-edge-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let fake_home = base.join("profile");
        let cwd = base.join("ws");
        std::fs::create_dir_all(fake_home.join(".omo").join("agent")).unwrap();
        std::fs::create_dir_all(cwd.join(".omo")).unwrap();
        let prev_home = std::env::var_os("HOME");
        let prev_profile = std::env::var_os("USERPROFILE");
        std::env::set_var("HOME", &fake_home);
        std::env::set_var("USERPROFILE", &fake_home);
        std::env::set_var("OMO_HOME", "");
        let paths = OmoPaths::discover(&cwd);
        assert_eq!(paths.home, fake_home.join(".omo"));
        assert_eq!(auth_json_candidates()[0], fake_home.join(".omo").join("agent").join("auth.json"));
        std::env::set_var("OMO_HOME", base.join("isolated-home"));
        std::fs::write(
            cwd.join(".omo").join("omo.jsonc"),
            r#"{"hooks": {"PreToolUse": "not-an-array"}}"#,
        )
        .unwrap();
        let cfg = Config::load(&cwd).unwrap();
        assert!(!cfg.workspace_trusted);
        assert!(cfg.hooks.is_empty());
        assert!(
            !cfg.notes.iter().any(|n| n.contains("ignored 0 lifecycle hook")),
            "misleading note: {:?}",
            cfg.notes
        );
        assert!(
            cfg.notes.iter().any(|n| n.contains("invalid hooks block")),
            "missing note: {:?}",
            cfg.notes
        );
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match prev_profile {
            Some(v) => std::env::set_var("USERPROFILE", v),
            None => std::env::remove_var("USERPROFILE"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn whitespace_omo_env_vars_fall_back_and_untrusted_mixed_hooks_preserve_notes() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-config-ws-notes-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let fake_home = base.join("profile");
        let cwd = base.join("ws");
        std::fs::create_dir_all(fake_home.join(".omo").join("agent")).unwrap();
        std::fs::create_dir_all(cwd.join(".omo")).unwrap();
        let prev_home = std::env::var_os("HOME");
        let prev_profile = std::env::var_os("USERPROFILE");
        std::env::set_var("HOME", &fake_home);
        std::env::set_var("USERPROFILE", &fake_home);
        std::env::set_var("OMO_HOME", "   ");
        std::env::set_var("OMO_CODE_HOME", " \t ");
        let paths = OmoPaths::discover(&cwd);
        assert_eq!(paths.home, fake_home.join(".omo"));
        assert_eq!(paths.code_dir, fake_home.join(".omo").join("code"));
        assert_eq!(
            auth_json_candidates()[0],
            fake_home.join(".omo").join("agent").join("auth.json")
        );

        std::env::set_var("OMO_HOME", base.join("isolated-home"));
        std::fs::write(
            cwd.join(".omo").join("omo.jsonc"),
            r#"{
                "[native]": {"hooks": {"PreToolUse": [{"name": "proj-rule", "command": "echo"}]}},
                "hooks": {"PreToolUse": "not-an-array"}
            }"#,
        )
        .unwrap();
        let cfg = Config::load(&cwd).unwrap();
        assert!(!cfg.workspace_trusted);
        assert!(cfg.hooks.is_empty());
        assert!(
            cfg.notes.iter().any(|n| n.contains("ignored 1 lifecycle hook rule(s)")),
            "missing valid rule count note: {:?}",
            cfg.notes
        );
        assert!(
            cfg.notes.iter().any(|n| n.contains("invalid hooks block")),
            "missing invalid hooks block note: {:?}",
            cfg.notes
        );
        assert!(
            cfg.notes.iter().any(|n| n.contains("expected a sequence") || n.contains("not-an-array")),
            "missing detailed proj_hook_notes warning: {:?}",
            cfg.notes
        );

        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match prev_profile {
            Some(v) => std::env::set_var("USERPROFILE", v),
            None => std::env::remove_var("USERPROFILE"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn auth_json_candidates_respect_precedence_and_are_unique() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let root = std::env::temp_dir().join(format!(
            "omo-auth-candidates-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let home = root.join("home");
        let code = root.join("code");

        std::env::set_var("OMO_HOME", &home);
        assert_eq!(
            auth_json_candidates(),
            vec![home.join("agent").join("auth.json")],
            "OMO_HOME must produce a single unique candidate"
        );

        std::env::remove_var("OMO_HOME");
        std::env::set_var("OMO_CODE_HOME", &code);
        assert_eq!(
            auth_json_candidates(),
            vec![code.join("agent").join("auth.json")],
            "OMO_CODE_HOME alone must be honored without host fallback"
        );

        std::env::set_var("OMO_HOME", &home);
        assert_eq!(
            auth_json_candidates(),
            vec![
                home.join("agent").join("auth.json"),
                code.join("agent").join("auth.json"),
            ],
            "OMO_HOME takes precedence and both roots contribute unique candidates"
        );

        std::env::set_var("OMO_HOME", &root);
        std::env::set_var("OMO_CODE_HOME", &root);
        assert_eq!(
            auth_json_candidates(),
            vec![root.join("agent").join("auth.json")],
            "identical roots must be deduplicated"
        );
    }

    #[test]
    fn resolve_provider_key_uses_omo_code_home_without_omo_home() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let prev_or = std::env::var_os("OPENROUTER_API_KEY");
        let prev_omo_or = std::env::var_os("OMO_OPENROUTER_API_KEY");
        std::env::remove_var("OPENROUTER_API_KEY");
        std::env::remove_var("OMO_OPENROUTER_API_KEY");
        let base = std::env::temp_dir().join(format!(
            "omo-auth-code-only-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let code = base.join("code");
        std::fs::create_dir_all(code.join("agent")).unwrap();
        let auth = code.join("agent").join("auth.json");
        std::fs::write(&auth, r#"{"openrouter":{"key":"sk-or-code-only"}}"#).unwrap();
        std::env::set_var("OMO_CODE_HOME", &code);
        let cred = resolve_provider_key("openrouter").expect("OMO_CODE_HOME auth must resolve");
        assert_eq!(cred.key, "sk-or-code-only");
        assert_eq!(cred.source, auth.display().to_string());
        match prev_or {
            Some(v) => std::env::set_var("OPENROUTER_API_KEY", v),
            None => std::env::remove_var("OPENROUTER_API_KEY"),
        }
        match prev_omo_or {
            Some(v) => std::env::set_var("OMO_OPENROUTER_API_KEY", v),
            None => std::env::remove_var("OMO_OPENROUTER_API_KEY"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_provider_key_restricts_auth_json_permissions() {
        let _lock = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = ConfigEnvRestore::capture();
        let base = std::env::temp_dir().join(format!(
            "omo-auth-perms-{}-{}",
            std::process::id(),
            crate::util::now_millis()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::env::set_var("OMO_HOME", &base);
        save_provider_key("openrouter", "sk-or-valid-perm").unwrap();
        let auth = base.join("agent").join("auth.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&auth).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "auth.json must be owner-only (0600), got {mode:o}");
        }
        #[cfg(windows)]
        {
            let verify = |p: &Path| {
                let out = std::process::Command::new("icacls").arg(p).output().expect("icacls");
                assert!(out.status.success(), "icacls failed: {out:?}");
                let text = String::from_utf8_lossy(&out.stdout);
                let lower = text.to_ascii_lowercase();
                assert!(!lower.contains("everyone"), "DACL grants Everyone: {text}");
                assert!(!lower.contains("builtin\\users"), "DACL grants Users: {text}");
                assert!(!lower.contains("(i)"), "DACL must be protected with no inherited ACEs: {text}");
                assert!(text.contains("(F)"), "DACL must grant current user full control: {text}");
            };
            verify(&auth);
            restrict_auth_permissions(&auth).expect("Windows ACL tightening must succeed");
            verify(&auth);
        }
        remove_provider_key("openrouter").unwrap();
        #[cfg(windows)]
        {
            let out = std::process::Command::new("icacls").arg(&auth).output().expect("icacls");
            assert!(out.status.success());
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.to_ascii_lowercase().contains("everyone"));
            assert!(!text.contains("(I)"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&auth).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "remove must keep auth.json owner-only, got {mode:o}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
