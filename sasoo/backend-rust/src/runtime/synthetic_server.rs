//! Explicit synthetic-only server wiring. No live provider transport is used.
use crate::{
    analysis::config::{ConfigInput, ConfigSnapshot, resolve_config},
    error::{Result, SasooError},
    http::{analysis::AnalysisService, papers::validate_isolated_root},
    runtime::{
        accept::{AcceptInput, PdfPreparationReceipt},
        publish::AnalysisReader,
        recovery::recover_owner,
        supervisor::{QueuePolicy, claim_next, spawn_replay_claim},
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

pub(super) fn child_dir(parent: &Path, name: &str, create: bool) -> Result<PathBuf> {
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

pub(super) fn read_file(dir: &Path, name: &str, limit: u64) -> Result<Vec<u8>> {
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
        let active: Option<(String, bool)> = tx.query_row("SELECT e.state,e.cancel_requested FROM runtime_executions e JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.execution_id=?1 AND e.current_attempt_id=?2 AND e.generation=?3 AND e.state IN ('claimed','running','cancelling') AND a.state IN ('claimed','spawning','spawned','running') AND s.owner_id=?4",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0,owner],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db_sql_error)?;
        let Some((_, cancelled)) = active else { return Ok(()); };
        let (unknown, dispatched): (bool, bool) = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE attempt_id=?1 AND state IN ('outcome_unknown','recovery_unknown')), EXISTS(SELECT 1 FROM runtime_requests WHERE attempt_id=?1 AND state='dispatched')",[scope.attempt_id.0.to_string()],|r|Ok((r.get(0)?,r.get(1)?))).map_err(db_sql_error)?;
        let state = if unknown || dispatched { "needs_reconciliation" } else if cancelled { "cancelled" } else { "recovery_pending" };
        tx.execute("UPDATE runtime_requests SET state='settled',terminal='incomplete' WHERE attempt_id=?1 AND state='prepared'",[scope.attempt_id.0.to_string()]).map_err(db_sql_error)?;
        tx.execute("UPDATE runtime_attempts SET state=?1 WHERE attempt_id=?2 AND execution_id=?3 AND generation=?4 AND state IN ('claimed','spawning','spawned','running')",params![state,scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
        tx.execute("UPDATE runtime_executions SET state=?1 WHERE execution_id=?2 AND current_attempt_id=?3 AND generation=?4 AND state IN ('claimed','running','cancelling')",params![state,scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
        tx.execute("UPDATE analysis_runs SET status=?1 WHERE paper_id=?2 AND generation=?3 AND status='running'",params![state,scope.paper_id.0,scope.generation.0]).map_err(db_sql_error)?;
        if state == "cancelled" { tx.execute("UPDATE papers SET status='cancelled' WHERE id=?1 AND status='analyzing'",[scope.paper_id.0]).map_err(db_sql_error)?; }
        tx.commit().map_err(db_sql_error)
    })
}

fn materialize(root: &Path, fixture: &Fixture, execution: Uuid) -> Result<()> {
    let base = child_dir(root, "synthetic", false)?;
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
    let signal = notify.clone();
    let (done_tx, done_rx) = watch::channel(false);
    let service = AnalysisService::new(db.clone(), reader, prepare)?;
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
    tokio::spawn(async move {
        supervise(
            db,
            root,
            executable,
            fixtures,
            notify,
            shutdown,
            !preserve_status,
        )
        .await;
        let _ = done_tx.send(true);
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
    cancel_on_quit: bool,
) {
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
            let lease = match now_ms() {
                Ok(now) => match claim_next(&db, now, &policy).await {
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
                let id = lease.scope.execution_id.0.to_string();
                let (version, config_hash): (String, Vec<u8>) = db.blocking_call(move |conn| {
                    conn.query_row("SELECT extraction_version,config_hash FROM runtime_executions WHERE execution_id=?1", [id], |row| Ok((row.get(0)?, row.get(1)?))).map_err(db_sql_error)
                })?;
                if version != fixture.extraction_version || config_hash != fixture.config.sha256() {
                    return Err(SasooError::Conflict("Prepared extraction or configuration changed".into()));
                }
                materialize(&root, &fixture, lease.scope.execution_id.0)
            });
            if let Err(error) = prepared {
                eprintln!("Synthetic fixture preparation failed: {error}");
                if let Err(error) = mark_unstarted(&db, &lease) {
                    eprintln!("Synthetic attempt reconciliation required: {error}");
                    if let Err(error) = reconcile_child_exit(&db, &lease) {
                        eprintln!("Synthetic attempt remains unresolved: {error}");
                    }
                }
                break;
            }
            let mut child = match spawn_replay_claim(&db, &lease, &executable).await {
                Ok(child) => child,
                Err(error) => {
                    eprintln!("Synthetic spawn requires inspection: {error:?}");
                    if let Err(error) = reconcile_child_exit(&db, &lease) {
                        eprintln!("Synthetic spawn reconciliation required: {error}");
                    }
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
                        let _ = child.wait();
                        break;
                    }
                }
                if stop_at
                    .is_some_and(|at: std::time::Instant| at.elapsed() > Duration::from_secs(3))
                {
                    let _ = child.kill();
                    let _ = child.wait();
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
                            if cancel_on_quit {
                                let _ = crate::storage::executions::cancel_execution(
                                    &db, lease.scope.paper_id, &lease.scope.execution_id.0.to_string()
                                ).await;
                            }
                            if let Err(error) = quiesce(&db).await { eprintln!("Synthetic shutdown fence failed: {error}"); }
                            stop_at = Some(std::time::Instant::now());
                            drop(child.stdin.take());
                        }
                    }
                }
            }
            if let Err(error) = reconcile_child_exit(&db, &lease) {
                eprintln!("Synthetic child reconciliation required: {error}");
            }
            if stopping || *shutdown.borrow() {
                return;
            }
        }
    }
    if let Err(error) = quiesce(&db).await {
        eprintln!("Synthetic shutdown fence failed: {error}");
    }
}

async fn quiesce(db: &Db) -> Result<()> {
    let owner = db.owner_id()?.to_owned();
    db.call(move |conn| {
        let changed = conn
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
        Ok(())
    })
    .await
}
