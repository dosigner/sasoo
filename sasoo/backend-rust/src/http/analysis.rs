//! Explicitly injected analysis API for an isolated runtime.
use std::{collections::BTreeMap, sync::Arc};

use crate::{
    error::{Result, SasooError},
    runtime::{
        accept::{AcceptInput, AcceptedRun, accept_run},
        publish::AnalysisReader,
    },
    storage::db::{Db, DbAccess, db_sql_error},
    types::{PaperId, VersionId},
};
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use tokio::sync::watch;

const PHASES: [&str; 5] = ["screening", "citation", "visual", "recipe", "deep_dive"];
const RESULT_PHASES: [&str; 6] = [
    "screening",
    "citation",
    "visual",
    "recipe",
    "deep_dive",
    "review_map",
];
const CHECK_PHASES: [&str; 8] = [
    "screening",
    "citation",
    "visual",
    "recipe",
    "deep_dive",
    "synthesis",
    "visualization",
    "review_map",
];

pub struct AnalysisService {
    db: Db,
    reader: AnalysisReader,
    prepare: Arc<dyn Fn(PaperId) -> Result<AcceptInput> + Send + Sync>,
    synthetic_accept: bool,
    shutdown_done: Option<watch::Receiver<bool>>,
    supervisor: Option<
        Arc<
            dyn Fn(AcceptedRun) -> crate::providers::transport::BoxFuture<'static, ()>
                + Send
                + Sync,
        >,
    >,
}

