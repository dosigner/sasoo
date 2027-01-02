use super::identity::{WorkerIdentity, register_worker};
use crate::{
    error::{Result, SasooError},
    http::papers::validate_isolated_root,
    storage::{
        db::{DbAccess, open_db},
        paths::RuntimePaths,
    },
    types::CommitScope,
    types::Hash256,
};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, Read, Write},
    path::PathBuf,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartRequest {
    pub root: PathBuf,
    pub scope: CommitScope,
    pub claim_nonce: Uuid,
    pub boot_id: String,
    pub identity: WorkerIdentity,
    #[serde(default)]
    pub synthetic_replay: bool,
    #[serde(default)]
    pub validation_manifest_sha256: Option<Hash256>,
    #[serde(default)]
    pub production: bool,
}

pub fn child_main() -> Result<()> {
    let mut stdin = std::io::stdin().lock();
    let mut line = String::new();
    if stdin.by_ref().take(16385).read_line(&mut line)? > 16384 || !line.ends_with('\n') {
        return Err(SasooError::InvalidInput(
            "Invalid worker start message".into(),
        ));
    }
    let request: StartRequest = serde_json::from_str(&line)
        .map_err(|_| SasooError::InvalidInput("Invalid worker start message".into()))?;
    if request.synthetic_replay && request.validation_manifest_sha256.is_some() {
        return Err(SasooError::InvalidInput(
            "Synthetic replay and provider validation are separate modes".into(),
        ));
    }
    if request.production
        && (request.synthetic_replay || request.validation_manifest_sha256.is_none())
    {
        return Err(SasooError::InvalidInput(
            "Production worker requires a frozen manifest and excludes synthetic replay".into(),
        ));
    }
    let root = if request.production {
        crate::runtime::validation_input::validate_production_root(&request.root)?
    } else if request.validation_manifest_sha256.is_some() {
        crate::runtime::validation_input::validate_worker_root(&request.root)?
    } else {
        validate_isolated_root(&request.root)?
    };
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let db = open_db(&paths, DbAccess::Worker)?;
    tokio::runtime::Runtime::new()?.block_on(register_worker(
        &db,
        request.scope.clone(),
        request.claim_nonce,
        request.boot_id.clone(),
        request.identity.clone(),
    ))?;
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{}", request.identity.instance_id)?;
    stdout.flush()?;
    drop(stdout);
    if request.synthetic_replay {
        drop(stdin);
        return run_synthetic(db, root, request);
    }
    if let Some(manifest_hash) = request.validation_manifest_sha256 {
        drop(stdin);
        return run_validation(db, root, request, manifest_hash);
    }
    // shortcut: the analysis graph is not connected, stop on owner EOF until worker execution is wired.
    let mut remaining = [0u8; 1];
    while stdin.read(&mut remaining)? != 0 {}
    let scope = request.scope;
    let instance = request.identity.instance_id.to_string();
    db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(crate::storage::db::db_sql_error)?;
        let changed = tx.execute("UPDATE runtime_attempts SET state='recovery_pending' WHERE attempt_id=?1 AND execution_id=?2 AND generation=?3 AND state='running' AND json_extract(worker_identity_json,'$.instance_id')=?4",params![scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0,instance]).map_err(crate::storage::db::db_sql_error)?;
        if changed == 1 {
            tx.execute("UPDATE runtime_executions SET state='recovery_pending' WHERE execution_id=?1 AND current_attempt_id=?2 AND generation=?3 AND state='running'",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(crate::storage::db::db_sql_error)?;
        }
        tx.commit().map_err(crate::storage::db::db_sql_error)?;
        Ok(())
    })?;
    Ok(())
}

// Only this worker owns the read end. EOF also covers a parent crash without a callback.
fn watch_owner() -> CancellationToken {
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 1];
        while matches!(stdin.read(&mut buf), Ok(1)) {}
        signal.cancel();
        // A blocked native call may ignore cooperative cancellation. Never signal a stored PID.
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::process::exit(1);
    });
    cancel
}

