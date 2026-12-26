use super::db::{Db, db_sql_error};
use crate::{
    error::{Result, SasooError},
    types::{ExecutionId, Hash256, PaperEpoch, PaperId, ProviderId, SecretRef},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) struct NewExecution {
    pub execution_id: ExecutionId,
    pub paper_id: PaperId,
    pub paper_epoch: PaperEpoch,
    pub source_sha256: Hash256,
    pub extraction_version: String,
    pub config_bytes: Vec<u8>,
    pub config_hash: Hash256,
    pub settings_revision: i64,
    pub secret_refs: Vec<SecretRef>,
}

pub(crate) async fn enqueue_execution(
    db: &Db,
    input: NewExecution,
    preserve_paper_status: bool,
    rerun: Option<crate::runtime::rerun::Request>,
) -> Result<()> {
    let owner_id = db.owner_id()?.to_string();
    let created_at_ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SasooError::Internal("Clock is before the Unix epoch".into()))?
            .as_millis(),
    )
    .map_err(|_| SasooError::Internal("Clock is outside the supported range".into()))?;
    db.call(move |conn| {
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let state:Option<(String,i64,i64)>=tx.query_row("SELECT owner_id,quiescing,settings_revision FROM runtime_server_state WHERE singleton=1 AND schema_revision=1",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional().map_err(db_sql_error)?;
        let Some((current_owner,quiescing,revision))=state else {return Err(SasooError::Unsupported("An owned runtime schema is required before accepting an analysis".into()));};
        if current_owner!=owner_id || quiescing!=0 { return Err(SasooError::Conflict("Server ownership changed or shutdown has begun".into())); }
        if revision!=input.settings_revision { return Err(SasooError::Conflict("Settings changed after PDF preparation; resolve the configuration again".into())); }
        let paper_status:Option<Option<String>>=tx.query_row("SELECT status FROM papers WHERE id=?1",[input.paper_id.0],|row|row.get(0)).optional().map_err(db_sql_error)?;
        let deleted:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)",[input.paper_id.0],|row|row.get(0)).map_err(db_sql_error)?;
        if paper_status.is_none() || deleted {return Err(SasooError::NotFound("Paper no longer exists".into()));}
        if preserve_paper_status && !matches!(paper_status.as_ref().and_then(|s|s.as_deref()),Some("pending" | "completed" | "error" | "cancelled")) {return Err(SasooError::Conflict("Synthetic paper status is active or unrecognized".into()));}
        let source:Option<(i64,Option<Vec<u8>>)>=tx.query_row("SELECT paper_epoch,source_sha256 FROM runtime_paper_epochs WHERE paper_id=?1",[input.paper_id.0],|row|Ok((row.get(0)?,row.get(1)?))).optional().map_err(db_sql_error)?;
        if !matches!(source,Some((epoch,Some(ref hash))) if epoch==input.paper_epoch.0 && hash.as_slice()==input.source_sha256) {
            return Err(SasooError::Conflict("Paper source changed after PDF preparation".into()));
        }
        let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM analysis_runs WHERE paper_id=?1 AND status IN ('queued','running')) OR EXISTS(SELECT 1 FROM runtime_executions WHERE paper_id=?1 AND state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit'))",[input.paper_id.0],|row|row.get(0)).map_err(db_sql_error)?;
        if active {return Err(SasooError::Conflict("Analysis is already queued, active or awaiting reconciliation".into()));}
        for reference in &input.secret_refs {
            let provider=match reference.provider {ProviderId::OpenAi=>"openai",ProviderId::Gemini=>"gemini"};
            let epoch:Option<i64>=tx.query_row("SELECT epoch FROM runtime_credential_epochs WHERE provider=?1",[provider],|row|row.get(0)).optional().map_err(db_sql_error)?;
            if epoch!=Some(reference.epoch.0) {return Err(SasooError::CredentialUnavailable("Credential reference changed or is unavailable".into()));}
            let key=format!("{provider}_api_key");
            let present:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1 AND value IS NOT NULL AND length(value)>0)",[key],|row|row.get(0)).map_err(db_sql_error)?;
            if !present {return Err(SasooError::CredentialUnavailable("A selected provider has no stored credential".into()));}
        }
        let epoch=input.paper_epoch.0.checked_add(1).ok_or_else(||SasooError::Conflict("Paper epoch is exhausted".into()))?;
        if let Some(request)=rerun {crate::runtime::rerun::Plan::freeze(&tx,&input,request,created_at_ms)?;}
        let execution=input.execution_id.0.to_string();
        tx.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'queued',?9)",params![execution,input.paper_id.0,epoch,input.source_sha256.as_slice(),input.extraction_version,input.config_bytes,input.config_hash.as_slice(),input.settings_revision,created_at_ms]).map_err(db_sql_error)?;
        // Starting a new analysis invalidates older interactive operation scopes.
        let changed=tx.execute("UPDATE runtime_paper_epochs SET paper_epoch=?1,current_execution_id=?2,updated_at_ms=?3 WHERE paper_id=?4 AND paper_epoch=?5 AND source_sha256=?6",params![epoch,execution,created_at_ms,input.paper_id.0,input.paper_epoch.0,input.source_sha256.as_slice()]).map_err(db_sql_error)?;
        if changed!=1 {return Err(SasooError::Conflict("Prepared paper epoch no longer has write authority".into()));}
        let queued=tx.execute("INSERT INTO analysis_runs(paper_id,status,generation,current_phase,progress_pct,cancel_requested,attempts,pid,error_message,started_at,last_attempt_at,heartbeat_at,updated_at) VALUES(?1,'queued',0,NULL,0,0,0,NULL,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),NULL,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(paper_id) DO UPDATE SET status='queued',current_phase=NULL,progress_pct=0,cancel_requested=0,attempts=0,pid=NULL,error_message=NULL,started_at=excluded.started_at,last_attempt_at=NULL,heartbeat_at=NULL,updated_at=excluded.updated_at WHERE analysis_runs.status NOT IN ('queued','running')",[input.paper_id.0]).map_err(db_sql_error)?;
        if queued!=1 {return Err(SasooError::Conflict("Analysis was accepted by another request".into()));}
        if !preserve_paper_status {
            let changed=tx.execute("UPDATE papers SET status='analyzing' WHERE id=?1",[input.paper_id.0]).map_err(db_sql_error)?;
            if changed!=1 {return Err(SasooError::NotFound("Paper disappeared during acceptance".into()));}
        }
        tx.commit().map_err(db_sql_error)
    }).await
}

