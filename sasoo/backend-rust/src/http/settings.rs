//! Legacy settings DTO mapping. Persistence and credential access are injected by the owner.
use crate::error::{Result, SasooError};
use crate::{
    storage::{
        credentials::{CredentialManager, SecretState, SecretUpdate},
        db::Db,
        paths::{Platform, usable_library_path},
    },
    types::{KeyEpoch, ProviderId},
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, sync::Arc};

pub const DEFAULT_GEMINI_IMAGE_MODEL: &str = "gemini-nano-banana-3";
pub const DEFAULT_GEMINI_MODEL: &str = crate::providers::gemini::HELIUM;
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-6-luna";
pub const DEFAULT_OPENAI_IMAGE_MODEL: &str = "gpt-image-2.6-flare";
pub const ALLOWED_OPENAI_MODELS: [&str; 2] = ["gpt-6-luna", "gpt-6.1-terra"];
pub const AI_PROVIDERS: [&str; 3] = ["openai", "gemini", "anthropic"];
pub const ALLOWED_GEMINI_MODELS: [&str; 3] =
    [DEFAULT_GEMINI_MODEL, "gemini-4-hydrogen", "gemini-4-neon"];

pub struct SettingsService {
    pub db: Db,
    pub credentials: Arc<CredentialManager>,
    pub library_setting_key: String,
    pub default_library: String,
    pub home: std::path::PathBuf,
    pub platform: Platform,
}

impl SettingsService {
    pub fn get_settings(&self) -> Result<SettingsDto> {
        let rows=self.db.blocking_call(|connection| {
            let mut query=connection.prepare("SELECT key,value FROM settings ORDER BY key").map_err(crate::storage::db::db_sql_error)?;
            let mut rows=BTreeMap::new();
            let values=query.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,Option<String>>(1)?))).map_err(crate::storage::db::db_sql_error)?;
            for value in values {
                let (key,value)=value.map_err(crate::storage::db::db_sql_error)?;
                if let Some(value)=value {rows.insert(key,value);} else if matches!(key.as_str(),"openai_api_key"|"gemini_api_key"|"anthropic_api_key") {
                    rows.insert(key,String::new());
                } else if matches!(key.as_str(),"openai_model"|"gemini_model"|"ai_provider"|"image_provider"|"image_quality"|"default_domain"|"auto_analyze"|"language"|"theme"|"max_concurrent_analyses"|"pdf_parser_mode"|"extraction_pipeline_version"|"pdf_visual_engine"|"research_context"|"default_explanation_level"|"research_areas"|"field_expertise"|"reading_experience"|"research_role") {
                    return Err(SasooError::InvalidInput("A stored setting is null and cannot be represented by the legacy response contract.".into()));
                }
            }
            Ok(rows)
        })?;
        let display = describe_secrets(&self.credentials)?;
        let library = rows
            .get(&self.library_setting_key)
            .and_then(|raw| usable_library_path(raw, &self.home, self.platform))
            .or_else(|| {
                rows.get("library_path")
                    .and_then(|raw| usable_library_path(raw, &self.home, self.platform))
            })
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.default_library.clone());
        settings_from_rows(&rows, &library, display)
    }

    pub fn update_settings(
        &self,
        patch: SettingsPatch,
        expected_epochs: &[(ProviderId, KeyEpoch)],
        validate_library: impl FnOnce(&str) -> Result<String>,
    ) -> Result<SettingsDto> {
        let prepared = prepare_settings_patch(patch, &self.library_setting_key, validate_library)?;
        persist(&self.credentials, prepared, expected_epochs)?;
        self.get_settings()
    }

    pub fn resolve_model_settings(&self) -> Result<crate::analysis::model_registry::ModelSettings> {
        let dto = self.get_settings()?;
        crate::analysis::model_registry::ModelSettings::from_settings_dto(&dto)
    }
}

