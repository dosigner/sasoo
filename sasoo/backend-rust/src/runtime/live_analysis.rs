//! Bind one explicitly approved development run to a native extraction.
use super::synthetic_server::{Fixture, child_dir, read_file};
use crate::{
    analysis::config::{ConfigInput, resolve_config},
    error::{Result, SasooError},
    pdf::{
        DocumentArtifact,
        artifacts::{VersionReceipt, full_text, page_text, read_bounded},
    },
    types::{PaperId, ProviderId},
};
use rusqlite::{OptionalExtension, params};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

pub(super) const APPROVAL: &str = "development_analysis_approval";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    approval_id: Uuid,
    config: ConfigInput,
    max_requests: u32,
    max_usd: String,
    max_output_tokens: u32,
}

fn invalid() -> SasooError {
    SasooError::BudgetBlocked("Invalid or mismatched live analysis approval".into())
}

fn paper_analysis_overrides(
    db: &crate::storage::db::Db,
    paper: PaperId,
) -> Result<(Option<Value>, Option<String>)> {
    db.blocking_call(move |conn| {
        let has_papers: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='papers')",
                [],
                |row| row.get(0),
            )
            .map_err(crate::storage::db::db_sql_error)?;
        if !has_papers {
            return Ok((None, None));
        }
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT analysis_focus, explanation_level FROM papers WHERE id = ?1",
                params![paper.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(crate::storage::db::db_sql_error)?;
        let Some((raw_focus, raw_level)) = row else {
            return Ok((None, None));
        };
        let focus = raw_focus
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|value| {
                let mut chips: Vec<String> = Vec::new();
                if let Some(items) = value.get("chips").and_then(Value::as_array) {
                    for item in items {
                        if let Some(key) = item.as_str().map(str::trim)
                            && matches!(
                                key,
                                "reproduction"
                                    | "contribution"
                                    | "limitations"
                                    | "theory"
                                    | "related_work"
                            )
                            && !chips.iter().any(|existing| existing == key)
                        {
                            chips.push(key.to_owned());
                        }
                    }
                }
                let note: String = value
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("")
                    .chars()
                    .take(2000)
                    .collect();
                if chips.is_empty() && note.is_empty() {
                    None
                } else {
                    Some(json!({ "chips": chips, "note": note }))
                }
            });
        let level = raw_level
            .as_deref()
            .map(str::trim)
            .filter(|s| {
                matches!(
                    *s,
                    "elementary" | "middle" | "high" | "undergrad" | "masters" | "phd"
                )
            })
            .map(str::to_owned);
        Ok((focus, level))
    })
}

