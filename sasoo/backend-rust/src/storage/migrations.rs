use super::db::{Db, DbAccess, db_sql_error};
use crate::error::{Result, SasooError};
use rusqlite::{Connection, OptionalExtension, types::ValueRef};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

const RUNTIME_SQL: &str = include_str!("../../migrations/0001_runtime.sql");
const READING_SESSIONS_SQL: &str = include_str!("../../migrations/0003_reading_sessions.sql");
const READING_RECORD_SQL: &str = include_str!("../../migrations/0004_reading_record.sql");
const ISOLATION_MARKER: &str = "synthetic-only\n";

#[derive(Debug)]
pub struct BackupReceipt {
    pub destination: PathBuf,
    pub source: PathBuf,
    pub destination_sha256: [u8; 32],
    pub source_content_sha256: [u8; 32],
    pub source_schema_sha256: [u8; 32],
    owner_id: String,
}
#[derive(Debug)]
pub struct MigrationReport {
    pub revision: i64,
    pub legacy_rows_changed: usize,
}
#[derive(Debug)]
pub struct SchemaCompatibility {
    pub legacy_readable: bool,
    pub runtime_revision: Option<i64>,
    pub runtime_collisions: Vec<String>,
}

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
fn hash_file(path: &Path) -> Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        hash.update(&buf[..count]);
    }
    Ok(hash.finalize().into())
}
fn schema_rows(conn: &Connection) -> Result<Vec<(String, String, String)>> {
    let mut stmt = conn
        .prepare("SELECT type,name,COALESCE(sql,'') FROM sqlite_schema ORDER BY type,name")
        .map_err(db_sql_error)?;
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(db_sql_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_sql_error)
}
fn schema_hash(conn: &Connection) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    for row in schema_rows(conn)? {
        for value in [row.0, row.1, row.2] {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
    }
    Ok(hash.finalize().into())
}
fn content_hash(conn: &Connection) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(schema_hash(conn)?);
    for (kind, name, _) in schema_rows(conn)? {
        if kind != "table" {
            continue;
        }
        let columns = conn
            .prepare(&format!(
                "SELECT * FROM {} LIMIT 0",
                quote_identifier(&name)
            ))
            .map_err(db_sql_error)?
            .column_count();
        let order = (1..=columns)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT * FROM {} ORDER BY {order}",
                quote_identifier(&name)
            ))
            .map_err(db_sql_error)?;
        let mut rows = stmt.query([]).map_err(db_sql_error)?;
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        while let Some(row) = rows.next().map_err(db_sql_error)? {
            hash.update([255]);
            for i in 0..columns {
                match row.get_ref(i).map_err(db_sql_error)? {
                    ValueRef::Null => hash.update([0]),
                    ValueRef::Integer(v) => {
                        hash.update([1]);
                        hash.update(v.to_be_bytes());
                    }
                    ValueRef::Real(v) => {
                        hash.update([2]);
                        hash.update(v.to_bits().to_be_bytes());
                    }
                    ValueRef::Text(v) => {
                        hash.update([3]);
                        hash.update((v.len() as u64).to_be_bytes());
                        hash.update(v);
                    }
                    ValueRef::Blob(v) => {
                        hash.update([4]);
                        hash.update((v.len() as u64).to_be_bytes());
                        hash.update(v);
                    }
                }
            }
        }
    }
    for pragma in ["user_version", "application_id"] {
        let value: i64 = conn
            .pragma_query_value(None, pragma, |r| r.get(0))
            .map_err(db_sql_error)?;
        hash.update(value.to_be_bytes());
    }
    Ok(hash.finalize().into())
}

