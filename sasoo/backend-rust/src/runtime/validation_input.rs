//! Explicit, hash-bound input for a separately approved provider validation run.
use crate::{
    analysis::{
        config::{ConfigInput, resolve_config},
        graph::RunContext,
        visual::VisualSnapshot,
    },
    error::{Result, SasooError},
    pdf::DocumentArtifact,
    runtime::ledger::LiveBudget,
    storage::db::{Db, DbAccess, db_sql_error},
    types::{CommitScope, Hash256, ProviderId},
};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub(super) approval_ref: String,
    pub(super) source_sha256: String,
    pub(super) text_sha256: String,
    pub(super) document_sha256: String,
    pub(super) config_sha256: String,
    pub(super) provider: ProviderId,
    pub(super) model: String,
    pub(super) max_requests: u32,
    pub(super) max_input_tokens: u64,
    pub(super) max_output_tokens: u32,
    pub(super) input_usd_per_million: String,
    pub(super) output_usd_per_million: String,
    pub(super) max_usd: String,
    pub(super) max_upload_requests: u32,
    pub(super) max_poll_requests: u32,
}

pub struct ValidationInput {
    pub context: RunContext,
    pub full_text: String,
    pub pdf_path: PathBuf,
    pub visual: VisualSnapshot,
    pub budget: LiveBudget,
    pub max_upload_requests: u32,
    pub max_poll_requests: u32,
}

/// Conservative reservation bounds and default per-execution USD ceiling for
/// all supported production text models.
pub(crate) fn model_budget_spec(
    provider: ProviderId,
    model: &str,
) -> Result<(u64, u32, &'static str, &'static str, &'static str)> {
    match (provider, model) {
        // Long-context GPT cache writes can cost 2 x 0.125 per million.
        (ProviderId::OpenAi, "gpt-6-luna") => Ok((1_050_000, 128_000, "0.25", "0.75", "15.00")),
        (ProviderId::OpenAi, "gpt-6.1-terra") => Ok((1_050_000, 128_000, "2.00", "7.50", "25.00")),
        (ProviderId::Gemini, crate::providers::gemini::HELIUM) => Ok((
            1_048_576,
            crate::providers::gemini::HELIUM_SYNC_OUTPUT,
            "1.50",
            "7.50",
            "15.00",
        )),
        (ProviderId::Gemini, crate::providers::gemini::HYDROGEN) => {
            Ok((1_048_576, 65_536, "1.50", "7.50", "15.00"))
        }
        (ProviderId::Gemini, "gemini-4-neon") => Ok((1_048_576, 65_536, "3.00", "15.00", "25.00")),
        (ProviderId::Anthropic, crate::providers::anthropic::MODEL) => {
            Ok((1_000_000, 128_000, "2.00", "10.00", "15.00"))
        }
        _ => Err(SasooError::InvalidInput(
            "Unsupported provider/model combination".into(),
        )),
    }
}

pub(crate) fn validate_production_root(root: &Path) -> Result<PathBuf> {
    if !root.is_absolute() || !root.symlink_metadata()?.is_dir() {
        return Err(SasooError::InvalidInput(
            "An absolute non-symlink production app data root is required".into(),
        ));
    }
    let root = root.canonicalize()?;
    let db = root.join("sasoo.db");
    let meta = fs::symlink_metadata(&db)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(SasooError::Forbidden(
            "Production database must be a regular non-symlink file".into(),
        ));
    }
    Ok(root)
}