fn describe_secrets(credentials: &CredentialManager) -> Result<SecretDisplay> {
    let openai = credentials.read_secret_state(ProviderId::OpenAi)?;
    let gemini = credentials.read_secret_state(ProviderId::Gemini)?;
    let anthropic = credentials.read_secret_state(ProviderId::Anthropic)?;
    let describe = |state: SecretState| -> (String, bool, bool) {
        match state {
            SecretState::Missing => (String::new(), false, false),
            SecretState::Unreadable => (String::new(), true, false),
            SecretState::Readable(secret) => (
                mask_api_key(secret.expose_secret()),
                false,
                !secret.expose_secret().trim().is_empty(),
            ),
        }
    };
    let (openai_masked, openai_unreadable, openai_available) = describe(openai);
    let (gemini_masked, gemini_unreadable, gemini_available) = describe(gemini);
    let (anthropic_masked, anthropic_unreadable, anthropic_available) = describe(anthropic);
    let display = SecretDisplay {
        openai_masked,
        openai_unreadable,
        openai_available,
        gemini_masked,
        gemini_unreadable,
        gemini_available,
        anthropic_masked,
        anthropic_unreadable,
        anthropic_available,
    };
    Ok(display)
}

fn persist(
    credentials: &CredentialManager,
    mut prepared: PreparedSettingsPatch,
    expected_epochs: &[(ProviderId, KeyEpoch)],
) -> Result<()> {
    let mut secrets = Vec::new();
    for (key, value) in prepared.secret_updates {
        prepared.stored_updates.remove(&key);
        let provider = match key.as_str() {
            "openai_api_key" => ProviderId::OpenAi,
            "anthropic_api_key" => ProviderId::Anthropic,
            _ => ProviderId::Gemini,
        };
        let expected = expected_epochs
            .iter()
            .find_map(|(candidate, epoch)| (*candidate == provider).then_some(*epoch))
            .ok_or_else(|| {
                SasooError::Conflict(
                    "A credential epoch is required before updating an API key.".into(),
                )
            })?;
        let update = match value {
            Some(value) => SecretUpdate::Set {
                provider,
                value: SecretString::from(value),
            },
            None => SecretUpdate::Clear { provider },
        };
        secrets.push((update, expected));
    }
    credentials.apply_settings_update(secrets, prepared.stored_updates)?;
    Ok(())
}

/// One row of the Home topic map. Papers match by name or keyword.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResearchTopic {
    pub name: String,
    #[serde(default)]
    pub keywords: Vec<String>,
}

#[derive(Default, Deserialize)]
pub struct SettingsPatch {
    pub openai_model: Option<String>,
    pub gemini_model: Option<String>,
    pub gemini_api_key: Option<String>,
    pub openai_api_key: Option<String>,
    pub anthropic_api_key: Option<String>,
    pub ai_provider: Option<String>,
    pub image_provider: Option<String>,
    pub image_quality: Option<String>,
    pub library_path: Option<String>,
    pub default_domain: Option<String>,
    pub auto_analyze: Option<bool>,
    pub language: Option<String>,
    pub theme: Option<String>,
    pub max_concurrent_analyses: Option<i64>,
    pub pdf_parser_mode: Option<String>,
    pub extraction_pipeline_version: Option<String>,
    pub pdf_visual_engine: Option<String>,
    pub research_context: Option<String>,
    pub default_explanation_level: Option<String>,
    pub research_areas: Option<Vec<String>>,
    pub field_expertise: Option<String>,
    pub reading_experience: Option<String>,
    pub research_role: Option<String>,
    pub research_topics: Option<Vec<ResearchTopic>>,
    pub agent_overrides: Option<BTreeMap<String, BTreeMap<String, String>>>,
}

// This value may hold secrets. Debug output contains only counts.
pub struct PreparedSettingsPatch {
    pub stored_updates: BTreeMap<String, String>,
    pub secret_updates: BTreeMap<String, Option<String>>,
    pub library_path: Option<String>,
}
impl fmt::Debug for PreparedSettingsPatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedSettingsPatch")
            .field("stored_count", &self.stored_updates.len())
            .field("secret_count", &self.secret_updates.len())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
pub struct SecretDisplay {
    pub openai_masked: String,
    pub gemini_masked: String,
    pub openai_unreadable: bool,
    pub gemini_unreadable: bool,
    pub openai_available: bool,
    pub gemini_available: bool,
    pub anthropic_masked: String,
    pub anthropic_unreadable: bool,
    pub anthropic_available: bool,
}