fn inspect_connection(conn: &Connection) -> Result<SchemaCompatibility> {
    let schema = schema_rows(conn)?;
    let has = |name: &str| {
        schema
            .iter()
            .any(|(kind, n, _)| kind == "table" && n == name)
    };
    let mut legacy_readable = ["papers", "settings", "analysis_results", "analysis_runs"]
        .into_iter()
        .all(has);
    for (table, required) in [
        ("papers", &["id", "title", "folder_name", "status"][..]),
        ("settings", &["key", "value"][..]),
        (
            "analysis_results",
            &[
                "id",
                "paper_id",
                "phase",
                "result",
                "cost_usd",
                "created_at",
            ][..],
        ),
        (
            "analysis_runs",
            &["paper_id", "status", "generation", "cancel_requested"][..],
        ),
    ] {
        if has(table) {
            let mut columns = conn
                .prepare(&format!("PRAGMA table_info({})", quote_identifier(table)))
                .map_err(db_sql_error)?;
            let names = columns
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(db_sql_error)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db_sql_error)?;
            legacy_readable &= required
                .iter()
                .all(|name| names.iter().any(|actual| actual == name));
        }
    }
    let runtime_revision = if has("runtime_server_state") {
        conn.query_row(
            "SELECT schema_revision FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(db_sql_error)?
    } else {
        None
    };
    let runtime_collisions = if runtime_revision.is_none() {
        schema
            .into_iter()
            .filter(|(_, name, _)| name.starts_with("runtime_"))
            .map(|(_, name, _)| name)
            .collect()
    } else {
        vec![]
    };
    Ok(SchemaCompatibility {
        legacy_readable,
        runtime_revision,
        runtime_collisions,
    })
}

const OLD_PROVIDER_CHECK: &str = "IN ('openai','gemini'))";
const PROVIDER_CHECK: &str = "IN ('openai','gemini','anthropic'))";

fn runtime_rows(conn: &Connection) -> Result<Vec<(String, String, String)>> {
    Ok(schema_rows(conn)?
        .into_iter()
        .filter(|(_, name, _)| {
            name.starts_with("runtime_")
                || name.starts_with("idx_runtime_")
                || name.starts_with("sqlite_autoindex_runtime_")
        })
        // `ensure_credential_providers` widens this check later in the same startup.
        .map(|(kind, name, sql)| (kind, name, sql.replace(OLD_PROVIDER_CHECK, PROVIDER_CHECK)))
        .collect())
}

/// SQLite cannot alter a CHECK, so rebuild the epoch table once to accept the third provider.
pub fn ensure_credential_providers(db: &Db, production: bool) -> Result<bool> {
    let outdated = |conn: &Connection| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='runtime_credential_epochs' AND instr(sql,?1)>0)",
            [OLD_PROVIDER_CHECK],
            |row| row.get::<_, bool>(0),
        )
        .map_err(db_sql_error)
    };
    if !db.blocking_call(move |conn| outdated(conn))? {
        return Ok(false);
    }
    let backup = db.path().with_file_name(format!(
        "before-credential-providers-{}.sqlite",
        uuid::Uuid::new_v4()
    ));
    let content = create_backup_in(db, &backup, production)?.source_content_sha256;
    let create = RUNTIME_SQL
        .split_inclusive(';')
        .find(|sql| sql.contains("CREATE TABLE runtime_credential_epochs"))
        .ok_or_else(|| SasooError::Internal("Credential epoch schema is missing".into()))?;
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        if content_hash(&tx)? != content {
            return Err(SasooError::Conflict(
                "Database changed after the consistent backup".into(),
            ));
        }
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE saved_epochs AS SELECT provider,epoch FROM runtime_credential_epochs;
             DROP TABLE runtime_credential_epochs;
             {create}
             INSERT INTO runtime_credential_epochs(provider,epoch) SELECT provider,epoch FROM saved_epochs;
             DROP TABLE saved_epochs;"
        ))
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)
    })?;
    Ok(true)
}

fn validate_runtime_schema(conn: &Connection) -> Result<()> {
    let expected = Connection::open_in_memory().map_err(db_sql_error)?;
    expected.execute_batch(RUNTIME_SQL).map_err(db_sql_error)?;
    if runtime_rows(conn)? != runtime_rows(&expected)? {
        return Err(SasooError::Unsupported(
            "Runtime schema differs from the owned migration; preserve it for reconciliation"
                .into(),
        ));
    }
    Ok(())
}

pub fn inspect_schema(db: &Db) -> Result<SchemaCompatibility> {
    db.blocking_call(|conn| inspect_connection(conn))
}

pub fn create_backup(db: &Db, destination: &Path) -> Result<BackupReceipt> {
    create_backup_in(db, destination, false)
}