impl AnalysisService {
    pub(super) fn read_saved(db: Db, artifacts: std::path::PathBuf) -> Result<Self> {
        let reader = AnalysisReader::open(db.clone(), artifacts)?;
        Ok(Self {
            db,
            reader,
            prepare: Arc::new(|_| Err(SasooError::Forbidden("Saved analysis is read only".into()))),
            synthetic_accept: false,
            shutdown_done: None,
            supervisor: None,
        })
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub fn status(&self, paper: PaperId) -> Result<Value> {
        self.snapshot(paper).map(|(status, _)| status)
    }

    pub async fn wait_shutdown(&self) -> Result<()> {
        if let Some(mut done) = self.shutdown_done.clone() {
            while !*done.borrow() {
                done.changed().await.map_err(|_| {
                    SasooError::Incomplete("Runtime supervisor stopped before cleanup".into())
                })?;
            }
        }
        Ok(())
    }

    pub(crate) fn with_shutdown_done(mut self, done: watch::Receiver<bool>) -> Self {
        self.shutdown_done = Some(done);
        self
    }

    /// The caller must provide prepared inputs and run a supervisor for the queue.
    pub fn new(
        db: Db,
        reader: AnalysisReader,
        prepare: Arc<dyn Fn(PaperId) -> Result<AcceptInput> + Send + Sync>,
    ) -> Result<Self> {
        if db.access() != DbAccess::ServerOwner {
            return Err(SasooError::Forbidden(
                "Analysis API requires the queue owner".into(),
            ));
        }
        let root = db
            .path()
            .parent()
            .ok_or_else(|| SasooError::InvalidInput("Database root is missing".into()))?;
        super::papers::validate_isolated_root(root)?;
        Ok(Self {
            db,
            reader,
            prepare,
            synthetic_accept: false,
            shutdown_done: None,
            supervisor: None,
        })
    }

    pub(crate) fn with_synthetic_accept(mut self) -> Self {
        self.synthetic_accept = true;
        self
    }

    pub fn with_supervisor(
        mut self,
        supervisor: Arc<
            dyn Fn(AcceptedRun) -> crate::providers::transport::BoxFuture<'static, ()>
                + Send
                + Sync,
        >,
    ) -> Self {
        self.supervisor = Some(supervisor);
        self
    }

    async fn run(&self, paper: PaperId) -> Result<Value> {
        let input = (self.prepare)(paper)?;
        if input.paper_id != paper {
            return Err(SasooError::InvalidInput(
                "Prepared input does not match requested paper".into(),
            ));
        }
        let accepted = if self.synthetic_accept {
            crate::runtime::accept::accept_synthetic_run(&self.db, input).await?
        } else {
            accept_run(&self.db, input).await?
        };
        if let Some(supervisor) = &self.supervisor {
            tokio::spawn(supervisor(accepted.clone()));
        }
        Ok(
            json!({"paper_id":paper.0, "status":"started", "message":"Analysis pipeline queued. Poll /status for progress.", "execution_id":accepted.execution_id.0}),
        )
    }

    fn snapshot(&self, paper: PaperId) -> Result<(Value, BTreeMap<String, Value>)> {
        let (state, execution, attempt, generation, versions, manifest, ledger_has_requests) = self.db.blocking_call(move |conn| {
            let tx = conn.transaction().map_err(db_sql_error)?;
            let paper_state: String = tx.query_row("SELECT status FROM papers WHERE id=?1", [paper.0], |r| r.get(0))
                .optional().map_err(db_sql_error)?
                .ok_or_else(|| SasooError::NotFound(format!("Paper {} not found.", paper.0)))?;
            let current: Option<(String, String, Option<String>, i64)> = tx.query_row(
                "SELECT e.state,e.execution_id,e.current_attempt_id,e.generation FROM runtime_paper_epochs p JOIN runtime_executions e ON e.execution_id=p.current_execution_id AND e.paper_id=p.paper_id WHERE p.paper_id=?1", [paper.0], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
            ).optional().map_err(db_sql_error)?;
            if current.as_ref().is_some_and(|(state, _, attempt, _)| state == "completed" && attempt.is_none()) {
                return Err(SasooError::Incomplete("Completed execution has no current attempt".into()));
            }
            let mut versions = Vec::new();
            {
                let mut stmt = tx.prepare("SELECT l.resource_key,v.version_id,v.metadata_json,v.execution_id FROM runtime_latest l JOIN runtime_artifact_versions v ON v.version_id=l.version_id AND v.paper_id=l.paper_id AND v.resource_key=l.resource_key WHERE l.paper_id=?1 AND v.state='ready'").map_err(db_sql_error)?;
                let rows = stmt.query_map([paper.0], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?, r.get::<_,Option<String>>(3)?))).map_err(db_sql_error)?;
                for row in rows { versions.push(row.map_err(db_sql_error)?); }
            }
            if let Some((_, execution_id, Some(attempt_id), generation)) = &current {
                let mut stmt = tx.prepare("SELECT resource_key,version_id,metadata_json FROM runtime_artifact_versions WHERE paper_id=?1 AND execution_id=?2 AND attempt_id=?3 AND state='ready' AND json_valid(metadata_json) AND json_extract(metadata_json,'$.generation')=?4 AND json_extract(metadata_json,'$.publication') IN ('checkpoint','transport_error') ORDER BY created_at_ms,rowid").map_err(db_sql_error)?;
                let found = stmt.query_map(rusqlite::params![paper.0,execution_id,attempt_id,generation], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).map_err(db_sql_error)?;
                for row in found {
                    let (key,id,metadata) = row.map_err(db_sql_error)?;
                    versions.push((format!("current/{key}"),id,metadata,Some(execution_id.clone())));
                }
            }
            let ledger_has_requests: bool = if let Some((_, execution_id, _, _)) = &current {
                tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE paper_id=?1 AND execution_id=?2)", rusqlite::params![paper.0,execution_id], |r| r.get(0)).map_err(db_sql_error)?
            } else { false };
            let manifest = if let Some((state, execution_id, Some(attempt_id), generation)) = &current {
                if state == "completed" {
                    let mut stmt = tx.prepare("SELECT version_id,metadata_json FROM runtime_artifact_versions WHERE paper_id=?1 AND execution_id=?2 AND attempt_id=?3 AND resource_key='analysis/core_completion' AND state='ready' AND json_valid(metadata_json) AND json_extract(metadata_json,'$.generation')=?4 AND json_extract(metadata_json,'$.publication')='completion_manifest'").map_err(db_sql_error)?;
                    let found = stmt.query_map(rusqlite::params![paper.0,execution_id,attempt_id,generation], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(db_sql_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_sql_error)?;
                    if found.len() != 1 { return Err(SasooError::Incomplete("Completed execution has no unique completion manifest".into())); }
                    found.into_iter().next()
                } else { None }
            } else { None };
            tx.commit().map_err(db_sql_error)?;
            let (state, execution, attempt, generation) = current.map(|(state, id, attempt, generation)| (state, Some(id), attempt, Some(generation))).unwrap_or((paper_state, None, None, None));
            Ok((state, execution, attempt, generation, versions, manifest, ledger_has_requests))
        })?;
        let mut rows = BTreeMap::new();
        let mut verdicts = BTreeMap::new();
        let mut current_versions = BTreeMap::new();
        let mut published_versions = BTreeMap::new();
        for (key, version, metadata, row_execution) in versions {
            let is_current = key.starts_with("current/");
            let key = key.strip_prefix("current/").unwrap_or(&key);
            let Some(phase) = key.strip_prefix("analysis/") else {
                continue;
            };
            if !CHECK_PHASES.contains(&phase) && phase != "synthesis_error" {
                continue;
            }
            let version = uuid::Uuid::parse_str(&version)
                .map_err(|_| SasooError::Incomplete("Invalid result version".into()))?;
            let bytes = self.reader.read_version(VersionId(version))?;
            let row: Value = serde_json::from_slice(&bytes)
                .map_err(|_| SasooError::Incomplete("Invalid result row".into()))?;
            let metadata: Value = serde_json::from_str(&metadata)
                .map_err(|_| SasooError::Incomplete("Invalid result metadata".into()))?;
            let verdict = metadata
                .get("verdict")
                .ok_or_else(|| SasooError::Incomplete("Missing result verdict".into()))?;
            let status = if phase == "synthesis"
                && metadata.get("publication").and_then(Value::as_str) == Some("transport_error")
            {
                "error"
            } else if verdict == "Valid" {
                "completed"
            } else if verdict.get("SkippedWithReason").is_some() {
                "skipped"
            } else if verdict.get("Partial").is_some() {
                "partial"
            } else {
                return Err(SasooError::Incomplete(
                    "Unpublishable result verdict".into(),
                ));
            };
            let result = row
                .get("result")
                .and_then(Value::as_str)
                .ok_or_else(|| SasooError::Incomplete("Missing result content".into()))?;
            let parsed = crate::analysis::stage::parse_summary_json(result)
                .map_err(|_| SasooError::Incomplete("Invalid result content".into()))?;
            if !parsed.is_object() {
                return Err(SasooError::Incomplete(
                    "Result content is not an object".into(),
                ));
            }
            if is_current && execution.is_some() && row_execution == execution {
                verdicts.insert(phase.to_owned(), status);
                current_versions.insert(phase.to_owned(), version.to_string());
                rows.insert(format!("current/{phase}"), row);
            } else if !is_current {
                if execution.is_none() || row_execution != execution {
                    rows.insert(format!("previous/{phase}"), row.clone());
                }
                if state == "completed" && execution.is_some() && row_execution != execution {
                    rows.insert(format!("previous/{phase}"), row);
                } else {
                    if state == "completed" && row_execution == execution {
                        published_versions.insert(phase.to_owned(), version.to_string());
                    }
                    rows.insert(phase.to_owned(), row);
                }
            }
        }
        let core_completed = if let Some((manifest_id, metadata)) = manifest {
            let id = uuid::Uuid::parse_str(&manifest_id)
                .map_err(|_| SasooError::Incomplete("Invalid completion manifest ID".into()))?;
            let value: Value = serde_json::from_slice(&self.reader.read_version(VersionId(id))?)
                .map_err(|_| SasooError::Incomplete("Invalid completion manifest".into()))?;
            let meta: Value = serde_json::from_str(&metadata).map_err(|_| {
                SasooError::Incomplete("Invalid completion manifest metadata".into())
            })?;
            let version_list =
                value
                    .get("versions")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        SasooError::Incomplete("Completion manifest versions are missing".into())
                    })?;
            let mut manifest_versions = std::collections::BTreeSet::new();
            for version in version_list {
                let version = version.as_str().ok_or_else(|| {
                    SasooError::Incomplete("Invalid completion manifest version".into())
                })?;
                if !manifest_versions.insert(version.to_owned()) {
                    return Err(SasooError::Incomplete(
                        "Duplicate completion manifest version".into(),
                    ));
                }
            }
            let actual_versions: std::collections::BTreeSet<_> =
                current_versions.values().cloned().collect();
            if meta["completion_scope"] != "analysis_core"
                || value["completion_scope"] != "analysis_core"
                || value["scope"]["paper_id"] != paper.0
                || value["scope"]["execution_id"].as_str() != execution.as_deref()
                || value["scope"]["attempt_id"].as_str() != attempt.as_deref()
                || value["scope"]["generation"].as_i64() != generation
                || actual_versions != manifest_versions
                || current_versions != published_versions
            {
                return Err(SasooError::Incomplete(
                    "Completion manifest does not match current results".into(),
                ));
            }
            true
        } else {
            false
        };
        let deep_reason = rows
            .get("current/deep_dive")
            .filter(|_| verdicts.get("deep_dive") == Some(&"skipped"))
            .and_then(|r| r.get("result"))
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .filter(|v| v.get("skipped").and_then(Value::as_bool) == Some(true))
            .and_then(|v| v.get("reason").and_then(Value::as_str).map(str::to_owned));
        let review = deep_reason.as_deref() == Some("review_paper");
        if review
            || (verdicts.get("recipe") == Some(&"skipped")
                && verdicts.get("deep_dive") == Some(&"skipped"))
        {
            verdicts.insert("synthesis".into(), "skipped");
            verdicts.insert("visualization".into(), "skipped");
        }
        if !review
            && !verdicts.contains_key("review_map")
            && matches!(verdicts.get("deep_dive"), Some(&"completed" | &"skipped"))
        {
            verdicts.insert("review_map".into(), "skipped");
        }
        if core_completed && verdicts.get("visualization") != Some(&"completed") {
            verdicts.insert("visualization".into(), "unsupported");
        }
        let definitions: [(&str, &[&str]); 8] = [
            ("스크리닝", &["domain", "summary", "key_topics"]),
            (
                "인용 분석",
                &["total_references", "top_cited", "citation_distribution"],
            ),
            (
                "시각 자료",
                &["quality_summary", "key_findings_from_visuals"],
            ),
            ("레시피", &["title", "objective", "parameters", "steps"]),
            (
                "심층 분석",
                &[
                    "problem_definition",
                    "method_summary",
                    "key_results",
                    "section_answers",
                    "transfer_checks",
                ],
            ),
            (
                "종합",
                &[
                    "problem_sentence",
                    "method_sentence",
                    "key_metrics",
                    "equations",
                    "result_figures",
                    "key_parameters",
                ],
            ),
            ("시각화", &["items"]),
            (
                "리뷰 지도",
                &[
                    "field_overview",
                    "parts",
                    "future_directions",
                    "reading_paths",
                ],
            ),
        ];
        let checks: Vec<Value> = CHECK_PHASES.iter().zip(definitions).map(|(phase, (label, required))| {
            let status = verdicts.get(*phase).copied().unwrap_or("missing");
            let reason = match status {
                "completed" => "필수 산출물과 저장 형식을 확인했습니다.",
                "skipped" => "이번 실행 대상이 아닙니다.",
                "partial" => "산출물이 일부만 준비됐습니다.",
                "error" => "산출물 생성에 실패했습니다.",
                "unsupported" => "이 실행 범위에서는 시각화 생성을 지원하지 않습니다.",
                _ => "저장된 산출물이 없습니다.",
            };
            json!({"stage":phase,"label":label,"status":status,"reason":reason,"required":required,"result_id":null})
        }).collect();
        let settled = checks
            .iter()
            .filter(|c| matches!(c["status"].as_str(), Some("completed" | "skipped")))
            .count();
        let mut phases = Vec::new();
        let (mut tin, mut tout, mut cost) = (0i64, 0i64, 0f64);
        // shortcut: request costs cannot be matched to stage rows yet; add request-level reconciliation.
        let mut usage_unknown = ledger_has_requests;
        for phase in CHECK_PHASES {
            if let Some(r) = rows.get(&format!("current/{phase}")) {
                if r.get("usage_complete").and_then(Value::as_bool) == Some(false) {
                    usage_unknown = true;
                }
                match r.get("tokens_in").and_then(Value::as_i64) {
                    Some(value) => tin += value,
                    None => usage_unknown = true,
                }
                match r.get("tokens_out").and_then(Value::as_i64) {
                    Some(value) => tout += value,
                    None => usage_unknown = true,
                }
                match r.get("cost_usd").and_then(Value::as_f64) {
                    Some(value) => cost += value,
                    None => usage_unknown = true,
                }
            }
        }
        for phase in PHASES {
            let row = rows.get(&format!("current/{phase}"));
            let status = verdicts.get(phase).copied().unwrap_or("pending");
            phases.push(json!({"phase":phase,"status":status,"started_at":null,"completed_at":row.and_then(|r|r.get("created_at")),"model_used":row.and_then(|r|r.get("model_used")),"tokens_in":row.and_then(|r|r.get("tokens_in")),"tokens_out":row.and_then(|r|r.get("tokens_out")),"cost_usd":row.and_then(|r|r.get("cost_usd")),"error_message":null,"stale_model":null}));
        }
        let overall = match state.as_str() {
            "claimed" | "running" | "cancelling" => "running",
            "queued" => "running",
            "completed" if settled == CHECK_PHASES.len() => "completed",
            "completed" => "partial",
            "failed" | "error" => "error",
            "cancelled" => "cancelled",
            "partial" => "partial",
            "pending" => "pending",
            _ => "unknown",
        };
        let progress = (settled as f64 * 100.0 / CHECK_PHASES.len() as f64)
            .min(if overall == "completed" { 100.0 } else { 99.0 });
        Ok((
            json!({"paper_id":paper.0,"execution_id":execution,"overall_status":overall,"runtime_state":state,"saved_visuals_supported":self.synthetic_accept,"analysis_core_status":if core_completed { "completed" } else { "incomplete" },"completion_scope":if core_completed { Some("analysis_core") } else { None },"phases":phases,"completion_checks":checks,"progress_pct":progress,"current_phase":null,"total_cost_usd":if usage_unknown { None } else { Some(cost) },"total_tokens_in":if usage_unknown { None } else { Some(tin) },"total_tokens_out":if usage_unknown { None } else { Some(tout) },"usage_unknown":usage_unknown}),
            rows,
        ))
    }

    pub fn results(&self, paper: PaperId) -> Result<Value> {
        let (status, rows) = self.snapshot(paper)?;
        let mut result = serde_json::Map::new();
        result.insert("paper_id".into(), paper.0.into());
        result.insert("status".into(), status);
        for phase in RESULT_PHASES
            .into_iter()
            .chain(["synthesis", "visualization"])
        {
            let value = rows
                .get(phase)
                .and_then(|row| row.get("result"))
                .and_then(Value::as_str)
                .map(crate::analysis::stage::parse_summary_json)
                .transpose()
                .map_err(|_| SasooError::Incomplete("Invalid result content".into()))?
                .unwrap_or(Value::Null);
            result.insert(phase.into(), value);
        }
        let mut current = serde_json::Map::new();
        for phase in CHECK_PHASES {
            let value = rows
                .get(&format!("current/{phase}"))
                .and_then(|row| row.get("result"))
                .and_then(Value::as_str)
                .map(crate::analysis::stage::parse_summary_json)
                .transpose()
                .map_err(|_| SasooError::Incomplete("Invalid current result".into()))?
                .unwrap_or(Value::Null);
            current.insert(phase.into(), value);
        }
        result.insert("current_results".into(), Value::Object(current));
        let mut previous = serde_json::Map::new();
        for phase in CHECK_PHASES {
            let value = rows
                .get(&format!("previous/{phase}"))
                .and_then(|row| row.get("result"))
                .and_then(Value::as_str)
                .map(crate::analysis::stage::parse_summary_json)
                .transpose()
                .map_err(|_| SasooError::Incomplete("Invalid previous result".into()))?
                .unwrap_or(Value::Null);
            previous.insert(phase.into(), value);
        }
        result.insert("previous_results".into(), Value::Object(previous));
        Ok(Value::Object(result))
    }
}

