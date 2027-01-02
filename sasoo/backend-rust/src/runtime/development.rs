//! Isolated development server with native uploads and opt-in, PDF-bound provider access.
use super::calculator_live::{self, Approval};
use super::synthetic_server::{
    FixtureSource, child_dir, open_queue, open_queue_with_mode, read_file, read_fixture,
};
use crate::{
    analysis::config::ConfigInput,
    error::{Result, SasooError},
    http::analysis::AnalysisService,
    storage::{
        credentials::{provider_name, setting_name},
        db::{Db, db_sql_error},
        migrations::{
            create_backup, create_backup_in, ensure_credential_providers, migrate_owned_db,
        },
    },
    types::PaperId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;
use uuid::Uuid;

pub fn open(
    root: PathBuf,
    executable: PathBuf,
    shutdown: watch::Receiver<bool>,
) -> Result<(Arc<AnalysisService>, Arc<crate::pdf::import::PdfCandidate>)> {
    use crate::pdf::{
        artifacts::{full_text, page_text},
        import::{CANDIDATE_MARKER, PdfCandidate},
        process::Policy,
    };

    let root = crate::http::papers::validate_isolated_root(&root)?;
    if read_file(&root, ".sasoo-rust-development", 64)? != b"isolated-replay-v1\n" {
        return Err(SasooError::Forbidden(
            "A Rust development root marker is required".into(),
        ));
    }
    let base = child_dir(&root, "synthetic", true)?;
    let cassettes = child_dir(&base, "uploads", true)?;
    child_dir(&root, "library", true)?;
    initialize_database(&root)?;
    let marker = root.join(".sasoo-rust-pdf-candidate");
    if !marker.exists() {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)?
            .write_all(CANDIDATE_MARKER.as_bytes())?;
    }
    let pdf = Arc::new(
        PdfCandidate::open_runtime(&root)?
            .with_execution(Policy::new(executable.clone(), Duration::from_secs(90))),
    );
    let db = pdf.db.clone();
    let initialized = db.blocking_call(|conn| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='runtime_server_state')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db_sql_error)
    })?;
    if !initialized {
        let backup = create_backup(
            &db,
            &root.join(format!("before-runtime-{}.sqlite", Uuid::new_v4())),
        )?;
        migrate_owned_db(&db, &backup)?;
    }
    ensure_credential_providers(&db, false)?;
    crate::storage::discussion::ensure_discussion_context(&db)?;
    crate::storage::migrations::ensure_reading_sessions_schema(&db)?;
    let prepare_pdf = pdf.clone();
    let credential_db = db.clone();
    let approval_root = root.clone();
    let source: FixtureSource = Arc::new(move |paper| {
        let (path, receipt, document) = prepare_pdf.analysis_source(paper)?;
        if let Some(live) = super::live_analysis::prepare(
            &credential_db,
            &approval_root,
            paper,
            &path,
            &receipt,
            &document,
        )? {
            return Ok(Arc::new(live));
        }
        let dir =
            child_dir(&cassettes, &receipt.source_sha256, false).map_err(|error| match error {
                SasooError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
                    SasooError::BudgetBlocked(
                        "No offline provider cassette is available for this PDF".into(),
                    )
                }
                other => other,
            })?;
        let mut fixture = read_fixture(&dir)?;
        let text = full_text(&page_text(&document)).into_bytes();
        let document = serde_json::to_vec(&document)
            .map_err(|_| SasooError::Incomplete("Cannot serialize native extraction".into()))?;
        let pdf_bytes = crate::pdf::artifacts::read_bounded(
            &path,
            crate::pdf::artifacts::MAX_PDF_BYTES as u64,
        )?;
        for (name, actual) in [
            ("source.pdf", pdf_bytes),
            ("full_text.txt", text),
            ("document.json", document),
        ] {
            let saved = fixture
                .files
                .iter_mut()
                .find(|(key, _)| key == name)
                .expect("required fixture file");
            if saved.1 != actual {
                return Err(SasooError::Conflict(
                    "Provider cassette does not match the uploaded extraction".into(),
                ));
            }
            saved.1 = actual;
        }
        let approval_bytes = match fs::symlink_metadata(dir.join(calculator_live::FILE)) {
            Ok(_) => Some(read_file(&dir, calculator_live::FILE, 4096)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        // The worker may start after this directory has changed. Bind the exact cassette to its claim.
        let mut digest = Sha256::new();
        for (name, bytes) in &fixture.files {
            digest.update((name.len() as u64).to_le_bytes());
            digest.update(name);
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        let mut input = fixture.config.snapshot().clone();
        // Freeze paper options before checking approvals. Replay still requires exact request matches.
        apply_paper_analysis_options(&credential_db, paper, &mut input)?;
        input
            .prompt_schema_hashes
            .insert("offline_provider_cassette".into(), digest.finalize().into());
        for key in [
            crate::analysis::visualization::MODE_LIMIT,
            crate::analysis::visualization::HTML_LIMIT,
        ] {
            input.limits.remove(key);
            if input.limits.get("synthetic_pdf_input") == Some(&1) {
                input.limits.insert(key.into(), 1);
            }
        }
        input
            .prompt_schema_hashes
            .remove(calculator_live::CONFIG_KEY);
        let installed_epoch = calculator_live::installed_epoch(&credential_db)?;
        if let Some(epoch) = installed_epoch {
            for reference in &mut input.secret_refs {
                if reference.provider == crate::types::ProviderId::OpenAi {
                    reference.epoch = epoch;
                }
            }
        }
        if let Some(raw) = approval_bytes {
            let snapshot = crate::analysis::config::resolve_config(&input)?;
            let (_, bytes) = fixture
                .files
                .iter()
                .find(|(name, _)| name == "full_text.txt")
                .expect("required fixture text");
            let text = std::str::from_utf8(bytes)
                .map_err(|_| SasooError::InvalidInput("Invalid calculator source text".into()))?;
            if !crate::analysis::calculator::enabled(&snapshot, text) {
                return Err(SasooError::BudgetBlocked(
                    "The approval requires an enabled calculator with a supported equation".into(),
                ));
            }
            let approval: Approval = serde_json::from_slice(&raw)
                .map_err(|_| SasooError::InvalidInput("Invalid calculator live approval".into()))?;
            approval.check_request(&approval_root, &snapshot, text)?;
            approval.check_unused(&credential_db)?;
            if installed_epoch.is_none() {
                return Err(SasooError::CredentialUnavailable(
                    "Configure an OpenAI credential in the isolated development library".into(),
                ));
            }
            if installed_epoch != Some(approval.credential_epoch) {
                return Err(SasooError::CredentialUnavailable(
                    "The approved OpenAI credential changed. Approve the request again.".into(),
                ));
            }
            input.prompt_schema_hashes.insert(
                calculator_live::CONFIG_KEY.into(),
                Sha256::digest(&raw).into(),
            );
            fixture.files.push((calculator_live::FILE.into(), raw));
        }
        fixture.config = crate::analysis::config::resolve_config(&input)?;
        fixture.extraction_version = receipt.version;
        Ok(Arc::new(fixture))
    });
    let prepare_source = source.clone();
    let prepare_db = db.clone();
    // Seed only the synthetic provider references and the exact catalog source for this run.
    let admit: FixtureSource = Arc::new(move |paper| {
        let fixture = prepare_source(paper)?;
        let version = fixture.extraction_version.clone();
        let sha = fixture.config.snapshot().pdf_identity.source_sha256;
        let refs = if fixture.live_manifest().is_some() {
            Vec::new()
        } else {
            fixture.config.snapshot().secret_refs.clone()
        };
        prepare_db.blocking_call(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
            let current: String = tx.query_row("SELECT version FROM pdf_candidate_current WHERE paper_id=?1", [paper.0], |r| r.get(0)).map_err(db_sql_error)?;
            if current != version { return Err(SasooError::Conflict("Extraction changed before analysis admission".into())); }
            tx.execute("INSERT OR IGNORE INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256) VALUES(?1,0,?2)", params![paper.0,sha.as_slice()]).map_err(db_sql_error)?;
            for reference in refs {
                let (provider, setting) = (provider_name(reference.provider), setting_name(reference.provider));
                tx.execute("INSERT OR IGNORE INTO runtime_credential_epochs(provider,epoch) VALUES(?1,?2)", params![provider,reference.epoch.0]).map_err(db_sql_error)?;
                tx.execute("INSERT OR IGNORE INTO settings(key,value) VALUES(?1,'enc:v1:synthetic')", [setting]).map_err(db_sql_error)?;
            }
            tx.commit().map_err(db_sql_error)
        })?;
        Ok(fixture)
    });
    Ok((
        open_queue(root, db, executable, admit, shutdown, false)?,
        pdf,
    ))
}

