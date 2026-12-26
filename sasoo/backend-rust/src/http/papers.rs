use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, TransactionBehavior, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    error::{Result, SasooError},
    storage::{
        db::{Db, DbAccess, db_sql_error},
        legacy::row_json,
    },
    types::PaperId,
};

pub fn validate_isolated_root(root: &std::path::Path) -> Result<std::path::PathBuf> {
    if !root.is_absolute() || !root.is_dir() {
        return Err(SasooError::InvalidInput(
            "An existing absolute isolated root is required".into(),
        ));
    }
    let root = root.canonicalize()?;
    let marker = root.join(".sasoo-rust-isolated-fixture");
    if marker.symlink_metadata()?.file_type().is_symlink()
        || std::fs::read_to_string(marker)? != "synthetic-only\n"
    {
        return Err(SasooError::Forbidden(
            "A synthetic-only isolated root marker is required".into(),
        ));
    }
    Ok(root)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct PaperQuery {
    pub page: u64,
    pub page_size: i64,
    pub status: Option<String>,
    pub domain: Option<String>,
    pub search: Option<String>,
    pub sort_by: String,
    pub sort_order: String,
}

impl Default for PaperQuery {
    fn default() -> Self {
        Self {
            page: 1,
            page_size: 20,
            status: None,
            domain: None,
            search: None,
            sort_by: "created_at".into(),
            sort_order: "desc".into(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PaperPatch {
    pub title: Option<String>,
    pub authors: Option<String>,
    pub year: Option<i64>,
    pub journal: Option<String>,
    pub doi: Option<String>,
    pub domain: Option<String>,
    pub agent_used: Option<String>,
    pub tags: Option<String>,
    pub notes: Option<String>,
    pub status: Option<String>,
    pub explanation_level: Option<String>,
    pub analysis_focus: Option<Map<String, Value>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PaperDto {
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PaperListDto {
    pub papers: Vec<PaperDto>,
    pub completed_count: Option<i64>,
    pub total: i64,
    pub page: u64,
    pub page_size: i64,
}

/// Observations come from the artifact/title adapters, never from row defaults.
#[derive(Clone, Debug)]
pub struct PaperObservation {
    pub resolved_title: Option<String>,
    pub text_ready: bool,
    pub visual_ready: bool,
    pub visual_state: String,
    pub visual_error: Option<String>,
    pub openalex_field: Option<String>,
}

/// This isolated milestone does not schedule refresh or run analysis.
#[derive(Clone)]
pub struct PaperService {
    pub db: Db,
    pub observations: BTreeMap<i64, PaperObservation>,
    pub domain_agents: BTreeMap<String, String>,
    pub filesystem_root: Option<std::path::PathBuf>,
}

pub(crate) fn ensure_idle(conn: &rusqlite::Connection) -> Result<()> {
    let analyzing: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM papers WHERE status = 'analyzing'",
            [],
            |row| row.get(0),
        )
        .map_err(db_sql_error)?;
    if analyzing > 0 {
        return Err(SasooError::Unsupported(
            "Active papers require the W10 runtime integration".into(),
        ));
    }
    let has_runs: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='analysis_runs')", [], |row| row.get(0)).map_err(db_sql_error)?;
    if has_runs {
        let active: i64 = conn.query_row("SELECT COUNT(*) FROM analysis_runs WHERE status NOT IN ('completed','error','cancelled')", [], |row| row.get(0)).map_err(db_sql_error)?;
        if active > 0 {
            return Err(SasooError::Unsupported(
                "Queued or active executions require the W10 runtime integration".into(),
            ));
        }
    }
    let has_runtime: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runtime_executions')", [], |row| row.get(0)).map_err(db_sql_error)?;
    if has_runtime {
        let executions: i64 = conn
            .query_row("SELECT COUNT(*) FROM runtime_executions", [], |row| {
                row.get(0)
            })
            .map_err(db_sql_error)?;
        // This milestone has no execution-state adapter yet.
        if executions > 0 {
            return Err(SasooError::Unsupported(
                "Runtime execution history requires the W10 state adapter".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn ensure_idle_for_production(conn: &rusqlite::Connection) -> Result<()> {
    let analyzing: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM papers WHERE status = 'analyzing'",
            [],
            |row| row.get(0),
        )
        .map_err(db_sql_error)?;
    if analyzing > 0 {
        return Err(SasooError::Conflict(
            "진행 중인 논문이 남아 있어 업그레이드를 완료할 수 없습니다.".into(),
        ));
    }
    let has_runs: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='analysis_runs')",
            [],
            |row| row.get(0),
        )
        .map_err(db_sql_error)?;
    if has_runs {
        let active: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM analysis_runs WHERE status NOT IN ('completed','error','cancelled','partial')",
                [],
                |row| row.get(0),
            )
            .map_err(db_sql_error)?;
        if active > 0 {
            return Err(SasooError::Conflict(
                "대기 또는 실행 중인 분석이 남아 있어 업그레이드를 완료할 수 없습니다.".into(),
            ));
        }
    }
    let has_runtime: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runtime_executions')",
            [],
            |row| row.get(0),
        )
        .map_err(db_sql_error)?;
    if has_runtime {
        let executions: i64 = conn
            .query_row("SELECT COUNT(*) FROM runtime_executions", [], |row| {
                row.get(0)
            })
            .map_err(db_sql_error)?;
        if executions > 0 {
            return Err(SasooError::Conflict(
                "기존 실행 이력이 있어 자동 초기 전환을 중단했습니다.".into(),
            ));
        }
    }
    Ok(())
}

/// Normalize active runs that Python left behind to `cancelled` when production
/// Rust boots (after `before-rust-*` backup is verified). This covers the first
/// upgrade and every return from a Python rollback.
/// Fails closed if any recorded legacy Python worker PID is still alive.
/// Leaves `partial` rows and runs owned by a Rust execution untouched.
#[cfg(feature = "pdf-xberg-native")]
pub(crate) fn settle_legacy_active_for_production_upgrade(
    tx: &rusqlite::Transaction<'_>,
) -> Result<usize> {
    let has_runtime: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='runtime_server_state')",
            [],
            |row| row.get(0),
        )
        .map_err(db_sql_error)?;
    // Rust stores an execution with each active run. A run without one belongs to Python.
    let python_owned = |paper: &str| {
        if has_runtime {
            format!(
                " AND NOT EXISTS(SELECT 1 FROM runtime_executions e WHERE e.paper_id={paper}
                    AND e.state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit'))"
            )
        } else {
            String::new()
        }
    };
    let active_runs = format!(
        "status NOT IN ('completed','error','cancelled','partial','failed'){}",
        python_owned("analysis_runs.paper_id")
    );
    let mut updated = 0usize;
    let has_runs: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='analysis_runs')",
            [],
            |row| row.get(0),
        )
        .map_err(db_sql_error)?;
    if has_runs {
        let mut stmt = tx
            .prepare(&format!(
                "SELECT pid,CAST(strftime('%s',heartbeat_at) AS INTEGER)*1000 FROM analysis_runs
                 WHERE {active_runs} AND pid IS NOT NULL"
            ))
            .map_err(db_sql_error)?;
        let pids: Vec<(i64, Option<i64>)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_sql_error)?;
        drop(stmt);
        for (pid, heartbeat_ms) in pids {
            if pid > 0
                && let Ok(pid_u32) = u32::try_from(pid)
                && crate::runtime::recovery::process_may_be_alive(pid_u32)?
                && !crate::runtime::recovery::pid_reused_after(pid_u32, heartbeat_ms)
            {
                return Err(SasooError::Conflict(
                    "이전 Python 분석 프로세스가 아직 실행 중입니다. 기존 Sasoo 앱을 완전히 종료한 뒤 다시 실행해 주세요.".into(),
                ));
            }
        }
        updated += tx
            .execute(
                &format!(
                    "UPDATE analysis_runs
                     SET status='cancelled',
                         pid=NULL,
                         error_message=COALESCE(error_message,'업그레이드 중 중단되어 취소되었습니다. 필요하면 다시 분석해 주세요.'),
                         updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
                     WHERE {active_runs}"
                ),
                [],
            )
            .map_err(db_sql_error)?;
    }
    updated += tx
        .execute(
            &format!(
                "UPDATE papers SET status='cancelled' WHERE status='analyzing'{}",
                python_owned("papers.id")
            ),
            [],
        )
        .map_err(db_sql_error)?;
    Ok(updated)
}

