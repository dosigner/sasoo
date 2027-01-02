//! Shared queue for offline replay and explicitly approved development runs.
use crate::{
    analysis::config::{ConfigInput, ConfigSnapshot, resolve_config},
    error::{Result, SasooError},
    http::{analysis::AnalysisService, papers::validate_isolated_root},
    runtime::{
        accept::{AcceptInput, PdfPreparationReceipt},
        publish::AnalysisReader,
        recovery::recover_owner,
        supervisor::{QueuePolicy, claim_next_with_mode, spawn_replay_claim},
    },
    storage::{
        db::{Db, DbAccess, db_sql_error, open_db},
        paths::RuntimePaths,
    },
    types::{PaperEpoch, PaperId},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

pub(super) struct Fixture {
    pub(super) config: ConfigSnapshot,
    pub(super) extraction_version: String,
    pub(super) files: Vec<(String, Vec<u8>)>,
}

impl Fixture {
    /// The same run with every reader field removed, for reading-session Core analysis.
    fn reader_free(&self) -> Result<Self> {
        let mut input = self.config.snapshot().clone();
        crate::analysis::reading_prompts::strip_reader(&mut input);
        let config = crate::analysis::config::resolve_config(&input)?;
        let mut files = self.files.clone();
        if let Some((_, bytes)) = files.iter_mut().find(|(name, _)| name == "manifest.json") {
            let invalid = |_| SasooError::BudgetBlocked("Invalid live manifest".into());
            let mut manifest: serde_json::Value = serde_json::from_slice(bytes).map_err(invalid)?;
            manifest["config_sha256"] = super::validation_input::hex(&config.sha256()).into();
            *bytes = serde_json::to_vec(&manifest).map_err(invalid)?;
        }
        Ok(Self {
            config,
            extraction_version: self.extraction_version.clone(),
            files,
        })
    }

    pub(super) fn live_manifest(&self) -> Option<crate::types::Hash256> {
        self.files
            .iter()
            .find(|(name, _)| name == "manifest.json")
            .map(|(_, data)| Sha256::digest(data).into())
    }
}

pub(crate) fn child_dir(parent: &Path, name: &str, create: bool) -> Result<PathBuf> {
    let path = parent.join(name);
    if create {
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    if fs::symlink_metadata(&path)?.file_type().is_symlink()
        || path.canonicalize()?.parent() != Some(parent)
        || !path.is_dir()
    {
        return Err(SasooError::Forbidden(
            "Synthetic directory leaves its isolated root".into(),
        ));
    }
    Ok(path)
}

pub(crate) fn read_file(dir: &Path, name: &str, limit: u64) -> Result<Vec<u8>> {
    let path = dir.join(name);
    if !fs::symlink_metadata(&path)?.is_file() || path.canonicalize()?.parent() != Some(dir) {
        return Err(SasooError::Forbidden(
            "Synthetic fixture leaves its directory".into(),
        ));
    }
    let mut data = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(SasooError::InvalidInput(
            "Synthetic fixture exceeds its size limit".into(),
        ));
    }
    Ok(data)
}

fn read_fixtures(root: &Path) -> Result<HashMap<i64, Arc<Fixture>>> {
    let base = child_dir(root, "synthetic", false)?;
    let papers = child_dir(&base, "papers", false)?;
    let mut fixtures = HashMap::new();
    for entry in fs::read_dir(&papers)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| SasooError::InvalidInput("Invalid synthetic paper directory".into()))?;
        let paper = name
            .parse::<i64>()
            .map_err(|_| SasooError::InvalidInput("Invalid synthetic paper ID".into()))?;
        if paper <= 0 || name != paper.to_string() {
            return Err(SasooError::InvalidInput(
                "Invalid synthetic paper ID".into(),
            ));
        }
        let dir = child_dir(&papers, &name, false)?;
        let fixture = read_fixture(&dir)?;
        if [
            crate::analysis::visualization::MODE_LIMIT,
            crate::analysis::visualization::IMAGE_LIMIT,
            crate::analysis::visualization::HTML_LIMIT,
            crate::analysis::calculator::MODE_LIMIT,
        ]
        .iter()
        .any(|key| fixture.config.snapshot().limits.contains_key(*key))
        {
            return Err(SasooError::InvalidInput(
                "Visualization requires the normal development runtime".into(),
            ));
        }
        if fixture
            .config
            .snapshot()
            .prompt_schema_hashes
            .contains_key(super::calculator_live::CONFIG_KEY)
        {
            return Err(SasooError::Forbidden(
                "Live calculator requires the development runtime".into(),
            ));
        }
        fixtures.insert(paper, Arc::new(fixture));
    }
    if fixtures.is_empty() {
        return Err(SasooError::InvalidInput(
            "At least one synthetic fixture is required".into(),
        ));
    }
    Ok(fixtures)
}