pub fn open_production(
    paths: crate::storage::paths::RuntimePaths,
    executable: PathBuf,
    shutdown: watch::Receiver<bool>,
) -> Result<(Arc<AnalysisService>, Arc<crate::pdf::import::PdfCandidate>)> {
    use crate::pdf::{import::PdfCandidate, process::Policy};

    fs::create_dir_all(&paths.app_data_root)?;
    fs::create_dir_all(&paths.default_library_root)?;
    initialize_database(&paths.app_data_root)?;
    let pdf = Arc::new(
        PdfCandidate::open_production(&paths)?
            .with_execution(Policy::new(executable.clone(), Duration::from_secs(90))),
    );
    let db = pdf.db.clone();
    let initialized = db.blocking_call(|conn| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='runtime_server_state')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(db_sql_error)
    })?;
    if !initialized {
        let backup = create_backup_in(
            &db,
            &paths
                .app_data_root
                .join(format!("before-runtime-{}.sqlite", Uuid::new_v4())),
            true,
        )?;
        migrate_owned_db(&db, &backup)?;
    }
    ensure_credential_providers(&db, true)?;
    crate::storage::discussion::ensure_discussion_context_in(&db, true)?;
    crate::storage::migrations::ensure_reading_sessions_schema(&db)?;
    if let Err(error) = crate::storage::credentials::CredentialManager::for_db(
        Arc::new(crate::storage::credentials::OsKeyStore),
        db.clone(),
        &paths.app_data_root,
    )
    .with_legacy_read_only(&paths.app_data_root)
    .migrate_legacy_keys()
    {
        eprintln!("Legacy credential migration skipped: {error}");
    }
    // Python saves keys without an epoch, and analysis admission rejects a key that has none.
    db.blocking_call(|conn| {
        conn.execute(
            "INSERT OR IGNORE INTO runtime_credential_epochs(provider,epoch)
             SELECT replace(key,'_api_key',''),1 FROM settings
             WHERE key IN ('openai_api_key','gemini_api_key','anthropic_api_key') AND value LIKE 'enc:v1:%'",
            [],
        )
        .map_err(db_sql_error)
    })?;

    let prepare_pdf = pdf.clone();
    let prepare_db = db.clone();
    let root = paths.app_data_root.clone();
    let admit: FixtureSource = Arc::new(move |paper| {
        let (path, receipt, document) = prepare_pdf.ensure_analysis_source(paper)?;
        let fixture = super::live_analysis::prepare_production(
            &prepare_db,
            &root,
            paper,
            &path,
            &receipt,
            &document,
        )?;
        let version = fixture.extraction_version.clone();
        let sha = fixture.config.snapshot().pdf_identity.source_sha256;
        prepare_db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            let current: String = tx
                .query_row(
                    "SELECT version FROM pdf_candidate_current WHERE paper_id=?1",
                    [paper.0],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)?;
            if current != version {
                return Err(SasooError::Conflict(
                    "Extraction changed before analysis admission".into(),
                ));
            }
            tx.execute(
                "INSERT OR IGNORE INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256) VALUES(?1,0,?2)",
                params![paper.0, sha.as_slice()],
            )
            .map_err(db_sql_error)?;
            tx.commit().map_err(db_sql_error)
        })?;
        Ok(Arc::new(fixture))
    });
    Ok((
        open_queue_with_mode(
            paths.app_data_root,
            db,
            executable,
            admit,
            shutdown,
            false,
            true,
        )?,
        pdf,
    ))
}