/// Cancel only the execution the caller observed. A queued run has no child to collect.
pub async fn cancel_execution(db: &Db, paper: PaperId, execution_id: &str) -> Result<Value> {
    let requested = uuid::Uuid::parse_str(execution_id)
        .map_err(|_| SasooError::InvalidInput("Invalid execution_id".into()))?
        .to_string();
    let owner = db.owner_id()?.to_owned();
    db.call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let owned: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND owner_id=?1 AND quiescing=0)", [&owner], |r| r.get(0)).map_err(db_sql_error)?;
        if !owned { return Err(SasooError::FenceLost("Analysis owner changed or shutdown began".into())); }
        let current: Option<(String, String, bool)> = tx.query_row(
            "SELECT e.execution_id,e.state,e.cancel_requested FROM runtime_paper_epochs p JOIN runtime_executions e ON e.execution_id=p.current_execution_id AND e.paper_id=p.paper_id AND e.paper_epoch=p.paper_epoch AND e.source_sha256=p.source_sha256 WHERE p.paper_id=?1 AND EXISTS(SELECT 1 FROM papers WHERE id=p.paper_id)
             AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=p.paper_id)",
            [paper.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional().map_err(db_sql_error)?;
        let Some((current_id, state, already_requested)) = current else { return Err(SasooError::NotFound("Current execution is missing".into())); };
        if current_id != requested { return Err(SasooError::Conflict("Execution ID is stale".into())); }
        let (next, cancel_requested) = match state.as_str() {
            "queued" => {
                let execution = tx.execute("UPDATE runtime_executions SET state='cancelled',cancel_requested=1 WHERE execution_id=?1 AND state='queued'", [&requested]).map_err(db_sql_error)?;
                let run = tx.execute("UPDATE analysis_runs SET status='cancelled',cancel_requested=1,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE paper_id=?1 AND status='queued'", [paper.0]).map_err(db_sql_error)?;
                if execution != 1 || run != 1 { return Err(SasooError::FenceLost("Queued analysis changed during cancellation".into())); }
                tx.execute("UPDATE papers SET status='cancelled' WHERE id=?1 AND status='analyzing'", [paper.0]).map_err(db_sql_error)?;
                ("cancelled", true)
            }
            "claimed" | "running" | "cancelling" => {
                let execution = tx.execute("UPDATE runtime_executions SET state='cancelling',cancel_requested=1 WHERE execution_id=?1 AND state IN ('claimed','running','cancelling')", [&requested]).map_err(db_sql_error)?;
                let run = tx.execute("UPDATE analysis_runs SET cancel_requested=1,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE paper_id=?1 AND status='running'
                    AND generation=(SELECT generation FROM runtime_executions WHERE execution_id=?2)", params![paper.0, requested]).map_err(db_sql_error)?;
                if execution != 1 || run != 1 { return Err(SasooError::FenceLost("Active analysis changed during cancellation".into())); }
                ("cancelling", true)
            }
            _ => (state.as_str(), already_requested),
        };
        tx.commit().map_err(db_sql_error)?;
        Ok(json!({"paper_id":paper.0,"execution_id":requested,"status":next,"runtime_state":next,"cancel_requested":cancel_requested}))
    }).await
}

