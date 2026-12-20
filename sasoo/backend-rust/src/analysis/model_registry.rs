//! Provider x role model registry wired to persisted settings (`openai_model`,
//! `gemini_model`, `ai_provider`, `image_provider`) and frozen `ConfigInput`.
use crate::{
    analysis::{config::ConfigInput, stage::ModelChoice},
    error::{Result, SasooError},
    http::settings::{
        ALLOWED_GEMINI_MODELS, ALLOWED_OPENAI_MODELS, DEFAULT_GEMINI_IMAGE_MODEL,
        DEFAULT_GEMINI_MODEL, DEFAULT_OPENAI_IMAGE_MODEL, DEFAULT_OPENAI_MODEL, SettingsDto,
    },
    providers::gemini::validate_thinking_level,
    types::ProviderId,
};
use std::collections::{BTreeMap, BTreeSet};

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
    /// Absent keys fall back to current defaults; present unsupported values fail.
    pub fn from_stored_rows(rows: &BTreeMap<String, String>) -> Result<Self> {
        let ai_raw = rows
            .get("ai_provider")
            .map(String::as_str)
            .unwrap_or("openai");
        let ai_provider = parse_provider(ai_raw)?;
        let image_raw = rows
            .get("image_provider")
            .map(String::as_str)
            .unwrap_or(ai_raw);
        let image_provider = parse_provider(image_raw)?;
        let openai_model = rows
            .get("openai_model")
            .map(String::as_str)
            .unwrap_or(DEFAULT_OPENAI_MODEL);
        let gemini_model = rows
            .get("gemini_model")
            .map(String::as_str)
            .unwrap_or(DEFAULT_GEMINI_MODEL);
        Self::new(ai_provider, image_provider, openai_model, gemini_model)
    }
}

fn parse_provider(raw: &str) -> Result<ProviderId> {
    match raw {
        "openai" => Ok(ProviderId::OpenAi),
        "gemini" => Ok(ProviderId::Gemini),
        _ => Err(SasooError::InvalidInput(
            "provider must be 'openai' or 'gemini'.".into(),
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