pub fn create_backup_in(db: &Db, destination: &Path, production: bool) -> Result<BackupReceipt> {
    let owner_id = db.owner_id()?.to_string();
    let root = db
        .path()
        .parent()
        .ok_or_else(|| SasooError::InvalidInput("Database root is missing".into()))?;
    // A Rust owner lock cannot attest that the legacy Python owner has stopped.
    if !production
        && std::fs::read_to_string(root.join(".sasoo-rust-isolated-fixture"))
            .ok()
            .as_deref()
            != Some(ISOLATION_MARKER)
        && crate::runtime::validation_input::validate_validation_root(root).is_err()
    {
        return Err(SasooError::Forbidden("Backup/migration requires an isolated synthetic or validation root; live roots need frozen-writes evidence".into()));
    }
    let canonical_root = root.canonicalize()?;
    let parent = destination
        .parent()
        .ok_or_else(|| SasooError::InvalidInput("Backup directory is missing".into()))?
        .canonicalize()?;
    if !parent.starts_with(&canonical_root) {
        return Err(SasooError::Forbidden(
            "Synthetic backup must remain inside its isolated app-data root".into(),
        ));
    }
    let name = destination
        .file_name()
        .ok_or_else(|| SasooError::InvalidInput("Backup filename is missing".into()))?;
    let destination = parent.join(name);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&destination)?;
    drop(file);
    let target = destination.clone();
    let source = db.path().to_path_buf();
    let (source_content_sha256, source_schema_sha256) = db.blocking_call(move |conn| {
        let mut dest = Connection::open(&target).map_err(db_sql_error)?;
        {
            let backup = rusqlite::backup::Backup::new(conn, &mut dest).map_err(db_sql_error)?;
            backup
                .run_to_completion(64, Duration::from_millis(5), None)
                .map_err(db_sql_error)?;
        }
        // Hash the consistent destination, not independently read source pages.
        Ok((content_hash(&dest)?, schema_hash(&dest)?))
    })?;
    crate::storage::durability::sync_file(&destination)?;
    let destination_sha256 = hash_file(&destination)?;
    Ok(BackupReceipt {
        destination,
        source,
        destination_sha256,
        source_content_sha256,
        source_schema_sha256,
        owner_id,
    })
}

// Reuse the same baseline as development bootstrap. Only known Python upgrades
// may extend existing tables. Never infer missing paper or settings data.
const LEGACY_BASELINE: &str = include_str!("../../tests/fixtures/legacy/schema.sql");
const LEGACY_EXTENSIONS: &str = "
    ALTER TABLE analysis_results ADD COLUMN config_hash TEXT;
    ALTER TABLE discussion_messages ADD COLUMN context_json TEXT;
    CREATE INDEX IF NOT EXISTS idx_analysis_config_hash
        ON analysis_results(paper_id, phase, config_hash);";

fn legacy_changes(conn: &Connection) -> Result<Vec<String>> {
    let expected = Connection::open_in_memory().map_err(db_sql_error)?;
    expected
        .execute_batch(LEGACY_BASELINE)
        .map_err(db_sql_error)?;
    expected
        .execute_batch(LEGACY_EXTENSIONS)
        .map_err(db_sql_error)?;
    let columns = |db: &Connection, table: &str| {
        db.prepare("SELECT name,type,pk FROM pragma_table_info(?1)")
            .map_err(db_sql_error)?
            .query_map([table], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_sql_error)
    };
    let mut changes = Vec::new();
    let schema = schema_rows(conn)?;
    for (kind, table, sql) in schema_rows(&expected)? {
        if table.starts_with("sqlite_") {
            continue;
        }
        let existing = schema.iter().find(|(_, name, _)| name == &table);
        if existing.is_some_and(|(actual, _, _)| actual != &kind) {
            return Err(SasooError::Conflict(
                "Legacy object has an incompatible kind".into(),
            ));
        }
        if kind == "index" {
            if existing.is_none() {
                // Indexes follow the table and column upgrades below.
                changes.push(sql);
            }
            continue;
        }
        if existing.is_none() {
            if matches!(
                table.as_str(),
                "papers" | "analysis_results" | "settings" | "figures"
            ) {
                return Err(SasooError::Unsupported(
                    "Legacy library is missing a core table".into(),
                ));
            }
            changes.insert(0, sql);
            continue;
        }
        let actual = columns(conn, &table)?;
        for (name, ty, pk) in columns(&expected, &table)? {
            if let Some((_, actual_ty, actual_pk)) = actual.iter().find(|(n, _, _)| n == &name) {
                if !actual_ty.eq_ignore_ascii_case(&ty) || *actual_pk != pk {
                    return Err(SasooError::Conflict(
                        "Incompatible legacy column type or primary key".into(),
                    ));
                }
                continue;
            }
            let suffix = match (table.as_str(), name.as_str()) {
                (
                    "papers",
                    "analysis_focus"
                    | "explanation_level"
                    | "pdf_file_uri"
                    | "pdf_file_expires_at"
                    | "openalex_subfield_id",
                )
                | ("analysis_results", "input_hash" | "interaction_id" | "config_hash")
                | ("discussion_messages", "context_json")
                | (
                    "figures",
                    "detailed_explanation"
                    | "page_number"
                    | "bbox_json"
                    | "extraction_engine"
                    | "confidence"
                    | "classifier_label"
                    | "classifier_model"
                    | "parent_figure_id"
                    | "is_composite"
                    | "resolver_version"
                    | "extraction_status",
                )
                | ("tables", "repair_reason" | "repair_confidence") => "",
                ("tables", "repair_attempted" | "review_required") => " DEFAULT 0",
                _ => {
                    return Err(SasooError::Unsupported(
                        "Unrecognized partial legacy schema".into(),
                    ));
                }
            };
            // All identifiers and types originate from the embedded baseline.
            changes.insert(
                0,
                format!("ALTER TABLE {table} ADD COLUMN {name} {ty}{suffix}"),
            );
        }
    }
    Ok(changes)
}