/// Revoke only the current analysis. Keep its request and usage records for late settlement.
#[cfg(any(test, feature = "pdf-xberg-native"))]
pub(crate) fn revoke_for_delete(
    tx: &rusqlite::Transaction<'_>,
    paper: PaperId,
    owner: &str,
) -> Result<bool> {
    let current: Option<String> = tx.query_row(
        "SELECT e.execution_id FROM runtime_executions e
         JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id
           AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256
         JOIN analysis_runs ar ON ar.paper_id=e.paper_id
         JOIN runtime_server_state s ON s.singleton=1 AND s.owner_id=?2 AND s.quiescing=0
         WHERE e.paper_id=?1
           AND ((e.state='queued' AND ar.status='queued' AND e.current_attempt_id IS NULL)
             OR (e.state IN ('claimed','running','cancelling') AND ar.status='running' AND ar.generation=e.generation
                 AND EXISTS(SELECT 1 FROM runtime_attempts a WHERE a.attempt_id=e.current_attempt_id
                   AND a.execution_id=e.execution_id AND a.paper_id=e.paper_id AND a.generation=e.generation
                   AND a.state IN ('claimed','spawning','spawned','running')))
             OR (e.state IN ('recovery_pending','needs_reconciliation','paused_for_quit') AND ar.status=e.state))
           AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)
           AND NOT EXISTS(SELECT 1 FROM runtime_executions other WHERE other.paper_id=?1
             AND other.execution_id<>e.execution_id AND other.state NOT IN ('completed','partial','failed','error','cancelled'))
           AND NOT EXISTS(SELECT 1 FROM runtime_operations WHERE paper_id=?1
             AND state NOT IN ('completed','failed','error','cancelled','deleted'))
           AND NOT EXISTS(SELECT 1 FROM runtime_requests r WHERE r.paper_id=?1
             AND r.state IN ('prepared','dispatched','outcome_unknown','recovery_unknown')
             AND (r.execution_id IS NOT e.execution_id OR r.operation_id IS NOT NULL OR r.import_id IS NOT NULL))",
        params![paper.0, owner], |r| r.get(0),
    ).optional().map_err(db_sql_error)?;
    let Some(execution) = current else {
        return Ok(false);
    };
    // The supervisor observes cancel_requested and collects the child independently.
    let changed = tx.execute(
        "UPDATE runtime_executions SET state='deleted',cancel_requested=1 WHERE execution_id=?1",
        [execution],
    ).map_err(db_sql_error)?;
    if changed != 1 {
        return Err(SasooError::FenceLost(
            "Analysis changed during deletion".into(),
        ));
    }
    Ok(true)
}

