//! One approved OpenAI validation in a new isolated root.
use rusqlite::{OpenFlags, OptionalExtension};
use sasoo_backend::{
    analysis::config::{ConfigInput, ConfigSnapshot, resolve_config},
    error::{Result, SasooError},
    runtime::{
        accept::{AcceptInput, PdfPreparationReceipt, accept_run},
        supervisor::{QueuePolicy, claim_next, spawn_validation_claim},
    },
    storage::{
        credentials::{
            CredentialManager, CredentialRepository, EncryptedSecretUpdate, OsKeyStore,
            SecretRecord, SecretUpdate,
        },
        db::{Db, DbAccess, db_sql_error, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{Hash256, KeyEpoch, PaperEpoch, PaperId, ProviderId},
};
use serde_json::json;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Child,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ACK: &str = "--approved-openai-1run-20261117";
const SOURCE_DB: &str = "/Users/dongj/dev/논문_사수_개발중/sasoo/backend/library/sasoo.db";
const PDF: &str = "/Users/dongj/dev/sasoo-m1-corpus/review-run/library/2019_FourierSpaceDNN_optics/Fourier-space Diffractive Deep Neural Network.pdf";
const TEXT: &str = "/tmp/sasoo-pdf-quality-20261117/v3/2019_FourierSpaceDNN_optics/full-text.txt";
const PDF_SHA: &str = "51c07295d668d5004c2bebb8b7844325740655004b931663e86fafb4b9c14b1a";
const TEXT_SHA: &str = "779aff9ba0556dd2d343a383f4182e0a6d5381295b26b778e359ee2f3c636fd5";
const DOCUMENT_SHA: &str = "2a259e976872e688b909419103a3c90d7279d01ff2a5a328dbac177c06aeeee1";
const CONFIG_SHA: &str = "9ef65f75eae6eba8ed256aa18d0bd05307c64b237dcb7f1a663b71a75316cf28";
const CONFIG: &[u8] = include_bytes!(
    "../../../docs/validation/rust-backend/remaining-work-20261117/task-d/config-openai-epoch1.json"
);
const LEGACY_SCHEMA: &str = include_str!("../tests/fixtures/legacy/schema.sql");
const PAPER: PaperId = PaperId(1);
const MAX_RUN: Duration = Duration::from_secs(15 * 60);

struct ApprovedSource;
impl CredentialRepository for ApprovedSource {
    fn authorize_write(&self) -> Result<()> {
        Err(SasooError::Forbidden(
            "Approved credential source is read-only".into(),
        ))
    }
    fn read(&self, provider: ProviderId) -> Result<SecretRecord> {
        if provider != ProviderId::OpenAi {
            return Err(SasooError::Forbidden("Only OpenAI was approved".into()));
        }
        let conn =
            rusqlite::Connection::open_with_flags(SOURCE_DB, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|_| {
                    SasooError::CredentialUnavailable(
                        "Approved credential source cannot be opened".into(),
                    )
                })?;
        let stored = conn
            .query_row(
                "SELECT value FROM settings WHERE key='openai_api_key'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| {
                SasooError::CredentialUnavailable("Approved OpenAI setting cannot be read".into())
            })?;
        Ok(SecretRecord {
            epoch: KeyEpoch(0),
            stored,
        })
    }
    fn commit_batch(
        &self,
        _: Vec<EncryptedSecretUpdate>,
        _: BTreeMap<String, String>,
    ) -> Result<Vec<(ProviderId, KeyEpoch)>> {
        self.authorize_write()?;
        unreachable!()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn hash(bytes: &[u8]) -> Hash256 {
    Sha256::digest(bytes).into()
}
fn verify_bytes(path: &Path, expected: &str, limit: u64) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() == 0 || meta.len() > limit {
        return Err(SasooError::Forbidden(
            "Approved input is not a bounded regular file".into(),
        ));
    }
    let bytes = fs::read(path)?;
    if hex(&hash(&bytes)) != expected {
        return Err(SasooError::Conflict("Approved input hash changed".into()));
    }
    Ok(bytes)
}
fn parse_args(args: &[String]) -> Result<(PathBuf, PathBuf, PathBuf, String)> {
    let prior = args.len() == 4 && args[1] == ACK;
    let current = args.len() == 5 && args[1] == "--approved-openai-1run-20261130";
    if !prior && !current {
        return Err(SasooError::Forbidden(
            "Explicit approved OpenAI one-run acknowledgement is required".into(),
        ));
    }
    let root = PathBuf::from(&args[2]);
    let worker = PathBuf::from(&args[3]);
    if !root.is_absolute() || root.exists() || !worker.is_absolute() {
        return Err(SasooError::InvalidInput(
            "A new absolute root and absolute worker binary are required".into(),
        ));
    }
    let parent = root
        .parent()
        .ok_or_else(|| SasooError::InvalidInput("Validation root parent is missing".into()))?;
    let parent = parent.canonicalize()?;
    if !parent.is_dir() {
        return Err(SasooError::Forbidden(
            "Validation root parent is invalid".into(),
        ));
    }
    let root = parent.join(
        root.file_name()
            .ok_or_else(|| SasooError::InvalidInput("Validation root name is missing".into()))?,
    );
    if root.exists() {
        return Err(SasooError::Conflict(
            "Validation root already exists".into(),
        ));
    }
    let meta = fs::symlink_metadata(&worker)?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(SasooError::Forbidden(
            "Worker binary must be an existing regular file".into(),
        ));
    }
    let (inputs, approval) = if prior {
        (
            Path::new(TEXT).parent().unwrap().to_path_buf(),
            "user-approved-openai-1run-20261117",
        )
    } else {
        (
            PathBuf::from(&args[4]).canonicalize()?,
            "user-approved-openai-1run-20261130",
        )
    };
    Ok((root, worker, inputs, approval.into()))
}
fn config() -> Result<ConfigSnapshot> {
    if hex(&hash(CONFIG)) != CONFIG_SHA {
        return Err(SasooError::Conflict("Approved config bytes changed".into()));
    }
    let input: ConfigInput = serde_json::from_slice(CONFIG)
        .map_err(|_| SasooError::InvalidInput("Approved config is invalid".into()))?;
    let snapshot = resolve_config(&input)?;
    if snapshot.canonical_bytes() != CONFIG
        || hex(&snapshot.sha256()) != CONFIG_SHA
        || input.secret_refs.len() != 1
        || input.secret_refs[0].provider != ProviderId::OpenAi
        || input.secret_refs[0].epoch != KeyEpoch(1)
    {
        return Err(SasooError::Conflict(
            "Approved frozen config is not exact".into(),
        ));
    }
    Ok(snapshot)
}
fn paths(root: &Path) -> RuntimePaths {
    RuntimePaths {
        app_data_root: root.into(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.join("library"),
        library_root: root.join("library"),
        library_search_roots: vec![root.join("library")],
        owner_lock_path: root.join("owner.lock"),
    }
}
fn create_private_root(root: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        fs::DirBuilder::new().mode(0o700).create(root)?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(root)?;
    }
    let mut marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(".sasoo-rust-validation-root"))?;
    marker.write_all(b"isolated-validation-v1\n")?;
    marker.sync_all()?;
    File::open(root)?.sync_all()?;
    Ok(())
}
fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let path = dir.join(name);
    #[cfg(unix)]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    #[cfg(not(unix))]
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
fn now_ms() -> Result<i64> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?
            .as_millis(),
    )
    .map_err(|_| SasooError::Internal("Clock is outside supported range".into()))
}
fn wait_child(child: &mut Child, root: &Path) -> Result<std::process::ExitStatus> {
    if let Some(mut stderr) = child.stderr.take() {
        let path = root.join("worker.stderr.private.log");
        std::thread::spawn(move || {
            #[cfg(unix)]
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path);
            #[cfg(not(unix))]
            let file = OpenOptions::new().write(true).create_new(true).open(path);
            if let Ok(mut file) = file {
                let _ = std::io::copy(&mut stderr, &mut file);
                let _ = file.sync_all();
            }
        });
    }
    let liveness = child.stdin.take();
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            drop(liveness);
            return Ok(status);
        }
        if started.elapsed() >= MAX_RUN {
            drop(liveness);
            let _ = child.kill();
            let _ = child.wait();
            return Err(SasooError::OutcomeUnknown(
                "Validation worker timed out; no provider retry is allowed".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn provision_openai(db: &Db, root: &Path) -> Result<()> {
    let source = CredentialManager::new(Arc::new(OsKeyStore), Arc::new(ApprovedSource), None);
    let secret = source.read_secret(ProviderId::OpenAi)?.ok_or_else(|| {
        SasooError::CredentialUnavailable("Approved OpenAI credential is missing".into())
    })?;
    let target = CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root);
    let epoch = target.apply_secret_update(
        SecretUpdate::Set {
            provider: ProviderId::OpenAi,
            value: secret,
        },
        KeyEpoch(0),
    )?;
    if epoch != KeyEpoch(1) {
        return Err(SasooError::Conflict(
            "Isolated credential epoch differs from approved config".into(),
        ));
    }

    Ok(())
}

// Keep each approved input explicit at the validation entry point.
#[allow(clippy::too_many_arguments)]
async fn start_prepared(
    db: &Db,
    root: &Path,
    worker_binary: &Path,
    paper: PaperId,
    config: ConfigSnapshot,
    approval: String,
    pdf: &[u8],
    text: &[u8],
    document: &[u8],
) -> Result<(sasoo_backend::runtime::accept::AcceptedRun, Child)> {
    let revision: i64 = db.blocking_call(|conn| {
        conn.query_row(
            "SELECT settings_revision FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .map_err(db_sql_error)
    })?;
    let accepted = accept_run(
        db,
        AcceptInput {
            paper_id: paper,
            pdf_receipt: PdfPreparationReceipt {
                paper_id: paper,
                paper_epoch: PaperEpoch(0),
                source_sha256: hash(pdf),
                extraction_version: config.snapshot().pdf_identity.engine_revision.clone(),
                ready: true,
            },
            config,
            settings_revision: revision,
        },
    )
    .await?;
    let dir = root
        .join("validation")
        .join(accepted.execution_id.0.to_string());
    fs::create_dir(root.join("validation"))?;
    fs::create_dir(&dir)?;
    write_new(&dir, "source.pdf", pdf)?;
    write_new(&dir, "full_text.txt", text)?;
    write_new(&dir, "document.json", document)?;
    let manifest = json!({
        "approval_ref":approval, "source_sha256":PDF_SHA,"text_sha256":hex(&hash(text)),"document_sha256":hex(&hash(document)),
        "config_sha256":CONFIG_SHA,"provider":"OpenAi","model":"gpt-6-luna","max_requests":6,"max_input_tokens":1050000,
        "max_output_tokens":24000,"input_usd_per_million":"0.20","output_usd_per_million":"0.75","max_usd":"1.40",
        "max_upload_requests":0,"max_poll_requests":0,
    });
    let manifest = serde_json::to_vec(&manifest)
        .map_err(|_| SasooError::Internal("Manifest cannot be encoded".into()))?;
    let manifest_sha = hash(&manifest);
    write_new(&dir, "manifest.json", &manifest)?;
    let policy = QueuePolicy {
        max_active: 1,
        max_attempts: 1,
        backoff_ms: 0,
        lease_ms: 900_000,
        boot_id: uuid::Uuid::new_v4().to_string(),
    };
    let lease = claim_next(db, now_ms()?, &policy)
        .await?
        .ok_or_else(|| SasooError::Conflict("Approved execution could not be claimed".into()))?;
    if lease.scope.execution_id != accepted.execution_id {
        return Err(SasooError::FenceLost(
            "Claim belongs to another execution".into(),
        ));
    }
    let child = spawn_validation_claim(db, &lease, worker_binary, manifest_sha)
        .await
        .map_err(|error| match error {
            sasoo_backend::runtime::supervisor::SpawnError::NotSpawned(e)
            | sasoo_backend::runtime::supervisor::SpawnError::Spawned(e) => e,
        })?;
    Ok((accepted, child))
}

async fn run(
    root: PathBuf,
    worker_binary: PathBuf,
    inputs: PathBuf,
    approval: String,
) -> Result<()> {
    // Verify every approved input before reading a credential.
    let pdf = verify_bytes(Path::new(PDF), PDF_SHA, 50_000_000)?;
    let text = verify_bytes(&inputs.join("full-text.txt"), TEXT_SHA, 32 * 1024 * 1024)?;
    let document = verify_bytes(
        &inputs.join("document.json"),
        DOCUMENT_SHA,
        32 * 1024 * 1024,
    )?;
    let config = config()?;
    create_private_root(&root)?;
    let library = root.join("library/2019_FourierSpaceDNN_optics");
    fs::create_dir_all(&library)?;
    write_new(&library, "source.pdf", &pdf)?;
    let metadata = fs::metadata(library.join("source.pdf"))?;
    let context = json!({"context_builder_version":"document-context-v4", "parser_version":config.snapshot().pdf_identity.engine_revision,
        "pdf_sha256":PDF_SHA,"pdf_size":metadata.len(),"pdf_mtime_ns":metadata.modified()?.duration_since(UNIX_EPOCH).map_err(|_| SasooError::Incomplete("Invalid PDF timestamp".into()))?.as_nanos() as u64,
        "full_text":std::str::from_utf8(&text).map_err(|_| SasooError::Incomplete("Invalid extracted UTF-8".into()))?});
    write_new(
        &library,
        ".document_context.json",
        &serde_json::to_vec(&context)
            .map_err(|_| SasooError::Incomplete("Invalid extraction context".into()))?,
    )?;
    let db_path = root.join("sasoo.db");
    let conn = rusqlite::Connection::open(&db_path).map_err(db_sql_error)?;
    conn.execute_batch(LEGACY_SCHEMA).map_err(db_sql_error)?;
    drop(conn);
    let db = open_db(&paths(&root), DbAccess::ServerOwner)?;
    let backup = create_backup(&db, &root.join("before-runtime.sqlite"))?;
    migrate_owned_db(&db, &backup)?;

    provision_openai(&db, &root)?;
    let source_hash = hash(&pdf);
    db.blocking_call(move |conn| {
        conn.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(?1,'Fourier-space Diffractive Deep Neural Network','2019_FourierSpaceDNN_optics','pending')",[PAPER.0]).map_err(db_sql_error)?;
        conn.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,updated_at_ms) VALUES(?1,0,?2,?3)",rusqlite::params![PAPER.0,source_hash.as_slice(),now_ms()?]).map_err(db_sql_error)?;
        Ok(())
    })?;
    let (accepted, mut child) = start_prepared(
        &db,
        &root,
        &worker_binary,
        PAPER,
        config,
        approval,
        &pdf,
        &text,
        &document,
    )
    .await?;
    let status = wait_child(&mut child, &root)?;
    let execution = accepted.execution_id.0.to_string();
    let summary = db.blocking_call(move |conn| {
        let state:String = conn.query_row("SELECT state FROM runtime_executions WHERE execution_id=?1",[&execution],|r|r.get(0)).map_err(db_sql_error)?;
        let requests:i64 = conn.query_row("SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1",[&execution],|r|r.get(0)).map_err(db_sql_error)?;
        let unknown:i64 = conn.query_row("SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1 AND state IN ('outcome_unknown','recovery_unknown','dispatched')",[&execution],|r|r.get(0)).map_err(db_sql_error)?;
        let known:i64 = conn.query_row("SELECT COUNT(*) FROM runtime_usage_events u JOIN runtime_requests r ON r.request_id=u.request_id WHERE r.execution_id=?1 AND u.usage_state='reported'",[&execution],|r|r.get(0)).map_err(db_sql_error)?;
        Ok(json!({"execution_id":execution,"runtime_state":state,"request_count":requests,"unresolved_request_count":unknown,"known_usage_event_count":known,"worker_exit_success":status.success()}))
    })?;
    println!("{summary}");
    if !status.success() {
        return Err(SasooError::Incomplete(
            "Approved worker did not finish successfully".into(),
        ));
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args = std::env::args().collect::<Vec<_>>();
    #[cfg(feature = "pdf-xberg-native")]
    if args.get(1).is_some_and(|flag| {
        matches!(
            flag.as_str(),
            "--approved-openai-upload-once" | "--upload-preflight"
        )
    }) {
        if let Err(err) = uploaded::serve(&args).await {
            eprintln!("Upload validation server stopped: {err}");
            std::process::exit(1);
        }
        return;
    }
    let result = match parse_args(&args) {
        Ok((root, worker, inputs, approval)) => run(root, worker, inputs, approval).await,
        Err(error) => Err(error),
    };
    if result.is_err() {
        eprintln!("approved run stopped; no automatic provider retry");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn acknowledgement_is_required_before_any_io() {
        let args = vec![
            "runner".into(),
            "--wrong".into(),
            "/tmp/new".into(),
            "/tmp/worker".into(),
        ];
        assert!(matches!(parse_args(&args), Err(SasooError::Forbidden(_))));
    }
    #[test]
    fn approved_config_and_input_hashes_are_exact() {
        assert_eq!(hex(&hash(CONFIG)), CONFIG_SHA);
        assert!(config().is_ok());
        assert_ne!(hex(&hash(b"changed")), PDF_SHA);
    }
}

#[cfg(feature = "pdf-xberg-native")]
#[path = "upload_validation/server.rs"]
mod uploaded;