pub(super) fn read_fixture(dir: &Path) -> Result<Fixture> {
    let raw = read_file(dir, "config.json", 1024 * 1024)?;
    let input: ConfigInput = serde_json::from_slice(&raw)
        .map_err(|_| SasooError::InvalidInput("Invalid synthetic configuration".into()))?;
    let config = resolve_config(&input)?;
    if config.canonical_bytes() != raw {
        return Err(SasooError::InvalidInput(
            "Synthetic configuration must be canonical".into(),
        ));
    }
    let mut files = Vec::new();
    for (name, limit) in [
        (".synthetic-replay", 64),
        ("source.pdf", 128 * 1024 * 1024),
        ("full_text.txt", 32 * 1024 * 1024),
        ("document.json", 32 * 1024 * 1024),
        ("responses.json", 32 * 1024 * 1024),
    ] {
        files.push((name.to_owned(), read_file(dir, name, limit)?));
    }
    if files[0].1 != b"synthetic-only\n"
        || <[u8; 32]>::from(Sha256::digest(&files[1].1))
            != config.snapshot().pdf_identity.source_sha256
    {
        return Err(SasooError::InvalidInput(
            "Synthetic marker or source hash differs".into(),
        ));
    }
    let text = std::str::from_utf8(&files[2].1)
        .map_err(|_| SasooError::InvalidInput("Synthetic text must be UTF-8".into()))?;
    if text.trim().is_empty() {
        return Err(SasooError::InvalidInput("Synthetic text is empty".into()));
    }
    let document: crate::pdf::DocumentArtifact = serde_json::from_slice(&files[3].1)
        .map_err(|_| SasooError::InvalidInput("Invalid synthetic document".into()))?;
    document.validate()?;
    let pdf = &config.snapshot().pdf_identity;
    if document.source_sha256 != pdf.source_sha256
        || document.engine.name != pdf.engine
        || document.engine.revision.as_deref() != Some(pdf.engine_revision.as_str())
        || document.extraction_options_sha256 != Some(pdf.options_hash)
    {
        return Err(SasooError::InvalidInput(
            "Synthetic extraction identity differs".into(),
        ));
    }
    for (name, limit) in [("options.json", 1024), ("visual.json", 32 * 1024 * 1024)] {
        match fs::symlink_metadata(dir.join(name)) {
            Ok(_) => files.push((name.to_owned(), read_file(dir, name, limit)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let extraction_version = config.snapshot().pdf_identity.engine_revision.clone();
    Ok(Fixture {
        config,
        extraction_version,
        files,
    })
}

pub(super) type FixtureSource = Arc<dyn Fn(PaperId) -> Result<Arc<Fixture>> + Send + Sync>;

fn prepare(db: &Db, fixture: &Fixture, paper: PaperId, legacy: bool) -> Result<AcceptInput> {
    let id = paper.0;
    let (epoch, revision): (i64, i64) = db.blocking_call(move |conn| {
        conn.query_row("SELECT p.paper_epoch,s.settings_revision FROM runtime_paper_epochs p JOIN runtime_server_state s ON s.singleton=1 WHERE p.paper_id=?1", [id], |r| Ok((r.get(0)?,r.get(1)?)))
            .optional().map_err(db_sql_error)?.ok_or_else(|| SasooError::NotFound("Synthetic paper is not prepared".into()))
    })?;
    let config = fixture.config.clone();
    for reference in &config.snapshot().secret_refs {
        let key = match reference.provider {
            crate::types::ProviderId::OpenAi => "openai_api_key",
            crate::types::ProviderId::Gemini => "gemini_api_key",
        };
        let synthetic: bool = db.blocking_call(move |conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1 AND value='enc:v1:synthetic')",
                [key],
                |r| r.get(0),
            )
            .map_err(db_sql_error)
        })?;
        if !legacy && fixture.live_manifest().is_some() {
            let provider = match reference.provider {
                crate::types::ProviderId::OpenAi => "openai",
                crate::types::ProviderId::Gemini => "gemini",
            };
            let epoch = reference.epoch.0;
            let installed = db.blocking_call(move |conn| {
                conn.query_row("SELECT EXISTS(SELECT 1 FROM runtime_credential_epochs WHERE provider=?1 AND epoch=?2 AND EXISTS(SELECT 1 FROM settings WHERE key=?3 AND value LIKE 'enc:v1:%' AND value!='enc:v1:synthetic'))",
                    params![provider, epoch, key], |r| r.get::<_, bool>(0)).map_err(db_sql_error)
            })?;
            if !installed {
                return Err(SasooError::CredentialUnavailable(
                    "Approved credential is missing or changed".into(),
                ));
            }
            continue;
        }
        let isolated_openai = !legacy
            && reference.provider == crate::types::ProviderId::OpenAi
            && super::calculator_live::installed_epoch(db)? == Some(reference.epoch);
        if !synthetic && !isolated_openai {
            return Err(SasooError::Forbidden(
                "Synthetic credential marker is required".into(),
            ));
        }
    }
    let source = config.snapshot().pdf_identity.source_sha256;
    Ok(AcceptInput {
        paper_id: paper,
        pdf_receipt: PdfPreparationReceipt {
            paper_id: paper,
            paper_epoch: PaperEpoch(epoch),
            source_sha256: source,
            extraction_version: fixture.extraction_version.clone(),
            ready: true,
        },
        config,
        settings_revision: revision,
    })
}

fn reconcile_child_exit(db: &Db, lease: &crate::runtime::supervisor::Lease) -> Result<()> {
    let scope = lease.scope.clone();
    let owner = db.owner_id()?.to_owned();
    db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let active: Option<(String, bool)> = tx.query_row("SELECT e.state,e.cancel_requested FROM runtime_executions e JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.execution_id=?1 AND e.current_attempt_id=?2 AND e.generation=?3 AND (e.state IN ('claimed','running','cancelling') OR (e.state='deleted' AND e.cancel_requested=1 AND EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id))) AND a.execution_id=e.execution_id AND a.generation=e.generation AND a.state IN ('claimed','spawning','spawned','running') AND s.owner_id=?4",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0,owner],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db_sql_error)?;
        let Some((execution_state, cancelled)) = active else {
            tx.execute(
                "UPDATE analysis_runs SET pid=NULL WHERE paper_id=?1 AND generation=?2 AND pid IS NOT NULL",
                params![scope.paper_id.0, scope.generation.0],
            )
            .map_err(db_sql_error)?;
            return tx.commit().map_err(db_sql_error);
        };
        let (unknown, dispatched): (bool, bool) = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_requests r LEFT JOIN runtime_permits p ON p.request_id=r.request_id WHERE r.attempt_id=?1 AND (r.state IN ('outcome_unknown','recovery_unknown') OR p.state='remote_unknown')),
                    EXISTS(SELECT 1 FROM runtime_requests WHERE attempt_id=?1 AND state='dispatched')",
            [scope.attempt_id.0.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).map_err(db_sql_error)?;
        let state = if unknown || dispatched { "needs_reconciliation" } else if cancelled { "cancelled" } else { "recovery_pending" };
        tx.execute("UPDATE runtime_requests SET state='settled',terminal='incomplete' WHERE attempt_id=?1 AND state='prepared'",[scope.attempt_id.0.to_string()]).map_err(db_sql_error)?;
        tx.execute("UPDATE runtime_attempts SET state=?1 WHERE attempt_id=?2 AND execution_id=?3 AND generation=?4 AND state IN ('claimed','spawning','spawned','running')",params![state,scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
        if execution_state == "deleted" { return tx.commit().map_err(db_sql_error); }
        tx.execute("UPDATE runtime_executions SET state=?1 WHERE execution_id=?2 AND current_attempt_id=?3 AND generation=?4 AND state IN ('claimed','running','cancelling')",params![state,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
        tx.execute("UPDATE analysis_runs SET status=?1,pid=NULL WHERE paper_id=?2 AND generation=?3 AND status='running'",params![state,scope.paper_id.0,scope.generation.0]).map_err(db_sql_error)?;
        if state == "cancelled" { tx.execute("UPDATE papers SET status='cancelled' WHERE id=?1 AND status='analyzing'",[scope.paper_id.0]).map_err(db_sql_error)?; }
        tx.commit().map_err(db_sql_error)
    })
}

fn materialize(root: &Path, fixture: &Fixture, execution: Uuid, production: bool) -> Result<()> {
    let _ = production;
    let base = if fixture.live_manifest().is_some() {
        child_dir(root, "validation", true)?
    } else {
        child_dir(root, "synthetic", false)?
    };
    let name = execution.to_string();
    let dir = base.join(&name);
    fs::create_dir(&dir)?;
    if dir.canonicalize()?.parent() != Some(base.as_path()) {
        return Err(SasooError::Forbidden(
            "Synthetic execution leaves root".into(),
        ));
    }
    for (name, data) in &fixture.files {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(name))?;
        file.write_all(data)?;
        file.sync_all()?;
    }
    #[cfg(feature = "pdf-xberg-native")]
    if !production && fixture.live_manifest().is_some() {
        let approvals = child_dir(root, "live-analysis", false)?;
        let snapshot = fixture.config.snapshot();
        let name = format!(
            "{}.json",
            super::validation_input::hex(&snapshot.pdf_identity.source_sha256)
        );
        let expected = snapshot
            .prompt_schema_hashes
            .get(super::live_analysis::APPROVAL)
            .ok_or_else(|| SasooError::BudgetBlocked("Missing approval digest".into()))?;
        // Move the one-run approval out of the pending directory before starting the worker.
        std::fs::rename(approvals.join(name), dir.join("approval.json"))?;
        let bytes = read_file(&dir, "approval.json", 1024 * 1024)?;
        if Sha256::digest(bytes).as_slice() != expected {
            return Err(SasooError::BudgetBlocked(
                "Live approval changed during dispatch".into(),
            ));
        }
        crate::storage::durability::sync_directory(&approvals)?;
    }
    crate::storage::durability::sync_directory(&dir)?;
    crate::storage::durability::sync_directory(&base)?;
    Ok(())
}

