//! Provider x role model registry wired to persisted settings (`openai_model`,
//! `gemini_model`, `ai_provider`, `image_provider`) and frozen `ConfigInput`.
use crate::{
    analysis::{
        config::ConfigInput,
        pricing::{PinnedRates, standard_rates},
        stage::{ModelChoice, provider_name},
    },
    error::{Result, SasooError},
    http::settings::{
        ALLOWED_GEMINI_MODELS, ALLOWED_OPENAI_MODELS, DEFAULT_GEMINI_IMAGE_MODEL,
        DEFAULT_GEMINI_MODEL, DEFAULT_OPENAI_IMAGE_MODEL, DEFAULT_OPENAI_MODEL, SettingsDto,
        stored_model,
    },
    providers::{gemini::validate_thinking_level, types::NewRequestSpec},
    types::{ProviderId, UtcMillis},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
};

pub const CORE_ANALYSIS_ROLES: [&str; 6] = [
    "screening",
    "citation",
    "visual",
    "recipe",
    "deep_dive",
    "synthesis",
];

pub const ALL_ROLES: [&str; 17] = [
    "screening",
    "visual",
    "pdf_parse",
    "citation",
    "recipe",
    "deep_dive",
    "viz_planning",
    "mermaid",
    "chat",
    "figure_explain",
    "figure_resolver",
    "table_resolver",
    "subfigure",
    "naming",
    "viz_image_plan",
    "synthesis",
    "image",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSettings {
    pub ai_provider: ProviderId,
    pub image_provider: ProviderId,
    pub openai_model: String,
    pub gemini_model: String,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            ai_provider: ProviderId::OpenAi,
            image_provider: ProviderId::OpenAi,
            openai_model: DEFAULT_OPENAI_MODEL.into(),
            gemini_model: DEFAULT_GEMINI_MODEL.into(),
        }
    }
}

impl ModelSettings {
    pub fn new(
        ai_provider: ProviderId,
        image_provider: ProviderId,
        openai_model: impl Into<String>,
        gemini_model: impl Into<String>,
    ) -> Result<Self> {
        let settings = Self {
            ai_provider,
            image_provider,
            openai_model: openai_model.into(),
            gemini_model: gemini_model.into(),
        };
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&self) -> Result<()> {
        if !ALLOWED_OPENAI_MODELS.contains(&self.openai_model.as_str()) {
            return Err(SasooError::InvalidInput("openai_model is invalid.".into()));
        }
        if !ALLOWED_GEMINI_MODELS.contains(&self.gemini_model.as_str()) {
            return Err(SasooError::InvalidInput("gemini_model is invalid.".into()));
        }
        Ok(())
    }

    /// Resolve validated model settings from the HTTP/service `SettingsDto`.
    /// Uses `active_provider` when credential availability selected it, or falls
    /// back to the configured `ai_provider`.
    pub fn from_settings_dto(dto: &SettingsDto) -> Result<Self> {
        let ai_provider =
            parse_provider(dto.active_provider.as_deref().unwrap_or(&dto.ai_provider))?;
        let image_provider = parse_provider(&dto.image_provider)?;
        Self::new(
            ai_provider,
            image_provider,
            dto.openai_model.clone(),
            dto.gemini_model.clone(),
        )
    }

    /// Resolve validated model settings directly from stored SQLite `settings` rows.
    /// Absent keys fall back to current defaults; so do saved models that this version no longer offers.
    /// An unsupported provider fails.
    pub fn from_stored_rows(rows: &BTreeMap<String, String>) -> Result<Self> {
        let ai_raw = rows
            .get("ai_provider")
            .map(String::as_str)
            .unwrap_or("openai");
        let ai_provider = parse_provider(ai_raw)?;
        let image_raw =
            rows.get("image_provider")
                .map(String::as_str)
                .unwrap_or(if ai_raw == "anthropic" {
                    "openai"
                } else {
                    ai_raw
                });
        let image_provider = parse_provider(image_raw)?;
        let openai_model = stored_model(
            rows,
            "openai_model",
            &ALLOWED_OPENAI_MODELS,
            DEFAULT_OPENAI_MODEL,
        );
        let gemini_model = stored_model(
            rows,
            "gemini_model",
            &ALLOWED_GEMINI_MODELS,
            DEFAULT_GEMINI_MODEL,
        );
        Self::new(ai_provider, image_provider, openai_model, gemini_model)
    }
}

