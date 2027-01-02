//! Recover local evidence after the previous server and its workers have exited.
use crate::{
    error::{Result, SasooError},
    runtime::{identity::WorkerIdentity, ledger::Ledger, synthetic_server::child_dir},
    storage::{
        db::{Db, db_sql_error},
        reading_sessions::now_ms,
    },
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
    pub recovered_sessions: usize,
    pub released_reservations: usize,
}

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

#[cfg(unix)]
pub(crate) fn process_may_be_alive(pid: u32) -> Result<bool> {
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

#[cfg(windows)]
pub(crate) fn process_may_be_alive(pid: u32) -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    if pid == 0 {
        return Err(SasooError::Conflict(
            "Previous worker PID is invalid".into(),
        ));
    }
    // Request wait access only. A reused PID or denied access must block ownership transfer.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(false);
        }
        return Err(SasooError::Io(error));
    }
    // The handle belongs to this function and stays valid until CloseHandle.
    let result = match unsafe { WaitForSingleObject(handle, 0) } {
        WAIT_OBJECT_0 => Ok(false),
        WAIT_TIMEOUT => Ok(true),
        _ => Err(SasooError::Io(std::io::Error::last_os_error())),
    };
    unsafe { CloseHandle(handle) };
    result
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn process_may_be_alive(_pid: u32) -> Result<bool> {
    Ok(true)
}

#[cfg(target_os = "macos")]
pub(crate) fn process_start_time_ms(pid: u32) -> Option<i64> {
    let output = std::process::Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    parse_ps_lstart_utc_ms(text)
}

#[cfg(target_os = "macos")]
fn parse_ps_lstart_utc_ms(text: &str) -> Option<i64> {
    // Format under LC_ALL=C TZ=UTC: "Thu Dec 26 07:45:12 2026"
    let mut parts = text.split_whitespace();
    let _weekday = parts.next()?;
    let month = match parts.next()? {
        "Jan" => 1i64,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let day: i64 = parts.next()?.parse().ok()?;
    let time = parts.next()?;
    let year: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=31).contains(&day) {
        return None;
    }
    let mut hms = time.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let min: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some() || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Howard Hinnant's days-from-civil algorithm (UTC, Gregorian calendar).
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days.checked_mul(86_400)? + hour * 3_600 + min * 60 + sec;
    secs.checked_mul(1_000)
}

#[cfg(windows)]
pub(crate) fn process_start_time_ms(pid: u32) -> Option<i64> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut creation = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = creation;
    let mut kernel = creation;
    let mut user = creation;
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    let ticks = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
    let ms_since_1601 = i64::try_from(ticks / 10_000).ok()?;
    Some(ms_since_1601 - 11_644_473_600_000)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn process_start_time_ms(_pid: u32) -> Option<i64> {
    None
}

/// A worker starts right after its claim records a heartbeat. A process that
/// started later than that only reuses the number.
#[cfg(feature = "pdf-xberg-native")]
pub(crate) fn pid_reused_after(pid: u32, heartbeat_ms: Option<i64>) -> bool {
    matches!(
        (process_start_time_ms(pid), heartbeat_ms),
        (Some(started), Some(heartbeat)) if started > heartbeat.saturating_add(60_000)
    )
}

fn worker_process_may_be_alive(worker: &WorkerIdentity) -> Result<bool> {
    if !process_may_be_alive(worker.pid)? {
        return Ok(false);
    }
    if let (Some(recorded), Some(actual)) = (
        worker.process_started_at_ms,
        process_start_time_ms(worker.pid),
    ) {
        return Ok((actual - recorded).abs() <= 5_000);
    }
    Ok(true)
}