fn mark_unstarted(db: &Db, lease: &crate::runtime::supervisor::Lease) -> Result<()> {
    let scope = lease.scope.clone();
    let owner = db.owner_id()?.to_owned();
    db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let changed = tx.execute("UPDATE runtime_attempts SET state='failed' WHERE attempt_id=?1 AND execution_id=?2 AND generation=?3 AND state='claimed' AND EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND owner_id=?4 AND quiescing=0)",params![scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0,owner]).map_err(db_sql_error)?;
        if changed != 1 { return Err(SasooError::FenceLost("Unstarted synthetic attempt lost its fence".into())); }
        let changed = tx.execute("UPDATE runtime_executions SET state='failed' WHERE execution_id=?1 AND current_attempt_id=?2 AND generation=?3 AND state='claimed'",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
        if changed != 1 { return Err(SasooError::FenceLost("Unstarted synthetic execution changed".into())); }
        let changed = tx.execute("UPDATE analysis_runs SET status='failed' WHERE paper_id=?1 AND generation=?2 AND status='running'",params![scope.paper_id.0,scope.generation.0]).map_err(db_sql_error)?;
        if changed != 1 { return Err(SasooError::FenceLost("Unstarted synthetic analysis changed".into())); }
        tx.execute("UPDATE papers SET status='error' WHERE id=?1 AND status='analyzing'", [scope.paper_id.0]).map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)
    })
}