/// Resolve effective model settings using credential availability so settings,
/// analysis, chat, and interactive features agree on the active provider.
pub fn resolve_effective_model_settings(
    rows: &BTreeMap<String, String>,
    credentials: &crate::storage::credentials::CredentialManager,
) -> Result<ModelSettings> {
    use crate::storage::credentials::SecretState;
    use secrecy::ExposeSecret;

    let mut settings = ModelSettings::from_stored_rows(rows)?;
    let has_key = |provider: ProviderId| {
        matches!(
            credentials.read_secret_state(provider),
            Ok(SecretState::Readable(secret)) if !secret.expose_secret().trim().is_empty()
        )
    };
    let has_openai = has_key(ProviderId::OpenAi);
    let has_gemini = has_key(ProviderId::Gemini);
    let has_anthropic = has_key(ProviderId::Anthropic);
    let effective = |stored, has_anthropic| {
        crate::http::settings::effective_provider(
            Some(provider_name(stored)),
            has_openai,
            has_gemini,
            has_anthropic,
        )
    };
    if let Some(active) = effective(settings.ai_provider, has_anthropic) {
        let resolved = parse_provider(active)?;
        settings.ai_provider = resolved;
        settings.image_provider = if resolved == ProviderId::Anthropic {
            // Anthropic has no image model, so use whichever other key exists.
            parse_provider(effective(settings.image_provider, false).unwrap_or("openai"))?
        } else {
            resolved
        };
    }
    Ok(settings)
}

fn parse_provider(raw: &str) -> Result<ProviderId> {
    match raw {
        "openai" => Ok(ProviderId::OpenAi),
        "gemini" => Ok(ProviderId::Gemini),
        "anthropic" => Ok(ProviderId::Anthropic),
        _ => Err(SasooError::InvalidInput(
            "provider must be 'openai', 'gemini' or 'anthropic'.".into(),
        )),
    }
}

/// Use a single policy for the settings registry and live approvals.
pub fn helium_effort(role: &str) -> &'static str {
    match role {
        "naming" | "pdf_parse" => "minimal",
        "screening" | "citation" | "figure_resolver" | "table_resolver" | "subfigure" => "low",
        "recipe" | "viz_planning" | "viz_image_plan" | "chat" => "medium",
        _ => "high",
    }
}

/// Claude follows the Helium policy but has no `minimal` level.
pub fn claude_effort(role: &str) -> &'static str {
    match helium_effort(role) {
        "minimal" => "low",
        effort => effort,
    }
}

/// Resolve the `(provider, model, effort)` choice for a single role using the
/// provider assigned in `settings` (`image_provider` for `"image"`, `ai_provider`
/// for all text/analysis roles).
pub fn resolve_role(role: &str, settings: &ModelSettings) -> Result<ModelChoice> {
    let provider = if role == "image" {
        settings.image_provider
    } else {
        settings.ai_provider
    };
    resolve_role_for_provider(role, provider, settings)
}