pub(super) fn apply_paper_analysis_options(
    db: &Db,
    paper: PaperId,
    input: &mut ConfigInput,
) -> Result<()> {
    let (focus, level) = db.blocking_call(move |conn| {
        let has_papers: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='papers')",
                [],
                |row| row.get(0),
            )
            .map_err(db_sql_error)?;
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
            .map_err(db_sql_error)?;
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
    })?;
    if let Some(focus) = focus {
        input.focus = focus;
    }
    if let Some(level) = level {
        if !input.profile.is_object() {
            input.profile = json!({});
        }
        input.profile["explanation_level"] = json!(level);
    }
    Ok(())
}

fn initialize_database(root: &Path) -> Result<()> {
    let destination = root.join("sasoo.db");
    if destination.exists() {
        return Ok(());
    }
    let staged = root.join(format!(".bootstrap-{}.sqlite", Uuid::new_v4()));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)?;
    let result: Result<()> = (|| {
        let mut conn = rusqlite::Connection::open(&staged).map_err(db_sql_error)?;
        let tx = conn.transaction().map_err(db_sql_error)?;
        tx.execute_batch(include_str!("../../tests/fixtures/legacy/schema.sql"))
            .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        drop(conn);
        crate::storage::durability::sync_file(&staged)?;
        // Publish a complete database without replacing any existing database.
        match fs::hard_link(&staged, &destination) {
            Ok(()) => crate::storage::durability::sync_directory(root)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    })();
    let cleanup = fs::remove_file(staged);
    result?;
    cleanup?;
    Ok(())
}