fn now_ms() -> Result<i64> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SasooError::Internal("Clock predates epoch".into()))?
            .as_millis(),
    )
    .map_err(|_| SasooError::Internal("Clock is out of range".into()))
}

/// The input DB must already have the owned runtime schema and synthetic rows.
pub fn open(
    root: &Path,
    executable: PathBuf,
    shutdown: watch::Receiver<bool>,
) -> Result<Arc<AnalysisService>> {
    let root = validate_isolated_root(root)?;
    let fixtures = read_fixtures(&root)?;
    let source: FixtureSource = Arc::new(move |paper| {
        fixtures
            .get(&paper.0)
            .cloned()
            .ok_or_else(|| SasooError::NotFound("No synthetic fixture for paper".into()))
    });
    let paths = runtime_paths(&root);
    let db = open_db(&paths, DbAccess::ServerOwner)?;
    open_queue(root, db, executable, source, shutdown, true)
}

fn runtime_paths(root: &Path) -> RuntimePaths {
    RuntimePaths {
        app_data_root: root.to_path_buf(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.to_path_buf(),
        library_root: root.to_path_buf(),
        library_search_roots: vec![root.to_path_buf()],
        owner_lock_path: root.join("owner.lock"),
    }
}

pub(super) fn open_queue(
    root: PathBuf,
    db: Db,
    executable: PathBuf,
    fixtures: FixtureSource,
    shutdown: watch::Receiver<bool>,
    preserve_status: bool,
) -> Result<Arc<AnalysisService>> {
    open_queue_with_mode(
        root,
        db,
        executable,
        fixtures,
        shutdown,
        preserve_status,
        false,
    )
}

pub(super) fn open_queue_with_mode(
    root: PathBuf,
    db: Db,
    executable: PathBuf,
    fixtures: FixtureSource,
    shutdown: watch::Receiver<bool>,
    preserve_status: bool,
    production: bool,
) -> Result<Arc<AnalysisService>> {
    let spool = child_dir(&root, "replay-spool", true)?;
    let recovery = recover_owner(&db, &spool)?;
    if recovery.replayed_outcomes != 0 || recovery.recovered_runs != 0 {
        eprintln!(
            "Synthetic recovery: {} outcomes, {} runs",
            recovery.replayed_outcomes, recovery.recovered_runs
        );
    }
    let artifacts = child_dir(&root, "analysis-artifacts", true)?;
    child_dir(&artifacts, "staging", true)?;
    child_dir(&artifacts, "results", true)?;
    let reader = AnalysisReader::open(
        open_db(&runtime_paths(&root), DbAccess::ReadOnly)?,
        artifacts,
    )?;
    let notify = Arc::new(Notify::new());
    let prepare_db = db.clone();
    let prepare_fixtures = fixtures.clone();
    let prepare = Arc::new(move |paper| {
        prepare(
            &prepare_db,
            prepare_fixtures(paper)?.as_ref(),
            paper,
            preserve_status,
        )
    });
    let core_db = db.clone();
    let core_fixtures = fixtures.clone();
    let core_prepare = Arc::new(move |paper| {
        self::prepare(
            &core_db,
            &core_fixtures(paper)?.reader_free()?,
            paper,
            preserve_status,
        )
    });
    let signal = notify.clone();
    let (done_tx, done_rx) = watch::channel(false);
    let service = AnalysisService::new_with_mode(db.clone(), reader, prepare, production)?
        .with_core_prepare(core_prepare);
    let service = if preserve_status {
        service.with_synthetic_accept()
    } else {
        service
    };
    let service = service
        .with_shutdown_done(done_rx)
        .with_supervisor(Arc::new(move |_| {
            let signal = signal.clone();
            Box::pin(async move {
                signal.notify_one();
            })
        }));
    let mut shutdown = shutdown;
    let (stop, stopping) = watch::channel(false);
    let owner = db.clone();
    let receipt_db = db.clone();
    // Revoke admission even while the supervisor waits for the worker handshake.
    let fence = tokio::spawn(async move {
        let _ = shutdown.wait_for(|stop| *stop).await;
        let result = quiesce(&owner, !preserve_status).await;
        let _ = stop.send(true);
        result
    });
    tokio::spawn(async move {
        let result = supervise(db, root, executable, fixtures, notify, stopping, production).await;
        match (result, fence.await) {
            (Ok(observed), Ok(Ok(revoked))) => {
                match shutdown_receipt(&receipt_db, revoked, observed).await {
                    Ok(receipt) => {
                        eprintln!("Runtime shutdown {receipt}");
                        let _ = done_tx.send(true);
                    }
                    Err(error) => eprintln!("Runtime shutdown incomplete: {error}"),
                }
            }
            _ => eprintln!("Runtime shutdown incomplete, recovery required"),
        }
    });
    Ok(Arc::new(service))
}

async fn supervise(
    db: Db,
    root: PathBuf,
    executable: PathBuf,
    fixtures: FixtureSource,
    notify: Arc<Notify>,
    mut shutdown: watch::Receiver<bool>,
    production: bool,
) -> Result<Option<Uuid>> {
    let policy = QueuePolicy {
        max_active: 1,
        max_attempts: 3,
        backoff_ms: 1000,
        lease_ms: 30_000,
        boot_id: Uuid::new_v4().to_string(),
    };
    loop {
        tokio::select! {
            _ = notify.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
            changed = shutdown.changed() => { if changed.is_err() || *shutdown.borrow() { break; } }
        }
        if *shutdown.borrow() {
            break;
        }
        loop {
            if *shutdown.borrow() {
                return Ok(None);
            }
            let lease = match now_ms() {
                Ok(now) => match claim_next_with_mode(&db, now, &policy, production).await {
                    Ok(Some(lease)) => lease,
                    Ok(None) => break,
                    Err(error) => {
                        eprintln!("Synthetic claim failed: {error}");
                        break;
                    }
                },
                Err(error) => {
                    eprintln!("Synthetic clock failed: {error}");
                    break;
                }
            };
            let prepared = fixtures(lease.scope.paper_id).and_then(|fixture| {
                let execution = lease.scope.execution_id.0;
                let root = root.clone();
                db.blocking_call(move |conn| {
                    let claim: Option<(String, Vec<u8>)> = conn.query_row(
                        "SELECT extraction_version,config_hash FROM runtime_executions WHERE execution_id=?1 AND state='claimed' AND cancel_requested=0 AND EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND quiescing=0)",
                        [execution.to_string()], |row| Ok((row.get(0)?, row.get(1)?))
                    ).optional().map_err(db_sql_error)?;
                    // Cancellation or deletion can revoke the claim during PDF preparation.
                    let Some((version, config_hash)) = claim else { return Ok(None); };
                    // A reading-session run froze the reader-free form of this fixture.
                    let fixture = if config_hash != fixture.config.sha256() {
                        Arc::new(fixture.reader_free()?)
                    } else {
                        fixture
                    };
                    if version != fixture.extraction_version || config_hash != fixture.config.sha256() {
                        return Err(SasooError::Conflict("Prepared extraction or configuration changed".into()));
                    }
                    // Serialize creation with deletion on the owner connection.
                    materialize(&root, &fixture, execution, production)?;
                    Ok(Some(fixture.live_manifest()))
                })
            });
            let manifest = match prepared {
                Ok(Some(hash)) => hash,
                Ok(None) => {
                    reconcile_child_exit(&db, &lease)?;
                    break;
                }
                Err(error) => {
                    eprintln!("Synthetic fixture preparation failed: {error}");
                    if let Err(error) = mark_unstarted(&db, &lease) {
                        eprintln!("Synthetic attempt reconciliation required: {error}");
                        reconcile_child_exit(&db, &lease)?;
                    }
                    break;
                }
            };
            let spawned = match manifest {
                Some(hash) if production => {
                    super::supervisor::spawn_production_claim(&db, &lease, &executable, hash).await
                }
                Some(hash) => {
                    super::supervisor::spawn_validation_claim(&db, &lease, &executable, hash).await
                }
                None => spawn_replay_claim(&db, &lease, &executable).await,
            };
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    eprintln!("Synthetic spawn requires inspection: {error:?}");
                    reconcile_child_exit(&db, &lease)?;
                    break;
                }
            };
            if let Some(mut stderr) = child.stderr.take() {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut stderr, &mut std::io::sink());
                });
            }
            let mut stopping = false;
            let mut cancel_sent = false;
            let mut stop_at = None;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!("Synthetic child status unavailable: {error}");
                        let _ = child.kill();
                        child.wait()?;
                        break;
                    }
                }
                if stop_at
                    .is_some_and(|at: std::time::Instant| at.elapsed() > Duration::from_secs(3))
                {
                    let _ = child.kill();
                    child.wait()?;
                    break;
                }
                if !cancel_sent {
                    let execution = lease.scope.execution_id.0.to_string();
                    match db.call(move |conn| conn.query_row("SELECT cancel_requested FROM runtime_executions WHERE execution_id=?1", [execution], |r| r.get::<_, bool>(0)).map_err(db_sql_error)).await {
                        Ok(true) => { cancel_sent = true; stop_at = Some(std::time::Instant::now()); drop(child.stdin.take()); }
                        Ok(false) => {}
                        Err(error) => eprintln!("Synthetic cancellation check failed: {error}"),
                    }
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {},
                    changed = shutdown.changed(), if !stopping => {
                        if changed.is_err() || *shutdown.borrow() {
                            stopping = true;
                            stop_at = Some(std::time::Instant::now());
                            drop(child.stdin.take());
                        }
                    }
                }
            }
            reconcile_child_exit(&db, &lease)?;
            if stopping || *shutdown.borrow() {
                return Ok(Some(lease.scope.attempt_id.0));
            }
        }
    }
    Ok(None)
}

