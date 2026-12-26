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

#[derive(Clone)]
pub struct Lease {
    pub scope: CommitScope,
    pub claim_nonce: Uuid,
    pub boot_id: String,
    pub deadline_ms: UtcMillis,
}

pub async fn claim_next(db: &Db, now: UtcMillis, policy: &QueuePolicy) -> Result<Option<Lease>> {
    claim_next_with_mode(db, now, policy, false).await
}

pub(crate) async fn claim_next_with_mode(
    db: &Db,
    now: UtcMillis,
    policy: &QueuePolicy,
    production: bool,
) -> Result<Option<Lease>> {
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
        // In production, exited executions awaiting reconciliation do not block unrelated papers.
        // Non-production contract tests keep the strict DB-wide cap.
        let active: i64 = tx.query_row(
            if production {
                "SELECT COUNT(*) FROM runtime_executions e
                 LEFT JOIN analysis_runs ar ON ar.paper_id=e.paper_id
                 WHERE e.state IN ('claimed','running','cancelling','paused_for_quit')
                    OR (e.state IN ('recovery_pending','needs_reconciliation') AND ar.pid IS NOT NULL)"
            } else {
                "SELECT COUNT(*) FROM runtime_executions WHERE state IN ('claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')"
            },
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

#[derive(Debug)]
pub enum SpawnError {
    NotSpawned(SasooError),
    Spawned(SasooError),
}

/// A successful return owns the live child and its stdin liveness pipe.
pub async fn spawn_claim(
    db: &Db,
    lease: &Lease,
    executable: &std::path::Path,
) -> std::result::Result<std::process::Child, SpawnError> {
    spawn_inner(db, lease, executable, false, None, false).await
}

pub async fn spawn_replay_claim(
    db: &Db,
    lease: &Lease,
    executable: &std::path::Path,
) -> std::result::Result<std::process::Child, SpawnError> {
    spawn_inner(db, lease, executable, true, None, false).await
}

/// Explicit entrypoint after a reviewed validation manifest is pinned.
pub async fn spawn_validation_claim(
    db: &Db,
    lease: &Lease,
    executable: &std::path::Path,
    manifest_sha256: crate::types::Hash256,
) -> std::result::Result<std::process::Child, SpawnError> {
    spawn_inner(db, lease, executable, false, Some(manifest_sha256), false).await
}

pub(super) async fn spawn_production_claim(
    db: &Db,
    lease: &Lease,
    executable: &std::path::Path,
    manifest_sha256: crate::types::Hash256,
) -> std::result::Result<std::process::Child, SpawnError> {
    spawn_inner(db, lease, executable, false, Some(manifest_sha256), true).await
}

async fn spawn_inner(
    db: &Db,
    lease: &Lease,
    executable: &std::path::Path,
    synthetic_replay: bool,
    validation_manifest_sha256: Option<crate::types::Hash256>,
    production: bool,
) -> std::result::Result<std::process::Child, SpawnError> {
    use super::{identity::WorkerIdentity, worker::StartRequest};
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
        sync::mpsc,
        time::Duration,
    };
    let owner = db.owner_id().map_err(SpawnError::NotSpawned)?.to_owned();
    let root = db
        .path()
        .parent()
        .ok_or_else(|| {
            SpawnError::NotSpawned(SasooError::InvalidInput("Database root is missing".into()))
        })?
        .to_path_buf();
    let root = if production {
        crate::runtime::validation_input::validate_production_root(&root)
    } else if validation_manifest_sha256.is_some() {
        crate::runtime::validation_input::validate_worker_root(&root)
    } else {
        crate::http::papers::validate_isolated_root(&root)
    }
    .map_err(SpawnError::NotSpawned)?;
    let scope = lease.scope.clone();
    let nonce = lease.claim_nonce;
    let boot_id = lease.boot_id.clone();
    let owner_check = owner.clone();
    let scope_check = scope.clone();
    db.call(move |conn| {
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let changed=tx.execute("UPDATE runtime_attempts SET state='spawning' WHERE attempt_id=?1 AND execution_id=?2 AND paper_id=?3 AND generation=?4 AND state='claimed' AND claim_nonce=?5 AND boot_id=?6 AND EXISTS(SELECT 1 FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id JOIN analysis_runs a ON a.paper_id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.execution_id=?2 AND e.paper_id=?3 AND e.current_attempt_id=?1 AND e.generation=?4 AND e.state='claimed' AND e.cancel_requested=0 AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 AND a.status='running' AND a.generation=?4 AND a.cancel_requested=0 AND s.owner_id=?7 AND s.quiescing=0 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id))",params![scope_check.attempt_id.0.to_string(),scope_check.execution_id.0.to_string(),scope_check.paper_id.0,scope_check.generation.0,nonce.to_string(),boot_id,owner_check]).map_err(db_sql_error)?;
        if changed!=1 {return Err(SasooError::FenceLost("Worker spawn claim is no longer valid".into()));}
        tx.commit().map_err(db_sql_error)?;
        Ok(())
    }).await.map_err(SpawnError::NotSpawned)?;
    let mut command = Command::new(executable);
    command.arg("--analysis-worker").env_clear();
    // Winsock resolves system providers through SystemRoot on Windows.
    #[cfg(windows)]
    command.envs(std::env::var_os("SystemRoot").map(|value| ("SystemRoot", value)));
    let spawn = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawn {
        Ok(child) => child,
        Err(error) => {
            let failed_scope = scope.clone();
            let owner_check = owner.clone();
            // Only an OS-confirmed spawn failure may return this execution to the queue.
            let _ = db.call(move |conn| {
                let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
                let changed=tx.execute("UPDATE runtime_attempts SET state='spawn_failed' WHERE attempt_id=?1 AND execution_id=?2 AND generation=?3 AND state='spawning' AND EXISTS(SELECT 1 FROM runtime_server_state WHERE singleton=1 AND owner_id=?4 AND quiescing=0)",params![failed_scope.attempt_id.0.to_string(),failed_scope.execution_id.0.to_string(),failed_scope.generation.0,owner_check]).map_err(db_sql_error)?;
                if changed!=1{return Err(SasooError::FenceLost("Spawn failure could not be reconciled".into()));}
                let changed=tx.execute("UPDATE runtime_executions SET state='queued',current_attempt_id=NULL WHERE execution_id=?1 AND current_attempt_id=?2 AND generation=?3 AND state='claimed' AND cancel_requested=0",params![failed_scope.execution_id.0.to_string(),failed_scope.attempt_id.0.to_string(),failed_scope.generation.0]).map_err(db_sql_error)?;
                if changed!=1{return Err(SasooError::FenceLost("Execution changed during spawn failure".into()));}
                let changed=tx.execute("UPDATE analysis_runs SET status='queued',pid=NULL WHERE paper_id=?1 AND generation=?2 AND status='running' AND cancel_requested=0",params![failed_scope.paper_id.0,failed_scope.generation.0]).map_err(db_sql_error)?;
                if changed!=1{return Err(SasooError::FenceLost("Analysis changed during spawn failure".into()));}
                tx.commit().map_err(db_sql_error)?;
                Ok(())
            }).await;
            return Err(SpawnError::NotSpawned(SasooError::Io(error)));
        }
    };
    let identity = WorkerIdentity {
        owner_id: owner.clone(),
        pid: child.id(),
        instance_id: Uuid::new_v4(),
        process_started_at_ms: super::recovery::process_start_time_ms(child.id()),
    };
    let identity_json = serde_json::to_string(&identity)
        .map_err(|_| SpawnError::Spawned(SasooError::Internal("Invalid worker identity".into())))?;
    let record_scope = scope.clone();
    let record_owner = owner.clone();
    let pid = child.id();
    let recorded=db.call(move |conn| {
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let changed=tx.execute("UPDATE runtime_attempts SET state='spawned',worker_identity_json=?1 WHERE attempt_id=?2 AND execution_id=?3 AND generation=?4 AND state='spawning' AND EXISTS(SELECT 1 FROM runtime_executions e JOIN runtime_server_state s ON s.singleton=1 WHERE e.execution_id=?3 AND e.current_attempt_id=?2 AND e.generation=?4 AND e.state='claimed' AND e.cancel_requested=0 AND s.owner_id=?5 AND s.quiescing=0)",params![identity_json,record_scope.attempt_id.0.to_string(),record_scope.execution_id.0.to_string(),record_scope.generation.0,record_owner]).map_err(db_sql_error)?;
        if changed!=1{return Err(SasooError::FenceLost("Spawned worker could not be recorded".into()));}
        let changed=tx.execute("UPDATE analysis_runs SET pid=?1 WHERE paper_id=?2 AND generation=?3 AND status='running' AND cancel_requested=0",params![pid,record_scope.paper_id.0,record_scope.generation.0]).map_err(db_sql_error)?;
        if changed!=1{return Err(SasooError::FenceLost("Analysis changed after worker spawn".into()));}
        tx.commit().map_err(db_sql_error)?;
        Ok(())
    }).await;
    if let Err(error) = recorded {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SpawnError::Spawned(error));
    }
    let request = StartRequest {
        root,
        scope,
        claim_nonce: nonce,
        boot_id: lease.boot_id.clone(),
        identity: identity.clone(),
        synthetic_replay,
        validation_manifest_sha256,
        production,
    };
    let mut wire = match serde_json::to_vec(&request) {
        Ok(wire) => wire,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SpawnError::Spawned(SasooError::Internal(
                "Invalid worker start message".into(),
            )));
        }
    };
    wire.push(b'\n');
    let write_result = child
        .stdin
        .as_mut()
        .ok_or_else(|| SasooError::Incomplete("Worker input pipe missing".into()))
        .and_then(|input| input.write_all(&wire).map_err(SasooError::Io));
    if let Err(error) = write_result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SpawnError::Spawned(error));
    }
    let output = match child.stdout.take() {
        Some(output) => output,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SpawnError::Spawned(SasooError::Incomplete(
                "Worker output pipe missing".into(),
            )));
        }
    };
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(output).read_line(&mut line);
        let _ = tx.send((result, line));
    });
    let received =
        tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10))).await;
    let matched =
        matches!(received,Ok(Ok((Ok(_),line))) if line.trim()==identity.instance_id.to_string());
    if !matched {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SpawnError::Spawned(SasooError::OutcomeUnknown(
            "Worker handshake failed; reconciliation is required".into(),
        )));
    }
    Ok(child)
}