pub fn needs_legacy_compat(db: &Db) -> Result<bool> {
    db.blocking_call(|conn| Ok(!legacy_changes(conn)?.is_empty()))
}

pub fn ensure_legacy_compat(db: &Db) -> Result<Option<BackupReceipt>> {
    ensure_legacy_compat_in(db, false)
}

pub fn ensure_legacy_compat_in(db: &Db, production: bool) -> Result<Option<BackupReceipt>> {
    db.owner_id()?;
    if !needs_legacy_compat(db)? {
        return Ok(None);
    }
    let backup = db
        .path()
        .with_file_name(format!("before-legacy-{}.sqlite", uuid::Uuid::new_v4()));
    let receipt = create_backup_in(db, &backup, production)?;
    migrate_legacy_compat_in(db, &receipt, production)?;
    Ok(Some(receipt))
}

pub fn migrate_legacy_compat(db: &Db, receipt: &BackupReceipt) -> Result<MigrationReport> {
    migrate_legacy_compat_in(db, receipt, false)
}

pub fn migrate_legacy_compat_in(
    db: &Db,
    receipt: &BackupReceipt,
    production: bool,
) -> Result<MigrationReport> {
    if db.owner_id()? != receipt.owner_id
        || db.path() != receipt.source
        || hash_file(&receipt.destination)? != receipt.destination_sha256
    {
        return Err(SasooError::Conflict(
            "Legacy backup receipt no longer matches".into(),
        ));
    }
    let content = receipt.source_content_sha256;
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        if content_hash(&tx)? != content {
            return Err(SasooError::Conflict(
                "Database changed after the legacy backup".into(),
            ));
        }
        let changes = legacy_changes(&tx)?;
        if !changes.is_empty() {
            // A verified Rust runtime may have completed history or unfinished
            // work for startup recovery. Only a legacy-only DB must be idle.
            let state = inspect_connection(&tx)?;
            match state.runtime_revision {
                None if state.runtime_collisions.is_empty() => {
                    if production {
                        crate::http::papers::ensure_idle_for_production(&tx)?
                    } else {
                        crate::http::papers::ensure_idle(&tx)?
                    }
                }
                Some(1) => validate_runtime_schema(&tx)?,
                Some(2) => validate_figure_runtime_schema(&tx)?,
                _ => return Err(SasooError::Unsupported("Unknown runtime schema".into())),
            }
            for sql in changes {
                tx.execute(&sql, []).map_err(db_sql_error)?;
            }
            if !legacy_changes(&tx)?.is_empty() {
                return Err(SasooError::Conflict(
                    "Legacy migration did not converge".into(),
                ));
            }
        }
        let revision = inspect_connection(&tx)?.runtime_revision.unwrap_or(0);
        tx.commit().map_err(db_sql_error)?;
        Ok(MigrationReport {
            revision,
            legacy_rows_changed: 0,
        })
    })
}

