
/// The single model that post-install Oh My OpenCode exposes.
///
/// The product decision for this build is strict: the model picker, every agent, every
/// category, and every fallback resolve to `DeepSeek: V4.1 Flash 1214 {TEE}`. No other
/// model is selectable, including through `omo.jsonc`, the CLI, or the desktop picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSpec {
    /// OmO canonical identifier (what `omo.jsonc` uses).
    pub id: &'static str,
    /// Human label shown in the UI (the only model shown post-install).
    pub display_name: &'static str,
    /// Provider id.
    pub provider: &'static str,
    /// Model slug sent to the provider API.
    pub api_model: &'static str,
    pub context_window: u32,
    pub max_output: u32,
    pub reasoning_levels: &'static [&'static str],
    pub default_reasoning: &'static str,
    pub notes: &'static str,
}

pub const REASONING_LEVELS: &[&str] = &["off", "low", "medium", "high", "xhigh", "max"];

pub const DEEPSEEK_V41_FLASH_1214_TEE: ModelSpec = ModelSpec {
    id: "openrouter/deepseek/deepseek-v4.1-flash-1214:tee",
    display_name: "DeepSeek: V4.1 Flash 1214 {TEE}",
    provider: "openrouter",
    api_model: "deepseek/deepseek-v4.1-flash-1214:tee",
    context_window: 1_048_576,
    max_output: 32_768,
    reasoning_levels: REASONING_LEVELS,
    default_reasoning: "high",
    notes: "Trusted Execution Environment variant. The only model exposed by this install.",
};

/// The complete post-install model catalog: exactly one entry.
pub const AVAILABLE_MODELS: &[ModelSpec] = &[DEEPSEEK_V41_FLASH_1214_TEE];

pub fn only_model() -> &'static ModelSpec {
    &AVAILABLE_MODELS[0]
}

/// Display strings for pickers. Always length 1 post-install.
pub fn model_choices() -> Vec<String> {
    AVAILABLE_MODELS
        .iter()
        .map(|m| format!("{}  [{}]", m.display_name, m.id))
        .collect()
}

/// Resolve a user/config supplied model name against the catalog.
///
/// Accepts the canonical id, the API slug, the display name, the bare `deepseek`
/// family name, or `default`/`auto`/empty. Everything else is rejected with the strict
/// post-install message so no caller can silently fall back to another model.
pub fn resolve_model(requested: &str) -> Result<&'static ModelSpec, String> {
    let want = requested.trim().to_ascii_lowercase();
    let normalized = want
        .trim_start_matches('@')
        .replace("{tee}", ":tee")
        .replace(' ', "");
    let acceptable = [
        "",
        "default",
        "auto",
        "only",
        "deepseek",
        "deepseek: v4.1 flash 1214 {tee}",
        "deepseek:v4.1flash1214:tee",
        DEEPSEEK_V41_FLASH_1214_TEE.id,
        DEEPSEEK_V41_FLASH_1214_TEE.api_model,
    ];
    let normalized_acceptable: Vec<String> = acceptable
        .iter()
        .map(|s| s.to_ascii_lowercase().replace(' ', ""))
        .collect();
    if normalized.is_empty() || normalized_acceptable.iter().any(|a| *a == normalized) {
        return Ok(only_model());
    }
    Err(format!(
        "Only one model is available post-install: {}. Refusing to resolve '{}'.",
        only_model().display_name,
        requested
    ))
}

/// Resolve a reasoning effort to a value this model understands (`off`..`max`).
pub fn normalize_reasoning(requested: &str) -> Result<&'static str, String> {
    let want = requested.trim().to_ascii_lowercase();
    let mapped = match want.as_str() {
        "none" | "disabled" | "no" => "off",
        "minimal" => "low",
        "med" | "normal" => "medium",
        "very-high" | "veryhigh" => "xhigh",
        "maximum" | "ultra" => "max",
        other => other,
    };
    REASONING_LEVELS
        .iter()
        .copied()
        .find(|l| *l == mapped)
        .ok_or_else(|| {
            format!(
                "Unknown reasoning level '{}'. Valid levels: {}.",
                requested,
                REASONING_LEVELS.join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_exactly_one_model() {
        assert_eq!(AVAILABLE_MODELS.len(), 1);
        assert_eq!(model_choices().len(), 1);
        assert!(model_choices()[0].contains("DeepSeek: V4.1 Flash 1214 {TEE}"));
    }

    #[test]
    fn resolves_aliases_and_rejects_other_models() {
        for ok in [
            "",
            "default",
            "auto",
            "openrouter/deepseek/deepseek-v4.1-flash-1214:tee",
            "deepseek/deepseek-v4.1-flash-1214:tee",
            "DeepSeek: V4.1 Flash 1214 {TEE}",
            "deepseek: v4.1 flash 1214:tee",
        ] {
            assert_eq!(resolve_model(ok).unwrap().id, only_model().id, "alias {ok}");
        }
        for bad in [
            "openai/gpt-6.3-astra",
            "anthropic/claude-opus-5-5",
            "google/gemini-4-argon",
            "deepseek/deepseek-flash",
        ] {
            let err = resolve_model(bad).unwrap_err();
            assert!(err.contains("Only one model is available post-install"));
        }
    }

    #[test]
    fn reasoning_normalizes() {
        assert_eq!(normalize_reasoning("HIGH").unwrap(), "high");
        assert_eq!(normalize_reasoning("none").unwrap(), "off");
        assert_eq!(normalize_reasoning("minimal").unwrap(), "low");
        assert!(normalize_reasoning("ludicrous").is_err());
    }
}