pub(super) fn prepare(
    db: &crate::storage::db::Db,
    root: &Path,
    paper: PaperId,
    path: &Path,
    receipt: &VersionReceipt,
    document: &DocumentArtifact,
) -> Result<Option<Fixture>> {
    if !root.join("live-analysis").try_exists()? {
        return Ok(None);
    }
    let directory = child_dir(root, "live-analysis", false)?;
    let name = format!("{}.json", receipt.source_sha256);
    if !directory.join(&name).try_exists()? {
        return Ok(None);
    }
    let raw = read_file(&directory, &name, 1024 * 1024)?;
    let approval: Approval = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    let mut input = approval.config;
    let provider = *input.provider_roles.get("visual").ok_or_else(invalid)?;
    check_roles(&input, provider)?;
    let (model, context, output, input_price, output_price) =
        super::validation_input::development_model(provider);
    let (uploads, polls) = match provider {
        ProviderId::OpenAi => (0, 0),
        ProviderId::Gemini => (2, approval.max_requests.saturating_sub(8).min(12)),
    };
    if approval.approval_id.is_nil()
        || (input.secret_refs.len() > 1 && approval.max_output_tokens > 65_536)
        || !(6 + uploads + polls..=100).contains(&approval.max_requests)
        || (provider == ProviderId::Gemini && polls == 0)
        || !(24_000..=output).contains(&approval.max_output_tokens)
        || approval.max_usd.parse::<Decimal>().map_err(|_| invalid())? <= Decimal::ZERO
        || input.pdf_identity.source_sha256 != document.source_sha256
    {
        return Err(invalid());
    }
    let text = full_text(&page_text(document));
    if text.trim().is_empty() {
        return Err(SasooError::InvalidInput(
            "Live analysis requires extracted text".into(),
        ));
    }
    let pdf = read_bounded(path, 50_000_000)?;
    if Sha256::digest(&pdf).as_slice() != document.source_sha256 {
        return Err(invalid());
    }
    let serialized = serde_json::to_vec(document).map_err(|_| invalid())?;
    input.profile = crate::analysis::agents::reader_settings(db)?;
    let (paper_focus, paper_level) = paper_analysis_overrides(db, paper)?;
    if let Some(focus) = paper_focus {
        input.focus = focus;
    }
    if let Some(level) = paper_level
        && let Some(profile) = input.profile.as_object_mut()
    {
        profile.insert("explanation_level".into(), json!(level));
    }
    input.frozen_agent_catalog = crate::analysis::agents::catalog(root)?
        .into_values()
        .map(|entry| entry.frozen)
        .collect();
    input.agent_selection_policy_version = crate::analysis::agents::DEVELOPMENT_POLICY.into();
    input.raw_agent_hash = None;
    input.pdf_identity.engine = document.engine.name.clone();
    input.pdf_identity.engine_revision = document.engine.revision.clone().ok_or_else(invalid)?;
    input.pdf_identity.options_hash = document.extraction_options_sha256.ok_or_else(invalid)?;
    input.limits.remove("synthetic_pdf_input");
    input.limits.insert("single_attempt".into(), 1);
    input
        .prompt_schema_hashes
        .insert(APPROVAL.into(), Sha256::digest(&raw).into());
    let config = resolve_config(&input)?;
    let manifest = serde_json::json!({
        "approval_ref": approval.approval_id,
        "source_sha256": receipt.source_sha256,
        "text_sha256": format!("{:x}", Sha256::digest(text.as_bytes())),
        "document_sha256": format!("{:x}", Sha256::digest(&serialized)),
        "config_sha256": super::validation_input::hex(&config.sha256()),
        "provider": provider, "model": model, "max_requests": approval.max_requests,
        "max_input_tokens": context, "max_output_tokens": approval.max_output_tokens,
        "input_usd_per_million": input_price, "output_usd_per_million": output_price,
        "max_usd": approval.max_usd, "max_upload_requests": uploads, "max_poll_requests": polls
    });
    Ok(Some(Fixture {
        config,
        extraction_version: receipt.version.clone(),
        files: vec![
            (
                "manifest.json".into(),
                serde_json::to_vec(&manifest).map_err(|_| invalid())?,
            ),
            ("source.pdf".into(), pdf),
            ("document.json".into(), serialized),
            ("full_text.txt".into(), text.into_bytes()),
        ],
    }))
}

fn check_roles(input: &ConfigInput, main: ProviderId) -> Result<()> {
    let roles = [
        "screening",
        "citation",
        "visual",
        "recipe",
        "deep_dive",
        "synthesis",
    ];
    if input.provider_roles.len() != roles.len()
        || input.models.len() != roles.len()
        || input
            .secret_refs
            .iter()
            .any(|r| r.epoch.0 <= 0 || !input.provider_roles.values().any(|p| *p == r.provider))
    {
        return Err(invalid());
    }
    for role in roles {
        let provider = *input.provider_roles.get(role).ok_or_else(invalid)?;
        let model = super::validation_input::development_model(provider).0;
        if input.models.get(role).map(String::as_str) != Some(model)
            || (matches!(role, "visual" | "recipe" | "synthesis") && provider != main)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn verify_approval(
    dir: &Path,
    frozen: &ConfigInput,
    manifest: &super::validation_input::Manifest,
) -> Result<()> {
    let raw = read_file(dir, "approval.json", 1024 * 1024)?;
    let approval: Approval = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    let expected: [u8; 32] = Sha256::digest(&raw).into();
    if frozen.prompt_schema_hashes.get(APPROVAL) != Some(&expected)
        || approval.approval_id.to_string() != manifest.approval_ref
        || approval.max_requests != manifest.max_requests
        || approval.max_output_tokens != manifest.max_output_tokens
        || approval.max_usd != manifest.max_usd
        || approval.config.pdf_identity.source_sha256 != frozen.pdf_identity.source_sha256
        || approval.config.secret_refs != frozen.secret_refs
        || approval.config.provider_roles != frozen.provider_roles
        || approval.config.models != frozen.models
        || manifest.model != super::validation_input::development_model(manifest.provider).0
    {
        return Err(invalid());
    }
    check_roles(frozen, manifest.provider)
}
