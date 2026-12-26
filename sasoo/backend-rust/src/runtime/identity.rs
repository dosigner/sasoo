use crate::{
    error::{Result, SasooError},
    storage::db::{Db, DbAccess, db_sql_error},
    types::CommitScope,
};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkerIdentity {
    pub owner_id: String,
    pub pid: u32,
    pub instance_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started_at_ms: Option<i64>,
}

pub(crate) async fn register_worker(
    db: &Db,
    scope: CommitScope,
    nonce: Uuid,
    boot_id: String,
    identity: WorkerIdentity,
) -> Result<()> {
    if db.access() != DbAccess::Worker || identity.pid != std::process::id() {
        return Err(SasooError::Forbidden("Worker identity is invalid".into()));
    }
    db.call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let changed = tx.execute(
            "UPDATE runtime_attempts SET state='running',claim_nonce='' WHERE attempt_id=?1 AND execution_id=?2 AND paper_id=?3 AND generation=?4 AND state='spawned' AND claim_nonce=?5 AND boot_id=?6 AND json_extract(worker_identity_json,'$.owner_id')=?7 AND json_extract(worker_identity_json,'$.pid')=?8 AND json_extract(worker_identity_json,'$.instance_id')=?9 AND EXISTS(SELECT 1 FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id JOIN analysis_runs a ON a.paper_id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.execution_id=?2 AND e.paper_id=?3 AND e.current_attempt_id=?1 AND e.generation=?4 AND e.state='claimed' AND e.cancel_requested=0 AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 AND a.status='running' AND a.generation=?4 AND a.cancel_requested=0 AND s.owner_id=?7 AND s.quiescing=0 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id))",
            params![scope.attempt_id.0.to_string(),scope.execution_id.0.to_string(),scope.paper_id.0,scope.generation.0,nonce.to_string(),boot_id,identity.owner_id,identity.pid,identity.instance_id.to_string()],
        ).map_err(db_sql_error)?;
        if changed != 1 { return Err(SasooError::FenceLost("Worker registration was rejected".into())); }
        let changed = tx.execute("UPDATE runtime_executions SET state='running' WHERE execution_id=?1 AND current_attempt_id=?2 AND generation=?3 AND state='claimed' AND cancel_requested=0",params![scope.execution_id.0.to_string(),scope.attempt_id.0.to_string(),scope.generation.0]).map_err(db_sql_error)?;
        if changed != 1 { return Err(SasooError::FenceLost("Execution changed during worker registration".into())); }
        tx.commit().map_err(db_sql_error)?;
        Ok(())
    }).await
}