fn paper_not_found(id: PaperId) -> SasooError {
    SasooError::NotFound(format!("Paper {} not found.", id.0))
}

fn load_row(conn: &rusqlite::Connection, id: PaperId) -> Result<Map<String, Value>> {
    conn.query_row("SELECT * FROM papers WHERE id = ?1", [id.0], row_json)
        .optional()
        .map_err(db_sql_error)?
        .ok_or_else(|| paper_not_found(id))
}

impl PaperService {
    pub fn open_isolated(root: &std::path::Path) -> Result<Self> {
        let paths = super::paper_files::isolated_paths(root)?;
        let db = crate::storage::db::open_db(&paths, DbAccess::ReadOnly)?;
        Ok(Self {
            db,
            observations: BTreeMap::new(),
            domain_agents: BTreeMap::new(),
            filesystem_root: Some(paths.library_root),
        })
    }
    pub(crate) fn present(&self, row: Map<String, Value>) -> Result<PaperDto> {
        let id = row
            .get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| SasooError::Incomplete("Paper row has no integer ID".into()))?;
        let observed = self
            .filesystem_root
            .as_ref()
            .map(|root| super::paper_files::observe(root, &row))
            .transpose()?;
        let observation = observed.as_ref().or_else(||self.observations.get(&id)).ok_or_else(|| SasooError::Unsupported(format!("Paper {id} requires an observed artifact/title state; refresh adapter is not connected")))?;
        if !["ready", "running", "error", "partial"].contains(&observation.visual_state.as_str()) {
            return Err(SasooError::InvalidInput(
                "Unknown visual_state observation".into(),
            ));
        }
        let mut fields = Map::new();
        for name in [
            "id",
            "title",
            "authors",
            "year",
            "journal",
            "doi",
            "domain",
            "agent_used",
            "folder_name",
            "tags",
            "status",
            "analyzed_at",
            "notes",
            "created_at",
        ] {
            let default = match name {
                "domain" => Value::from("optics"),
                "agent_used" => Value::from("photon"),
                "status" => Value::from("pending"),
                _ => Value::Null,
            };
            fields.insert(name.into(), row.get(name).cloned().unwrap_or(default));
        }
        if let Some(title) = &observation.resolved_title {
            fields.insert("title".into(), Value::from(title.clone()));
        }
        for name in [
            "id",
            "title",
            "folder_name",
            "domain",
            "agent_used",
            "status",
        ] {
            if fields[name].is_null() {
                return Err(SasooError::Incomplete(format!(
                    "Paper row has null required field {name}"
                )));
            }
        }
        fields.insert("text_ready".into(), observation.text_ready.into());
        fields.insert("visual_ready".into(), observation.visual_ready.into());
        fields.insert(
            "visual_state".into(),
            observation.visual_state.clone().into(),
        );
        fields.insert(
            "visual_error".into(),
            observation
                .visual_error
                .clone()
                .map(Value::from)
                .unwrap_or(Value::Null),
        );
        fields.insert(
            "artifacts_ready".into(),
            (observation.text_ready && observation.visual_ready).into(),
        );
        for name in [
            "explanation_level",
            "analysis_focus",
            "pdf_file_uri",
            "pdf_file_expires_at",
            "openalex_subfield_id",
        ] {
            fields.insert(name.into(), row.get(name).cloned().unwrap_or(Value::Null));
        }
        fields.insert(
            "openalex_field".into(),
            observation
                .openalex_field
                .clone()
                .map(Value::from)
                .unwrap_or(Value::Null),
        );
        Ok(PaperDto { fields })
    }

    pub fn list_papers(&self, query: PaperQuery) -> Result<PaperListDto> {
        let (rows, total, completed_count, page, page_size) = self.list_rows(query)?;
        let papers = rows
            .into_iter()
            .map(|row| self.present(row))
            .collect::<Result<_>>()?;
        Ok(PaperListDto {
            papers,
            completed_count: Some(completed_count),
            total,
            page,
            page_size,
        })
    }

    pub(crate) fn list_rows(&self, query: PaperQuery) -> Result<PaperPageRows> {
        self.db.blocking_call(move |conn| {
            let tx = conn.transaction().map_err(db_sql_error)?;
            ensure_idle(&tx)?;
            let page = read_page(&tx, query, "papers")?;
            tx.commit().map_err(db_sql_error)?;
            Ok(page)
        })
    }

    pub fn get_paper(&self, id: PaperId) -> Result<PaperDto> {
        let row = self.db.blocking_call(move |conn| {
            let row = load_row(conn, id)?;
            ensure_idle(conn)?;
            Ok(row)
        })?;
        self.present(row)
    }

    pub fn patch_paper(&self, id: PaperId, patch: PaperPatch) -> Result<PaperDto> {
        if self.db.access() != DbAccess::ServerOwner {
            return Err(SasooError::Forbidden(
                "Only the server owner may update papers".into(),
            ));
        }
        let fields = patch_fields(patch, &self.domain_agents)?;
        let observation = self.observations.get(&id.0).cloned();
        let row = self.db.blocking_call(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_sql_error)?;
            load_row(&tx, id)?;
            ensure_idle(&tx)?;
            if observation.is_none() {
                return Err(SasooError::Unsupported(
                    "Artifact/title observations are required before updating a paper".into(),
                ));
            }
            write_patch(&tx, id, fields)?;
            let row = load_row(&tx, id)?;
            tx.commit().map_err(db_sql_error)?;
            Ok(row)
        })?;
        self.present(row)
    }
}