/// Resolve `(provider, model, effort)` for a role with an explicit provider.
///
/// Gemini 4 text models (`gemini-4-hydrogen`, `gemini-4-neon`) reject `minimal`
/// and only accept `low`, `medium`, `high`, or `xhigh`; `screening` and `naming`
/// therefore resolve to `low` instead of legacy flash-lite `minimal`.
/// The Gemini `"image"` role resolves to `gemini-nano-banana-3` with default
/// effort (`None`, server default `medium`; allowed levels `minimal|medium|high`).
pub fn resolve_role_for_provider(
    role: &str,
    provider: ProviderId,
    settings: &ModelSettings,
) -> Result<ModelChoice> {
    settings.validate()?;
    let (model, effort): (&str, Option<&str>) = match provider {
        ProviderId::Gemini => match role {
            "image" => (DEFAULT_GEMINI_IMAGE_MODEL, None),
            role if settings.gemini_model == crate::providers::gemini::HELIUM
                && ALL_ROLES.contains(&role) =>
            {
                (settings.gemini_model.as_str(), Some(helium_effort(role)))
            }
            "screening" | "visual" | "pdf_parse" | "citation" | "figure_resolver"
            | "table_resolver" | "subfigure" | "naming" => {
                (settings.gemini_model.as_str(), Some("low"))
            }
            "recipe" | "viz_planning" | "viz_image_plan" | "synthesis" => {
                (settings.gemini_model.as_str(), Some("medium"))
            }
            "deep_dive" | "mermaid" | "figure_explain" => {
                (settings.gemini_model.as_str(), Some("high"))
            }
            "chat" => (settings.gemini_model.as_str(), None),
            _ => {
                return Err(SasooError::InvalidInput(format!(
                    "Unknown model role: {role}"
                )));
            }
        },
        ProviderId::Anthropic if role != "image" && ALL_ROLES.contains(&role) => (
            crate::providers::anthropic::MODEL,
            Some(claude_effort(role)),
        ),
        ProviderId::Anthropic => {
            return Err(SasooError::InvalidInput(format!(
                "Anthropic has no model for role: {role}"
            )));
        }
        ProviderId::OpenAi => match role {
            "image" => (DEFAULT_OPENAI_IMAGE_MODEL, None),
            "screening" | "visual" | "pdf_parse" | "citation" | "chat" | "figure_resolver"
            | "table_resolver" | "subfigure" | "naming" => {
                (settings.openai_model.as_str(), Some("low"))
            }
            "recipe" | "viz_planning" | "figure_explain" | "viz_image_plan" | "synthesis" => {
                (settings.openai_model.as_str(), Some("medium"))
            }
            "mermaid" => (settings.openai_model.as_str(), Some("high")),
            "deep_dive" => (settings.openai_model.as_str(), Some("xhigh")),
            _ => {
                return Err(SasooError::InvalidInput(format!(
                    "Unknown model role: {role}"
                )));
            }
        },
    };
    if provider == ProviderId::Gemini {
        validate_thinking_level(model, effort)?;
    }
    Ok(ModelChoice {
        provider,
        model: model.to_owned(),
        effort: effort.map(str::to_owned),
    })
}

/// Bind every requested role in a `ConfigInput` deterministically from validated
/// `ModelSettings` before freezing it with `resolve_config`.
pub fn apply_role_registry(
    input: &mut ConfigInput,
    roles: &[&str],
    settings: &ModelSettings,
) -> Result<()> {
    if roles.is_empty() {
        return Err(SasooError::InvalidInput(
            "At least one role is required to populate model bindings".into(),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut provider_roles = BTreeMap::new();
    let mut models = BTreeMap::new();
    let mut efforts = BTreeMap::new();
    for &role in roles {
        if !seen.insert(role) {
            return Err(SasooError::InvalidInput(format!(
                "Duplicate role in model binding: {role}"
            )));
        }
        let choice = resolve_role(role, settings)?;
        provider_roles.insert(role.to_owned(), choice.provider);
        models.insert(role.to_owned(), choice.model);
        efforts.insert(role.to_owned(), choice.effort);
    }
    input.provider_roles = provider_roles;
    input.models = models;
    input.efforts = efforts;
    Ok(())
}

/// All reading-session stages managed by the unified production model registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    Skim,
    Screen,
    Resolve,
    Quiz,
    Grade,
    Core,
    Visual,
    Citation,
    Explain,
    Recipe,
    Simulate,
    Experiment,
    Internalize,
    Apply,
    Validate,
}

pub const ALL_STAGE_KINDS: [StageKind; 15] = [
    StageKind::Skim,
    StageKind::Screen,
    StageKind::Resolve,
    StageKind::Quiz,
    StageKind::Grade,
    StageKind::Core,
    StageKind::Visual,
    StageKind::Citation,
    StageKind::Explain,
    StageKind::Recipe,
    StageKind::Simulate,
    StageKind::Experiment,
    StageKind::Internalize,
    StageKind::Apply,
    StageKind::Validate,
];

impl StageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skim => "skim",
            Self::Screen => "screen",
            Self::Resolve => "resolve",
            Self::Quiz => "quiz",
            Self::Grade => "grade",
            Self::Core => "core",
            Self::Visual => "visual",
            Self::Citation => "citation",
            Self::Explain => "explain",
            Self::Recipe => "recipe",
            Self::Simulate => "simulate",
            Self::Experiment => "experiment",
            Self::Internalize => "internalize",
            Self::Apply => "apply",
            Self::Validate => "validate",
        }
    }
}