// Conservative reservation limits shared by approval and dispatch.
pub(super) fn development_model(
    provider: ProviderId,
) -> (&'static str, u64, u32, &'static str, &'static str) {
    match provider {
        ProviderId::OpenAi => ("gpt-6-luna", 1_050_000, 128_000, "0.20", "0.75"),
        ProviderId::Gemini => (
            crate::providers::gemini::HELIUM,
            1_048_576,
            crate::providers::gemini::HELIUM_SYNC_OUTPUT,
            "1.5",
            "7.5",
        ),
        ProviderId::Anthropic => (
            crate::providers::anthropic::MODEL,
            1_000_000,
            128_000,
            "2.00",
            "10.00",
        ),
    }
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn validate_validation_root(root: &Path) -> Result<PathBuf> {
    if !root.is_absolute() || !root.is_dir() {
        return Err(SasooError::InvalidInput(
            "An absolute validation root is required".into(),
        ));
    }
    let root = root.canonicalize()?;
    let marker = root.join(".sasoo-rust-validation-root");
    if fs::symlink_metadata(&marker)?.file_type().is_symlink()
        || fs::read_to_string(marker)? != "isolated-validation-v1\n"
        || root.join(".sasoo-rust-isolated-fixture").exists()
    {
        return Err(SasooError::Forbidden(
            "A separate isolated validation root marker is required".into(),
        ));
    }
    Ok(root)
}
pub(super) fn validate_worker_root(root: &Path) -> Result<PathBuf> {
    #[cfg(feature = "pdf-xberg-native")]
    if root.join(".sasoo-rust-development").try_exists()? {
        let root = crate::http::papers::validate_isolated_root(root)?;
        if super::synthetic_server::read_file(&root, ".sasoo-rust-development", 64)?
            == b"isolated-replay-v1\n"
        {
            return Ok(root);
        }
        return Err(SasooError::Forbidden("Invalid development root".into()));
    }
    validate_validation_root(root)
}

fn read_input(dir: &Path, name: &str, limit: u64) -> Result<Vec<u8>> {
    let path = dir.join(name);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || meta.len() == 0
        || meta.len() > limit
        || path.canonicalize()?.parent() != Some(dir)
    {
        return Err(SasooError::Forbidden(
            "Validation input is not a bounded regular file inside its run".into(),
        ));
    }
    Ok(fs::read(path)?)
}

/// This loader verifies bytes and ownership; an approval reference is audit data,
/// not authority to access a credential or send a provider request.
pub fn load_validation_input(
    db: &Db,
    root: &Path,
    scope: &CommitScope,
    owner: &str,
    instance: Uuid,
    expected_manifest_sha256: Hash256,
) -> Result<ValidationInput> {
    load_validation_input_with_mode(
        db,
        root,
        scope,
        owner,
        instance,
        expected_manifest_sha256,
        false,
    )
}

pub(super) fn load_validation_input_with_mode(
    db: &Db,
    root: &Path,
    scope: &CommitScope,
    owner: &str,
    instance: Uuid,
    expected_manifest_sha256: Hash256,
    production: bool,
) -> Result<ValidationInput> {
    if db.access() != DbAccess::Worker {
        return Err(SasooError::Forbidden(
            "Validation requires a registered worker".into(),
        ));
    }
    let root = if production {
        validate_production_root(root)?
    } else {
        validate_worker_root(root)?
    };
    let base = root.join("validation");
    let dir = base.join(scope.execution_id.0.to_string());
    if fs::symlink_metadata(&base)?.file_type().is_symlink()
        || fs::symlink_metadata(&dir)?.file_type().is_symlink()
        || base.canonicalize()?.parent() != Some(root.as_path())
        || dir.canonicalize()?.parent() != Some(base.as_path())
    {
        return Err(SasooError::Forbidden(
            "Validation input leaves its isolated root".into(),
        ));
    }
    let bytes = read_input(&dir, "manifest.json", 64 * 1024)?;
    if Sha256::digest(&bytes).as_slice() != expected_manifest_sha256 {
        return Err(SasooError::Conflict(
            "Validation manifest changed after spawn".into(),
        ));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|_| SasooError::InvalidInput("Validation manifest is invalid".into()))?;
    if manifest.approval_ref.trim().is_empty()
        || manifest.max_upload_requests > manifest.max_requests
        || manifest.max_poll_requests > manifest.max_requests
        || manifest
            .max_upload_requests
            .checked_add(manifest.max_poll_requests)
            .is_none_or(|n| n > manifest.max_requests)
    {
        return Err(SasooError::InvalidInput(
            "Validation approval reference or request bounds are invalid".into(),
        ));
    }
    let current = scope.clone();
    let owner = owner.to_owned();
    let pid = std::process::id();
    let row: Option<(Vec<u8>,Vec<u8>,Vec<u8>)> = db.blocking_call(move |conn| {
        conn.query_row("SELECT e.source_sha256,e.config_bytes,e.config_hash FROM runtime_executions e JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id AND a.execution_id=e.execution_id JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.execution_id=?1 AND e.paper_id=?2 AND e.current_attempt_id=?3 AND e.generation=?4 AND e.state='running' AND e.cancel_requested=0 AND a.state='running' AND ar.status='running' AND ar.generation=e.generation AND ar.cancel_requested=0 AND ar.pid=?5 AND s.owner_id=?6 AND s.quiescing=0 AND json_valid(a.worker_identity_json) AND json_extract(a.worker_identity_json,'$.owner_id')=?6 AND json_extract(a.worker_identity_json,'$.pid')=?5 AND json_extract(a.worker_identity_json,'$.instance_id')=?7 AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id)",params![current.execution_id.0.to_string(),current.paper_id.0,current.attempt_id.0.to_string(),current.generation.0,pid,owner,instance.to_string()],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(db_sql_error)
    })?;
    let (source_hash, config_bytes, config_hash) = row.ok_or_else(|| {
        SasooError::FenceLost("Validation worker lost execution ownership".into())
    })?;
    if Sha256::digest(&config_bytes).as_slice() != config_hash
        || hex(&config_hash) != manifest.config_sha256
    {
        return Err(SasooError::Incomplete(
            "Frozen validation configuration differs".into(),
        ));
    }
    let config: ConfigInput = serde_json::from_slice(&config_bytes)
        .map_err(|_| SasooError::Incomplete("Frozen validation configuration is invalid".into()))?;
    let snapshot = resolve_config(&config)?;
    let development = !production
        && cfg!(feature = "pdf-xberg-native")
        && root.join(".sasoo-rust-development").try_exists()?;
    #[cfg(feature = "pdf-xberg-native")]
    if production {
        if !config
            .prompt_schema_hashes
            .contains_key(super::live_analysis::PRODUCTION_POLICY)
        {
            return Err(SasooError::BudgetBlocked(
                "Missing production runtime policy digest".into(),
            ));
        }
        model_budget_spec(manifest.provider, &manifest.model)?;
        for (role, role_provider) in &config.provider_roles {
            let role_model = config
                .models
                .get(role)
                .ok_or_else(|| SasooError::InvalidInput("Missing role model binding".into()))?;
            model_budget_spec(*role_provider, role_model)?;
        }
    } else if development {
        super::live_analysis::verify_approval(&dir, &config, &manifest)?;
    }
    if snapshot.canonical_bytes() != config_bytes
        || config.limits.get("single_attempt") != Some(&1)
        || config.limits.get("synthetic_pdf_input") == Some(&1)
        || (!development
            && !production
            && (config
                .provider_roles
                .values()
                .any(|p| *p != manifest.provider)
                || config.models.values().any(|m| m != &manifest.model)))
    {
        return Err(SasooError::Incomplete(
            "Validation config is not an all-single-attempt frozen provider run".into(),
        ));
    }
    let source = read_input(&dir, "source.pdf", 50_000_000)?;
    let text_bytes = read_input(&dir, "full_text.txt", 32 * 1024 * 1024)?;
    let document_bytes = read_input(&dir, "document.json", 32 * 1024 * 1024)?;
    let actual_source: Hash256 = Sha256::digest(&source).into();
    if !source.starts_with(b"%PDF-")
        || source_hash != actual_source
        || snapshot.snapshot().pdf_identity.source_sha256 != actual_source
        || hex(&actual_source) != manifest.source_sha256
        || hex(&Sha256::digest(&text_bytes)) != manifest.text_sha256
        || hex(&Sha256::digest(&document_bytes)) != manifest.document_sha256
    {
        return Err(SasooError::Incomplete(
            "Validation source, text or document hash differs".into(),
        ));
    }
    let full_text = String::from_utf8(text_bytes)
        .map_err(|_| SasooError::InvalidInput("Validation text is not UTF-8".into()))?;
    if full_text.trim().is_empty() {
        return Err(SasooError::InvalidInput("Validation text is empty".into()));
    }
    let document: DocumentArtifact = serde_json::from_slice(&document_bytes)
        .map_err(|_| SasooError::InvalidInput("Validation document is invalid".into()))?;
    document.validate()?;
    let pdf = &snapshot.snapshot().pdf_identity;
    if document.source_sha256 != actual_source
        || document.engine.name != pdf.engine
        || document.engine.revision.as_deref() != Some(pdf.engine_revision.as_str())
        || document.extraction_options_sha256 != Some(pdf.options_hash)
    {
        return Err(SasooError::Incomplete(
            "Validation extraction provenance differs".into(),
        ));
    }
    let budget = LiveBudget {
        one_shot_epoch: None,
        production,
        policy_version: hex(&expected_manifest_sha256),
        config_sha256: snapshot.sha256(),
        source_sha256: actual_source,
        provider: manifest.provider,
        model: manifest.model,
        max_requests: manifest.max_requests,
        max_input_tokens: manifest.max_input_tokens,
        max_output_tokens: manifest.max_output_tokens,
        input_usd_per_million: manifest
            .input_usd_per_million
            .parse()
            .map_err(|_| SasooError::InvalidInput("Invalid input USD rate".into()))?,
        output_usd_per_million: manifest
            .output_usd_per_million
            .parse()
            .map_err(|_| SasooError::InvalidInput("Invalid output USD rate".into()))?,
        max_usd: manifest
            .max_usd
            .parse()
            .map_err(|_| SasooError::InvalidInput("Invalid USD ceiling".into()))?,
    };
    // Reviewed 2026-12-14: OpenAI Standard (>272k long-context ceilings) and
    // Gemini Developer API Paid Standard docs (1,048,576 context / 65,536 sync output).
    let (context_limit, output_limit, floor_input, floor_output) =
        match (budget.provider, budget.model.as_str()) {
            (ProviderId::OpenAi, "gpt-6-luna") => (1_050_000, 128_000, "0.20", "0.75"),
            (ProviderId::OpenAi, "gpt-6.1-terra") => (1_050_000, 128_000, "2.00", "7.50"),
            (ProviderId::Gemini, "gemini-3.8-flash") => (1_048_576, 65_536, "0.75", "3.75"),
            (ProviderId::Gemini, crate::providers::gemini::HELIUM | "gemini-4-hydrogen") => {
                (1_048_576, 65_536, "1.50", "7.50")
            }
            (ProviderId::Gemini, "gemini-4-neon") => (1_048_576, 65_536, "3.00", "15.00"),
            // Reviewed 2027-01-02: flat 1M context, no long-context surcharge.
            (ProviderId::Anthropic, crate::providers::anthropic::MODEL) => {
                (1_000_000, 128_000, "2.00", "10.00")
            }
            _ => {
                return Err(SasooError::Unsupported(
                    "Validation model has no reviewed context/pricing bound".into(),
                ));
            }
        };
    if budget.max_input_tokens != context_limit
        || budget.max_output_tokens == 0
        || budget.max_output_tokens > output_limit
        || budget.input_usd_per_million < floor_input.parse().unwrap()
        || budget.output_usd_per_million < floor_output.parse().unwrap()
    {
        return Err(SasooError::BudgetBlocked(
            "Validation manifest under-reserves the documented model bounds".into(),
        ));
    }
    Ok(ValidationInput {
        context: RunContext {
            scope: scope.clone(),
            snapshot,
            document: Arc::new(document),
            cancel: CancellationToken::new(),
        },
        full_text,
        pdf_path: dir.join("source.pdf"),
        visual: VisualSnapshot {
            contract: serde_json::json!({"visual_state":"unavailable"}),
            figures: vec![],
            tables: vec![],
        },
        budget,
        max_upload_requests: manifest.max_upload_requests,
        max_poll_requests: manifest.max_poll_requests,
    })
}

#[cfg(test)]
mod budget_spec_tests {
    use super::*;

    #[test]
    fn model_budget_spec_covers_all_allowed_models_and_rejects_unknowns() {
        for (provider, model) in [
            (ProviderId::OpenAi, "gpt-6-luna"),
            (ProviderId::OpenAi, "gpt-6.1-terra"),
            (ProviderId::Gemini, crate::providers::gemini::HELIUM),
            (ProviderId::Gemini, crate::providers::gemini::HYDROGEN),
            (ProviderId::Gemini, "gemini-4-neon"),
            (ProviderId::Anthropic, crate::providers::anthropic::MODEL),
        ] {
            let (ctx, out, input, output, cap) = model_budget_spec(provider, model).unwrap();
            assert!(ctx >= 1_000_000);
            assert!(out >= 65_536);
            assert!(input.parse::<rust_decimal::Decimal>().unwrap() > rust_decimal::Decimal::ZERO);
            assert!(output.parse::<rust_decimal::Decimal>().unwrap() > rust_decimal::Decimal::ZERO);
            assert!(cap.parse::<rust_decimal::Decimal>().unwrap() > rust_decimal::Decimal::ZERO);
        }
        assert_eq!(
            model_budget_spec(ProviderId::OpenAi, "gpt-6-luna")
                .unwrap()
                .2,
            "0.25"
        );
        assert!(model_budget_spec(ProviderId::OpenAi, "gemini-4-hydrogen").is_err());
        assert!(model_budget_spec(ProviderId::Gemini, "unknown-model").is_err());
    }
}