fn validate_patch(patch: &PaperPatch) -> Result<()> {
    if let Some(domain) = &patch.domain
        && !["optics", "bio", "ai_ml", "ee", "general"].contains(&domain.as_str())
    {
        return Err(SasooError::InvalidInput("Invalid domain".into()));
    }
    if let Some(agent) = &patch.agent_used
        && !["photon", "cell", "neural", "circuit"].contains(&agent.as_str())
    {
        return Err(SasooError::InvalidInput("Invalid agent_used".into()));
    }
    if let Some(status) = &patch.status
        && !["pending", "analyzing", "completed", "error"].contains(&status.as_str())
    {
        return Err(SasooError::InvalidInput("Invalid paper status".into()));
    }
    Ok(())
}

fn patch_fields(
    patch: PaperPatch,
    domain_agents: &BTreeMap<String, String>,
) -> Result<Map<String, Value>> {
    validate_patch(&patch)?;
    if patch.status.as_deref() == Some("analyzing") {
        return Err(SasooError::Unsupported(
            "Analysis status is managed by the runtime.".into(),
        ));
    }
    let default_agent = if patch.agent_used.is_none() {
        patch
            .domain
            .as_ref()
            .map(|domain| {
                domain_agents.get(domain).cloned().ok_or_else(|| {
                    SasooError::Unsupported("The frozen agent catalog has no domain mapping".into())
                })
            })
            .transpose()?
    } else {
        None
    };
    let Value::Object(mut fields) =
        serde_json::to_value(patch).map_err(|error| SasooError::Internal(error.to_string()))?
    else {
        unreachable!()
    };
    fields.retain(|_, value| !value.is_null());
    if fields.is_empty() {
        return Err(SasooError::InvalidInput("No fields to update.".into()));
    }
    if let Some(agent) = default_agent {
        fields.insert("agent_used".into(), agent.into());
    }
    Ok(fields)
}

fn write_patch(
    tx: &rusqlite::Transaction<'_>,
    id: PaperId,
    fields: Map<String, Value>,
) -> Result<()> {
    let mut assignments = Vec::new();
    let mut values = Vec::<rusqlite::types::Value>::new();
    for (name, value) in fields {
        assignments.push(format!("{name} = ?"));
        values.push(match value {
            Value::String(text) => text.into(),
            Value::Number(number) => number
                .as_i64()
                .ok_or_else(|| SasooError::InvalidInput("year must be an integer".into()))?
                .into(),
            Value::Object(_) if name == "analysis_focus" => python_json(&value)?.into(),
            _ => {
                return Err(SasooError::InvalidInput(format!(
                    "Invalid patch field {name}"
                )));
            }
        });
    }
    values.push(id.0.into());
    let changed = tx
        .execute(
            &format!("UPDATE papers SET {} WHERE id = ?", assignments.join(", ")),
            params_from_iter(values.iter()),
        )
        .map_err(db_sql_error)?;
    if changed != 1 {
        return Err(paper_not_found(id));
    }
    Ok(())
}