pub fn migrate_owned_db(db: &Db, receipt: &BackupReceipt) -> Result<MigrationReport> {
    if db.owner_id()? != receipt.owner_id
        || db.path() != receipt.source
        || hash_file(&receipt.destination)? != receipt.destination_sha256
    {
        return Err(SasooError::Conflict(
            "Backup receipt does not match this owner/source or its bytes changed".into(),
        ));
    }
    let source_content = receipt.source_content_sha256;
    let source_schema = receipt.source_schema_sha256;
    let owner_id = receipt.owner_id.clone();
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        if content_hash(&tx)? != source_content || schema_hash(&tx)? != source_schema {
            return Err(SasooError::Conflict(
                "Database changed after the consistent backup".into(),
            ));
        }
        let compatibility = inspect_connection(&tx)?;
        if !compatibility.legacy_readable {
            return Err(SasooError::Unsupported(
                "Required legacy tables are missing; no defaults or schema were synthesized".into(),
            ));
        }
        if !compatibility.runtime_collisions.is_empty() {
            return Err(SasooError::Conflict(
                "Existing runtime names do not have an owned schema revision".into(),
            ));
        }
        match compatibility.runtime_revision {
            Some(1) => {
                validate_runtime_schema(&tx)?;
                return Ok(MigrationReport {
                    revision: 1,
                    legacy_rows_changed: 0,
                });
            }
            Some(_) => {
                return Err(SasooError::Unsupported(
                    "Runtime schema revision is unsupported".into(),
                ));
            }
            None => {}
        }
        tx.execute_batch(RUNTIME_SQL).map_err(db_sql_error)?;
        tx.execute(
            "INSERT INTO runtime_server_state(singleton,schema_revision,owner_id) VALUES(1,1,?1)",
            [owner_id],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(MigrationReport {
            revision: 1,
            legacy_rows_changed: 0,
        })
    })
}

/// Add the legacy discussion context column only after an unchanged isolated backup.
pub fn migrate_discussion_context(db: &Db, receipt: &BackupReceipt) -> Result<bool> {
    migrate_discussion_context_in(db, receipt, false)
}

pub fn migrate_discussion_context_in(
    db: &Db,
    receipt: &BackupReceipt,
    production: bool,
) -> Result<bool> {
    if db.owner_id()? != receipt.owner_id
        || db.path() != receipt.source
        || hash_file(&receipt.destination)? != receipt.destination_sha256
    {
        return Err(SasooError::Conflict(
            "Backup receipt does not match this owner/source or its bytes changed".into(),
        ));
    }
    let root = db
        .path()
        .parent()
        .ok_or_else(|| SasooError::InvalidInput("Database root is missing".into()))?;
    if !production
        && std::fs::read_to_string(root.join(".sasoo-rust-isolated-fixture"))
            .ok()
            .as_deref()
            != Some(ISOLATION_MARKER)
    {
        return Err(SasooError::Forbidden(
            "Discussion migration requires an isolated fixture".into(),
        ));
    }
    let source_content = receipt.source_content_sha256;
    let source_schema = receipt.source_schema_sha256;
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        if content_hash(&tx)? != source_content || schema_hash(&tx)? != source_schema {
            return Err(SasooError::Conflict(
                "Database changed after the consistent backup".into(),
            ));
        }
        let columns = {
            let mut statement = tx
                .prepare("PRAGMA table_info(discussion_messages)")
                .map_err(db_sql_error)?;
            let values = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
                })
                .map_err(db_sql_error)?;
            values
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db_sql_error)?
        };
        if columns.is_empty() {
            return Err(SasooError::Unsupported(
                "Discussion table is missing".into(),
            ));
        }
        if let Some((_, kind)) = columns.iter().find(|(name, _)| name == "context_json") {
            if !kind.eq_ignore_ascii_case("text") {
                return Err(SasooError::Conflict(
                    "Existing discussion context column has an incompatible type".into(),
                ));
            }
            tx.commit().map_err(db_sql_error)?;
            return Ok(false);
        }
        tx.execute(
            "ALTER TABLE discussion_messages ADD COLUMN context_json TEXT",
            [],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(true)
    })
}

/// Add only the opt-in PDF candidate catalog to an unchanged synthetic backup.
pub fn migrate_pdf_candidate(db: &Db, receipt: &BackupReceipt) -> Result<()> {
    migrate_pdf_candidate_in(db, receipt, false)
}

