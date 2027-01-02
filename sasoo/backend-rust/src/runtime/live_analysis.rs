//! Bind one explicitly approved development run to a native extraction.
use super::synthetic_server::{Fixture, child_dir, read_file};
use crate::{
    analysis::config::{ConfigInput, resolve_config},
    error::{Result, SasooError},
    pdf::{
        DocumentArtifact,
        artifacts::{VersionReceipt, full_text, page_text, read_bounded},
    },
    providers::anthropic,
    types::{PaperId, ProviderId},
};
use rust_decimal::Decimal;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

pub(super) const APPROVAL: &str = "development_analysis_approval";
pub(super) const PRODUCTION_POLICY: &str = "production_runtime_policy";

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
        ProviderId::OpenAi | ProviderId::Anthropic => (0, 0),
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
    super::development::apply_paper_analysis_options(db, paper, &mut input)?;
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
    crate::analysis::visualization::enable(&mut input.limits);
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

/// Only Anthropic has this limit. Other providers keep their own.
fn check_pdf_limit(provider: ProviderId, bytes: usize, pages: usize) -> Result<()> {
    if provider == ProviderId::Anthropic
        && (bytes > anthropic::MAX_PDF_BYTES || pages > anthropic::MAX_PDF_PAGES)
    {
        return Err(SasooError::InvalidInput(
            "Anthropic은 23MB, 600쪽 이하의 PDF만 분석할 수 있습니다. 설정에서 다른 AI 공급사를 선택해 주세요."
                .into(),
        ));
    }
    Ok(())
}

pub(super) fn prepare_production(
    db: &crate::storage::db::Db,
    root: &Path,
    paper: PaperId,
    path: &Path,
    receipt: &VersionReceipt,
    document: &DocumentArtifact,
) -> Result<Fixture> {
    use crate::{
        analysis::model_registry::{CORE_ANALYSIS_ROLES, apply_role_registry},
        storage::{
            credentials::{CredentialManager, OsKeyStore},
            settings::read_settings,
        },
        types::SecretRef,
    };
    use std::{collections::BTreeMap, sync::Arc};

    let rows = read_settings(db)?;
    let credentials = CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root)
        .with_legacy_read_only(root);
    let model_settings =
        crate::analysis::model_registry::resolve_effective_model_settings(&rows, &credentials)?;
    let provider = model_settings.ai_provider;
    if credentials.read_secret(provider)?.is_none() {
        return Err(SasooError::CredentialUnavailable(
            "선택한 AI 공급사의 API 키가 설정되지 않았습니다. 설정에서 API 키를 입력해 주세요."
                .into(),
        ));
    }
    db.blocking_call(|conn| {
        super::ledger::check_monthly_budget_tx(conn, rust_decimal::Decimal::ZERO)
    })?;
    let epoch = credentials.epoch(provider)?;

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
    check_pdf_limit(provider, pdf.len(), page_text(document).len())?;
    let serialized = serde_json::to_vec(document).map_err(|_| invalid())?;

    let mut input = ConfigInput {
        schema_version: 1,
        provider_roles: BTreeMap::new(),
        models: BTreeMap::new(),
        efforts: BTreeMap::new(),
        prompt_schema_hashes: BTreeMap::new(),
        raw_agent_hash: None,
        frozen_agent_catalog: crate::analysis::agents::catalog(root)?
            .into_values()
            .map(|entry| entry.frozen)
            .collect(),
        agent_selection_policy_version: crate::analysis::agents::DEVELOPMENT_POLICY.into(),
        profile: crate::analysis::agents::reader_settings(db)?,
        focus: serde_json::json!({}),
        pdf_identity: crate::analysis::config::PdfIdentity {
            source_sha256: document.source_sha256,
            engine: document.engine.name.clone(),
            engine_revision: document.engine.revision.clone().ok_or_else(invalid)?,
            options_hash: document.extraction_options_sha256.ok_or_else(invalid)?,
        },
        limits: BTreeMap::from([("single_attempt".into(), 1)]),
        cache_version: "production-v1".into(),
        secret_refs: vec![SecretRef { provider, epoch }],
    };
    crate::analysis::visualization::enable(&mut input.limits);
    apply_role_registry(&mut input, &CORE_ANALYSIS_ROLES, &model_settings)?;
    super::development::apply_paper_analysis_options(db, paper, &mut input)?;
    let policy_digest: [u8; 32] = Sha256::digest(PRODUCTION_POLICY.as_bytes()).into();
    input
        .prompt_schema_hashes
        .insert(PRODUCTION_POLICY.into(), policy_digest);

    let model = input.models.get("visual").ok_or_else(invalid)?.clone();
    let (context, max_out, input_price, output_price, max_usd) =
        super::validation_input::model_budget_spec(provider, &model)?;
    let max_output_tokens = 32_000.min(max_out);
    let max_requests = 30;
    let (uploads, polls) = match provider {
        ProviderId::OpenAi | ProviderId::Anthropic => (0, 0),
        ProviderId::Gemini => (2, 12),
    };
    let config = resolve_config(&input)?;
    let manifest = serde_json::json!({
        "approval_ref": Uuid::new_v4(),
        "source_sha256": receipt.source_sha256,
        "text_sha256": format!("{:x}", Sha256::digest(text.as_bytes())),
        "document_sha256": format!("{:x}", Sha256::digest(&serialized)),
        "config_sha256": super::validation_input::hex(&config.sha256()),
        "provider": provider,
        "model": model,
        "max_requests": max_requests,
        "max_input_tokens": context,
        "max_output_tokens": max_output_tokens,
        "input_usd_per_million": input_price,
        "output_usd_per_million": output_price,
        "max_usd": max_usd,
        "max_upload_requests": uploads,
        "max_poll_requests": polls
    });
    Ok(Fixture {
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_anthropic_has_the_pdf_limit() {
        let (bytes, pages) = (anthropic::MAX_PDF_BYTES, anthropic::MAX_PDF_PAGES);
        assert!(check_pdf_limit(ProviderId::Anthropic, bytes, pages).is_ok());
        assert!(check_pdf_limit(ProviderId::Anthropic, bytes + 1, 1).is_err());
        assert!(check_pdf_limit(ProviderId::Anthropic, 1, pages + 1).is_err());
        for provider in [ProviderId::OpenAi, ProviderId::Gemini] {
            assert!(check_pdf_limit(provider, bytes + 1, pages + 1).is_ok());
        }
    }
}