#[derive(Serialize)]
pub struct SettingsDto {
    pub openai_model: String,
    pub gemini_model: String,
    pub gemini_api_key: String,
    pub gemini_key_unreadable: bool,
    pub openai_api_key: String,
    pub openai_key_unreadable: bool,
    pub anthropic_api_key: String,
    pub anthropic_key_unreadable: bool,
    pub ai_provider: String,
    pub active_provider: Option<String>,
    pub switched_to: Option<String>,
    pub image_provider: String,
    pub image_quality: String,
    pub library_path: String,
    pub default_domain: String,
    pub auto_analyze: bool,
    pub language: String,
    pub theme: String,
    pub max_concurrent_analyses: i64,
    pub pdf_parser_mode: String,
    pub extraction_pipeline_version: String,
    pub pdf_visual_engine: String,
    pub research_context: String,
    pub default_explanation_level: String,
    pub research_areas: Vec<String>,
    pub field_expertise: String,
    pub reading_experience: String,
    pub research_role: String,
    pub research_topics: Vec<ResearchTopic>,
}

pub fn mask_api_key(key: &str) -> String {
    let length = key.chars().count();
    if length == 0 {
        String::new()
    } else if length < 16 {
        "***".into()
    } else {
        let start: String = key.chars().take(8).collect();
        let end: String = key.chars().skip(length - 4).collect();
        format!("{start}...{end}")
    }
}

pub fn parse_research_areas(raw: &str) -> Vec<String> {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .take(3)
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn parse_research_topics(raw: &str) -> Vec<ResearchTopic> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn checked_research_topics(topics: Vec<ResearchTopic>) -> Result<Vec<ResearchTopic>> {
    let fits = |text: &str| !text.is_empty() && text.chars().count() <= 60;
    let topics: Vec<_> = topics
        .into_iter()
        .map(|topic| ResearchTopic {
            name: topic.name.trim().to_owned(),
            keywords: topic
                .keywords
                .iter()
                .map(|word| word.trim().to_owned())
                .collect(),
        })
        .collect();
    if topics.len() > 8
        || topics.iter().any(|topic| {
            !fits(&topic.name)
                || topic.keywords.len() > 30
                || topic.keywords.iter().any(|word| !fits(word))
        })
    {
        return Err(SasooError::InvalidInput(
            "research_topics allows 8 topics, 30 keywords each, 60 characters each.".into(),
        ));
    }
    Ok(topics)
}

pub fn effective_provider(
    stored: Option<&str>,
    has_openai: bool,
    has_gemini: bool,
    has_anthropic: bool,
) -> Option<&'static str> {
    match stored {
        Some("anthropic") if has_anthropic => Some("anthropic"),
        Some("openai") if has_openai => Some("openai"),
        Some("gemini") if has_gemini => Some("gemini"),
        _ if has_openai => Some("openai"),
        _ if has_gemini => Some("gemini"),
        _ if has_anthropic => Some("anthropic"),
        _ => None,
    }
}

fn allowed(value: &str, values: &[&str], message: &str) -> Result<()> {
    if values.contains(&value) {
        Ok(())
    } else {
        Err(SasooError::InvalidInput(message.into()))
    }
}

fn legacy_json_areas(values: &[String]) -> String {
    let encoded = values
        .iter()
        .take(3)
        .map(|value| {
            let quoted = serde_json::to_string(value).expect("a string can be JSON encoded");
            let mut output = String::new();
            for ch in quoted.chars() {
                if ch <= '\u{7e}' {
                    output.push(ch)
                } else {
                    let mut units = [0u16; 2];
                    for unit in ch.encode_utf16(&mut units) {
                        output.push_str(&format!("\\u{unit:04x}"));
                    }
                }
            }
            output
        })
        .collect::<Vec<_>>();
    format!("[{}]", encoded.join(", "))
}