fn python_json(value: &Value) -> Result<String> {
    match value {
        Value::Array(values) => Ok(format!(
            "[{}]",
            values
                .iter()
                .map(python_json)
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        )),
        Value::Object(fields) => {
            let entries = fields
                .iter()
                .map(|(key, value)| {
                    Ok(format!(
                        "{}: {}",
                        serde_json::to_string(key)
                            .map_err(|error| SasooError::Internal(error.to_string()))?,
                        python_json(value)?
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(format!("{{{}}}", entries.join(", ")))
        }
        _ => serde_json::to_string(value).map_err(|error| SasooError::Internal(error.to_string())),
    }
}

pub(crate) type PaperPageRows = (Vec<Map<String, Value>>, i64, i64, u64, i64);

// Legacy preview is explicitly injected and remains disconnected from main.
pub(crate) fn legacy_snapshot_rows(db: &Db, query: PaperQuery) -> Result<PaperPageRows> {
    db.blocking_call(move |conn| {
        let tx = conn.transaction().map_err(db_sql_error)?;
        let rows = read_page(&tx, query, "papers")?;
        tx.commit().map_err(db_sql_error)?;
        Ok(rows)
    })
}
pub(crate) fn runtime_snapshot_rows(db: &Db, query: PaperQuery) -> Result<PaperPageRows> {
    if db.access() == DbAccess::ReadOnly {
        let root = db
            .path()
            .parent()
            .ok_or_else(|| SasooError::Forbidden("Missing validation root".into()))?;
        crate::runtime::validation_input::validate_validation_root(root)?;
    } else if db.access() != DbAccess::ServerOwner {
        return Err(SasooError::Forbidden(
            "Runtime reads require the server owner or a saved validation library".into(),
        ));
    }
    db.blocking_call(move |conn| {
        let tx = conn.transaction().map_err(db_sql_error)?;
        // Filter and count the current execution, not the previous paper success.
        let source = "(SELECT p.id,p.title,p.authors,p.year,p.journal,p.doi,p.domain,p.agent_used,p.folder_name,p.tags,p.analyzed_at,p.notes,p.created_at,p.explanation_level,p.analysis_focus,p.pdf_file_uri,p.pdf_file_expires_at,p.openalex_subfield_id,
            CASE WHEN COALESCE(e.state,p.status) IN ('queued','claimed','running','cancelling') THEN 'analyzing'
                 WHEN e.state IN ('completed','partial') AND p.status='error' THEN 'error'
                 WHEN e.state='completed' AND EXISTS(
                    SELECT 1 FROM runtime_latest l JOIN runtime_artifact_versions v USING(version_id)
                    WHERE l.paper_id=p.id AND v.execution_id=e.execution_id AND v.state='ready'
                        AND (l.resource_key IN ('analysis/visualization','analysis/review_map')
                            OR (l.resource_key='analysis/deep_dive' AND p.status='completed'
                                AND json_valid(v.metadata_json) AND json_type(v.metadata_json,'$.verdict.SkippedWithReason')='object')))
                    THEN 'completed'
                 WHEN e.state='completed' THEN 'error'
                 WHEN e.state IS NULL AND p.status='completed' THEN 'partial'
                 WHEN COALESCE(e.state,p.status) IN ('failed','error') THEN 'error'
                 WHEN COALESCE(e.state,p.status) IN ('pending','partial','cancelled') THEN COALESCE(e.state,p.status)
                 ELSE 'unknown' END AS status
            FROM papers p LEFT JOIN runtime_paper_epochs r ON r.paper_id=p.id
            LEFT JOIN runtime_executions e ON e.execution_id=r.current_execution_id AND e.paper_id=p.id)";
        let rows = read_page(&tx, query, source)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(rows)
    })
}

fn read_page(
    conn: &rusqlite::Connection,
    query: PaperQuery,
    source: &str,
) -> Result<PaperPageRows> {
    if query.page < 1 || !(1..=100).contains(&query.page_size) {
        return Err(SasooError::InvalidInput(
            "page must be at least 1; page_size must be between 1 and 100".into(),
        ));
    }
    let offset = (query.page - 1)
        .checked_mul(query.page_size as u64)
        .and_then(|offset| i64::try_from(offset).ok())
        .ok_or_else(|| SasooError::InvalidInput("Pagination offset is too large".into()))?;
    let page = query.page;
    let page_size = query.page_size;
    let sort_by = if [
        "created_at",
        "title",
        "year",
        "status",
        "domain",
        "analyzed_at",
    ]
    .contains(&query.sort_by.as_str())
    {
        query.sort_by.as_str()
    } else {
        "created_at"
    };
    let sort_order = if query.sort_order.eq_ignore_ascii_case("asc") {
        "asc"
    } else {
        "desc"
    };
    let mut clauses = Vec::new();
    let mut values = Vec::<rusqlite::types::Value>::new();
    for (column, filter) in [("status", query.status), ("domain", query.domain)] {
        if let Some(value) = filter.filter(|text| !text.is_empty()) {
            clauses.push(format!("{column} = ?"));
            values.push(value.into());
        }
    }
    if let Some(search) = query.search.filter(|text| !text.is_empty()) {
        clauses.push("(title LIKE ? OR authors LIKE ? OR tags LIKE ? OR notes LIKE ?)".into());
        values.extend((0..4).map(|_| rusqlite::types::Value::from(format!("%{search}%"))));
    }
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let count_sql = format!(
        "SELECT COUNT(*), COALESCE(SUM(status = 'completed'), 0) FROM {source} {where_clause}"
    );
    let page_sql = format!(
        "SELECT * FROM {source} {where_clause} ORDER BY {sort_by} {sort_order} LIMIT ? OFFSET ?"
    );
    let (total, completed): (i64, i64) = conn
        .query_row(&count_sql, params_from_iter(values.iter()), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(db_sql_error)?;
    values.push(page_size.into());
    values.push(offset.into());
    let rows = {
        let mut stmt = conn.prepare(&page_sql).map_err(db_sql_error)?;
        stmt.query_map(params_from_iter(values.iter()), row_json)
            .map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_sql_error)?
    };

    let mut rows = rows;
    if !rows.is_empty() {
        let ids = rows
            .iter()
            .map(|r| {
                r["id"]
                    .as_i64()
                    .ok_or_else(|| SasooError::Incomplete("Paper ID is missing".into()))
            })
            .collect::<Result<Vec<_>>>()?;
        let placeholders = vec!["?"; ids.len()].join(",");
        let mut counts = BTreeMap::<i64, i64>::new();
        for table in ["figures", "tables"] {
            let sql = format!(
                "SELECT paper_id,COUNT(*) FROM {table} WHERE paper_id IN ({placeholders}) AND COALESCE(extraction_status,'resolved')!='rejected' GROUP BY paper_id"
            );
            let mut stmt = conn.prepare(&sql).map_err(db_sql_error)?;
            for row in stmt
                .query_map(params_from_iter(ids.iter()), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })
                .map_err(db_sql_error)?
            {
                let (id, count) = row.map_err(db_sql_error)?;
                *counts.entry(id).or_default() += count;
            }
        }
        for row in &mut rows {
            row.insert(
                "__visual_row_count".into(),
                counts
                    .get(&row["id"].as_i64().unwrap())
                    .copied()
                    .unwrap_or(0)
                    .into(),
            );
        }
    }
    Ok((rows, total, completed, page, page_size))
}

pub(crate) async fn list_http(
    service: std::sync::Arc<PaperService>,
    raw: &str,
) -> axum::response::Response {
    use axum::{Json, http::StatusCode, response::IntoResponse};
    if service.db.access() != DbAccess::ReadOnly || service.filesystem_root.is_none() {
        return (StatusCode::NOT_IMPLEMENTED,Json(serde_json::json!({"detail":"Paper HTTP requires a prepared read-only filesystem service"}))).into_response();
    }
    let mut params = BTreeMap::<String, String>::new();
    for pair in raw.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let decode = |s: &str| {
            percent_encoding::percent_decode_str(&s.replace('+', " "))
                .decode_utf8_lossy()
                .into_owned()
        };
        params.insert(decode(key), decode(value));
    }
    let mut query = PaperQuery::default();
    let mut errors = vec![];
    let mut overflow = false;
    let integer = regex::Regex::new(r"^[+-]?[0-9](?:_?[0-9])*(?:\.0+)?$")
        .expect("Static query integer pattern");
    for (name, max) in [("page", None), ("page_size", Some(100))] {
        let Some(raw) = params.get(name) else {
            continue;
        };
        let text = raw.trim();
        let mut error = None;
        if !integer.is_match(text) {
            error = Some(
                serde_json::json!({"type":"int_parsing","loc":["query",name],"msg":"Input should be a valid integer, unable to parse string as an integer","input":raw}),
            );
        } else {
            let whole = text.split('.').next().unwrap().replace('_', "");
            let digits = whole.trim_start_matches(['+', '-']).trim_start_matches('0');
            if digits.len() > 4300 {
                error = Some(
                    serde_json::json!({"type":"int_parsing_size","loc":["query",name],"msg":"Unable to parse input string as an integer, exceeded maximum size","input":raw}),
                );
            } else if whole.starts_with('-') || digits.is_empty() {
                error = Some(
                    serde_json::json!({"type":"greater_than_equal","loc":["query",name],"msg":"Input should be greater than or equal to 1","input":raw,"ctx":{"ge":1}}),
                );
            } else if max.is_some()
                && (digits.len() > 3 || digits.parse::<u64>().is_ok_and(|n| n > 100))
            {
                error = Some(
                    serde_json::json!({"type":"less_than_equal","loc":["query",name],"msg":"Input should be less than or equal to 100","input":raw,"ctx":{"le":100}}),
                );
            } else {
                match digits.parse::<u64>() {
                    Ok(value) => {
                        if name == "page" {
                            query.page = value;
                        } else {
                            query.page_size = value as i64;
                        }
                    }
                    Err(_) => overflow = true,
                }
            }
        }
        if let Some(error) = error {
            errors.push(error);
        }
    }
    if !errors.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"detail":errors})),
        )
            .into_response();
    }
    if overflow
        || (query.page - 1)
            .checked_mul(query.page_size as u64)
            .is_none_or(|offset| offset > i64::MAX as u64)
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response();
    }
    query.status = params.remove("status");
    query.domain = params.remove("domain");
    query.search = params.remove("search");
    if let Some(value) = params.remove("sort_by") {
        query.sort_by = value;
    }
    if let Some(value) = params.remove("sort_order") {
        query.sort_order = value;
    }
    match tokio::task::spawn_blocking(move || service.list_papers(query)).await {
        Ok(Ok(page)) => Json(page).into_response(),
        Ok(Err(error)) => {
            let (status, message) = match error {
                SasooError::Unsupported(message) => (StatusCode::NOT_IMPLEMENTED, message),
                SasooError::Forbidden(message) => (StatusCode::FORBIDDEN, message),
                SasooError::StorageBusy(message) => (StatusCode::SERVICE_UNAVAILABLE, message),
                SasooError::InvalidInput(message) => (StatusCode::UNPROCESSABLE_ENTITY, message),
                _ => {
                    return (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
                        .into_response();
                }
            };
            (status, Json(serde_json::json!({"detail":message}))).into_response()
        }
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response(),
    }
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn ensure_mutable(tx: &rusqlite::Transaction<'_>, owner: &str, id: PaperId) -> Result<()> {
    let idle: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND owner_id=?2 AND quiescing=0)
         AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)
         AND NOT EXISTS(SELECT 1 FROM papers WHERE id=?1 AND status='analyzing')
         AND NOT EXISTS(SELECT 1 FROM analysis_runs WHERE paper_id=?1 AND status NOT IN ('completed','partial','failed','error','cancelled'))
         AND NOT EXISTS(SELECT 1 FROM runtime_executions WHERE paper_id=?1 AND state NOT IN ('completed','partial','failed','error','cancelled'))
         AND NOT EXISTS(SELECT 1 FROM runtime_operations WHERE paper_id=?1 AND state NOT IN ('completed','failed','error','cancelled','deleted'))
         AND NOT EXISTS(SELECT 1 FROM runtime_requests WHERE paper_id=?1 AND state IN ('prepared','dispatched','outcome_unknown','recovery_unknown'))",
        rusqlite::params![id.0,owner], |r|r.get(0)).map_err(db_sql_error)?;
    if !idle {
        return Err(SasooError::Conflict(
            "Paper has unfinished work or the server is shutting down.".into(),
        ));
    }
    Ok(())
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn delete_rows(tx: &rusqlite::Transaction<'_>, id: PaperId) -> Result<()> {
    // Retain the request, cost, and execution audit trail. Revoke all live references.
    tx.execute("INSERT INTO runtime_tombstones(paper_id,paper_epoch,deleted_at_ms)
        VALUES(?1,COALESCE((SELECT paper_epoch FROM runtime_paper_epochs WHERE paper_id=?1),0)+1,unixepoch('subsec')*1000)",[id.0]).map_err(db_sql_error)?;

    for table in [
        "runtime_latest",
        "runtime_paper_epochs",
        "analysis_runs",
        "analysis_results",
        "figures",
        "tables",
        "analysis_cache_events",
        "experiment_plans",
        "discussion_messages",
    ] {
        tx.execute(&format!("DELETE FROM {table} WHERE paper_id=?1"), [id.0])
            .map_err(db_sql_error)?;
    }
    tx.execute(
        "UPDATE runtime_artifact_versions SET state='deleted' WHERE paper_id=?1",
        [id.0],
    )
    .map_err(db_sql_error)?;
    for (table, sql) in [
        (
            "runtime_figure_snapshots",
            "DELETE FROM runtime_figure_snapshots WHERE operation_id IN (SELECT operation_id FROM runtime_operations WHERE paper_id=?1)",
        ),
        (
            "runtime_figure_resources",
            "DELETE FROM runtime_figure_resources WHERE paper_id=?1",
        ),
        (
            "pdf_candidate_operations",
            "DELETE FROM pdf_candidate_operations WHERE version IN (SELECT version FROM pdf_candidate_versions WHERE paper_id=?1)",
        ),
        (
            "pdf_candidate_current",
            "DELETE FROM pdf_candidate_current WHERE paper_id=?1",
        ),
        (
            "pdf_candidate_versions",
            "DELETE FROM pdf_candidate_versions WHERE paper_id=?1",
        ),
    ] {
        if tx.table_exists(None, table).map_err(db_sql_error)? {
            tx.execute(sql, [id.0]).map_err(db_sql_error)?;
        }
    }
    if tx
        .execute("DELETE FROM papers WHERE id=?1", [id.0])
        .map_err(db_sql_error)?
        != 1
    {
        return Err(paper_not_found(id));
    }
    Ok(())
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
struct ExecutionInputs {
    dir: std::path::PathBuf,
    files: Vec<std::path::PathBuf>,
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn execution_inputs(
    tx: &rusqlite::Transaction<'_>,
    root: &std::path::Path,
    id: PaperId,
) -> Result<Vec<ExecutionInputs>> {
    use sha2::{Digest, Sha256};
    use std::{fs, io::Read};
    let unsafe_path = || SasooError::Forbidden("Unsafe execution input path.".into());
    let mismatch = || SasooError::Conflict("Execution inputs do not match this paper.".into());
    let mut stmt=tx.prepare("SELECT execution_id,source_sha256,lower(hex(config_hash)) FROM runtime_executions WHERE paper_id=?1").map_err(db_sql_error)?;
    let rows = stmt
        .query_map([id.0], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(db_sql_error)?;
    let mut inputs = Vec::new();
    for row in rows {
        let (execution, source, config) = row.map_err(db_sql_error)?;
        let uuid = uuid::Uuid::parse_str(&execution).map_err(|_| unsafe_path())?;
        if execution != uuid.to_string() {
            return Err(unsafe_path());
        }
        for kind in ["validation", "synthetic"] {
            let base = root.join(kind);
            let dir = base.join(&execution);
            if !base.try_exists()? {
                continue;
            }
            if !fs::symlink_metadata(&base)?.is_dir() || base.canonicalize()? != base {
                return Err(unsafe_path());
            }
            match fs::symlink_metadata(&dir) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
                Ok(meta) if meta.is_dir() && dir.canonicalize()? == dir => {}
                Ok(_) => return Err(unsafe_path()),
            }
            // Delete only files written by materialize. Keep approvals and unknown files.
            let mut files = Vec::new();
            let names: &[&str] = if kind == "validation" {
                &[
                    "manifest.json",
                    "source.pdf",
                    "document.json",
                    "full_text.txt",
                ]
            } else {
                &[
                    ".synthetic-replay",
                    "source.pdf",
                    "document.json",
                    "full_text.txt",
                    "responses.json",
                    "options.json",
                    "visual.json",
                ]
            };
            for name in names {
                let path = dir.join(name);
                match fs::symlink_metadata(&path) {
                    Ok(meta)
                        if meta.is_file()
                            && path.canonicalize()?.parent() == Some(dir.as_path()) =>
                    {
                        files.push(path)
                    }
                    Ok(_) => return Err(unsafe_path()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            if files.is_empty() {
                continue;
            }
            let pdf = dir.join("source.pdf");
            let marker = dir.join(names[0]);
            if !files.contains(&pdf) || !files.contains(&marker) || marker.metadata()?.len() > 65536
            {
                return Err(mismatch());
            }
            let raw = fs::read(&marker)?;
            if kind == "validation" {
                let manifest: Value = serde_json::from_slice(&raw).map_err(|_| mismatch())?;
                let hex: String = source.iter().map(|v| format!("{v:02x}")).collect();
                if manifest["source_sha256"] != hex || manifest["config_sha256"] != config {
                    return Err(mismatch());
                }
            } else if raw != b"synthetic-only\n" {
                return Err(mismatch());
            }
            let mut hash = Sha256::new();
            let mut file = fs::File::open(&pdf)?.take(128 * 1024 * 1024 + 1);
            if std::io::copy(&mut file, &mut hash)? > 128 * 1024 * 1024
                || hash.finalize().as_slice() != source
            {
                return Err(mismatch());
            }
            inputs.push(ExecutionInputs { dir, files });
        }
    }
    Ok(inputs)
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
struct Cleanup {
    inputs: Vec<ExecutionInputs>,
    intent: String,
    folder: Option<std::path::PathBuf>,
    results: Vec<std::path::PathBuf>,
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn stage_delete(
    conn: &mut rusqlite::Connection,
    reader: &super::library::LibraryReader,
    id: PaperId,
) -> Result<Cleanup> {
    use std::fs;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_sql_error)?;
    let row = load_row(&tx, id)?;
    let owner = reader.db.owner_id()?;
    if !crate::storage::executions::revoke_for_delete(&tx, id, owner)? {
        ensure_mutable(&tx, owner, id)?;
    }
    let dir = reader.paper_dir(&row)?;
    let folder_name = row["folder_name"].as_str().unwrap_or("");
    let library = if reader.production {
        let mut matched = None;
        for candidate in &reader.assets.search_roots {
            if let Ok(meta) = fs::symlink_metadata(candidate)
                && !meta.file_type().is_symlink()
                && meta.is_dir()
                && let Ok(canon) = candidate.canonicalize()
                && canon == *candidate
                && dir.parent() == Some(canon.as_path())
            {
                matched = Some(canon);
                break;
            }
        }
        matched.ok_or_else(|| SasooError::Forbidden("Unsafe paper folder.".into()))?
    } else {
        let library = reader.root.join("library");
        if library.canonicalize()? != library || dir.parent() != Some(library.as_path()) {
            return Err(SasooError::Forbidden("Unsafe paper folder.".into()));
        }
        library
    };
    if folder_name.contains('/') || folder_name.contains('\\') {
        return Err(SasooError::Forbidden("Unsafe paper folder.".into()));
    }
    let intent = uuid::Uuid::new_v4().to_string();
    let folder = match fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() && !meta.is_symlink() => {
            let target = dir.canonicalize()?;
            let mut stmt = tx
                .prepare("SELECT folder_name FROM papers WHERE id<>?1")
                .map_err(db_sql_error)?;
            for name in stmt
                .query_map([id.0], |r| r.get::<_, String>(0))
                .map_err(db_sql_error)?
            {
                let other = library.join(name.map_err(db_sql_error)?);
                if other
                    .canonicalize()
                    .is_ok_and(|path| path.starts_with(&target))
                {
                    return Err(SasooError::Conflict("Paper folder is shared.".into()));
                }
            }
            Some(library.join(format!(".sasoo-delete-{intent}")))
        }
        Ok(_) => return Err(SasooError::Forbidden("Unsafe paper folder.".into())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let mut results = Vec::new();
    // Derive the filename from the immutable version ID. Never unlink a stored arbitrary path.
    {
        let base = reader.root.join("analysis-artifacts/results");
        let mut stmt = tx.prepare("SELECT version_id,relative_path FROM runtime_artifact_versions WHERE paper_id=?1 AND execution_id IS NOT NULL").map_err(db_sql_error)?;
        let versions = stmt
            .query_map([id.0], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_sql_error)?;
        for version in versions {
            let (version, relative) = version.map_err(db_sql_error)?;
            if uuid::Uuid::parse_str(&version).is_err()
                || relative != format!("results/{version}.json")
                || base.canonicalize()? != base
            {
                return Err(SasooError::Forbidden(
                    "Unsafe analysis artifact path.".into(),
                ));
            }
            let path = base.join(format!("{version}.json"));
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => results.push(path),
                Ok(_) => return Err(SasooError::Forbidden("Unsafe analysis result.".into())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    let inputs = execution_inputs(&tx, &reader.root, id)?;
    delete_rows(&tx, id)?;
    let paths: Vec<_> = folder
        .iter()
        .chain(&results)
        .chain(inputs.iter().flat_map(|entry| &entry.files))
        .collect();
    tx.execute(
        "INSERT INTO runtime_delete_intents(intent_id,paper_id,paths_json,state,created_at_ms)
       VALUES(?1,?2,?3,'pending',unixepoch('subsec')*1000)",
        rusqlite::params![intent, id.0, serde_json::json!(paths).to_string()],
    )
    .map_err(db_sql_error)?;
    // Reserve the old directory under a private name before allowing another upload.
    if let Some(trash) = &folder {
        fs::rename(&dir, trash)?;
    }
    if let Err(e) = tx.commit() {
        if let Some(trash) = &folder {
            fs::rename(trash, &dir)?;
        }
        return Err(db_sql_error(e));
    }
    Ok(Cleanup {
        inputs,
        intent,
        folder,
        results,
    })
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn remove_paper(reader: &super::library::LibraryReader, id: PaperId) -> Result<()> {
    let library_reader = reader.clone();
    let cleanup = reader
        .db
        .blocking_call(move |conn| stage_delete(conn, &library_reader, id))?;
    finish_delete(&reader.db, cleanup)
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn finish_delete(db: &crate::storage::db::Db, cleanup: Cleanup) -> Result<()> {
    let intent = cleanup.intent.clone();
    let result = drain_delete(cleanup);
    // The paper is already gone. Preserve the pending intent without exposing local paths.
    let (state, error) = match result {
        Ok(()) => ("completed", None),
        Err(SasooError::Io(e)) => ("pending", Some(format!("{:?}", e.kind()))),
        Err(_) => ("pending", Some("Cleanup verification failed".to_owned())),
    };
    db.blocking_call(move |conn| {
        conn.execute(
            "UPDATE runtime_delete_intents SET state=?1,error=?2 WHERE intent_id=?3",
            rusqlite::params![state, error, intent],
        )
        .map_err(db_sql_error)?;
        Ok(())
    })
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn drain_delete(cleanup: Cleanup) -> Result<()> {
    if let Some(folder) = cleanup.folder {
        std::fs::remove_dir_all(folder)?;
    }
    for input in cleanup.inputs {
        if input.dir.canonicalize()? != input.dir {
            return Err(SasooError::Forbidden(
                "Execution directory changed during deletion.".into(),
            ));
        }
        for file in input.files {
            std::fs::remove_file(file)?;
        }
        if std::fs::read_dir(&input.dir)?.next().is_none() {
            std::fs::remove_dir(input.dir)?;
        }
    }
    for result in cleanup.results {
        std::fs::remove_file(result)?;
    }
    Ok(())
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
fn patch_metadata(
    reader: &super::library::LibraryReader,
    id: PaperId,
    patch: PaperPatch,
) -> Result<Value> {
    let agents = BTreeMap::from([
        ("optics".into(), "photon".into()),
        ("bio".into(), "cell".into()),
        ("ai_ml".into(), "neural".into()),
        ("ee".into(), "circuit".into()),
        ("general".into(), "general".into()),
    ]);
    let owner = reader.db.owner_id()?.to_owned();
    reader.paper(id)?;
    reader.db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let row = load_row(&tx, id)?;
        ensure_mutable(&tx, &owner, id)?;
        if patch
            .status
            .as_ref()
            .is_some_and(|status| row["status"] != *status)
        {
            return Err(SasooError::Conflict(
                "Analysis status is managed by the runtime.".into(),
            ));
        }
        let fields = patch_fields(patch, &agents)?;
        write_patch(&tx, id, fields)?;
        tx.commit().map_err(db_sql_error)
    })?;
    reader.paper(id)
}

#[cfg(any(test, feature = "pdf-xberg-native"))]
pub(crate) async fn mutate_http(
    reader: std::sync::Arc<super::library::LibraryReader>,
    path: &str,
    req: &mut axum::extract::Request,
) -> Option<axum::response::Response> {
    use axum::{
        Json,
        body::{Body, to_bytes},
        http::{Method, StatusCode},
        response::IntoResponse,
    };
    let raw = path.strip_prefix("/api/papers/")?;
    if raw.contains('/')
        || !matches!(*req.method(), Method::PATCH | Method::DELETE)
        || !reader.supports_mutation()
    {
        return None;
    }
    let invalid = || {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"detail":"Invalid paper ID or metadata."})),
        )
            .into_response()
    };
    let Ok(id) = raw.parse::<i64>().map(PaperId) else {
        return Some(invalid());
    };
    let patch = if req.method() == Method::PATCH {
        let body = std::mem::replace(req.body_mut(), Body::empty());
        let Ok(bytes) = to_bytes(body, 1024 * 1024).await else {
            return Some(StatusCode::PAYLOAD_TOO_LARGE.into_response());
        };
        let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(&bytes) else {
            return Some(invalid());
        };
        let Ok(patch) = serde_json::from_value::<PaperPatch>(Value::Object(fields)) else {
            return Some(invalid());
        };
        if validate_patch(&patch).is_err() {
            return Some(invalid());
        }
        Some(patch)
    } else {
        None
    };
    let result = tokio::task::spawn_blocking(move || match patch {
        Some(patch) => patch_metadata(&reader, id, patch).map(|v| Json(v).into_response()),
        None => remove_paper(&reader, id).map(|_| super::empty_json_response()),
    })
    .await;
    Some(match result {
        Ok(Ok(response)) => response,
        Ok(Err(err)) => super::analysis::error_response(err),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    })
}

#[cfg(test)]
#[path = "../../tests/support/paper_mutations.rs"]
mod mutation_tests;