pub fn recover_owner(db: &Db, spool_root: &Path) -> Result<RecoveryReport> {
    let owner = db.owner_id()?.to_owned();
    let workers: Vec<String> = db.blocking_call(|conn| {
        let orphan: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM runtime_executions e
                WHERE e.state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')
                AND NOT EXISTS(SELECT 1 FROM runtime_paper_epochs p WHERE p.paper_id=e.paper_id
                    AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256)
            ) OR EXISTS(
                SELECT 1 FROM runtime_requests r WHERE r.state IN ('prepared','dispatched','outcome_unknown','recovery_unknown')
                AND NOT (r.execution_id IS NULL AND r.operation_id IS NOT NULL AND r.attempt_id IS NULL
                    AND EXISTS(SELECT 1 FROM runtime_permits p WHERE p.request_id=r.request_id AND p.class='interactive'))
                AND NOT EXISTS(
                    SELECT 1 FROM runtime_executions e WHERE e.execution_id=r.execution_id AND e.paper_id=r.paper_id
                    AND (e.state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')
                        OR (e.state='deleted' AND EXISTS(SELECT 1 FROM runtime_tombstones t
                            WHERE t.paper_id=e.paper_id AND t.paper_epoch>e.paper_epoch)))
                )
            ) OR EXISTS(
                SELECT 1 FROM runtime_executions e WHERE e.current_attempt_id IS NOT NULL
                AND e.state IN ('queued','claimed','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')
                AND NOT EXISTS(SELECT 1 FROM runtime_attempts a WHERE a.attempt_id=e.current_attempt_id
                    AND a.execution_id=e.execution_id AND a.paper_id=e.paper_id AND a.generation=e.generation)
            ) OR EXISTS(
                SELECT 1 FROM runtime_attempts WHERE state IN ('spawned','running')
                    AND worker_identity_json IS NULL
            )",
            [], |r| r.get(0),
        ).map_err(db_sql_error)?;
        if orphan { return Err(SasooError::Conflict("Runtime contains unresolved orphan work".into())); }
        let mut stmt = conn.prepare(
            "SELECT a.worker_identity_json FROM runtime_attempts a
             WHERE a.state IN ('claimed','spawning','spawned','running','cancelling','recovery_pending','needs_reconciliation','paused_for_quit')
             AND a.worker_identity_json IS NOT NULL"
        ).map_err(db_sql_error)?;
        stmt.query_map([], |r| r.get(0)).map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<String>>>().map_err(db_sql_error)
    })?;
    for identity in workers {
        let worker: WorkerIdentity = serde_json::from_str(&identity)
            .map_err(|_| SasooError::Conflict("Previous worker identity is invalid".into()))?;
        if worker_process_may_be_alive(&worker)? {
            return Err(SasooError::Conflict(
                "Previous worker is still alive; ownership is retained".into(),
            ));
        }
    }

    let mut spools = vec![spool_root.to_owned()];
    if let Some(root) = db.path().parent() {
        let interactive = root.join("interactive-spool");
        if interactive.try_exists()? && interactive != spool_root {
            spools.push(child_dir(root, "interactive-spool", false)?);
        }
    }
    let mut replayed_outcomes = 0;
    for path in spools {
        let ledger = Ledger::open(db.clone(), path)?;
        for entry in fs::read_dir(ledger.spool_root())? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().ends_with(".json")
                && ledger.replay_spool(&entry.path())?.inserted
            {
                replayed_outcomes += 1;
            }
        }
    }

    let (recovered_runs, recovered_sessions, released_reservations) = db.blocking_call(move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        let state: Option<(String, i64)> = tx.query_row("SELECT owner_id,quiescing FROM runtime_server_state WHERE singleton=1 AND schema_revision=1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(db_sql_error)?;
        if state.is_none() { return Err(SasooError::Unsupported("An owned runtime schema is required".into())); }
        // Replay durable responses first. Never resend a request with an uncertain outcome.
        tx.execute_batch(
            "UPDATE runtime_requests SET state='settled',terminal='incomplete' WHERE state='prepared';
             UPDATE runtime_requests SET state='recovery_unknown' WHERE state IN ('dispatched','outcome_unknown');
             UPDATE runtime_permits SET state='remote_unknown' WHERE state='reserved'
                 AND request_id IN (SELECT request_id FROM runtime_requests WHERE state='recovery_unknown');
             UPDATE runtime_operations SET state='recovery_unknown' WHERE kind='FigureInteractive' AND state='active';
             UPDATE runtime_attempts SET state='cancelled'
                 WHERE state IN ('claimed','spawning','spawned','running','cancelling','paused_for_quit')
                 AND EXISTS(SELECT 1 FROM runtime_executions e JOIN runtime_tombstones t ON t.paper_id=e.paper_id
                     WHERE e.execution_id=runtime_attempts.execution_id AND e.state='deleted' AND t.paper_epoch>e.paper_epoch);"
        ).map_err(db_sql_error)?;
        let runs: Vec<RecoverableRun> = {
            let mut stmt = tx.prepare(
                "SELECT e.execution_id,e.paper_id,e.state,e.cancel_requested,e.current_attempt_id,e.generation,a.state
                 FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id
                     AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256
                 LEFT JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id
                 WHERE e.state IN ('claimed','running','cancelling','paused_for_quit')
                    OR (e.state='queued' AND EXISTS(SELECT 1 FROM runtime_requests r WHERE r.execution_id=e.execution_id))
                    OR (e.state='recovery_pending' AND EXISTS(SELECT 1 FROM runtime_requests r
                        WHERE r.execution_id=e.execution_id AND r.state='recovery_unknown'))
                    OR (e.state IN ('recovery_pending','needs_reconciliation') AND EXISTS(
                        SELECT 1 FROM analysis_runs ar WHERE ar.paper_id=e.paper_id AND ar.generation=e.generation
                        AND (ar.pid IS NOT NULL OR ar.status='running')))"
            ).map_err(db_sql_error)?;
            stmt.query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).map_err(db_sql_error)?
                .collect::<rusqlite::Result<Vec<_>>>().map_err(db_sql_error)?
        };
        tx.execute("UPDATE runtime_server_state SET owner_id=?1,quiescing=0 WHERE singleton=1 AND schema_revision=1", [&owner]).map_err(db_sql_error)?;
        for (execution, paper, state, cancelled, attempt, generation, attempt_state) in &runs {
            if state == "claimed" && attempt_state.as_deref() == Some("claimed") && !cancelled
                && tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM runtime_requests WHERE execution_id=?1)
                    AND NOT EXISTS(SELECT 1 FROM runtime_attempts WHERE execution_id=?1 AND worker_identity_json IS NOT NULL)",
                    [execution], |r| r.get::<_,bool>(0)).map_err(db_sql_error)? {
                tx.execute("UPDATE runtime_attempts SET state='spawn_failed' WHERE attempt_id=?1 AND state='claimed'", [attempt]).map_err(db_sql_error)?;
                tx.execute("UPDATE runtime_executions SET state='queued',current_attempt_id=NULL WHERE execution_id=?1 AND state='claimed'", [execution]).map_err(db_sql_error)?;
                tx.execute("UPDATE analysis_runs SET status='queued',pid=NULL WHERE paper_id=?1 AND generation=?2 AND status='running'", params![paper,generation]).map_err(db_sql_error)?;
                continue;
            }
            let unknown: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE execution_id=?1 AND state='recovery_unknown')", [execution], |r| r.get(0)).map_err(db_sql_error)?;
            let target = if unknown || state == "needs_reconciliation" || attempt_state.as_deref() == Some("spawning") { "needs_reconciliation" } else if *cancelled { "cancelled" } else { "recovery_pending" };
            if let Some(attempt) = attempt {
                tx.execute("UPDATE runtime_attempts SET state=?1 WHERE attempt_id=?2 AND state IN ('claimed','spawning','spawned','running','cancelling','paused_for_quit','recovery_pending','needs_reconciliation')", params![target,attempt]).map_err(db_sql_error)?;
            }
            tx.execute("UPDATE runtime_executions SET state=?1 WHERE execution_id=?2 AND state IN ('queued','claimed','running','cancelling','paused_for_quit','recovery_pending','needs_reconciliation')", params![target,execution]).map_err(db_sql_error)?;
            tx.execute("UPDATE analysis_runs SET status=?1,pid=NULL WHERE paper_id=?2 AND generation=?3 AND status IN ('queued','running','recovery_pending','needs_reconciliation')", params![target,paper,generation]).map_err(db_sql_error)?;
            if target == "cancelled" { tx.execute("UPDATE papers SET status='cancelled' WHERE id=?1 AND status='analyzing'", [paper]).map_err(db_sql_error)?; }
        }
        let has_reading_sessions: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reading_sessions')",
                [],
                |r| r.get(0),
            )
            .map_err(db_sql_error)?;
        let (recovered_sessions, released_reservations) = if has_reading_sessions {
            let now = now_ms()?;
            let has_reservations: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reading_session_reservations')",
                    [],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)?;
            let released = if has_reservations {
                tx.execute(
                    "UPDATE reading_session_reservations SET status='released_recovery', updated_at_ms=?1 WHERE status='reserved'",
                    [now],
                )
                .map_err(db_sql_error)?
            } else {
                0
            };
            let recovered = tx
                .execute(
                    "UPDATE reading_sessions SET state='reader_ready', revision=revision+1, active_worker_id=NULL, last_error='recovered_after_restart', updated_at_ms=?1 WHERE state='analyzing'",
                    [now],
                )
                .map_err(db_sql_error)?;
            (recovered, released)
        } else {
            (0, 0)
        };
        tx.commit().map_err(db_sql_error)?;
        Ok((runs.len(), recovered_sessions, released_reservations))
    })?;
    Ok(RecoveryReport {
        replayed_outcomes,
        recovered_runs,
        recovered_sessions,
        released_reservations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn worker_process_check_detects_pid_reuse_via_start_time() {
        let pid = std::process::id();
        let actual = process_start_time_ms(pid);
        let matching = WorkerIdentity {
            owner_id: "o".into(),
            pid,
            instance_id: Uuid::new_v4(),
            process_started_at_ms: actual,
        };
        assert!(worker_process_may_be_alive(&matching).unwrap());

        if cfg!(any(target_os = "macos", windows)) {
            assert!(actual.is_some(), "Expected process start time on this OS");
            let reused = WorkerIdentity {
                owner_id: "o".into(),
                pid,
                instance_id: Uuid::new_v4(),
                process_started_at_ms: Some(1_000_000),
            };
            assert!(!worker_process_may_be_alive(&reused).unwrap());
        }
    }
}