/// Prepare all changes before writing. The caller encrypts secrets and commits once.
pub fn prepare_settings_patch(
    patch: SettingsPatch,
    library_setting_key: &str,
    validate_library: impl FnOnce(&str) -> Result<String>,
) -> Result<PreparedSettingsPatch> {
    let mut values = BTreeMap::new();
    macro_rules! put {
        ($field:ident) => {
            if let Some(value) = patch.$field {
                values.insert(stringify!($field).to_owned(), value);
            }
        };
    }
    put!(openai_model);
    put!(gemini_model);
    put!(gemini_api_key);
    put!(openai_api_key);
    put!(anthropic_api_key);
    put!(ai_provider);
    put!(image_provider);
    put!(image_quality);
    put!(default_domain);
    put!(language);
    put!(theme);
    put!(pdf_parser_mode);
    put!(extraction_pipeline_version);
    put!(pdf_visual_engine);
    put!(research_context);
    put!(default_explanation_level);
    put!(field_expertise);
    put!(reading_experience);
    put!(research_role);
    if let Some(overrides) = patch.agent_overrides {
        for (agent, stages) in &overrides {
            if agent.is_empty()
                || !agent
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || stages
                    .keys()
                    .any(|stage| !matches!(stage.as_str(), "visual" | "recipe" | "deep_dive"))
            {
                return Err(SasooError::InvalidInput(
                    "Invalid agent or prompt stage.".into(),
                ));
            }
        }
        values.insert(
            "agent_overrides".into(),
            serde_json::to_string(&overrides)
                .map_err(|_| SasooError::InvalidInput("Invalid agent overrides.".into()))?,
        );
    }
    if let Some(value) = patch.auto_analyze {
        values.insert("auto_analyze".into(), value.to_string());
    }
    if let Some(value) = patch.max_concurrent_analyses {
        values.insert("max_concurrent_analyses".into(), value.to_string());
    }
    if let Some(value) = patch.research_areas {
        values.insert("research_areas".into(), legacy_json_areas(&value));
    }
    if let Some(value) = patch.research_topics {
        values.insert(
            "research_topics".into(),
            serde_json::to_string(&checked_research_topics(value)?)
                .map_err(|_| SasooError::InvalidInput("Invalid research topics.".into()))?,
        );
    }
    if values.is_empty() && patch.library_path.is_none() {
        return Err(SasooError::InvalidInput("No settings to update.".into()));
    }
    let library_path = patch
        .library_path
        .as_deref()
        .map(validate_library)
        .transpose()?;
    if let Some(value) = values.get("openai_model") {
        allowed(value, &ALLOWED_OPENAI_MODELS, "openai_model is invalid.")?;
    }
    if let Some(value) = values.get("gemini_model") {
        allowed(value, &ALLOWED_GEMINI_MODELS, "gemini_model is invalid.")?;
    }
    if let Some(value) = values.get("ai_provider") {
        allowed(value, &AI_PROVIDERS, "ai_provider is invalid.")?;
    }
    if let Some(value) = values.get("image_provider") {
        allowed(
            value,
            &["openai", "gemini"],
            "image_provider must be 'openai' or 'gemini'.",
        )?;
    }
    if let Some(value) = values.get("image_quality") {
        allowed(
            value,
            &["low", "medium", "high"],
            "image_quality is invalid.",
        )?;
    }
    if let Some(value) = values.get("default_domain") {
        allowed(
            value,
            &["optics", "bio", "ai_ml", "ee", "general"],
            "default_domain is invalid.",
        )?;
    }
    if let Some(value) = values.get("pdf_parser_mode") {
        allowed(
            value,
            &["java"],
            "Slim build supports only 'java' for pdf_parser_mode.",
        )?;
    }
    if let Some(value) = values.get("extraction_pipeline_version") {
        allowed(
            value,
            &["resolver_v1"],
            "extraction_pipeline_version must be 'resolver_v1'.",
        )?;
    }
    if let Some(value) = values.get("pdf_visual_engine") {
        allowed(
            value,
            &["gemini", "odl"],
            "pdf_visual_engine must be 'gemini' or 'odl'.",
        )?;
    }
    // Anthropic has no image model, so the stored image provider stays.
    if let Some(provider) = values
        .get("ai_provider")
        .filter(|provider| *provider != "anthropic")
        .cloned()
    {
        values.insert("image_provider".into(), provider);
    }
    let mut secret_updates = BTreeMap::new();
    for key in ["gemini_api_key", "openai_api_key", "anthropic_api_key"] {
        if let Some(value) = values.remove(key)
            && value != "***"
            && !value.contains("...")
        {
            secret_updates.insert(
                key.to_owned(),
                if value.is_empty() { None } else { Some(value) },
            );
        }
    }
    for (key, value) in &secret_updates {
        if value.is_none() {
            values.insert(key.clone(), String::new());
        }
    }
    if let Some(path) = &library_path {
        values.insert(library_setting_key.into(), path.clone());
    }
    Ok(PreparedSettingsPatch {
        stored_updates: values,
        secret_updates,
        library_path,
    })
}