pub(super) fn error_response(error: SasooError) -> Response {
    let (status, message) = match error {
        SasooError::NotFound(m) => (StatusCode::NOT_FOUND, m),
        SasooError::Conflict(m) => (StatusCode::CONFLICT, m),
        SasooError::InvalidInput(m) => (StatusCode::BAD_REQUEST, m),
        SasooError::Forbidden(m) => (StatusCode::FORBIDDEN, m),
        SasooError::BudgetBlocked(m) => (StatusCode::PAYMENT_REQUIRED, m),
        SasooError::CredentialUnavailable(m) => (StatusCode::BAD_REQUEST, m),
        SasooError::StorageBusy(m) | SasooError::Incomplete(m) | SasooError::Unsupported(m) => {
            (StatusCode::SERVICE_UNAVAILABLE, m)
        }
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Analysis request failed".into(),
        ),
    };
    (status, Json(json!({"detail":message}))).into_response()
}

pub(crate) async fn dispatch(
    service: Arc<AnalysisService>,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    let rest = path.strip_prefix("/api/analysis/")?;
    let (id, action) = rest.split_once('/')?;
    if !matches!(action, "run" | "status" | "results" | "cancel") {
        return None;
    }
    let id = match id.parse::<i64>() {
        Ok(id) if id > 0 => PaperId(id),
        _ => {
            return Some(error_response(SasooError::InvalidInput(
                "Invalid paper ID".into(),
            )));
        }
    };
    let result = match (req.method(), action) {
        (&Method::POST, "run") => service
            .run(id)
            .await
            .map(|v| (StatusCode::ACCEPTED, Json(v)).into_response()),
        (&Method::GET, "status") => service.status(id).map(|v| Json(v).into_response()),
        (&Method::GET, "results") => service.results(id).map(|v| Json(v).into_response()),
        (&Method::POST, "cancel") => {
            let body = std::mem::replace(req.body_mut(), Body::empty());
            let bytes = match to_bytes(body, 1024).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Some(error_response(SasooError::InvalidInput(
                        "Invalid cancel request size".into(),
                    )));
                }
            };
            let execution: Option<String> =
                serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("execution_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    });
            let Some(execution) = execution else {
                return Some(error_response(SasooError::InvalidInput(
                    "Cancel requires execution_id".into(),
                )));
            };
            crate::storage::executions::cancel_execution(&service.db, id, &execution)
                .await
                .map(|v| Json(v).into_response())
        }
        _ => return None,
    };
    Some(result.unwrap_or_else(error_response))
}
