//! Recover local evidence after the previous server and its workers have exited.
use crate::{
    error::{Result, SasooError},
    runtime::ledger::Ledger,
    storage::db::{Db, db_sql_error},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{fs, path::Path};

type RecoverableRun = (
    String,
    i64,
    String,
    bool,
    Option<String>,
    i64,
    Option<String>,
);

#[derive(Debug)]
pub struct RecoveryReport {
    pub replayed_outcomes: usize,
    pub recovered_runs: usize,
}

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

#[cfg(unix)]
fn process_may_be_alive(pid: u32) -> Result<bool> {
    let pid = i32::try_from(pid)
        .map_err(|_| SasooError::Conflict("Previous worker PID is out of range".into()))?;
    if pid <= 0 {
        return Err(SasooError::Conflict(
            "Previous worker PID is invalid".into(),
        ));
    }
    // Signal zero checks process existence without changing it.
    if unsafe { kill(pid, 0) } == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(3) {
        return Ok(false);
    } // ESRCH
    Err(SasooError::Io(error))
}

#[cfg(not(unix))]
fn process_may_be_alive(_pid: u32) -> Result<bool> {
    // shortcut: prior worker recovery is blocked until this platform has a process identity check.
    Ok(true)
}

pub fn recover_owner(db: &Db, spool_root: &Path) -> Result<RecoveryReport> {
    let owner = db.owner_id()?.to_owned();
    let workers: Vec<String> = db.blocking_call(|conn| {
        let orphan: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_executions e WHERE e.state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit') AND NOT EXISTS(SELECT 1 FROM runtime_paper_epochs p WHERE p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256)) OR EXISTS(SELECT 1 FROM runtime_requests r WHERE r.state IN ('prepared','dispatched','outcome_unknown','recovery_unknown') AND (r.execution_id IS NULL OR NOT EXISTS(SELECT 1 FROM runtime_executions e WHERE e.execution_id=r.execution_id AND e.paper_id=r.paper_id AND e.state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit'))))",
            [], |r| r.get(0),
        ).map_err(db_sql_error)?;
        if orphan { return Err(SasooError::Conflict("Synthetic runtime contains unresolved orphan work".into())); }
        let mut stmt = conn.prepare("SELECT a.worker_identity_json FROM runtime_attempts a JOIN runtime_executions e ON e.execution_id=a.execution_id WHERE e.state IN ('claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit') AND a.state IN ('spawning','spawned','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit') AND a.worker_identity_json IS NOT NULL").map_err(db_sql_error)?;
        stmt.query_map([], |r| r.get(0)).map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<String>>>().map_err(db_sql_error)
    })?;
    for identity in workers {
        let value: serde_json::Value = serde_json::from_str(&identity)
            .map_err(|_| SasooError::Conflict("Previous worker identity is invalid".into()))?;
        let pid = value
            .get("pid")
            .and_then(serde_json::Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
            .ok_or_else(|| SasooError::Conflict("Previous worker PID is invalid".into()))?;
        if process_may_be_alive(pid)? {
            return Err(SasooError::Conflict(
                "Previous worker is still alive; ownership is retained".into(),
            ));
        }
    }

    let ledger = Ledger::open(db.clone(), spool_root.to_path_buf())?;
    let mut replayed_outcomes = 0;
    for entry in fs::read_dir(ledger.spool_root())? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().ends_with(".json")
            && ledger.replay_spool(&entry.path())?.inserted
        {
            replayed_outcomes += 1;
        }
    }

    let recovered_runs = db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let state: Option<(String, i64)> = tx.query_row("SELECT owner_id,quiescing FROM runtime_server_state WHERE singleton=1 AND schema_revision=1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(db_sql_error)?;
        if state.is_none() { return Err(SasooError::Unsupported("An owned runtime schema is required".into())); }
        let runs: Vec<RecoverableRun> = {
            let mut stmt = tx.prepare("SELECT e.execution_id,e.paper_id,e.state,e.cancel_requested,e.current_attempt_id,e.generation,a.state FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 LEFT JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id WHERE e.state IN ('claimed','running','cancelling','paused_for_quit') OR (e.state IN ('queued','recovery_pending','needs_reconciliation') AND EXISTS(SELECT 1 FROM runtime_requests r WHERE r.execution_id=e.execution_id AND r.state IN ('prepared','dispatched','outcome_unknown','recovery_unknown')))").map_err(db_sql_error)?;
            stmt.query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).map_err(db_sql_error)?
                .collect::<rusqlite::Result<Vec<_>>>().map_err(db_sql_error)?
        };
        tx.execute("UPDATE runtime_server_state SET owner_id=?1,quiescing=0 WHERE singleton=1 AND schema_revision=1", [&owner]).map_err(db_sql_error)?;
        for (execution, paper, state, cancelled, attempt, generation, attempt_state) in &runs {
            if state == "claimed" && attempt_state.as_deref() == Some("claimed") && !cancelled {
                tx.execute("UPDATE runtime_attempts SET state='spawn_failed' WHERE attempt_id=?1 AND state='claimed'", [attempt]).map_err(db_sql_error)?;
                tx.execute("UPDATE runtime_executions SET state='queued',current_attempt_id=NULL WHERE execution_id=?1 AND state='claimed'", [execution]).map_err(db_sql_error)?;
                tx.execute("UPDATE analysis_runs SET status='queued',pid=NULL WHERE paper_id=?1 AND generation=?2 AND status='running'", params![paper,generation]).map_err(db_sql_error)?;
                continue;
            }
            tx.execute("UPDATE runtime_requests SET state='settled',terminal='incomplete' WHERE execution_id=?1 AND state='prepared'", [execution]).map_err(db_sql_error)?;
            tx.execute("UPDATE runtime_requests SET state='recovery_unknown' WHERE execution_id=?1 AND state IN ('dispatched','outcome_unknown')", [execution]).map_err(db_sql_error)?;
            let unknown: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE execution_id=?1 AND state='recovery_unknown')", [execution], |r| r.get(0)).map_err(db_sql_error)?;
            let target = if unknown || state == "needs_reconciliation" || attempt_state.as_deref() == Some("spawning") { "needs_reconciliation" } else if *cancelled { "cancelled" } else { "recovery_pending" };
            if let Some(attempt) = attempt {
                tx.execute("UPDATE runtime_attempts SET state=?1 WHERE attempt_id=?2 AND state IN ('claimed','spawning','spawned','running','cancelling','paused_for_quit','recovery_pending','needs_reconciliation')", params![target,attempt]).map_err(db_sql_error)?;
            }
            tx.execute("UPDATE runtime_executions SET state=?1 WHERE execution_id=?2 AND state IN ('queued','claimed','running','cancelling','paused_for_quit','recovery_pending','needs_reconciliation')", params![target,execution]).map_err(db_sql_error)?;
            tx.execute("UPDATE analysis_runs SET status=?1,pid=NULL WHERE paper_id=?2 AND generation=?3 AND status IN ('queued','running','recovery_pending','needs_reconciliation')", params![target,paper,generation]).map_err(db_sql_error)?;
            if target == "cancelled" { tx.execute("UPDATE papers SET status='cancelled' WHERE id=?1 AND status='analyzing'", [paper]).map_err(db_sql_error)?; }
        }
        tx.commit().map_err(db_sql_error)?;
        Ok(runs.len())
    })?;
    Ok(RecoveryReport {
        replayed_outcomes,
        recovered_runs,
    })
}