pub fn migrate_pdf_candidate_in(db: &Db, receipt: &BackupReceipt, production: bool) -> Result<()> {
    if db.owner_id()? != receipt.owner_id
        || db.path() != receipt.source
        || hash_file(&receipt.destination)? != receipt.destination_sha256
    {
        return Err(SasooError::Conflict(
            "PDF backup receipt no longer matches".into(),
        ));
    }
    let content = receipt.source_content_sha256;
    let schema = receipt.source_schema_sha256;
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        if content_hash(&tx)? != content || schema_hash(&tx)? != schema {
            return Err(SasooError::Conflict(
                "Database changed after the PDF backup".into(),
            ));
        }
        if production {
            crate::http::papers::ensure_idle_for_production(&tx)?;
        } else {
            crate::http::papers::ensure_idle(&tx)?;
        }
        tx.execute_batch(include_str!("../../migrations/pdf_candidate.sql"))
            .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)
    })
}

/// Add recovery identities without promoting unpublished files.
pub fn migrate_pdf_process(db: &Db, receipt: &BackupReceipt) -> Result<()> {
    migrate_pdf_process_in(db, receipt, false)
}

pub fn migrate_pdf_process_in(db: &Db, receipt: &BackupReceipt, production: bool) -> Result<()> {
    if db.owner_id()? != receipt.owner_id
        || db.path() != receipt.source
        || hash_file(&receipt.destination)? != receipt.destination_sha256
    {
        return Err(SasooError::Conflict(
            "PDF backup receipt no longer matches".into(),
        ));
    }
    let content = receipt.source_content_sha256;
    let schema = receipt.source_schema_sha256;
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        if content_hash(&tx)? != content || schema_hash(&tx)? != schema {
            return Err(SasooError::Conflict(
                "Database changed after the PDF backup".into(),
            ));
        }
        if production {
            crate::http::papers::ensure_idle_for_production(&tx)?;
        } else {
            crate::http::papers::ensure_idle(&tx)?;
        }
        tx.execute_batch(include_str!("../../migrations/pdf_process.sql"))
            .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)
    })
}

/// Upgrade only an unchanged, backed-up synthetic runtime to FigureExplain revision 2.
pub fn migrate_figure_runtime(db: &Db, receipt: &BackupReceipt) -> Result<MigrationReport> {
    if db.owner_id()? != receipt.owner_id
        || db.path() != receipt.source
        || hash_file(&receipt.destination)? != receipt.destination_sha256
    {
        return Err(SasooError::Conflict(
            "Backup receipt does not match this owner/source or its bytes changed".into(),
        ));
    }
    let root = db
        .path()
        .parent()
        .ok_or_else(|| SasooError::InvalidInput("Database root is missing".into()))?;
    let marker = root.join(".sasoo-rust-isolated-fixture");
    if marker.symlink_metadata()?.file_type().is_symlink()
        || std::fs::read_to_string(marker)? != ISOLATION_MARKER
    {
        return Err(SasooError::Forbidden(
            "FigureExplain migration accepts synthetic fixtures only".into(),
        ));
    }
    let source_content = receipt.source_content_sha256;
    let source_schema = receipt.source_schema_sha256;
    let owner = receipt.owner_id.clone();
    db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_sql_error)?;
        if content_hash(&tx)? != source_content || schema_hash(&tx)? != source_schema {
            return Err(SasooError::Conflict("Database changed after the consistent backup".into()));
        }
        let compatibility = inspect_connection(&tx)?;
        match compatibility.runtime_revision {
            Some(1) => validate_runtime_schema(&tx)?,
            Some(2) => {
                validate_figure_runtime_schema(&tx)?;
                return Ok(MigrationReport { revision: 2, legacy_rows_changed: 0 });
            }
            _ => return Err(SasooError::Unsupported("FigureExplain requires an owned revision 1 or 2 runtime".into())),
        }
        let authorized: bool = tx.query_row("SELECT owner_id=?1 AND quiescing=0 FROM runtime_server_state WHERE singleton=1", [&owner], |row| row.get(0)).map_err(db_sql_error)?;
        if !authorized { return Err(SasooError::FenceLost("Runtime owner changed or shutdown has begun".into())); }
        tx.execute_batch(include_str!("../../migrations/0002_figure_explain.sql")).map_err(db_sql_error)?;
        let changed = tx.execute("UPDATE runtime_server_state SET schema_revision=2 WHERE singleton=1 AND schema_revision=1 AND owner_id=?1 AND quiescing=0", [&owner]).map_err(db_sql_error)?;
        if changed != 1 { return Err(SasooError::FenceLost("Runtime schema authority changed".into())); }
        validate_figure_runtime_schema(&tx)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(MigrationReport { revision: 2, legacy_rows_changed: 0 })
    })
}

