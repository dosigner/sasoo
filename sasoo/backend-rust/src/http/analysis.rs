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
    core_prepare: Option<Arc<dyn Fn(PaperId) -> Result<AcceptInput> + Send + Sync>>,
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
            core_prepare: None,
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
        Self::new_with_mode(db, reader, prepare, false)
    }

    pub(crate) fn new_with_mode(
        db: Db,
        reader: AnalysisReader,
        prepare: Arc<dyn Fn(PaperId) -> Result<AcceptInput> + Send + Sync>,
        production: bool,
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
        if production {
            crate::runtime::validation_input::validate_production_root(root)?;
        } else {
            super::papers::validate_isolated_root(root)?;
        }
        Ok(Self {
            db,
            reader,
            prepare,
            core_prepare: None,
            synthetic_accept: false,
            shutdown_done: None,
            supervisor: None,
        })
    }

    /// Prepared input with no reader profile, used only by reading-session Core runs.
    pub fn with_core_prepare(
        mut self,
        prepare: Arc<dyn Fn(PaperId) -> Result<AcceptInput> + Send + Sync>,
    ) -> Self {
        self.core_prepare = Some(prepare);
        self
    }

    pub(crate) async fn run_core(&self, paper: PaperId) -> Result<String> {
        let prepare = self.core_prepare.as_ref().ok_or_else(|| {
            SasooError::Unsupported("Reading-session analysis is not available here".into())
        })?;
        let value = self.start(paper, prepare(paper)?, None).await?;
        Ok(value["execution_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned())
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

    async fn run(
        &self,
        paper: PaperId,
        rerun: Option<crate::runtime::rerun::Request>,
    ) -> Result<Value> {
        self.start(paper, (self.prepare)(paper)?, rerun).await
    }

    async fn start(
        &self,
        paper: PaperId,
        input: AcceptInput,
        rerun: Option<crate::runtime::rerun::Request>,
    ) -> Result<Value> {
        if input.paper_id != paper {
            return Err(SasooError::InvalidInput(
                "Prepared input does not match requested paper".into(),
            ));
        }
        let accepted = if rerun.is_some() {
            crate::runtime::accept::accept(&self.db, input, self.synthetic_accept, rerun).await?
        } else if self.synthetic_accept {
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

    async fn synthesis(&self, paper: PaperId, regenerate: bool) -> Result<Value> {
        let requested = if regenerate {
            if self.supervisor.is_none() {
                return Err(SasooError::Unsupported(
                    "No analysis worker is available".into(),
                ));
            }
            Some(
                self.run(
                    paper,
                    Some(crate::runtime::rerun::Request {
                        stage: "synthesis".into(),
                        execution_id: None,
                    }),
                )
                .await?["execution_id"]
                    .clone(),
            )
        } else {
            None
        };
        if let Some(id) = requested.as_ref() {
            let execution = id.as_str().unwrap_or_default().to_owned();
            loop {
                let key = execution.clone();
                let state: String = self
                    .db
                    .call(move |conn| {
                        conn.query_row(
                            "SELECT state FROM runtime_executions WHERE execution_id=?1",
                            [key],
                            |r| r.get(0),
                        )
                        .map_err(db_sql_error)
                    })
                    .await?;
                match state.as_str() {
                    "partial" => break,
                    "queued" | "claimed" | "running" | "cancelling" => {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await
                    }
                    _ => {
                        return Err(SasooError::Incomplete(
                            "Synthesis regeneration failed".into(),
                        ));
                    }
                }
            }
        }
        let (status, rows) = self.snapshot(paper)?;
        if requested.is_some_and(|id| id != status["execution_id"]) {
            return Err(SasooError::Conflict("Synthesis was superseded".into()));
        }
        let row = rows
            .get("synthesis")
            .ok_or_else(|| SasooError::NotFound("No saved synthesis found".into()))?;
        let mut value =
            crate::analysis::stage::parse_summary_json(row["result"].as_str().unwrap_or_default())
                .map_err(|_| SasooError::Incomplete("Invalid synthesis".into()))?;
        value["paper_id"] = json!(paper.0);
        for key in ["model_used", "cost_usd", "created_at"] {
            value[key] = row[key].clone();
        }
        Ok(value)
    }

    fn snapshot(&self, paper: PaperId) -> Result<(Value, BTreeMap<String, Value>)> {
        let (state, execution, attempt, generation, versions, manifest, ledger_usage, rerun, imported) = self.db.blocking_call(move |conn| {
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
                let mut stmt = tx.prepare("SELECT l.resource_key,v.version_id,v.metadata_json,v.execution_id,datetime(v.created_at_ms/1000,'unixepoch') FROM runtime_latest l JOIN runtime_artifact_versions v ON v.version_id=l.version_id AND v.paper_id=l.paper_id AND v.resource_key=l.resource_key WHERE l.paper_id=?1 AND v.state='ready'").map_err(db_sql_error)?;
                let rows = stmt.query_map([paper.0], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?, r.get::<_,Option<String>>(3)?, r.get::<_,Option<String>>(4)?))).map_err(db_sql_error)?;
                for row in rows { versions.push(row.map_err(db_sql_error)?); }
            }
            let rerun=if let Some((_,id,_,_))=&current{
                crate::runtime::rerun::Plan::read(&tx,id)?
            }else{None};
            if let Some(plan)=&rerun{
                for (stage,version) in &plan.versions{
                    if stage==&plan.stage && current.as_ref().is_some_and(|(state,_,_,_)|state=="partial"){continue}
                    let key=format!("analysis/{stage}");
                    let (meta,created):(String,Option<String>)=tx.query_row("SELECT metadata_json,datetime(created_at_ms/1000,'unixepoch') FROM runtime_artifact_versions WHERE paper_id=?1 AND resource_key=?2 AND version_id=?3 AND state='ready'", rusqlite::params![paper.0,key,version.0.to_string()], |r|Ok((r.get(0)?,r.get(1)?))).map_err(db_sql_error)?;
                    versions.push((format!("inherited/{key}"),version.0.to_string(),meta,None,created));
                }
            }
            if let Some((_, execution_id, Some(attempt_id), generation)) = &current {
                let mut stmt = tx.prepare("SELECT resource_key,version_id,metadata_json,datetime(created_at_ms/1000,'unixepoch') FROM runtime_artifact_versions WHERE paper_id=?1 AND execution_id=?2 AND attempt_id=?3 AND state='ready' AND json_valid(metadata_json) AND json_extract(metadata_json,'$.generation')=?4 AND json_extract(metadata_json,'$.publication') IN ('checkpoint','transport_error') ORDER BY created_at_ms,rowid").map_err(db_sql_error)?;
                let found = stmt.query_map(rusqlite::params![paper.0,execution_id,attempt_id,generation], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?))).map_err(db_sql_error)?;
                for row in found {
                    let (key,id,metadata,created) = row.map_err(db_sql_error)?;
                    versions.push((format!("current/{key}"),id,metadata,Some(execution_id.clone()),created));
                }
            }
            let ledger_usage = match &current {
                Some((_, id, _, _)) => super::execution_usage::read(&tx, paper, id)?,
                None => super::execution_usage::Usage::Stages,
            };
            let manifest = if let Some((state, execution_id, Some(attempt_id), generation)) = &current {
                if state == "completed" {
                    let mut stmt = tx.prepare("SELECT version_id,metadata_json FROM runtime_artifact_versions WHERE paper_id=?1 AND execution_id=?2 AND attempt_id=?3 AND resource_key='analysis/core_completion' AND state='ready' AND json_valid(metadata_json) AND json_extract(metadata_json,'$.generation')=?4 AND json_extract(metadata_json,'$.publication')='completion_manifest'").map_err(db_sql_error)?;
                    let found = stmt.query_map(rusqlite::params![paper.0,execution_id,attempt_id,generation], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(db_sql_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_sql_error)?;
                    if found.len() != 1 { return Err(SasooError::Incomplete("Completed execution has no unique completion manifest".into())); }
                    found.into_iter().next()
                } else { None }
            } else { None };
            // Read prior Python results only before the first Rust execution.
            let mut imported = BTreeMap::new();
            if current.is_none() && versions.is_empty() {
                let mut stmt = tx.prepare(
                    "SELECT phase,result,model_used,tokens_in,tokens_out,cost_usd,created_at
                     FROM analysis_results WHERE paper_id=?1 ORDER BY created_at DESC,id DESC"
                ).map_err(db_sql_error)?;
                let mut saved = stmt.query([paper.0]).map_err(db_sql_error)?;
                while let Some(row) = saved.next().map_err(db_sql_error)? {
                    let phase: String = row.get(0).map_err(db_sql_error)?;
                    if !CHECK_PHASES.contains(&phase.as_str()) || imported.contains_key(&phase) {
                        continue;
                    }
                    let fields = crate::storage::legacy::row_json(row).map_err(db_sql_error)?;
                    if fields["result"].as_str().and_then(|text| serde_json::from_str::<Value>(text).ok()).is_some_and(|data| data.is_object()) {
                        imported.insert(phase, Value::Object(fields));
                    }
                }
            }
            tx.commit().map_err(db_sql_error)?;
            let (state, execution, attempt, generation) = current.map(|(state, id, attempt, generation)| (state, Some(id), attempt, Some(generation))).unwrap_or((paper_state, None, None, None));
            Ok((state, execution, attempt, generation, versions, manifest, ledger_usage, rerun, imported))
        })?;
        let mut rows = BTreeMap::new();
        let mut verdicts = BTreeMap::new();
        let legacy = !imported.is_empty();
        for (phase, row) in imported {
            verdicts.insert(phase.clone(), "partial");
            rows.insert(format!("current/{phase}"), row.clone());
            rows.insert(phase, row);
        }
        let mut current_versions = BTreeMap::new();
        let mut published_versions = BTreeMap::new();
        let mut visualization_execution_id = None;
        for (key, version, metadata, row_execution, created) in versions {
            let inherited = key.starts_with("inherited/");
            let key = key.strip_prefix("inherited/").unwrap_or(&key);
            let is_current = key.starts_with("current/");
            let key = key.strip_prefix("current/").unwrap_or(key);
            let Some(phase) = key.strip_prefix("analysis/") else {
                continue;
            };
            if !CHECK_PHASES.contains(&phase) && phase != "synthesis_error" {
                continue;
            }
            let version = uuid::Uuid::parse_str(&version)
                .map_err(|_| SasooError::Incomplete("Invalid result version".into()))?;
            let bytes = self.reader.read_version(VersionId(version))?;
            let mut row: Value = serde_json::from_slice(&bytes)
                .map_err(|_| SasooError::Incomplete("Invalid result row".into()))?;
            if row.is_object() && row["created_at"].is_null() {
                row["created_at"] = json!(created);
            }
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
            if inherited {
                verdicts.insert(phase.to_owned(), status);
                rows.insert(phase.to_owned(), row.clone());
                rows.insert(format!("current/{phase}"), row);
            } else if is_current && execution.is_some() && row_execution == execution {
                verdicts.insert(phase.to_owned(), status);
                current_versions.insert(phase.to_owned(), version.to_string());
                if rerun.is_none()
                    || status != "error"
                    || !rows.contains_key(&format!("current/{phase}"))
                {
                    rows.insert(format!("current/{phase}"), row);
                }
            } else if !is_current {
                if phase == "visualization"
                    && status == "completed"
                    && rerun.as_ref().is_some_and(|plan| {
                        plan.versions.get(phase) == Some(&VersionId(version))
                            || (plan.stage == phase && row_execution == execution)
                    })
                {
                    visualization_execution_id = row_execution.clone();
                }
                if (execution.is_none() || row_execution != execution)
                    && !rerun
                        .as_ref()
                        .is_some_and(|p| p.versions.get(phase) == Some(&VersionId(version)))
                {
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
        // Validate the immutable manifest first. HTML checks belong to the version
        // that supplied the diagram, including a reused version after a stage retry.
        #[cfg(feature = "pdf-xberg-native")]
        if verdicts.get("visualization") == Some(&"completed")
            && let Some(token) = visualization_execution_id
                .clone()
                .or_else(|| execution.clone())
            && let Some(row) = rows.get_mut("current/visualization")
        {
            let mut plan = crate::analysis::stage::parse_summary_json(
                row["result"].as_str().unwrap_or_default(),
            )
            .map_err(|_| SasooError::Incomplete("Invalid visualization plan".into()))?;
            let plan = self.db.blocking_call(move |conn| {
                super::visuals::apply_edits(conn, paper, &token, &mut plan)?;
                Ok(plan)
            })?;
            if plan["items"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["execution_check"]["status"] == "failed")
            }) {
                verdicts.insert("visualization".into(), "partial");
            }
            row["result"] = Value::String(plan.to_string());
            if state == "completed" || visualization_execution_id.is_some() {
                let edited = row.clone();
                rows.insert("visualization".into(), edited);
            }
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
                "completed" => "필수 산출물과 저장 형식을 확인했어요.",
                "skipped" => "이번 실행 대상이 아니에요.",
                "partial" if *phase == "visualization" => "시각화가 끝나지 않았거나 실행 검증에 실패했어요.",
                "partial" => "산출물이 일부만 준비됐어요.",
                "error" => "산출물 생성에 실패했어요.",
                _ => "저장된 산출물이 없어요.",
            };
            json!({"stage":phase,"label":label,"status":status,"reason":reason,"required":required,"result_id":null})
        }).collect();
        let settled = checks
            .iter()
            .filter(|c| matches!(c["status"].as_str(), Some("completed" | "skipped")))
            .count();
        let mut phases = Vec::new();
        let mut stages = Some((0i64, 0i64, 0f64));
        for phase in CHECK_PHASES {
            if rerun.as_ref().is_some_and(|plan| plan.stage != phase) {
                continue;
            }
            if let Some(r) = rows.get(&format!("current/{phase}")) {
                stages = stages.and_then(|(input, output, cost)| {
                    if r["usage_complete"] == false {
                        return None;
                    }
                    let i = r["tokens_in"].as_i64().filter(|n| *n >= 0)?;
                    let o = r["tokens_out"].as_i64().filter(|n| *n >= 0)?;
                    let cost = cost + r["cost_usd"].as_f64().filter(|n| *n >= 0.)?;
                    Some((input.checked_add(i)?, output.checked_add(o)?, cost))
                });
            }
        }
        let totals = ledger_usage.reconcile(stages);
        let usage_unknown = totals.is_none();
        let (tin, tout, cost) = totals.unwrap_or_default();
        for phase in PHASES {
            let row = rows.get(&format!("current/{phase}"));
            let status = verdicts.get(phase).copied().unwrap_or("pending");
            phases.push(json!({"phase":phase,"status":status,"started_at":null,"completed_at":row.and_then(|r|r.get("created_at")),"model_used":row.and_then(|r|r.get("model_used")),"tokens_in":row.and_then(|r|r.get("tokens_in")),"tokens_out":row.and_then(|r|r.get("tokens_out")),"cost_usd":row.and_then(|r|r.get("cost_usd")),"error_message":null,"stale_model":null}));
        }
        let overall = match state.as_str() {
            "claimed" | "running" | "cancelling" => "running",
            "queued" => "running",
            "completed" if settled == CHECK_PHASES.len() => "completed",
            "completed" => "error",
            "partial" if verdicts.get("visualization") == Some(&"partial") => "error",
            "failed" | "error" => "error",
            "cancelled" => "cancelled",
            "partial" => "partial",
            "pending" => "pending",
            _ => "unknown",
        };
        let interactive = self.supervisor.is_some()
            && !self.synthetic_accept
            && execution.is_some()
            && matches!(state.as_str(), "partial" | "failed" | "completed");
        let retryable = checks.iter().find(|c| {
            interactive
                && matches!(c["status"].as_str(), Some("partial" | "error" | "missing"))
                && (c["stage"] != "review_map" || review)
                && (c["stage"] != "visualization" || c["status"] != "missing")
        });
        let can_synthesize = interactive
            && !review
            && verdicts.get("deep_dive") == Some(&"completed")
            && matches!(verdicts.get("recipe"), Some(&"completed" | &"skipped"));
        let progress = (settled as f64 * 100.0 / CHECK_PHASES.len() as f64)
            .min(if overall == "completed" { 100.0 } else { 99.0 });
        Ok((
            json!({"paper_id":paper.0,"execution_id":execution,"overall_status":overall,"runtime_state":state,"saved_visuals_supported":self.supervisor.is_some(),"validation_state":legacy.then_some("legacy_unverified"),"interactive_supported":self.supervisor.is_some() && !self.synthetic_accept,"analysis_core_status":if core_completed { "completed" } else { "incomplete" },"completion_scope":if core_completed { Some("analysis_core") } else { None },"phases":phases,"completion_checks":checks,"progress_pct":progress,"visualization_execution_id":visualization_execution_id,"retryable_stage":retryable.map(|c|&c["stage"]),"synthesis_supported":can_synthesize,"local_experiment_plan":interactive && !review && verdicts.get("recipe") == Some(&"completed"),"retry_stage":rerun.as_ref().map(|plan|&plan.stage),"current_phase":null,"total_cost_usd":if usage_unknown { None } else { Some(cost) },"total_tokens_in":if usage_unknown { None } else { Some(tin) },"total_tokens_out":if usage_unknown { None } else { Some(tout) },"usage_unknown":usage_unknown}),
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
    if !matches!(
        action,
        "run" | "status" | "results" | "cancel" | "synthesis" | "reconcile"
    ) {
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
        (&Method::POST, "run") => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Retry {
                stage: String,
                execution_id: uuid::Uuid,
            }
            let body = std::mem::replace(req.body_mut(), Body::empty());
            let rerun = match to_bytes(body, 1024).await {
                Ok(bytes) if bytes.is_empty() => None,
                Ok(bytes) => match serde_json::from_slice::<Retry>(&bytes) {
                    Ok(job) if CHECK_PHASES.contains(&job.stage.as_str()) => {
                        Some(crate::runtime::rerun::Request {
                            stage: job.stage,
                            execution_id: Some(job.execution_id),
                        })
                    }
                    _ => {
                        return Some(error_response(SasooError::InvalidInput(
                            "Expected stage and execution_id".into(),
                        )));
                    }
                },
                Err(_) => {
                    return Some(error_response(SasooError::InvalidInput(
                        "Invalid retry request size".into(),
                    )));
                }
            };
            service
                .run(id, rerun)
                .await
                .map(|v| (StatusCode::ACCEPTED, Json(v)).into_response())
        }
        (&Method::GET, "synthesis") if service.supervisor.is_none() => return None,
        (&Method::GET | &Method::POST, "synthesis") => service
            .synthesis(id, req.method() == Method::POST)
            .await
            .map(|v| Json(v).into_response()),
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
                if bytes.is_empty() && service.supervisor.is_some() && !service.synthetic_accept {
                    match service.status(id) {
                        Ok(status) if status["overall_status"] == "running" => {}
                        Ok(_) => {
                            return Some(error_response(SasooError::NotFound(
                                "No active analysis".into(),
                            )));
                        }
                        Err(error) => return Some(error_response(error)),
                    }
                }
                return Some(error_response(SasooError::InvalidInput(
                    "Cancel requires execution_id".into(),
                )));
            };
            crate::storage::executions::cancel_execution(&service.db, id, &execution)
                .await
                .map(|v| Json(v).into_response())
        }
        #[cfg(feature = "pdf-xberg-native")]
        (&Method::POST, "reconcile") => {
            let body = std::mem::replace(req.body_mut(), Body::empty());
            let bytes = match to_bytes(body, 1024).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Some(error_response(SasooError::InvalidInput(
                        "Invalid reconcile request size".into(),
                    )));
                }
            };
            let execution: Option<String> = if bytes.is_empty() {
                None
            } else {
                // Settling costs money. Never fall back to the current execution.
                match serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|value| value["execution_id"].as_str().map(str::to_owned))
                {
                    Some(id) => Some(id),
                    None => {
                        return Some(error_response(SasooError::InvalidInput(
                            "Invalid execution_id".into(),
                        )));
                    }
                }
            };
            crate::storage::executions::reconcile_execution(&service.db, id, execution.as_deref())
                .await
                .map(|v| Json(v).into_response())
        }
        _ => return None,
    };
    Some(result.unwrap_or_else(error_response))
}