fn run_validation(
    db: crate::storage::db::Db,
    root: PathBuf,
    request: StartRequest,
    manifest_hash: Hash256,
) -> Result<()> {
    let result = run_validation_inner(&db, &root, &request, watch_owner(), manifest_hash);
    if let Err(error) = &result {
        finish_replay(&db, &request, error)?;
    }
    result
}

fn run_validation_inner(
    db: &crate::storage::db::Db,
    root: &std::path::Path,
    request: &StartRequest,
    cancel: CancellationToken,
    manifest_hash: Hash256,
) -> Result<()> {
    use crate::{
        analysis::{pipeline::run_pipeline, pipeline_driver::RealDriver, stage::ChainSource},
        providers::{gemini, transport::HttpsTransport},
        runtime::{
            gateway::{GeminiFilesTransport, LedgerGateway},
            ledger::Ledger,
            publish::AnalysisPublisher,
            validation_input::load_validation_input_with_mode,
        },
        storage::credentials::{CredentialManager, OsKeyStore},
        types::ProviderId,
    };
    use std::{collections::HashMap, sync::Arc, time::Duration};
    let mut input = load_validation_input_with_mode(
        db,
        root,
        &request.scope,
        &request.identity.owner_id,
        request.identity.instance_id,
        manifest_hash,
        request.production,
    )?;
    input.context.cancel = cancel.clone();
    if cancel.is_cancelled() {
        return Err(SasooError::Conflict("Worker owner disconnected".into()));
    }
    let provider = input.budget.provider;
    let config = input.context.snapshot.snapshot();
    let same_provider = config.provider_roles.get("deep_dive") == Some(&provider);
    let credentials = if request.production {
        CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root)
            .with_legacy_read_only(root)
    } else {
        CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root)
    };
    let mut keys = HashMap::new();
    for reference in &config.secret_refs {
        let id = reference.provider;
        if !config.provider_roles.values().any(|p| *p == id) {
            continue;
        }
        if credentials.epoch(id)? != reference.epoch {
            return Err(SasooError::CredentialUnavailable(
                "Frozen credential epoch changed".into(),
            ));
        }
        let key = credentials.read_secret(id)?.ok_or_else(|| {
            SasooError::CredentialUnavailable("Approved provider credential is unavailable".into())
        })?;
        keys.insert(id, key);
    }
    let key = keys
        .get(&provider)
        .ok_or_else(|| SasooError::CredentialUnavailable("Missing primary credential".into()))?
        .clone();
    let transport = Arc::new(HttpsTransport::new()?);
    let ledger = Arc::new(Ledger::open(
        db.clone(),
        isolated_child_dir(
            root,
            if request.production || root.join(".sasoo-rust-development").is_file() {
                "replay-spool"
            } else {
                "validation-spool"
            },
        )?,
    )?);
    let gateway = Arc::new(LedgerGateway {
        ledger,
        scope: request.scope.clone(),
        transport: transport.clone(),
        keys,
        cancel: cancel.clone(),
        owner_id: request.identity.owner_id.clone(),
        worker_instance_id: request.identity.instance_id,
        live_budget: Some(input.budget.clone()),
    });
    let publisher = AnalysisPublisher::open(
        db.clone(),
        isolated_child_dir(root, "analysis-artifacts")?,
        request.identity.owner_id.clone(),
        request.identity.instance_id,
    )?;
    let rerun = super::rerun::load(db, &request.scope, &publisher, &input.full_text, false)?;
    let driver = RealDriver::new(
        input.context,
        gateway.clone(),
        publisher,
        input.full_text,
        input.visual,
        true,
    )?
    .with_validation_source(rerun.as_ref().map(|job| job.phase), || {
        Ok(match provider {
            ProviderId::OpenAi | ProviderId::Anthropic => ChainSource::OpenAiPdf {
                path: input.pdf_path.clone(),
                sha256: input.budget.source_sha256,
            },
            ProviderId::Gemini => {
                let files = GeminiFilesTransport::new(
                    gateway.clone(),
                    input.max_upload_requests,
                    input.max_poll_requests,
                )?;
                let timeout = Duration::from_secs(
                    u64::from(input.max_poll_requests)
                        .saturating_mul(10)
                        .clamp(10, 300),
                );
                let policy = gemini::FilePollPolicy::bounded(
                    input.max_poll_requests,
                    Duration::from_secs(5),
                    timeout,
                )?;
                let file =
                    tokio::runtime::Runtime::new()?.block_on(gemini::upload_pdf_with_policy(
                        &input.pdf_path,
                        &input.budget.source_sha256,
                        policy,
                        &files,
                        &key,
                    ))?;
                ChainSource::GeminiFile(file)
            }
        })
    })?;
    let result = tokio::runtime::Runtime::new()?.block_on(async {
        if let Some(job) = rerun {
            crate::analysis::pipeline::run_stage_only(&driver, &cancel, job.phase, &job.prior).await
        } else {
            run_pipeline(&driver, &cancel, true, same_provider).await
        }
    })?;
    if cancel.is_cancelled() {
        return Err(SasooError::Conflict(
            "Analysis cancellation was requested".into(),
        ));
    }
    let attempt = request.scope.attempt_id.0.to_string();
    let unresolved: bool = db.blocking_call(move |conn| conn.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE attempt_id=?1 AND state IN ('dispatched','outcome_unknown','recovery_unknown'))",[&attempt],|r| r.get(0)).map_err(crate::storage::db::db_sql_error))?;
    if unresolved {
        return Err(SasooError::OutcomeUnknown(
            "Provider validation has unresolved requests".into(),
        ));
    }
    let versions = result
        .stages
        .iter()
        .map(|stage| stage.version_id)
        .collect::<Vec<_>>();
    if result.stages.len() >= 6 || (result.stages.len() == 5 && result.synthesis_skipped) {
        match driver.finish_validated_pdf(&versions, manifest_hash) {
            Ok(()) => return Ok(()),
            Err(SasooError::Incomplete(reason)) => {
                eprintln!("Analysis core remains partial: {reason}")
            }
            Err(error) => return Err(error),
        }
    }
    driver.finish_partial(&versions)
}