pub(crate) fn validate_figure_runtime_schema(conn: &Connection) -> Result<()> {
    let expected = Connection::open_in_memory().map_err(db_sql_error)?;
    expected.execute_batch(RUNTIME_SQL).map_err(db_sql_error)?;
    expected
        .execute_batch(include_str!("../../migrations/0002_figure_explain.sql"))
        .map_err(db_sql_error)?;
    if runtime_rows(conn)? != runtime_rows(&expected)? {
        return Err(SasooError::Unsupported(
            "FigureExplain runtime schema differs from its owned migration".into(),
        ));
    }
    Ok(())
}

/// Create only the additive reading-session tables (non-`runtime_` prefix) idempotently.
pub fn ensure_reading_sessions_schema(db: &Db) -> Result<()> {
    if db.access() == DbAccess::ReadOnly {
        return Err(SasooError::Forbidden(
            "Reading sessions schema setup requires write access".into(),
        ));
    }
    db.blocking_call(|conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        tx.execute_batch(READING_SESSIONS_SQL)
            .map_err(db_sql_error)?;
        tx.execute_batch(READING_RECORD_SQL).map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)
    })
}

/// Apply the additive 0003 reading sessions migration idempotently without modifying legacy rows
/// or `runtime_server_state.schema_revision`.
pub fn migrate_reading_sessions(db: &Db, receipt: &BackupReceipt) -> Result<MigrationReport> {
    migrate_reading_sessions_in(db, receipt, false)
}

pub fn migrate_reading_sessions_in(
    db: &Db,
    receipt: &BackupReceipt,
    production: bool,
) -> Result<MigrationReport> {
    if db.owner_id()? != receipt.owner_id
        || db.path() != receipt.source
        || hash_file(&receipt.destination)? != receipt.destination_sha256
    {
        return Err(SasooError::Conflict(
            "Backup receipt does not match this owner/source or its bytes changed".into(),
        ));
    }
    let root = db
        .path()
        .parent()
        .ok_or_else(|| SasooError::InvalidInput("Database root is missing".into()))?;
    if production {
        crate::runtime::validation_input::validate_production_root(root)?;
    } else {
        let marker = root.join(".sasoo-rust-isolated-fixture");
        let isolated_synthetic = marker
            .symlink_metadata()
            .ok()
            .is_some_and(|meta| !meta.file_type().is_symlink())
            && std::fs::read_to_string(&marker).ok().as_deref() == Some(ISOLATION_MARKER);
        if !isolated_synthetic
            && crate::runtime::validation_input::validate_validation_root(root).is_err()
        {
            return Err(SasooError::Forbidden(
                "Reading sessions migration requires an isolated synthetic or validation root"
                    .into(),
            ));
        }
    }
    let source_content = receipt.source_content_sha256;
    let source_schema = receipt.source_schema_sha256;
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        if content_hash(&tx)? != source_content || schema_hash(&tx)? != source_schema {
            return Err(SasooError::Conflict(
                "Database changed after the consistent backup".into(),
            ));
        }
        let compatibility = inspect_connection(&tx)?;
        if !compatibility.legacy_readable {
            return Err(SasooError::Unsupported(
                "Required legacy tables are missing; no defaults or schema were synthesized".into(),
            ));
        }
        if !compatibility.runtime_collisions.is_empty() {
            return Err(SasooError::Conflict(
                "Existing runtime names do not have an owned schema revision".into(),
            ));
        }
        match compatibility.runtime_revision {
            Some(1) => validate_runtime_schema(&tx)?,
            Some(2) => validate_figure_runtime_schema(&tx)?,
            None => {}
            Some(_) => {
                return Err(SasooError::Unsupported(
                    "Runtime schema revision is unsupported".into(),
                ));
            }
        }
        tx.execute_batch(READING_SESSIONS_SQL)
            .map_err(db_sql_error)?;
        match compatibility.runtime_revision {
            Some(1) => validate_runtime_schema(&tx)?,
            Some(2) => validate_figure_runtime_schema(&tx)?,
            _ => {}
        }
        tx.commit().map_err(db_sql_error)?;
        Ok(MigrationReport {
            revision: 3,
            legacy_rows_changed: 0,
        })
    })
}
