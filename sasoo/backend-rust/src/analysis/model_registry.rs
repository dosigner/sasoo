//! Provider x role model registry wired to persisted settings (`openai_model`,
//! `gemini_model`, `ai_provider`, `image_provider`) and frozen `ConfigInput`.
use crate::{
    analysis::{
        config::ConfigInput,
        stage::{ModelChoice, provider_name},
    },
    error::{Result, SasooError},
    http::settings::{
        ALLOWED_GEMINI_MODELS, ALLOWED_OPENAI_MODELS, DEFAULT_GEMINI_IMAGE_MODEL,
        DEFAULT_GEMINI_MODEL, DEFAULT_OPENAI_IMAGE_MODEL, DEFAULT_OPENAI_MODEL, SettingsDto,
        stored_model,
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