async fn quiesce(db: &Db, cancel_on_quit: bool) -> Result<i64> {
    let owner = db.owner_id()?.to_owned();
    db.call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let changed = tx
            .execute(
                "UPDATE runtime_server_state SET quiescing=1 WHERE singleton=1 AND owner_id=?1",
                [owner],
            )
            .map_err(db_sql_error)?;
        if changed != 1 {
            return Err(SasooError::FenceLost(
                "Shutdown lost server ownership".into(),
            ));
        }
        // Connection-local snapshots keep counts specific to this shutdown.
        tx.execute_batch("CREATE TEMP TABLE quit_attempts AS
            SELECT attempt_id FROM runtime_attempts WHERE state IN ('claimed','spawning','spawned','running');
            CREATE TEMP TABLE quit_requests AS
            SELECT request_id FROM runtime_requests WHERE state IN ('prepared','dispatched','outcome_unknown','recovery_unknown');").map_err(db_sql_error)?;
        let revoked = tx.query_row("SELECT count(*) FROM temp.quit_attempts", [], |r| r.get(0)).map_err(db_sql_error)?;
        if cancel_on_quit {
            tx.execute("UPDATE runtime_executions SET state='cancelling',cancel_requested=1 WHERE state IN ('claimed','running') AND EXISTS(SELECT 1 FROM runtime_paper_epochs p WHERE p.paper_id=runtime_executions.paper_id AND p.current_execution_id=runtime_executions.execution_id)", []).map_err(db_sql_error)?;
            tx.execute("UPDATE analysis_runs SET cancel_requested=1 WHERE status='running' AND EXISTS(SELECT 1 FROM runtime_executions e WHERE e.paper_id=analysis_runs.paper_id AND e.generation=analysis_runs.generation AND e.state='cancelling')", []).map_err(db_sql_error)?;
        }
        tx.commit().map_err(db_sql_error)?;
        Ok(revoked)
    })
    .await
}