fn run_synthetic(db: crate::storage::db::Db, root: PathBuf, request: StartRequest) -> Result<()> {
    let result = run_synthetic_inner(&db, &root, &request, watch_owner());
    if let Err(error) = &result {
        finish_replay(&db, &request, error)?;
    }
    result
}

fn run_synthetic_inner(
    db: &crate::storage::db::Db,
    root: &std::path::Path,
    request: &StartRequest,
    cancel: CancellationToken,
) -> Result<()> {
    use crate::{
        analysis::{
            completion::validate_stage,
            graph::{InputCoverage, StageOutput},
            pipeline::run_pipeline,
            pipeline_driver::RealDriver,
            visual::VisualSnapshot,
        },
        runtime::{
            gateway::LedgerGateway,
            ledger::Ledger,
            publish::AnalysisPublisher,
            replay_input::{ReplayTransport, load_replay_input},
        },
        types::ProviderId,
    };
    use secrecy::SecretString;
    use std::{collections::HashMap, sync::Arc};
    let mut input = load_replay_input(
        db,
        root,
        &request.scope,
        &request.identity.owner_id,
        request.identity.instance_id,
    )?;
    input.context.cancel = cancel.clone();
    if cancel.is_cancelled() {
        return Err(SasooError::Conflict("Worker owner disconnected".into()));
    }
    if input.pre_dispatch_delay_ms != 0 {
        std::thread::sleep(std::time::Duration::from_millis(
            input.pre_dispatch_delay_ms,
        ));
        if cancel.is_cancelled() {
            return Err(SasooError::Conflict(
                "Analysis cancellation was requested".into(),
            ));
        }
    }
    let transport = Arc::new(ReplayTransport::open(root, &request.scope)?);
    let ledger = Arc::new(Ledger::open(
        db.clone(),
        isolated_child_dir(root, "replay-spool")?,
    )?);
    let gateway = Arc::new(LedgerGateway {
        ledger,
        scope: request.scope.clone(),
        transport: transport.clone(),
        keys: HashMap::from([
            (ProviderId::OpenAi, SecretString::from("synthetic")),
            (ProviderId::Gemini, SecretString::from("synthetic")),
            (ProviderId::Anthropic, SecretString::from("synthetic")),
        ]),
        cancel: cancel.clone(),
        owner_id: request.identity.owner_id.clone(),
        worker_instance_id: request.identity.instance_id,
        live_budget: None,
    });
    let fixture_dir = root
        .join("synthetic")
        .join(request.scope.execution_id.0.to_string());
    let gateway = super::calculator_live::wrap(
        gateway,
        db,
        root,
        &fixture_dir,
        &input.context.snapshot,
        &input.full_text,
        &transport,
    )?;
    let publisher = AnalysisPublisher::open(
        db.clone(),
        isolated_child_dir(root, "analysis-artifacts")?,
        request.identity.owner_id.clone(),
        request.identity.instance_id,
    )?;
    let roles = &input.context.snapshot.snapshot().provider_roles;
    let same_provider =
        roles.get("visual").is_some() && roles.get("visual") == roles.get("deep_dive");
    // shortcut: replay has no visual refresh service, use an explicit unavailable snapshot until connected.
    let (visual, visual_hash) = match input.visual {
        Some((visual, hash)) => (visual, Some(hash)),
        None => (
            VisualSnapshot {
                contract: serde_json::json!({"visual_state":"unavailable"}),
                figures: vec![],
                tables: vec![],
            },
            None,
        ),
    };
    let full_pdf_fixture = input.pdf_path.is_some() && visual_hash.is_some();
    let pre_publication_delay_ms = input.pre_publication_delay_ms;
    let rerun = super::rerun::load(db, &request.scope, &publisher, &input.full_text, true)?;
    let targeted = rerun.is_some();
    let mut driver = RealDriver::new(
        input.context,
        gateway,
        publisher,
        input.full_text,
        visual,
        input.single_attempt,
    )?;
    if let (Some(path), Some(hash)) = (input.pdf_path, visual_hash) {
        driver = driver.with_synthetic_pdf(path, hash)?;
    }
    let execution = tokio::runtime::Runtime::new()?.block_on(async {
        if let Some(job) = rerun {
            crate::analysis::pipeline::run_stage_only(&driver, &cancel, job.phase, &job.prior).await
        } else {
            run_pipeline(&driver, &cancel, true, same_provider).await
        }
    });
    execution.and_then(|result| {
        // A single-stage replay consumes a subset of the full recording.
        if !targeted {transport.assert_exhausted()?;}
        if pre_publication_delay_ms != 0 { std::thread::sleep(std::time::Duration::from_millis(pre_publication_delay_ms)); }
        if cancel.is_cancelled() { return Err(SasooError::Conflict("Analysis cancellation was requested".into())); }
        let attempt = request.scope.attempt_id.0.to_string();
        let unresolved: bool = db.blocking_call(move |conn| {
            conn.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE attempt_id=?1 AND state IN ('dispatched','outcome_unknown','recovery_unknown'))", [&attempt], |row| row.get(0)).map_err(crate::storage::db::db_sql_error)
        })?;
        if unresolved { return Err(SasooError::OutcomeUnknown("Replay has unresolved provider requests".into())); }
        let versions = result.stages.iter().map(|stage| stage.version_id).collect::<Vec<_>>();
        let all_valid = result.stages.iter().all(|stage| {
            let reason = crate::analysis::stage::skip_reason(stage.payload.get("result").and_then(|v| v.as_str()).unwrap_or(""));
            let output = StageOutput {
                payload: stage.payload.clone(), request_ids: vec![], coverage: InputCoverage::Full, artifact_refs: vec![],
                skip_reason: (!reason.is_empty()).then_some(reason),
            };
            matches!(validate_stage(stage.phase, &output), crate::types::StageVerdict::Valid | crate::types::StageVerdict::SkippedWithReason { .. })
        });
        if !targeted && full_pdf_fixture && all_valid { driver.finish_completed(&versions) } else { driver.finish_partial(&versions) }
    })
}