/// A saved model that this version no longer offers counts as not saved.
/// v0.6.7 and earlier saved a Gemini model name at every start, so rejecting it locks users out.
pub(crate) fn stored_model<'a>(
    rows: &'a BTreeMap<String, String>,
    key: &str,
    offered: &[&str],
    default: &'a str,
) -> &'a str {
    rows.get(key)
        .map(String::as_str)
        .filter(|model| offered.contains(model))
        .unwrap_or(default)
}

/// Map stored metadata and already-masked credential state to the legacy response.
pub fn settings_from_rows(
    rows: &BTreeMap<String, String>,
    resolved_library: &str,
    secrets: SecretDisplay,
) -> Result<SettingsDto> {
    let get =
        |key: &str, default: &str| rows.get(key).cloned().unwrap_or_else(|| default.to_owned());
    let stored = get("ai_provider", "openai");
    let active = effective_provider(
        Some(&stored),
        secrets.openai_available,
        secrets.gemini_available,
        secrets.anthropic_available,
    )
    .map(str::to_owned);
    let switched = if AI_PROVIDERS.contains(&stored.as_str())
        && active.as_deref().is_some_and(|value| value != stored)
    {
        active.clone()
    } else {
        None
    };
    let concurrent = get("max_concurrent_analyses", "3")
        .trim()
        .parse::<i64>()
        .map_err(|_| {
            SasooError::InvalidInput("Stored max_concurrent_analyses is invalid.".into())
        })?;
    let openai_model = stored_model(
        rows,
        "openai_model",
        &ALLOWED_OPENAI_MODELS,
        DEFAULT_OPENAI_MODEL,
    )
    .to_owned();
    let gemini_model = stored_model(
        rows,
        "gemini_model",
        &ALLOWED_GEMINI_MODELS,
        DEFAULT_GEMINI_MODEL,
    )
    .to_owned();
    let pipeline = get("extraction_pipeline_version", "resolver_v1");
    Ok(SettingsDto {
        openai_model,
        gemini_model,
        gemini_api_key: secrets.gemini_masked,
        gemini_key_unreadable: secrets.gemini_unreadable,
        openai_api_key: secrets.openai_masked,
        openai_key_unreadable: secrets.openai_unreadable,
        anthropic_api_key: secrets.anthropic_masked,
        anthropic_key_unreadable: secrets.anthropic_unreadable,
        ai_provider: if AI_PROVIDERS.contains(&stored.as_str()) {
            stored
        } else {
            "openai".into()
        },
        active_provider: active,
        switched_to: switched,
        image_provider: get("image_provider", "openai"),
        image_quality: get("image_quality", "high"),
        library_path: resolved_library.into(),
        default_domain: get("default_domain", "optics"),
        auto_analyze: get("auto_analyze", "true").to_lowercase() == "true",
        language: get("language", "ko"),
        theme: get("theme", "light"),
        max_concurrent_analyses: concurrent,
        pdf_parser_mode: "java".into(),
        extraction_pipeline_version: if pipeline == "legacy" {
            "resolver_v1".into()
        } else {
            pipeline
        },
        pdf_visual_engine: get("pdf_visual_engine", "gemini"),
        research_context: get("research_context", ""),
        default_explanation_level: get("default_explanation_level", "masters"),
        research_areas: parse_research_areas(&get("research_areas", "[]")),
        field_expertise: get("field_expertise", "major"),
        reading_experience: get("reading_experience", "regular"),
        research_role: get("research_role", "grad_student"),
        research_topics: parse_research_topics(&get("research_topics", "[]")),
    })
}

#[cfg(feature = "pdf-xberg-native")]
pub(crate) use development::dispatch;

