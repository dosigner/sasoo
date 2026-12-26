//! Offline development switch only. Never replace the active database with an older copy.
use super::{
    db::{Db, DbAccess, db_sql_error, open_db},
    durability::{sync_directory, sync_file},
    migrations::{create_backup_in, inspect_schema},
    paths::RuntimePaths,
};
use crate::error::{Result, SasooError};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const LAST: &str = ".sasoo-last-backend";
const DEV: &str = ".sasoo-rust-development";

fn refused() -> SasooError {
    SasooError::Forbidden("Backend switch requires a contained isolated development root".into())
}

fn validate_db_files(root: &Path) -> Result<()> {
    for name in [
        "sasoo.db",
        "sasoo.db-wal",
        "sasoo.db-shm",
        "sasoo.db-journal",
        "sasoo.db.runtime-owner.lock",
        LAST,
    ] {
        match root.join(name).symlink_metadata() {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(refused());
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() != 1 {
                        return Err(refused());
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn production_paths(root: &Path) -> Result<RuntimePaths> {
    if !root.is_absolute() || !root.symlink_metadata()?.is_dir() {
        return Err(refused());
    }
    let root = root.canonicalize()?;
    if !root.join("library").symlink_metadata()?.is_dir()
        || !root.join("sasoo.db").symlink_metadata()?.is_file()
    {
        return Err(refused());
    }
    validate_db_files(&root)?;
    let library = root.join("library").canonicalize()?;
    Ok(RuntimePaths {
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: library.clone(),
        library_root: library.clone(),
        library_search_roots: vec![library],
        owner_lock_path: root.join("sasoo.db.runtime-owner.lock"),
        app_data_root: root,
    })
}

fn paths(root: &Path) -> Result<RuntimePaths> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(refused());
    }
    let root = crate::http::papers::validate_isolated_root(root)?;
    if !root.join(DEV).symlink_metadata()?.is_file()
        || fs::read(root.join(DEV))? != b"isolated-replay-v1\n"
        || !root.join("library").symlink_metadata()?.is_dir()
        || !root.join("sasoo.db").symlink_metadata()?.is_file()
    {
        return Err(refused());
    }
    validate_db_files(&root)?;
    let library = root.join("library");
    Ok(RuntimePaths {
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: library.clone(),
        library_root: library.clone(),
        library_search_roots: vec![library],
        owner_lock_path: root.join("sasoo.db.runtime-owner.lock"),
        app_data_root: root,
    })
}

fn private_dir(path: &Path) -> Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut private = builder;
        private.mode(0o700);
        private
    };
    builder.create(path)?;
    Ok(())
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

const ASSETS: &[&str] = &[
    "library",
    "analysis-artifacts",
    "agent_profiles",
    "agents",
    "replay-spool",
    "interactive-spool",
    "config.json",
    "spool",
];

// Hash names and contents in stable order. Do not write user file names into the receipt.
fn visit(source: &Path, dest: Option<&Path>, depth: usize, hash: &mut Sha256) -> Result<()> {
    if depth > 96 {
        return Err(refused());
    }
    let meta = source.symlink_metadata()?;
    let name = source.file_name().ok_or_else(refused)?.as_encoded_bytes();
    hash.update((name.len() as u64).to_be_bytes());
    hash.update(name);
    if meta.is_dir() {
        hash.update(b"D");
        if let Some(dest) = dest {
            private_dir(dest)?;
        }
        let mut names = fs::read_dir(source)?
            .map(|entry| entry.map(|e| e.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort();
        hash.update((names.len() as u64).to_be_bytes());
        for name in names {
            visit(
                &source.join(&name),
                dest.map(|d| d.join(&name)).as_deref(),
                depth + 1,
                hash,
            )?;
        }
        if let Some(dest) = dest {
            sync_directory(dest)?;
        }
    } else if meta.is_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 {
                return Err(refused());
            }
        }
        hash.update(b"F");
        hash.update(digest(source)?);
        if let Some(dest) = dest {
            let mut output = fs::File::create_new(dest)?;
            io::copy(&mut fs::File::open(source)?, &mut output)?;
            output.sync_all()?;
        }
    } else {
        return Err(refused());
    }
    Ok(())
}

fn assets(root: &Path, destination: Option<&Path>) -> Result<String> {
    let mut hash = Sha256::new();
    for name in ASSETS {
        let source = root.join(name);
        match source.symlink_metadata() {
            Ok(_) => visit(
                &source,
                destination.map(|d| d.join(name)).as_deref(),
                0,
                &mut hash,
            )?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn snapshot(db: &Db, root: &Path, target: &str, production: bool) -> Result<String> {
    let id = Uuid::new_v4();
    let staged = root.join(format!(".switch-incomplete-{id}"));
    private_dir(&staged)?;
    let backup = create_backup_in(db, &staged.join("sasoo.db"), production)?;
    let archived =
        Connection::open_with_flags(&backup.destination, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_sql_error)?;
    let ok = archived
        .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
        .map_err(db_sql_error)?;
    if ok != "ok" {
        return Err(SasooError::Incomplete(
            "Switch snapshot integrity check failed".into(),
        ));
    }
    drop(archived);
    let files = assets(root, Some(&staged))?;
    if files != assets(&staged, None)? || files != assets(root, None)? {
        return Err(SasooError::Conflict(
            "Files changed during backend switch".into(),
        ));
    }
    let receipt = staged.join("receipt.json");
    let sha = backup
        .destination_sha256
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    if digest(&backup.destination)? != sha {
        return Err(SasooError::Conflict(
            "Snapshot changed during switch".into(),
        ));
    }
    fs::write(
        &receipt,
        serde_json::json!({
            "target":target, "id":id, "db_sha256":sha,
            "assets_sha256":files, "asset_scope":ASSETS,
            "electron_profile":"retained_in_place", "credential_store":"retained_in_place"
        })
        .to_string(),
    )?;
    sync_file(&receipt)?;
    sync_directory(&staged)?;
    let name = format!("before-{target}-{id}");
    fs::rename(staged, root.join(&name))?;
    sync_directory(root)?;
    Ok(name)
}

fn select(root: &Path, name: &str) -> Result<()> {
    let marker = root.join(format!(".switch-{}", Uuid::new_v4()));
    let mut output = fs::File::create_new(&marker)?;
    output.write_all(name.as_bytes())?;
    output.sync_all()?;
    drop(output);
    fs::rename(marker, root.join(LAST))?;
    sync_directory(root)?;
    Ok(())
}

// Hold SQLite's writer slot on another connection while the backup API reads WAL pages.
fn freeze(db: &Db) -> Result<Connection> {
    let conn = Connection::open_with_flags(db.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(db_sql_error)?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(db_sql_error)?;
    Ok(conn)
}

fn already_selected(root: &Path, target: &str) -> bool {
    if let Ok(last) = fs::read_to_string(root.join(LAST))
        && let Some(id) = last.strip_prefix(&format!("before-{target}-"))
        && Uuid::parse_str(id).is_ok()
        && root.join(&last).join("receipt.json").is_file()
        && root.join(&last).join("sasoo.db").is_file()
    {
        return true;
    }
    false
}

pub fn backup_before_rust(db: &Db) -> Result<()> {
    backup_before_rust_in(db, false)
}

pub fn backup_before_rust_in(db: &Db, production: bool) -> Result<()> {
    db.owner_id()?;
    let root = db.path().parent().ok_or_else(refused)?;
    let checked = if production {
        production_paths(root)?
    } else {
        paths(root)?
    };
    if checked.db_path != db.path() {
        return Err(refused());
    }
    if already_selected(root, "rust") {
        return Ok(());
    }
    let _frozen = freeze(db)?;
    select(root, &snapshot(db, root, "rust", production)?)
}

/// Chat, image and figure calls end with the server that sent them. This process owns the
/// database, so none is still running: charge the full reservation and never resend.
/// The operation row still makes the user confirm before a figure is explained again.
fn settle_interrupted_interactive(db: &Db) -> Result<()> {
    if inspect_schema(db)?.runtime_revision.is_none() {
        return Ok(());
    }
    let root = db.path().parent().ok_or_else(refused)?;
    if root.join("interactive-spool").try_exists()? {
        let spool = crate::runtime::synthetic_server::child_dir(root, "interactive-spool", false)?;
        let ledger = crate::runtime::ledger::Ledger::open(db.clone(), spool)?;
        for entry in fs::read_dir(ledger.spool_root())? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().ends_with(".json") {
                ledger.replay_spool(&entry.path())?;
            }
        }
    }
    db.blocking_call(|conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        tx.execute_batch(
            "UPDATE runtime_requests
             SET state='settled', terminal=COALESCE(terminal,'outcome_unknown'),
                 settled_at_ms=COALESCE(settled_at_ms,CAST(strftime('%s','now') AS INTEGER)*1000)
             WHERE state IN ('dispatched','outcome_unknown','recovery_unknown')
               AND execution_id IS NULL
               AND request_id IN (SELECT request_id FROM runtime_permits WHERE class='interactive');
             UPDATE runtime_permits SET state='settled_usage_unknown'
             WHERE class='interactive' AND state IN ('reserved','remote_unknown');",
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)
    })
}

pub fn prepare_python_from_env() -> Result<()> {
    let production = env::var("SASOO_ENV").as_deref() == Ok("production")
        && env::var("SASOO_RUST_PRODUCTION").as_deref() == Ok("1");
    let paths = if production {
        let resolved = super::paths::resolve_production_paths_from_env()?;
        production_paths(&resolved.app_data_root)?;
        resolved
    } else {
        if env::var("SASOO_ENV").as_deref() == Ok("production") {
            return Err(refused());
        }
        let root = PathBuf::from(env::var_os("SASOO_RUST_ISOLATED_ROOT").ok_or_else(refused)?);
        let paths = paths(&root)?;
        if let Some(other) = env::var_os("SASOO_APP_DATA_ROOT")
            && PathBuf::from(other).canonicalize()? != paths.app_data_root
        {
            return Err(refused());
        }
        paths
    };
    let db = open_db(&paths, DbAccess::ServerOwner)?;
    settle_interrupted_interactive(&db)?;
    let frozen = freeze(&db)?;
    let schema = inspect_schema(&db)?;
    if !schema.runtime_collisions.is_empty()
        || !matches!(schema.runtime_revision, None | Some(1 | 2))
        || (schema.runtime_revision.is_some() && !schema.legacy_readable)
    {
        return Err(SasooError::Unsupported(
            "Cannot verify Python schema compatibility".into(),
        ));
    }
    if schema.runtime_revision.is_some() {
        let busy: bool = frozen.query_row(
        "SELECT EXISTS(SELECT 1 FROM analysis_runs WHERE status IN ('queued','running','cancelling'))
         OR EXISTS(SELECT 1 FROM runtime_executions WHERE state IN ('queued','claimed','running','cancelling','paused_for_quit','recovery_pending','needs_reconciliation'))
         OR EXISTS(SELECT 1 FROM runtime_attempts WHERE state IN ('claimed','spawning','spawned','running','cancelling'))
         OR EXISTS(SELECT 1 FROM runtime_permits WHERE state IN ('reserved','remote_unknown'))
         OR EXISTS(SELECT 1 FROM runtime_requests WHERE state IN ('prepared','dispatched','outcome_unknown','recovery_unknown'))",
        [], |row| row.get(0)).map_err(db_sql_error)?;
        if busy {
            return Err(SasooError::Conflict(
                "끝나지 않았거나 결과를 확인하지 못한 분석이 있습니다. Rust 서버에서 분석을 끝내거나 '미확인 상태 정리'를 누른 뒤 Python으로 전환해 주세요.".into(),
            ));
        }
    } else {
        // Python creates analysis_runs separately and may not have reached that step.
        frozen
            .prepare("SELECT id,title,folder_name FROM papers LIMIT 0")
            .map_err(db_sql_error)?;
    }
    if !production {
        let mut stmt = frozen.prepare("SELECT value FROM settings WHERE key IN ('library_path','library_path_darwin','library_path_win32','library_path_linux')").map_err(db_sql_error)?;
        for row in stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db_sql_error)?
        {
            let path = row.map_err(db_sql_error)?;
            if !path.trim().is_empty() && Path::new(path.trim()) != paths.library_root {
                return Err(refused());
            }
        }
        drop(stmt);
    }
    if already_selected(&paths.app_data_root, "python") {
        return Ok(());
    }
    let name = snapshot(&db, &paths.app_data_root, "python", production)?;
    drop(frozen);
    if schema.runtime_revision.is_some() {
        super::python_results::publish_for_python(&db)?;
    }
    select(&paths.app_data_root, &name)
}