async fn shutdown_receipt(
    db: &Db,
    revoked: i64,
    observed: Option<Uuid>,
) -> Result<serde_json::Value> {
    db.call(move |conn| {
        let (active, exited, settled, unknown): (i64, i64, i64, i64) = conn.query_row(
            "SELECT
                (SELECT count(*) FROM runtime_attempts JOIN temp.quit_attempts USING(attempt_id) WHERE state IN ('claimed','spawning','spawned','running')),
                (SELECT count(*) FROM temp.quit_attempts WHERE attempt_id=?1),
                (SELECT count(*) FROM runtime_requests JOIN temp.quit_requests USING(request_id) WHERE state='settled'),
                (SELECT count(*) FROM runtime_requests JOIN temp.quit_requests USING(request_id) WHERE state IN ('dispatched','outcome_unknown','recovery_unknown'))",
            [observed.map(|id|id.to_string())],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ).map_err(db_sql_error)?;
        if active != 0 {
            return Err(SasooError::Incomplete("Worker cleanup remains unresolved".into()));
        }
        Ok(serde_json::json!({
            "revoked_attempts": revoked,
            "workers_observed_exited": exited,
            "settled_requests": settled,
            "preserved_unknown": unknown,
        }))
    }).await
}

#[cfg(all(test, feature = "pdf-xberg-native"))]
mod approval_tests {
    use super::*;
    use crate::pdf::{
        PdfInput, artifacts::VersionReceipt, extract_document, native::native_options,
    };
    use crate::runtime::{live_analysis, validation_input};
    use serde_json::json;