#[cfg(feature = "pdf-xberg-native")]
mod development {
    use super::*;
    use crate::{
        http::library::LibraryReader,
        storage::{
            credentials::{KeyStore, OsKeyStore},
            paths::{checked_library_dir, clean_path_string},
            settings::development::Snapshot,
        },
    };
    use axum::{
        Json,
        body::{Body, to_bytes},
        extract::Request,
        http::{Method, StatusCode},
        response::{IntoResponse, Response},
    };
    use serde_json::{Value, json};
    use std::path::Path;

    #[derive(Default, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Epochs {
        openai: Option<i64>,
        gemini: Option<i64>,
        anthropic: Option<i64>,
    }

    #[derive(Deserialize)]
    struct Update {
        settings_revision: Option<i64>,
        #[serde(default)]
        credential_epochs: Epochs,
        #[serde(flatten)]
        patch: SettingsPatch,
    }

    fn settings_with_mode(
        db: &Db,
        root: &Path,
        library_root: &Path,
        production: bool,
        update: Option<Update>,
        keys: Arc<dyn KeyStore>,
    ) -> Result<Value> {
        let library = clean_path_string(library_root);
        let mut snapshot = Arc::new(Snapshot::load(db)?);
        if let Some(request) = update {
            if request
                .settings_revision
                .is_some_and(|v| v != snapshot.revision)
                || request
                    .credential_epochs
                    .openai
                    .is_some_and(|v| v != snapshot.epochs[0].1.0)
                || request
                    .credential_epochs
                    .gemini
                    .is_some_and(|v| v != snapshot.epochs[1].1.0)
                || request
                    .credential_epochs
                    .anthropic
                    .is_some_and(|v| v != snapshot.epochs[2].1.0)
            {
                return Err(SasooError::Conflict(
                    "Settings changed. Reload settings and try again.".into(),
                ));
            }
            let platform = crate::storage::paths::host_platform();
            let setting_key = if production {
                platform.setting_key()
            } else {
                "library_path"
            };
            let mut patch = prepare_settings_patch(request.patch, setting_key, |raw| {
                if production {
                    checked_library_dir(raw)
                } else {
                    if raw != library {
                        return Err(SasooError::InvalidInput(
                            "The development library is fixed to its isolated root.".into(),
                        ));
                    }
                    Ok(library.clone())
                }
            })?;
            if production {
                if let Some(updated) = patch.library_path.clone() {
                    patch.stored_updates.insert("library_path".into(), updated);
                }
            } else {
                // The desktop form always echoes the path. It cannot redirect a running server.
                patch.stored_updates.remove("library_path");
            }
            let manager = if production {
                CredentialManager::new(keys.clone(), snapshot.clone(), Some(root))
                    .with_legacy_read_only(root)
            } else {
                CredentialManager::new(keys.clone(), snapshot.clone(), Some(root))
            };
            // Fail before committing unrelated settings if a saved key cannot be accessed.
            for (name, provider) in [
                ("openai_api_key", ProviderId::OpenAi),
                ("gemini_api_key", ProviderId::Gemini),
                ("anthropic_api_key", ProviderId::Anthropic),
            ] {
                if !patch.secret_updates.contains_key(name) {
                    manager.read_secret_state(provider)?;
                }
            }
            persist(&manager, patch, &snapshot.epochs)?;
            snapshot = Arc::new(Snapshot::load(db)?);
        }
        let manager = if production {
            CredentialManager::new(keys, snapshot.clone(), Some(root)).with_legacy_read_only(root)
        } else {
            CredentialManager::new(keys, snapshot.clone(), Some(root))
        };
        let configured_library = if production {
            let platform = crate::storage::paths::host_platform();
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(std::path::PathBuf::from);
            home.and_then(|home| {
                snapshot
                    .rows
                    .get(platform.setting_key())
                    .or_else(|| snapshot.rows.get("library_path"))
                    .and_then(|raw| {
                        crate::storage::paths::usable_library_path(raw, &home, platform)
                    })
                    .map(|p| clean_path_string(&p))
            })
            .unwrap_or_else(|| library.clone())
        } else {
            library.clone()
        };
        let dto = settings_from_rows(
            &snapshot.rows,
            &configured_library,
            describe_secrets(&manager)?,
        )?;
        let mut response = serde_json::to_value(dto)
            .map_err(|_| SasooError::Internal("Cannot encode settings.".into()))?;
        response["active_library_path"] = json!(library);
        response["library_restart_required"] = json!(configured_library != library);
        let overrides = snapshot
            .rows
            .get("agent_overrides")
            .map(|raw| serde_json::from_str::<BTreeMap<String, BTreeMap<String, String>>>(raw))
            .transpose()
            .map_err(|_| SasooError::Incomplete("Stored agent overrides are invalid.".into()))?
            .unwrap_or_default();
        response["agent_overrides"] = json!(overrides);
        response["settings_revision"] = json!(snapshot.revision);
        response["credential_epochs"] = json!({"openai":snapshot.epochs[0].1.0,"gemini":snapshot.epochs[1].1.0,"anthropic":snapshot.epochs[2].1.0});
        response["backend_mode"] = json!(if production {
            "rust"
        } else {
            "rust-development"
        });
        response["credentials_access"] = json!("os_key_store");
        response["generation_supported"] = json!(true);
        response["interactive_supported"] = json!(true);
        response["mutation_supported"] = json!(true);
        response["upload_analysis_supported"] = json!(true);
        Ok(response)
    }

    #[cfg(test)]
    fn settings(
        db: &Db,
        root: &Path,
        update: Option<Update>,
        keys: Arc<dyn KeyStore>,
    ) -> Result<Value> {
        settings_with_mode(db, root, &root.join("library"), false, update, keys)
    }

    pub(crate) async fn dispatch(
        reader: &LibraryReader,
        path: &str,
        req: &mut Request,
    ) -> Option<Response> {
        if path != "/api/settings"
            || !reader.supports_mutation()
            || !matches!(*req.method(), Method::GET | Method::PUT)
        {
            return None;
        }
        let update = if req.method() == Method::PUT {
            let body = std::mem::replace(req.body_mut(), Body::empty());
            let Ok(bytes) = to_bytes(body, 1024 * 1024).await else {
                return Some(StatusCode::PAYLOAD_TOO_LARGE.into_response());
            };
            let invalid = || {
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({"detail":"Invalid settings."})),
                )
                    .into_response()
            };
            let Ok(update) = serde_json::from_slice::<Update>(&bytes) else {
                return Some(invalid());
            };
            let patch = &update.patch;
            if patch
                .ai_provider
                .as_deref()
                .is_some_and(|v| !AI_PROVIDERS.contains(&v))
                || patch
                    .image_provider
                    .as_deref()
                    .is_some_and(|v| !matches!(v, "openai" | "gemini"))
                || patch
                    .image_quality
                    .as_deref()
                    .is_some_and(|v| !matches!(v, "low" | "medium" | "high"))
                || patch
                    .default_domain
                    .as_deref()
                    .is_some_and(|v| !matches!(v, "optics" | "bio" | "ai_ml" | "ee" | "general"))
            {
                return Some(invalid());
            }
            Some(update)
        } else {
            None
        };
        let db = reader.db.clone();
        let root = reader.root.clone();
        let library_root = reader
            .assets
            .search_roots
            .first()
            .cloned()
            .unwrap_or_else(|| root.join("library"));
        let production = reader.production;
        let result = tokio::task::spawn_blocking(move || {
            settings_with_mode(
                &db,
                &root,
                &library_root,
                production,
                update,
                Arc::new(OsKeyStore),
            )
        })
        .await;
        let (status, detail) = match result {
            Ok(Ok(value)) => return Some(Json(value).into_response()),
            Ok(Err(SasooError::InvalidInput(message))) => (StatusCode::BAD_REQUEST, message),
            Ok(Err(SasooError::Conflict(message) | SasooError::StorageBusy(message))) => {
                (StatusCode::CONFLICT, message)
            }
            Ok(Err(SasooError::CredentialUnavailable(message))) => {
                (StatusCode::SERVICE_UNAVAILABLE, message)
            }
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Settings request failed.".into(),
            ),
        };
        Some((status, Json(json!({"detail":detail}))).into_response())
    }

    #[cfg(test)]
    mod tests {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/settings_mutations.rs"
        ));
    }
}