fn isolated_child_dir(root: &std::path::Path, name: &str) -> Result<PathBuf> {
    let path = root.join(name);
    match std::fs::create_dir(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    if std::fs::symlink_metadata(&path)?.file_type().is_symlink()
        || path.canonicalize()?.parent() != Some(root)
    {
        return Err(SasooError::Forbidden(
            "Replay output must remain in its isolated root".into(),
        ));
    }
    Ok(path)
}

fn finish_replay(
    db: &crate::storage::db::Db,
    request: &StartRequest,
    error: &SasooError,
) -> Result<()> {
    let scope = request.scope.clone();
    let owner = request.identity.owner_id.clone();
    let instance = request.identity.instance_id.to_string();
    let pid = std::process::id();
    let known_failure = matches!(
        error,
        SasooError::InvalidInput(_)
            | SasooError::NotFound(_)
            | SasooError::Unsupported(_)
            | SasooError::CredentialUnavailable(_)
            | SasooError::BudgetBlocked(_)
            | SasooError::Incomplete(_)
            | SasooError::ProviderTransport(_)
    );
    let fence_lost = matches!(error, SasooError::FenceLost(_));
    db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(crate::storage::db::db_sql_error)?;
        use rusqlite::OptionalExtension;
        let cancelled: Option<bool> = tx.query_row("SELECT e.cancel_requested OR ar.cancel_requested FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id AND a.execution_id=e.execution_id AND a.generation=e.generation JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.paper_id=?1 AND e.execution_id=?2 AND e.current_attempt_id=?3 AND e.generation=?4 AND e.state IN ('running','cancelling') AND a.state='running' AND ar.status='running' AND ar.generation=e.generation AND ar.pid=?5 AND s.owner_id=?6 AND s.quiescing=0 AND CASE WHEN json_valid(a.worker_identity_json) THEN json_extract(a.worker_identity_json,'$.owner_id')=?6 AND json_extract(a.worker_identity_json,'$.pid')=?5 AND json_extract(a.worker_identity_json,'$.instance_id')=?7 ELSE 0 END AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id)",params![scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0,pid,owner,instance],|r| r.get(0)).optional().map_err(crate::storage::db::db_sql_error)?;
        let cancelled = cancelled.ok_or_else(|| SasooError::FenceLost("Replay completion lost its worker fence".into()))?;
        if fence_lost && !cancelled { return Err(SasooError::FenceLost("Replay completion lost its worker fence".into())); }
        // The supervisor owns the child until wait confirms exit.
        if cancelled { return tx.commit().map_err(crate::storage::db::db_sql_error); }
        let (unknown, dispatched): (bool,bool) = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_requests r LEFT JOIN runtime_permits p ON p.request_id=r.request_id WHERE r.attempt_id=?1 AND (r.state IN ('outcome_unknown','recovery_unknown') OR p.state='remote_unknown')),
                    EXISTS(SELECT 1 FROM runtime_requests WHERE attempt_id=?1 AND state='dispatched')",
            [scope.attempt_id.0.to_string()],
            |r| Ok((r.get(0)?,r.get(1)?)),
        ).map_err(crate::storage::db::db_sql_error)?;
        let state = if unknown { "needs_reconciliation" } else if dispatched { "recovery_pending" } else if cancelled { "cancelled" } else if known_failure { "failed" } else { "recovery_pending" };
        tx.execute("UPDATE runtime_attempts SET state=?1 WHERE attempt_id=?2 AND execution_id=?3 AND generation=?4 AND state='running'",params![state,scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0]).map_err(crate::storage::db::db_sql_error)?;
        tx.execute("UPDATE runtime_executions SET state=?1 WHERE execution_id=?2 AND current_attempt_id=?3 AND generation=?4 AND state IN ('running','cancelling')",params![state,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(crate::storage::db::db_sql_error)?;
        tx.execute("UPDATE analysis_runs SET status=?1 WHERE paper_id=?2 AND generation=?3 AND status='running'",params![state,scope.paper_id.0,scope.generation.0]).map_err(crate::storage::db::db_sql_error)?;
        if state == "failed" {
            tx.execute("UPDATE papers SET status='error' WHERE id=?1 AND status='analyzing'", [scope.paper_id.0]).map_err(crate::storage::db::db_sql_error)?;
        }
        tx.commit().map_err(crate::storage::db::db_sql_error)?;
        Ok(())
    })
}