    #[test]
    fn uploaded_pdf_uses_exactly_one_hash_bound_approval_without_a_cassette() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let source = include_bytes!("../../tests/fixtures/stage/synthetic-figure.pdf");
        let path = root.join("source.pdf");
        fs::write(&path, source).unwrap();
        let hash = Sha256::digest(source);
        let options = native_options();
        let document = extract_document(
            &PdfInput {
                path: path.clone(),
                source_sha256: hash.into(),
            },
            &options,
            &tokio_util::sync::CancellationToken::new(),
        )
        .unwrap();
        let receipt = VersionReceipt {
            version: "native-v1".into(),
            source_sha256: format!("{hash:x}"),
            document_sha256: crate::pdf::artifacts::hash(&serde_json::to_vec(&document).unwrap()),
            options,
            settings_bytes: String::new(),
            text_state: "ready".into(),
            pages_with_text: 1,
            physical_pages: 1,
            visual_ready: false,
            analysis_state: "pending".into(),
            metadata_state: "unknown".into(),
            page_evidence: "unverified".into(),
        };
        let mut config: ConfigInput = serde_json::from_slice(include_bytes!(
            "../../../../docs/validation/rust-backend/remaining-work-20261117/task-d/config-openai-epoch1.json"
        )).unwrap();
        config.pdf_identity.source_sha256 = hash.into();
        let grant = json!({"approval_id":Uuid::new_v4(), "config":config,
            "max_requests":6,"max_output_tokens":24000,"max_usd":"2"});
        let pending = child_dir(&root, "live-analysis", true)
            .unwrap()
            .join(format!("{hash:x}.json"));
        fs::write(&pending, grant.to_string()).unwrap();
        fs::create_dir(root.join("library")).unwrap();
        fs::write(
            root.join(".sasoo-rust-isolated-fixture"),
            "synthetic-only\n",
        )
        .unwrap();
        let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
        db.execute_batch(r#"CREATE TABLE settings (key TEXT PRIMARY KEY,value TEXT);
        INSERT INTO settings VALUES ('research_context','reader-context-fixture'),('default_explanation_level','undergrad'),('research_areas','["optics"]'),('agent_overrides','{"general":{"visual":"visual-only-fixture","deep_dive":"deep-only-fixture"}}'),('unrelated','do-not-forward');"#).unwrap();
        let reader = crate::http::library::LibraryReader::open(&root).unwrap();
        let fixture =
            live_analysis::prepare(&reader.db, &root, PaperId(1), &path, &receipt, &document)
                .unwrap()
                .unwrap();
        use crate::analysis::{graph::AnalysisPhase, pipeline_driver::RealDriver};
        let frozen = fixture.config.snapshot();
        assert_eq!(frozen.frozen_agent_catalog.len(), 5);
        assert_eq!(frozen.profile["explanation_level"], "undergrad");
        assert_eq!(frozen.profile["research_areas"], json!(["optics"]));
        assert!(!frozen.profile.to_string().contains("do-not-forward"));
        db.execute("DELETE FROM settings", []).unwrap();
        for (phase, expected, excluded) in [
            (
                AnalysisPhase::Visual,
                "visual-only-fixture",
                "deep-only-fixture",
            ),
            (
                AnalysisPhase::DeepDive,
                "deep-only-fixture",
                "visual-only-fixture",
            ),
        ] {
            let prompt = RealDriver::instruction(frozen, phase, &[]);
            assert!(prompt.contains("reader-context-fixture"));
            assert!(prompt.contains(expected));
            assert!(!prompt.contains(excluded));
        }
        let execution = Uuid::new_v4();
        materialize(&root, &fixture, execution, false).unwrap();
        let run = root.join("validation").join(execution.to_string());
        let manifest = fs::read(run.join("manifest.json")).unwrap();
        assert_eq!(
            fixture.live_manifest().unwrap().as_slice(),
            Sha256::digest(&manifest).as_slice()
        );
        let parsed = serde_json::from_slice(&manifest).unwrap();
        live_analysis::verify_approval(&run, fixture.config.snapshot(), &parsed).unwrap();
        assert!(!pending.exists());
        assert!(
            live_analysis::prepare(&reader.db, &root, PaperId(1), &path, &receipt, &document)
                .unwrap()
                .is_none()
        );
        fs::write(run.join("approval.json"), "{}").unwrap();
        assert!(live_analysis::verify_approval(&run, fixture.config.snapshot(), &parsed).is_err());
        assert!(materialize(&root, &fixture, Uuid::new_v4(), false).is_err());
        assert_eq!(validation_input::hex(&hash), receipt.source_sha256);
    }