/// Explicitly reconcile a stuck execution (or stuck figure explanation ops) after
/// confirming no live worker remains. Never resends remote requests; unknown
/// permits are settled as `settled_usage_unknown` so their full reservation
/// counts against spend.
#[cfg(feature = "pdf-xberg-native")]
pub async fn reconcile_execution(
    db: &Db,
    paper: PaperId,
    execution_id: Option<&str>,
) -> Result<Value> {
    let requested = execution_id
        .map(|raw| {
            uuid::Uuid::parse_str(raw)
                .map(|id| id.to_string())
                .map_err(|_| SasooError::InvalidInput("Invalid execution_id".into()))
        })
        .transpose()?;
    let owner = db.owner_id()?.to_owned();
    let now_ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SasooError::Internal("Clock is before the Unix epoch".into()))?
            .as_millis(),
    )
    .map_err(|_| SasooError::Internal("Clock is outside the supported range".into()))?;
    db.call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let owned: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND owner_id=?1 AND quiescing=0)",
                [&owner],
                |r| r.get(0),
            )
            .map_err(db_sql_error)?;
        if !owned {
            return Err(SasooError::FenceLost(
                "Analysis owner changed or shutdown began".into(),
            ));
        }
        let current: Option<(String, String, bool, Option<i64>)> = tx
            .query_row(
                "SELECT e.execution_id, e.state, e.cancel_requested, ar.pid
                 FROM runtime_paper_epochs p
                 JOIN runtime_executions e
                   ON e.execution_id = p.current_execution_id
                  AND e.paper_id = p.paper_id
                  AND e.paper_epoch = p.paper_epoch
                  AND e.source_sha256 = p.source_sha256
                 LEFT JOIN analysis_runs ar ON ar.paper_id = p.paper_id
                 WHERE p.paper_id = ?1
                   AND EXISTS(SELECT 1 FROM papers WHERE id = p.paper_id)
                   AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id = p.paper_id)",
                [paper.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(db_sql_error)?;
        let Some((current_id, state, cancel_requested, pid)) = current else {
            return Err(SasooError::NotFound("Current execution is missing".into()));
        };
        if requested.as_deref().is_some_and(|id| id != current_id) {
            return Err(SasooError::Conflict("Execution ID is stale".into()));
        }
        if matches!(state.as_str(), "queued" | "claimed" | "running" | "cancelling") {
            return Err(SasooError::Conflict(
                "진행 중인 분석은 먼저 취소하거나 종료될 때까지 기다려 주세요.".into(),
            ));
        }
        let figure_permits = tx
            .execute(
                "UPDATE runtime_permits SET state='settled_usage_unknown'
                 WHERE class='interactive' AND state='remote_unknown'
                   AND request_id IN (
                     SELECT request_id FROM runtime_requests
                     WHERE paper_id=?1 AND json_extract(spec_json,'$.purpose')='figure'
                   )",
                [paper.0],
            )
            .map_err(db_sql_error)?;
        tx.execute(
            "UPDATE runtime_requests
             SET state='settled', terminal=COALESCE(terminal,'outcome_unknown'), settled_at_ms=COALESCE(settled_at_ms,?2)
             WHERE paper_id=?1
               AND json_extract(spec_json,'$.purpose')='figure'
               AND state IN ('outcome_unknown','recovery_unknown')",
            params![paper.0, now_ms],
        )
        .map_err(db_sql_error)?;
        let figure_ops = tx
            .execute(
                "UPDATE runtime_operations SET state='failed'
                 WHERE paper_id=?1 AND kind='FigureInteractive' AND state='recovery_unknown'",
                [paper.0],
            )
            .map_err(db_sql_error)?;
        if matches!(
            state.as_str(),
            "completed" | "partial" | "failed" | "error" | "cancelled"
        ) {
            tx.commit().map_err(db_sql_error)?;
            return Ok(json!({
                "paper_id": paper.0,
                "execution_id": current_id,
                "reconciled": figure_ops > 0 || figure_permits > 0,
                "runtime_state": state,
                "settled_permits": figure_permits,
                "settled_figure_operations": figure_ops,
            }));
        }
        if !matches!(
            state.as_str(),
            "recovery_pending" | "needs_reconciliation" | "paused_for_quit"
        ) {
            return Err(SasooError::Conflict(format!(
                "Cannot reconcile execution in state {state}"
            )));
        }
        if let Some(pid) = pid
            && pid > 0
            && u32::try_from(pid).is_ok_and(|p| {
                crate::runtime::recovery::process_may_be_alive(p).unwrap_or(true)
            })
        {
            return Err(SasooError::Conflict(
                "이전 분석 워커 프로세스가 아직 종료되지 않았습니다.".into(),
            ));
        }
        let settled_permits = tx
            .execute(
                "UPDATE runtime_permits SET state='settled_usage_unknown'
                 WHERE request_id IN (SELECT request_id FROM runtime_requests WHERE execution_id=?1)
                   AND state IN ('reserved','remote_unknown')",
                [&current_id],
            )
            .map_err(db_sql_error)?
            + figure_permits;
        tx.execute(
            "UPDATE runtime_requests
             SET state='settled', terminal=COALESCE(terminal,'outcome_unknown'), settled_at_ms=COALESCE(settled_at_ms,?2)
             WHERE execution_id=?1
               AND state IN ('prepared','dispatched','outcome_unknown','recovery_unknown')",
            params![current_id, now_ms],
        )
        .map_err(db_sql_error)?;
        let (target, run_status) = if cancel_requested {
            ("cancelled", "cancelled")
        } else {
            ("failed", "error")
        };
        tx.execute(
            "UPDATE runtime_attempts
             SET state=?1, finished_at_ms=COALESCE(finished_at_ms,?2)
             WHERE execution_id=?3
               AND state NOT IN ('completed','partial','failed','error','cancelled','spawn_failed')",
            params![target, now_ms, current_id],
        )
        .map_err(db_sql_error)?;
        tx.execute(
            "UPDATE runtime_executions SET state=?1 WHERE execution_id=?2",
            params![target, current_id],
        )
        .map_err(db_sql_error)?;
        tx.execute(
            "UPDATE analysis_runs
             SET status=?1, pid=NULL,
                 error_message=COALESCE(error_message,'사용자가 미확인 실행을 정산하고 잠금을 해제했습니다.'),
                 updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE paper_id=?2",
            params![run_status, paper.0],
        )
        .map_err(db_sql_error)?;
        tx.execute(
            "UPDATE papers SET status=?1 WHERE id=?2 AND status NOT IN ('completed')",
            params![run_status, paper.0],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(json!({
            "paper_id": paper.0,
            "execution_id": current_id,
            "reconciled": true,
            "runtime_state": target,
            "status": run_status,
            "settled_permits": settled_permits,
            "settled_figure_operations": figure_ops,
        }))
    })
    .await
}
