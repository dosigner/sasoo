//! Atomic queue claims. Spawning and recovery are separate gates.
use crate::{
    error::{Result, SasooError},
    storage::db::{Db, db_sql_error},
    types::{AttemptId, CommitScope, ExecutionId, Generation, PaperId, UtcMillis},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct QueuePolicy {
    pub max_active: u32,
    pub max_attempts: u32,
    pub backoff_ms: i64,
    pub lease_ms: i64,
    pub boot_id: String,
}

#[derive(Debug, Clone)]
pub struct Lease {
    pub scope: CommitScope,
    pub claim_nonce: Uuid,
    pub boot_id: String,
    pub deadline_ms: UtcMillis,
}

pub async fn claim_next(db: &Db, now: UtcMillis, policy: &QueuePolicy) -> Result<Option<Lease>> {
    if policy.max_active == 0
        || policy.max_attempts == 0
        || policy.backoff_ms < 0
        || policy.lease_ms <= 0
        || policy.boot_id.trim().is_empty()
        || now < 0
    {
        return Err(SasooError::InvalidInput(
            "Invalid queue policy or time".into(),
        ));
    }
    let deadline = now
        .checked_add(policy.lease_ms)
        .ok_or_else(|| SasooError::InvalidInput("Lease deadline overflow".into()))?;
    let cutoff = now.checked_sub(policy.backoff_ms).unwrap_or(i64::MIN);
    let owner = db.owner_id()?.to_string();
    let policy = policy.clone();
    db.call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let owned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND owner_id=?1 AND quiescing=0)",
            [&owner], |r| r.get(0),
        ).map_err(db_sql_error)?;
        if !owned { return Err(SasooError::FenceLost("Queue owner changed or shutdown began".into())); }
        // Unreconciled attempts count against the cap until their process ownership is resolved.
        let active: i64 = tx.query_row(
            "SELECT COUNT(*) FROM runtime_executions WHERE state IN ('claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')",
            [], |r| r.get(0),
        ).map_err(db_sql_error)?;
        if active >= i64::from(policy.max_active) { return Ok(None); }
        let candidate: Option<(String, i64, i64)> = tx.query_row(
            "SELECT e.execution_id,e.paper_id,a.generation FROM runtime_executions e JOIN analysis_runs a ON a.paper_id=e.paper_id JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 JOIN papers ON papers.id=e.paper_id WHERE e.state='queued' AND e.cancel_requested=0 AND a.status='queued' AND a.cancel_requested=0 AND a.attempts<?1 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id) AND a.attempts>=(SELECT COUNT(*) FROM runtime_attempts history WHERE history.execution_id=e.execution_id) AND NOT EXISTS(SELECT 1 FROM runtime_attempts unresolved WHERE unresolved.execution_id=e.execution_id AND unresolved.state!='spawn_failed') AND ((a.attempts=0 AND a.last_attempt_at IS NULL) OR EXISTS(SELECT 1 FROM runtime_attempts old WHERE old.execution_id=e.execution_id AND old.started_at_ms<?2 AND old.started_at_ms=(SELECT MAX(started_at_ms) FROM runtime_attempts WHERE execution_id=e.execution_id))) ORDER BY e.created_at_ms,e.execution_id LIMIT 1",
            params![policy.max_attempts, cutoff], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).optional().map_err(db_sql_error)?;
        let Some((execution, paper, generation)) = candidate else { return Ok(None); };
        let generation = generation.checked_add(1).ok_or_else(|| SasooError::Conflict("Generation exhausted".into()))?;
        let execution_id = Uuid::parse_str(&execution).map_err(|_| SasooError::Incomplete("Queued execution identity is invalid".into()))?;
        let attempt = Uuid::new_v4();
        let nonce = Uuid::new_v4();
        let updated = tx.execute("UPDATE analysis_runs SET status='running',generation=?1,attempts=attempts+1,last_attempt_at=strftime('%Y-%m-%dT%H:%M:%fZ',?2/1000.0,'unixepoch'),heartbeat_at=strftime('%Y-%m-%dT%H:%M:%fZ',?2/1000.0,'unixepoch'),updated_at=strftime('%Y-%m-%dT%H:%M:%fZ',?2/1000.0,'unixepoch'),pid=NULL,current_phase=NULL,progress_pct=0 WHERE paper_id=?3 AND status='queued' AND cancel_requested=0", params![generation,now,paper]).map_err(db_sql_error)?;
        if updated != 1 { return Err(SasooError::FenceLost("Queue row changed during claim".into())); }
        let updated = tx.execute("UPDATE runtime_executions SET state='claimed',current_attempt_id=?1,generation=?2 WHERE execution_id=?3 AND state='queued' AND cancel_requested=0", params![attempt.to_string(),generation,execution]).map_err(db_sql_error)?;
        if updated != 1 { return Err(SasooError::FenceLost("Execution changed during claim".into())); }
        tx.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,started_at_ms,lease_deadline_ms) VALUES(?1,?2,?3,?4,'claimed',?5,?6,?7,?8)",params![attempt.to_string(),execution,paper,generation,nonce.to_string(),policy.boot_id,now,deadline]).map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(Some(Lease { scope: CommitScope {paper_id: PaperId(paper),execution_id: ExecutionId(execution_id),attempt_id: AttemptId(attempt),generation: Generation(generation)}, claim_nonce: nonce, boot_id: policy.boot_id, deadline_ms: deadline }))
    }).await
}