#[cfg(all(test, unix))]
mod tests {
    use crate::{
        error::SasooError,
        runtime::supervisor::{QueuePolicy, claim_next},
        storage::{
            db::{Db, DbAccess, open_db},
            migrations::{create_backup, migrate_owned_db},
            paths::RuntimePaths,
        },
    };
    use uuid::Uuid;

    fn running() -> (tempfile::TempDir, Db, super::StartRequest) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(
            root.join(".sasoo-rust-isolated-fixture"),
            b"synthetic-only\n",
        )
        .unwrap();
        let paths = RuntimePaths {
            app_data_root: root.clone(),
            db_path: root.join("sasoo.db"),
            config_path: root.join("config.json"),
            default_library_root: root.clone(),
            library_root: root.clone(),
            library_search_roots: vec![root.clone()],
            owner_lock_path: root.join("owner.lock"),
        };
        let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
        conn.execute_batch(include_str!("../../tests/fixtures/legacy/schema.sql"))
            .unwrap();
        drop(conn);
        let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
        let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
        migrate_owned_db(&db, &backup).unwrap();
        let execution = Uuid::new_v4().to_string();
        db.blocking_call(move |c| {
            c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'fixture','fixture','analyzing')", []).unwrap();
            c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(1,'queued',0,0)", []).unwrap();
            c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![vec![7u8;32],execution]).unwrap();
            c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?2,0,'queued',1)", rusqlite::params![execution,vec![7u8;32],b"fixture".as_slice()]).unwrap();
            Ok(())
        }).unwrap();
        let lease = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(claim_next(
                &db,
                1000,
                &QueuePolicy {
                    max_active: 1,
                    max_attempts: 3,
                    backoff_ms: 100,
                    lease_ms: 1000,
                    boot_id: "fixture".into(),
                },
            ))
            .unwrap()
            .unwrap();
        let owner_id = db
            .blocking_call(|c| {
                Ok(c.query_row(
                    "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .unwrap())
            })
            .unwrap();
        let identity = super::WorkerIdentity {
            owner_id,
            pid: std::process::id(),
            instance_id: Uuid::new_v4(),
            process_started_at_ms: None,
        };
        let encoded = serde_json::to_string(&identity).unwrap();
        db.blocking_call(move |c| {
            c.execute("UPDATE runtime_executions SET state='running'", [])
                .unwrap();
            c.execute(
                "UPDATE runtime_attempts SET state='running', worker_identity_json=?1",
                [encoded],
            )
            .unwrap();
            c.execute("UPDATE analysis_runs SET pid=?1", [std::process::id()])
                .unwrap();
            Ok(())
        })
        .unwrap();
        let request = super::StartRequest {
            root,
            scope: lease.scope,
            claim_nonce: lease.claim_nonce,
            boot_id: lease.boot_id,
            identity,
            synthetic_replay: true,
            validation_manifest_sha256: None,
            production: false,
        };
        (dir, db, request)
    }

    fn states(db: &Db) -> (String, String, String) {
        db.blocking_call(|c| Ok(c.query_row("SELECT e.state,a.state,r.status FROM runtime_executions e JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id JOIN analysis_runs r ON r.paper_id=e.paper_id", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap())).unwrap()
    }

    #[test]
    fn replay_errors_preserve_fences_and_distinguish_outcomes() {
        let (_dir, db, request) = running();
        db.blocking_call(|c| {
            c.execute(
                "UPDATE runtime_executions SET cancel_requested=1,state='cancelling'",
                [],
            )
            .unwrap();
            c.execute("UPDATE analysis_runs SET cancel_requested=1", [])
                .unwrap();
            Ok(())
        })
        .unwrap();
        super::finish_replay(&db, &request, &SasooError::FenceLost("cancel".into())).unwrap();
        assert_eq!(
            states(&db),
            ("cancelling".into(), "running".into(), "running".into())
        );

        let (_dir, db, request) = running();
        super::finish_replay(&db, &request, &SasooError::InvalidInput("fixture".into())).unwrap();
        assert_eq!(
            states(&db),
            ("failed".into(), "failed".into(), "failed".into())
        );

        let (_dir, db, request) = running();
        let scope = request.scope.clone();
        db.blocking_call(move |c| { c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json,created_at_ms) VALUES(?1,?2,?3,?4,?5,'outcome_unknown','{}',1)", rusqlite::params![Uuid::new_v4().to_string(),scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).unwrap(); Ok(()) }).unwrap();
        super::finish_replay(
            &db,
            &request,
            &SasooError::ProviderTransport("unknown".into()),
        )
        .unwrap();
        assert_eq!(
            states(&db),
            (
                "needs_reconciliation".into(),
                "needs_reconciliation".into(),
                "needs_reconciliation".into()
            )
        );
        let ledger: String = db
            .blocking_call(|c| {
                Ok(
                    c.query_row("SELECT state FROM runtime_requests", [], |r| r.get(0))
                        .unwrap(),
                )
            })
            .unwrap();
        assert_eq!(ledger, "outcome_unknown");

        let (_dir, db, request) = running();
        let scope = request.scope.clone();
        db.blocking_call(move |c| { c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json,created_at_ms) VALUES(?1,?2,?3,?4,?5,'dispatched','{}',1)", rusqlite::params![Uuid::new_v4().to_string(),scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).unwrap(); Ok(()) }).unwrap();
        super::finish_replay(
            &db,
            &request,
            &SasooError::Io(std::io::Error::other("injected storage error")),
        )
        .unwrap();
        assert_eq!(
            states(&db),
            (
                "recovery_pending".into(),
                "recovery_pending".into(),
                "recovery_pending".into()
            )
        );

        let (_dir, db, request) = running();
        let scope = request.scope.clone();
        db.blocking_call(move |c| { c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,terminal,spec_json,created_at_ms) VALUES('http-500',?1,?2,?3,?4,'settled','failed','{}',1)", rusqlite::params![scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).unwrap(); Ok(()) }).unwrap();
        super::finish_replay(
            &db,
            &request,
            &SasooError::ProviderTransport("http 500".into()),
        )
        .unwrap();
        assert_eq!(
            states(&db),
            ("failed".into(), "failed".into(), "failed".into())
        );

        let (_dir, db, request) = running();
        let scope = request.scope.clone();
        db.blocking_call(move |c| {
            c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,terminal,spec_json,created_at_ms) VALUES('http-504',?1,?2,?3,?4,'settled','failed','{}',1)", rusqlite::params![scope.paper_id.0,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).unwrap();
            c.execute("INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms) VALUES('http-504','openai','live_validation','0.50','p1','remote_unknown',1)", []).unwrap();
            Ok(())
        }).unwrap();
        super::finish_replay(
            &db,
            &request,
            &SasooError::ProviderTransport("http 504".into()),
        )
        .unwrap();
        assert_eq!(
            states(&db),
            (
                "needs_reconciliation".into(),
                "needs_reconciliation".into(),
                "needs_reconciliation".into()
            )
        );

        let (_dir, db, request) = running();
        db.blocking_call(|c| {
            c.execute("UPDATE runtime_executions SET generation=generation+1", [])
                .unwrap();
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            super::finish_replay(&db, &request, &SasooError::FenceLost("stale".into())),
            Err(SasooError::FenceLost(_))
        ));
        assert_eq!(
            states(&db),
            ("running".into(), "running".into(), "running".into())
        );
    }

    #[test]
    fn replay_output_directory_rejects_symlinks() {
        let isolated = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = isolated.path().canonicalize().unwrap();
        std::os::unix::fs::symlink(other.path(), root.join("replay-spool")).unwrap();
        assert!(super::isolated_child_dir(&root, "replay-spool").is_err());
        assert!(super::isolated_child_dir(&root, "analysis-artifacts").is_ok());
    }
}
