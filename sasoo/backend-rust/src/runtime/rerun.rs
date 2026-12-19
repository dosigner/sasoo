//! A scoped operation pins previous successes before a new execution takes the paper epoch.
use crate::{
    analysis::{
        graph::{AnalysisPhase, PriorStage},
        pipeline_driver::phase_name,
    },
    error::{Result, SasooError},
    storage::{
        db::{Db, db_sql_error},
        executions::NewExecution,
    },
    types::{CommitScope, Json, VersionId},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(crate) struct Request {
    pub stage: String,
    pub execution_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Plan {
    pub stage: String,
    pub versions: BTreeMap<String, VersionId>,
}

const ORDER: [AnalysisPhase; 8] = {
    use AnalysisPhase::*;
    [
        Screening,
        Citation,
        Visual,
        Recipe,
        DeepDive,
        ReviewMap,
        Synthesis,
        Visualization,
    ]
};

// Each live run needs its own approval. All analysis settings must still match.
fn compatible(left: &[u8], right: &[u8]) -> bool {
    const KEY: &str = "development_analysis_approval";
    if left == right {
        return true;
    }
    let normalize = |bytes: &[u8]| -> Option<Json> {
        let mut value: Json = serde_json::from_slice(bytes).ok()?;
        value["prompt_schema_hashes"].as_object_mut()?.remove(KEY)?;
        Some(value)
    };
    matches!((normalize(left),normalize(right)),(Some(a),Some(b)) if a==b)
}

impl Plan {
    fn phase(&self) -> Result<AnalysisPhase> {
        ORDER
            .into_iter()
            .find(|p| phase_name(*p) == self.stage)
            .ok_or_else(|| SasooError::InvalidInput("Unknown analysis stage".into()))
    }

    pub fn read(conn: &Connection, execution: &str) -> Result<Option<Self>> {
        let data:Option<String>=conn.query_row("SELECT expected_versions_json FROM runtime_operations WHERE operation_id=?1 AND kind='AnalysisStagePlan'",[execution],|r|r.get(0)).optional().map_err(db_sql_error)?;
        data.map(|v| {
            serde_json::from_str(&v)
                .map_err(|_| SasooError::Incomplete("Invalid analysis stage plan".into()))
        })
        .transpose()
    }

    pub fn freeze(
        conn: &Connection,
        input: &NewExecution,
        request: Request,
        at: i64,
    ) -> Result<()> {
        let previous:Option<(String,Vec<u8>)>=conn.query_row(
            "SELECT e.execution_id,e.config_bytes FROM runtime_paper_epochs p JOIN runtime_executions e ON e.execution_id=p.current_execution_id AND e.paper_id=p.paper_id AND e.paper_epoch=p.paper_epoch WHERE p.paper_id=?1 AND e.source_sha256=?2 AND e.extraction_version=?3 AND e.state IN ('completed','partial','failed','cancelled') AND NOT EXISTS (SELECT 1 FROM runtime_requests WHERE execution_id=e.execution_id AND state IN ('dispatched','outcome_unknown','recovery_unknown'))",
            params![input.paper_id.0,input.source_sha256.as_slice(),input.extraction_version],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db_sql_error)?;
        let (previous, config) = previous.ok_or_else(|| {
            SasooError::Conflict("No settled analysis with matching source and settings".into())
        })?;
        if !compatible(&config, &input.config_bytes) {
            return Err(SasooError::Conflict(
                "Analysis settings changed. Run the full analysis again".into(),
            ));
        }
        if request
            .execution_id
            .is_some_and(|id| id.to_string() != previous)
        {
            return Err(SasooError::Conflict("Execution ID is stale".into()));
        }
        let mut plan = Self {
            stage: request.stage,
            versions: Self::read(conn, &previous)?
                .map(|p| p.versions)
                .unwrap_or_default(),
        };
        let target = plan.phase()?;
        let mut stmt=conn.prepare("SELECT v.resource_key,v.version_id,v.metadata_json FROM runtime_artifact_versions v JOIN runtime_executions e ON e.execution_id=v.execution_id AND e.current_attempt_id=v.attempt_id AND v.paper_id=e.paper_id WHERE e.execution_id=?1 AND v.state='ready' AND v.source_sha256=lower(hex(e.source_sha256)) AND json_extract(v.metadata_json,'$.config_sha256')=lower(hex(e.config_hash)) AND json_extract(v.metadata_json,'$.generation')=e.generation AND json_extract(v.metadata_json,'$.publication') IN ('checkpoint','transport_error') ORDER BY v.created_at_ms,v.rowid").map_err(db_sql_error)?;
        let rows = stmt
            .query_map([&previous], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(db_sql_error)?;
        for row in rows {
            let (key, id, meta) = row.map_err(db_sql_error)?;
            let Some(stage) = key.strip_prefix("analysis/") else {
                continue;
            };
            let metadata: Json = serde_json::from_str(&meta)
                .map_err(|_| SasooError::Incomplete("Invalid stage metadata".into()))?;
            if metadata["publication"] == "checkpoint"
                && (metadata["verdict"] == "Valid"
                    || metadata["verdict"].get("SkippedWithReason").is_some())
            {
                plan.versions.insert(
                    stage.to_owned(),
                    VersionId(
                        Uuid::parse_str(&id)
                            .map_err(|_| SasooError::Incomplete("Invalid stage version".into()))?,
                    ),
                );
            }
        }
        if request.execution_id.is_some() && plan.versions.contains_key(&plan.stage) {
            return Err(SasooError::Conflict("This stage already succeeded".into()));
        }
        if target != AnalysisPhase::Screening && !plan.versions.contains_key("screening") {
            return Err(SasooError::Conflict("Retry screening first".into()));
        }
        if matches!(
            target,
            AnalysisPhase::Synthesis | AnalysisPhase::Visualization | AnalysisPhase::ReviewMap
        ) && !["recipe", "deep_dive"]
            .iter()
            .all(|name| plan.versions.contains_key(*name))
        {
            return Err(SasooError::Conflict(
                "The method stages are not ready".into(),
            ));
        }
        let encoded = serde_json::to_string(&plan)
            .map_err(|_| SasooError::Internal("Cannot freeze stage inputs".into()))?;
        conn.execute("INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,source_sha256,expected_versions_json,state,created_at_ms) VALUES(?1,?2,?3,'AnalysisStagePlan',lower(hex(?4)),?5,'completed',?6)",params![input.execution_id.0.to_string(),input.paper_id.0,input.paper_epoch.0+1,input.source_sha256.as_slice(),encoded,at]).map_err(db_sql_error)?;
        Ok(())
    }
}

pub(crate) struct Rerun {
    pub phase: AnalysisPhase,
    pub prior: Vec<PriorStage>,
}

pub(crate) fn load(
    db: &Db,
    scope: &CommitScope,
    publisher: &super::publish::AnalysisPublisher,
    text: &str,
    synthetic: bool,
) -> Result<Option<Rerun>> {
    use sha2::{Digest, Sha256};
    let text_hash = Sha256::digest(text.as_bytes()).to_vec();
    let execution = scope.execution_id.0.to_string();
    let plan=db.blocking_call(move|conn|{
        let Some(plan)=Plan::read(conn,&execution)? else{return Ok(None)};
        let current:Vec<u8>=conn.query_row("SELECT config_bytes FROM runtime_executions WHERE execution_id=?1",[&execution],|r|r.get(0)).map_err(db_sql_error)?;
        for (stage,version) in &plan.versions{
            let original:Option<Vec<u8>>=conn.query_row(
                "SELECT parent.config_bytes FROM runtime_artifact_versions v
                JOIN runtime_executions parent ON parent.execution_id=v.execution_id AND parent.paper_id=v.paper_id
                JOIN runtime_executions e ON v.paper_id=e.paper_id AND parent.source_sha256=e.source_sha256
                WHERE e.execution_id=?1 AND v.version_id=?2 AND v.resource_key=?3
                AND v.source_sha256=lower(hex(e.source_sha256)) AND v.state='ready'
                AND json_extract(v.metadata_json,'$.text_sha256')=lower(hex(?4))
                AND json_extract(v.metadata_json,'$.config_sha256')=lower(hex(parent.config_hash))
                AND json_extract(v.metadata_json,'$.publication')='checkpoint'
                AND (json_extract(v.metadata_json,'$.verdict')='Valid' OR json_type(v.metadata_json,'$.verdict.SkippedWithReason')='object')",
                params![execution,version.0.to_string(),format!("analysis/{stage}"),text_hash],|r|r.get(0)).optional().map_err(db_sql_error)?;
            if !original.is_some_and(|bytes|compatible(&bytes,&current)){return Err(SasooError::Incomplete("Saved stage no longer matches the analysis input".into()))}
        }
        Ok(Some(plan))
    })?;
    let Some(plan) = plan else { return Ok(None) };
    let phase = plan.phase()?;
    let mut prior = vec![];
    for stage in ORDER.into_iter().take_while(|p| *p != phase).take(5) {
        let Some(&version_id) = plan.versions.get(phase_name(stage)) else {
            continue;
        };
        let payload: Json = serde_json::from_slice(&publisher.read_version(version_id)?)
            .map_err(|_| SasooError::Incomplete("Invalid saved stage".into()))?;
        if payload["phase"] != phase_name(stage) {
            return Err(SasooError::Incomplete(
                "Saved stage identity changed".into(),
            ));
        }
        // Offline recordings can refer to fixture IDs. Live reruns always restart from saved text.
        let remote_id = if synthetic {
            payload["interaction_id"].as_str().map(str::to_owned)
        } else {
            None
        };
        prior.push(PriorStage {
            phase: stage,
            version_id,
            payload,
            remote_id,
            in_chain: synthetic,
        });
    }
    if let Some(deep) = prior.iter().find(|r| r.phase == AnalysisPhase::DeepDive) {
        let reason = crate::analysis::stage::skip_reason(
            deep.payload["result"].as_str().unwrap_or_default(),
        );
        if (phase == AnalysisPhase::ReviewMap)
            != (reason == crate::analysis::stage::REVIEW_SKIP_REASON)
            || (phase != AnalysisPhase::ReviewMap && !reason.is_empty())
        {
            return Err(SasooError::InvalidInput(
                "Stage does not apply to this paper".into(),
            ));
        }
    }
    Ok(Some(Rerun { phase, prior }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_per_run_approval_can_change() {
        let make = |approval: u8, model: &str, epoch: u8| {
            serde_json::to_vec(&serde_json::json!({"prompt_schema_hashes":{"development_analysis_approval":[approval]},"models":{"visual":model},"secret_refs":[{"epoch":epoch}]})).unwrap()
        };
        let original = make(1, "a", 1);
        assert!(compatible(&original, &make(2, "a", 1)));
        assert!(!compatible(&original, &make(2, "b", 1)));
        assert!(!compatible(&original, &make(2, "a", 2)));
        assert!(!compatible(&original, b"{}"));
    }
}