    #[test]
    fn live_analysis_applies_per_paper_focus_and_explanation_level() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let source = include_bytes!("../../tests/fixtures/stage/synthetic-figure.pdf");
        let path = root.join("source.pdf");
        fs::write(&path, source).unwrap();
        let hash = Sha256::digest(source);
        let options = native_options();
        let document = extract_document(
            &PdfInput {
                path: path.clone(),
                source_sha256: hash.into(),
            },
            &options,
            &tokio_util::sync::CancellationToken::new(),
        )
        .unwrap();
        let receipt = VersionReceipt {
            version: "native-v1".into(),
            source_sha256: format!("{hash:x}"),
            document_sha256: crate::pdf::artifacts::hash(&serde_json::to_vec(&document).unwrap()),
            options,
            settings_bytes: String::new(),
            text_state: "ready".into(),
            pages_with_text: 1,
            physical_pages: 1,
            visual_ready: false,
            analysis_state: "pending".into(),
            metadata_state: "unknown".into(),
            page_evidence: "unverified".into(),
        };
        let mut config: ConfigInput = serde_json::from_slice(include_bytes!(
            "../../../../docs/validation/rust-backend/remaining-work-20261117/task-d/config-openai-epoch1.json"
        )).unwrap();
        config.pdf_identity.source_sha256 = hash.into();
        let grant = json!({"approval_id":Uuid::new_v4(), "config":config,
            "max_requests":6,"max_output_tokens":24000,"max_usd":"2"});
        let pending = child_dir(&root, "live-analysis", true)
            .unwrap()
            .join(format!("{hash:x}.json"));
        fs::write(&pending, grant.to_string()).unwrap();
        fs::create_dir(root.join("library")).unwrap();
        fs::write(
            root.join(".sasoo-rust-isolated-fixture"),
            "synthetic-only\n",
        )
        .unwrap();
        let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
        db.execute_batch(r#"
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT);
            INSERT INTO settings VALUES ('default_explanation_level', 'undergrad');
            CREATE TABLE papers (id INTEGER PRIMARY KEY, analysis_focus TEXT, explanation_level TEXT);
            INSERT INTO papers VALUES (1, '{"chips":["reproduction","theory","ignored_key"],"note":"수식 유도 중심으로 설명해줘","secret":"drop"}', 'phd');
        "#).unwrap();
        let reader = crate::http::library::LibraryReader::open(&root).unwrap();
        let fixture =
            live_analysis::prepare(&reader.db, &root, PaperId(1), &path, &receipt, &document)
                .unwrap()
                .unwrap();
        use crate::analysis::{graph::AnalysisPhase, pipeline_driver::RealDriver, prompts};
        let frozen = fixture.config.snapshot();
        assert_eq!(
            frozen.focus,
            json!({"chips": ["reproduction", "theory"], "note": "수식 유도 중심으로 설명해줘"})
        );
        assert_eq!(frozen.profile["explanation_level"], "phd");
        let prompt = RealDriver::instruction(frozen, AnalysisPhase::DeepDive, &[]);
        assert!(prompt.contains("재현 방법"));
        assert!(prompt.contains("수식·이론"));
        assert!(prompt.contains("수식 유도 중심으로 설명해줘"));
        assert!(prompt.contains(prompts::explanation_level("phd")));
        assert!(!prompt.contains("ignored_key"));
        assert!(!prompt.contains("drop"));
    }
}

#[cfg(test)]
mod reader_free_tests {
    use super::*;
    use crate::analysis::config::{ConfigInput, FrozenAgent, PdfIdentity, resolve_config};
    use crate::types::{KeyEpoch, ProviderId, SecretRef};

    #[test]
    fn reader_free_fixture_drops_reader_fields_and_rebinds_the_manifest() {
        let input = ConfigInput {
            schema_version: 1,
            provider_roles: [("deep_dive".to_owned(), ProviderId::OpenAi)].into(),
            models: [("deep_dive".to_owned(), "m".to_owned())].into(),
            efforts: [("deep_dive".to_owned(), None)].into(),
            prompt_schema_hashes: [("p".to_owned(), [3; 32])].into(),
            raw_agent_hash: None,
            frozen_agent_catalog: vec![FrozenAgent {
                name: "photon".into(),
                enabled: true,
                keywords: vec![],
                raw_md: "# photon".into(),
                sha256: Sha256::digest(b"# photon").into(),
            }],
            agent_selection_policy_version: "legacy-policy-v1".into(),
            profile: serde_json::json!({"research_context": "SECRET", "agent_overrides": {}}),
            focus: serde_json::json!({"note": "SECRET"}),
            pdf_identity: PdfIdentity {
                source_sha256: [1; 32],
                engine: "e".into(),
                engine_revision: "r".into(),
                options_hash: [2; 32],
            },
            limits: [("single_attempt".to_owned(), 1)].into(),
            cache_version: "v".into(),
            secret_refs: vec![SecretRef {
                provider: ProviderId::OpenAi,
                epoch: KeyEpoch(1),
            }],
        };
        let config = resolve_config(&input).unwrap();
        let fixture = Fixture {
            files: vec![(
                "manifest.json".into(),
                serde_json::to_vec(&serde_json::json!({"config_sha256": "old", "max_usd": "1"}))
                    .unwrap(),
            )],
            config,
            extraction_version: "x".into(),
        };
        let free = fixture.reader_free().unwrap();
        assert!(!String::from_utf8_lossy(free.config.canonical_bytes()).contains("SECRET"));
        let manifest: serde_json::Value = serde_json::from_slice(&free.files[0].1).unwrap();
        assert_eq!(
            manifest["config_sha256"],
            super::super::validation_input::hex(&free.config.sha256())
        );
        assert_eq!(manifest["max_usd"], "1");
    }
}