impl FromStr for StageKind {
    type Err = SasooError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim() {
            "skim" => Ok(Self::Skim),
            "screen" => Ok(Self::Screen),
            "resolve" => Ok(Self::Resolve),
            "quiz" => Ok(Self::Quiz),
            "grade" => Ok(Self::Grade),
            "core" => Ok(Self::Core),
            "visual" => Ok(Self::Visual),
            "citation" => Ok(Self::Citation),
            "explain" => Ok(Self::Explain),
            "recipe" => Ok(Self::Recipe),
            "simulate" => Ok(Self::Simulate),
            "experiment" => Ok(Self::Experiment),
            "internalize" => Ok(Self::Internalize),
            "apply" => Ok(Self::Apply),
            "validate" => Ok(Self::Validate),
            _ => Err(SasooError::InvalidInput(format!(
                "Unknown reading stage: {raw}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadingStagePolicy {
    pub stage: StageKind,
    pub provider: ProviderId,
    pub model: String,
    pub effort: Option<String>,
    pub max_output_tokens: u32,
    pub local_only: bool,
    pub display_name: String,
}

pub fn display_name_for_model(model: &str) -> &'static str {
    match model {
        crate::providers::gemini::HELIUM => "Gemini Helium",
        crate::providers::gemini::HYDROGEN => "Gemini 4 Hydrogen",
        "gemini-4-neon" => "Gemini 4 Neon",
        "gpt-6-luna" => "GPT-6 Luna",
        "gpt-6.1-terra" => "GPT-6.1 Terra",
        crate::providers::anthropic::MODEL => "Claude Sonnet 5.6",
        _ => "Unknown Model",
    }
}

/// Active model identifier for text/reading stages resolved from `ModelSettings`.
pub fn active_reading_model(settings: &ModelSettings) -> Result<&str> {
    settings.validate()?;
    Ok(match settings.ai_provider {
        ProviderId::Gemini => settings.gemini_model.as_str(),
        ProviderId::OpenAi => settings.openai_model.as_str(),
        ProviderId::Anthropic => crate::providers::anthropic::MODEL,
    })
}

/// Stable session-pin key (`"provider:model"`) frozen when a reading session starts.
pub fn provider_profile_key(settings: &ModelSettings) -> Result<String> {
    let model = active_reading_model(settings)?;
    Ok(format!("{}:{model}", provider_name(settings.ai_provider)))
}

/// Reconstruct validated `ModelSettings` from a stored session profile key.
/// Supports both canonical `"provider:model"` keys and legacy 2027 aliases.
pub fn model_settings_from_profile_key(key: &str) -> Result<ModelSettings> {
    match key.trim() {
        "helium_v1" => ModelSettings::new(
            ProviderId::Gemini,
            ProviderId::Gemini,
            DEFAULT_OPENAI_MODEL,
            crate::providers::gemini::HELIUM,
        ),
        "neon_v1" => ModelSettings::new(
            ProviderId::Gemini,
            ProviderId::Gemini,
            DEFAULT_OPENAI_MODEL,
            "gemini-4-neon",
        ),
        "luna_v1" => ModelSettings::new(
            ProviderId::OpenAi,
            ProviderId::OpenAi,
            "gpt-6-luna",
            DEFAULT_GEMINI_MODEL,
        ),
        other => {
            let (provider_raw, model) = other.split_once(':').ok_or_else(|| {
                SasooError::InvalidInput(format!("Unsupported provider profile: {other}"))
            })?;
            let provider = parse_provider(provider_raw)?;
            match provider {
                ProviderId::Gemini => ModelSettings::new(
                    ProviderId::Gemini,
                    ProviderId::Gemini,
                    DEFAULT_OPENAI_MODEL,
                    model,
                ),
                ProviderId::OpenAi => ModelSettings::new(
                    ProviderId::OpenAi,
                    ProviderId::OpenAi,
                    model,
                    DEFAULT_GEMINI_MODEL,
                ),
                ProviderId::Anthropic if model == crate::providers::anthropic::MODEL => {
                    ModelSettings::new(
                        ProviderId::Anthropic,
                        ProviderId::OpenAi,
                        DEFAULT_OPENAI_MODEL,
                        DEFAULT_GEMINI_MODEL,
                    )
                }
                ProviderId::Anthropic => Err(SasooError::InvalidInput(format!(
                    "Unsupported provider profile: {other}"
                ))),
            }
        }
    }
}

/// Resolve `(provider, model, effort, max_output_tokens)` for a reading stage from
/// the user's validated `ModelSettings`.
pub fn resolve_reading_stage(
    stage: StageKind,
    settings: &ModelSettings,
) -> Result<ReadingStagePolicy> {
    resolve_reading_stage_for_provider(stage, settings.ai_provider, settings)
}

pub fn resolve_reading_stage_for_provider(
    stage: StageKind,
    provider: ProviderId,
    settings: &ModelSettings,
) -> Result<ReadingStagePolicy> {
    settings.validate()?;
    let model = match provider {
        ProviderId::Gemini => settings.gemini_model.as_str(),
        ProviderId::OpenAi => settings.openai_model.as_str(),
        ProviderId::Anthropic => crate::providers::anthropic::MODEL,
    };
    let (local_only, effort, max_output_tokens): (bool, Option<&str>, u32) = match stage {
        StageKind::Skim => (true, None, 0),
        _ => match provider {
            // Gemini Helium and Claude count thinking tokens inside max_output_tokens, so
            // keep generous output headroom to prevent truncated JSON.
            _ if provider == ProviderId::Anthropic || model == crate::providers::gemini::HELIUM => {
                match stage {
                    StageKind::Skim => (true, None, 0),
                    StageKind::Screen => (false, Some("low"), 4096),
                    StageKind::Resolve => (false, Some("low"), 2048),
                    StageKind::Quiz => (false, Some("medium"), 8192),
                    StageKind::Grade => (false, Some("low"), 2048),
                    StageKind::Core => (false, Some("high"), 16384),
                    StageKind::Visual => (false, Some("medium"), 12288),
                    StageKind::Citation => (false, Some("medium"), 8192),
                    StageKind::Explain => (false, Some("medium"), 6144),
                    StageKind::Recipe | StageKind::Simulate | StageKind::Experiment => {
                        (false, Some("high"), 12288)
                    }
                    StageKind::Internalize | StageKind::Apply | StageKind::Validate => {
                        (false, Some("medium"), 4096)
                    }
                }
            }
            ProviderId::Gemini | ProviderId::Anthropic => match stage {
                StageKind::Skim => (true, None, 0),
                StageKind::Screen => (false, Some("low"), 2048),
                StageKind::Resolve => (false, Some("low"), 1024),
                StageKind::Quiz => (false, Some("medium"), 3072),
                StageKind::Grade => (false, Some("low"), 768),
                StageKind::Core => (false, Some("high"), 8192),
                StageKind::Visual | StageKind::Citation => (false, Some("medium"), 4096),
                StageKind::Explain => (false, Some("medium"), 3072),
                StageKind::Recipe | StageKind::Simulate | StageKind::Experiment => {
                    (false, Some("high"), 4096)
                }
                StageKind::Internalize | StageKind::Apply | StageKind::Validate => {
                    (false, Some("medium"), 2048)
                }
            },
            ProviderId::OpenAi => match stage {
                StageKind::Skim => (true, None, 0),
                StageKind::Screen => (false, Some("low"), 2048),
                StageKind::Resolve => (false, Some("medium"), 1024),
                StageKind::Quiz => (false, Some("medium"), 3072),
                StageKind::Grade => (false, Some("low"), 768),
                StageKind::Core => (false, Some("high"), 8192),
                StageKind::Visual => (false, Some("medium"), 4096),
                StageKind::Citation => (false, Some("low"), 4096),
                StageKind::Explain => (false, Some("medium"), 3072),
                StageKind::Recipe | StageKind::Simulate | StageKind::Experiment => {
                    (false, Some("high"), 4096)
                }
                StageKind::Internalize | StageKind::Apply | StageKind::Validate => {
                    (false, Some("medium"), 2048)
                }
            },
        },
    };
    if !local_only {
        validate_reading_stage_effort(provider, model, effort)?;
    }
    Ok(ReadingStagePolicy {
        stage,
        provider,
        model: model.to_owned(),
        effort: effort.map(str::to_owned),
        max_output_tokens,
        local_only,
        display_name: display_name_for_model(model).to_owned(),
    })
}

/// Validates explicit effort bounds for reading-session stages.
/// Prevents automatic escalation to `xhigh`/`max` and forbids `none` on OpenAI.
pub fn validate_reading_stage_effort(
    provider: ProviderId,
    model: &str,
    effort: Option<&str>,
) -> Result<()> {
    match (provider, effort) {
        (ProviderId::Gemini, Some("minimal")) if model == crate::providers::gemini::HELIUM => {
            validate_thinking_level(model, effort)
        }
        (ProviderId::Gemini, Some("low" | "medium" | "high")) => {
            validate_thinking_level(model, effort)
        }
        (ProviderId::Gemini, Some("xhigh")) => Err(SasooError::InvalidInput(format!(
            "{} reading policy forbids automatic escalation to xhigh",
            display_name_for_model(model)
        ))),
        (ProviderId::OpenAi | ProviderId::Anthropic, Some("low" | "medium" | "high")) => Ok(()),
        (ProviderId::OpenAi, Some("none" | "xhigh" | "max")) => {
            Err(SasooError::InvalidInput(format!(
                "{} reading policy forbids none, xhigh, and max effort levels",
                display_name_for_model(model)
            )))
        }
        (_, None) => Err(SasooError::InvalidInput(
            "An explicit effort level is required for remote reading stages".into(),
        )),
        (_, Some(other)) => Err(SasooError::InvalidInput(format!(
            "Unsupported reading effort level for {}: {other}",
            display_name_for_model(model)
        ))),
    }
}

/// Validates that a `NewRequestSpec` complies with the frozen reading stage policy.
pub fn validate_reading_stage_request(
    stage: StageKind,
    settings: &ModelSettings,
    spec: &NewRequestSpec,
) -> Result<ReadingStagePolicy> {
    let policy = resolve_reading_stage(stage, settings)?;
    if policy.local_only {
        return Err(SasooError::Forbidden(format!(
            "Stage {} is local-only and cannot be sent to a remote provider",
            stage.as_str()
        )));
    }
    if spec.provider != policy.provider {
        return Err(SasooError::Forbidden(format!(
            "Cross-provider request rejected for active reading model {}",
            policy.model
        )));
    }
    if spec.model != policy.model {
        return Err(SasooError::InvalidInput(format!(
            "Model {} does not match active reading model {}",
            spec.model, policy.model
        )));
    }
    validate_reading_stage_effort(policy.provider, &policy.model, spec.effort.as_deref())?;
    if spec.effort != policy.effort {
        return Err(SasooError::InvalidInput(format!(
            "Effort {:?} does not match policy {:?} for stage {}",
            spec.effort,
            policy.effort,
            stage.as_str()
        )));
    }
    if spec
        .max_output_tokens
        .is_none_or(|n| n == 0 || n > policy.max_output_tokens)
    {
        return Err(SasooError::InvalidInput(format!(
            "max_output_tokens {:?} is outside policy bound 1..={} for stage {}",
            spec.max_output_tokens,
            policy.max_output_tokens,
            stage.as_str()
        )));
    }
    Ok(policy)
}

/// Strict reading-session pricing lookup bound to the session's active model.
/// Uses `pricing::standard_rates` directly and never falls back to `legacy_rates`.
pub fn reading_stage_rates(
    settings: &ModelSettings,
    model: &str,
    at: UtcMillis,
    tokens_in: u64,
) -> Result<PinnedRates> {
    let expected = active_reading_model(settings)?;
    if model != expected {
        return Err(SasooError::Unsupported(format!(
            "Model {model} is not approved for active reading model {expected}"
        )));
    }
    standard_rates(model, at, tokens_in)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::credentials::{
        CredentialManager, CredentialRepository, EncryptedSecretUpdate, KeyStore, KeyStoreFailure,
        SecretRecord,
    };
    use crate::types::KeyEpoch;
    use secrecy::SecretString;
    use std::sync::Arc;

    struct NoKeys;
    impl KeyStore for NoKeys {
        fn get_key(&self) -> std::result::Result<Option<SecretString>, KeyStoreFailure> {
            Ok(None)
        }
        fn set_key(&self, _key: &SecretString) -> std::result::Result<(), KeyStoreFailure> {
            Err(KeyStoreFailure::Unavailable)
        }
    }

    struct StaticRepo(std::collections::HashMap<ProviderId, String>);
    impl CredentialRepository for StaticRepo {
        fn authorize_write(&self) -> Result<()> {
            Ok(())
        }
        fn read(&self, provider: ProviderId) -> Result<SecretRecord> {
            Ok(SecretRecord {
                stored: self.0.get(&provider).cloned(),
                epoch: KeyEpoch(1),
            })
        }
        fn commit_batch(
            &self,
            _secrets: Vec<EncryptedSecretUpdate>,
            _settings: BTreeMap<String, String>,
        ) -> Result<Vec<(ProviderId, KeyEpoch)>> {
            Err(SasooError::Forbidden("read-only".into()))
        }
    }

    #[test]
    fn resolve_effective_model_settings_falls_back_to_available_provider_key() {
        let rows = BTreeMap::from([("ai_provider".into(), "openai".into())]);
        let creds = CredentialManager::new(
            Arc::new(NoKeys),
            Arc::new(StaticRepo(std::collections::HashMap::from([(
                ProviderId::Gemini,
                "gemini-plain-key".into(),
            )]))),
            None,
        );
        let resolved = resolve_effective_model_settings(&rows, &creds).unwrap();
        assert_eq!(resolved.ai_provider, ProviderId::Gemini);
        assert_eq!(resolved.image_provider, ProviderId::Gemini);

        let no_creds = CredentialManager::new(
            Arc::new(NoKeys),
            Arc::new(StaticRepo(std::collections::HashMap::new())),
            None,
        );
        let unchanged = resolve_effective_model_settings(&rows, &no_creds).unwrap();
        assert_eq!(unchanged.ai_provider, ProviderId::OpenAi);
    }

    #[test]
    fn anthropic_follows_helium_effort_and_borrows_an_image_provider() {
        let resolve = |image: &str, keys: &[ProviderId]| {
            let rows = BTreeMap::from([
                ("ai_provider".into(), "anthropic".into()),
                ("image_provider".into(), image.into()),
            ]);
            let keys = keys.iter().map(|p| (*p, "plain-key".into())).collect();
            let creds = CredentialManager::new(Arc::new(NoKeys), Arc::new(StaticRepo(keys)), None);
            resolve_effective_model_settings(&rows, &creds).unwrap()
        };
        use ProviderId::{Anthropic, Gemini, OpenAi};
        let settings = resolve("gemini", &[Anthropic, OpenAi, Gemini]);
        assert_eq!(settings.ai_provider, Anthropic);
        assert_eq!(settings.image_provider, Gemini);
        assert_eq!(
            resolve("gemini", &[Anthropic, OpenAi]).image_provider,
            OpenAi
        );
        assert_eq!(
            resolve("openai", &[Anthropic, Gemini]).image_provider,
            Gemini
        );
        assert_eq!(resolve("openai", &[Anthropic]).image_provider, OpenAi);
        assert_eq!(resolve("openai", &[Gemini]).ai_provider, Gemini);

        for (role, effort) in [
            ("naming", "low"),
            ("screening", "low"),
            ("recipe", "medium"),
            ("chat", "medium"),
            ("deep_dive", "high"),
        ] {
            let choice = resolve_role(role, &settings).unwrap();
            assert_eq!(choice.model, crate::providers::anthropic::MODEL);
            assert_eq!(choice.effort.as_deref(), Some(effort));
        }
        assert!(resolve_role_for_provider("image", Anthropic, &settings).is_err());
    }
}
