//! Paid reading steps (reserve, call, commit) and the opt-in concept record.
use super::{
    db::{Db, db_sql_error},
    reading_sessions::{
        Event, ReadingSession, SessionId, SessionState, SnapshotKind, apply_transition_conn,
        load_session_for_owner_conn, now_ms,
    },
};
use crate::{
    analysis::reader_plan::{ConceptMastery, ReaderPlan},
    error::{Result, SasooError},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

#[derive(Clone)]
pub struct Step {
    pub session: ReadingSession,
    pub request_id: String,
    pub action: &'static str,
    reservation_id: String,
}

fn immediate<T: Send + 'static>(
    db: &Db,
    work: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
) -> Result<T> {
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let value = work(&tx)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(value)
    })
}

fn replayed(
    conn: &Connection,
    owner: &str,
    request_id: &str,
    id: SessionId,
    action: &str,
) -> Result<bool> {
    let stored: Option<(String, String)> = conn
        .query_row(
            "SELECT session_id, action FROM reading_session_requests WHERE owner=?1 AND request_id=?2",
            params![owner, request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_sql_error)?;
    match stored {
        None => Ok(false),
        Some((session, done)) if session == id.to_string() && done == action => Ok(true),
        Some(_) => Err(SasooError::Conflict(
            "request_id was already used for a different session or action".into(),
        )),
    }
}

/// Reserve the session for one step. `Ok(None)` means this request already committed.
#[allow(clippy::too_many_arguments)]
pub fn begin(
    db: &Db,
    id: SessionId,
    owner: &str,
    request_id: &str,
    action: &'static str,
    expected_revision: u64,
    allowed: &'static [SessionState],
    estimated_usd: String,
) -> Result<Option<Step>> {
    if request_id.trim().is_empty() {
        return Err(SasooError::InvalidInput(
            "request_id must not be empty".into(),
        ));
    }
    let (owner, request_id) = (owner.to_owned(), request_id.trim().to_owned());
    immediate(db, move |tx| {
        let session = load_session_for_owner_conn(tx, id, &owner)?;
        if replayed(tx, &owner, &request_id, id, action)? {
            return Ok(None);
        }
        if session.revision != expected_revision {
            return Err(SasooError::Conflict(format!(
                "Stale session revision: expected {expected_revision}, actual {}",
                session.revision
            )));
        }
        if !allowed.contains(&session.state) {
            return Err(SasooError::Conflict(format!(
                "{action} is not allowed while the session is {}",
                session.state
            )));
        }
        let busy: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM reading_session_reservations WHERE (session_id=?1 AND status='reserved') OR (owner=?2 AND request_id=?3))",
                params![id.to_string(), owner, request_id],
                |r| r.get(0),
            )
            .map_err(db_sql_error)?;
        if busy {
            return Err(SasooError::Conflict(
                "This request is already running or was already tried".into(),
            ));
        }
        let reservation_id = Uuid::new_v4().to_string();
        let now = now_ms()?;
        tx.execute(
            "INSERT INTO reading_session_reservations(reservation_id,session_id,owner,stage,request_id,estimated_usd,status,worker_id,created_at_ms,updated_at_ms) VALUES(?1,?2,?3,?4,?5,?6,'reserved',NULL,?7,?7)",
            params![reservation_id, id.to_string(), owner, action, request_id, estimated_usd, now],
        )
        .map_err(db_sql_error)?;
        Ok(Some(Step {
            session,
            request_id,
            action,
            reservation_id,
        }))
    })
}

fn close(conn: &Connection, reservation_id: &str, status: &str) -> Result<bool> {
    Ok(conn
        .execute(
            "UPDATE reading_session_reservations SET status=?1, updated_at_ms=?2 WHERE reservation_id=?3 AND status='reserved'",
            params![status, now_ms()?, reservation_id],
        )
        .map_err(db_sql_error)?
        == 1)
}

/// The step failed. Nothing is recorded, so the reader can try again or skip.
pub fn abort(db: &Db, step: &Step) -> Result<()> {
    let reservation = step.reservation_id.clone();
    immediate(db, move |tx| close(tx, &reservation, "failed").map(|_| ()))
}

/// What a successful step writes, all in one transaction.
#[derive(Default)]
pub struct Commit {
    pub reader_plan: Option<ReaderPlan>,
    pub events: Vec<Event>,
    /// (public items, private key)
    pub quiz: Option<(String, String)>,
    /// (attempt id, reader plan json)
    pub quiz_result: Option<(String, String)>,
    pub snapshot: Option<String>,
    pub last_error: Option<&'static str>,
}

pub fn commit(db: &Db, step: Step, change: Commit) -> Result<ReadingSession> {
    immediate(db, move |tx| {
        let id = step.session.session_id;
        let sid = id.to_string();
        let owner = step.session.owner.clone();
        // Cancel releases the reservation, so a late reply cannot land.
        if !close(tx, &step.reservation_id, "settled")? {
            return Err(SasooError::FenceLost(
                "The reading step was cancelled".into(),
            ));
        }
        let mut session = load_session_for_owner_conn(tx, id, &owner)?;
        if session.revision != step.session.revision {
            return Err(SasooError::Conflict(
                "Reading session changed while the request was running".into(),
            ));
        }
        let now = now_ms()?;
        if let Some((public, private)) = &change.quiz {
            tx.execute(
                "INSERT INTO quiz_attempts(attempt_id,session_id,owner,version,private_key_json,public_items_json,result_json,submission_id,created_at_ms,updated_at_ms) \
                 SELECT ?1,?2,?3,COALESCE(MAX(version),0)+1,?4,?5,NULL,NULL,?6,?6 FROM quiz_attempts WHERE session_id=?2",
                params![Uuid::new_v4().to_string(), sid, owner, private, public, now],
            )
            .map_err(db_sql_error)?;
        }
        if let Some((attempt, result)) = &change.quiz_result {
            tx.execute(
                "UPDATE quiz_attempts SET result_json=?1, submission_id=?2, updated_at_ms=?3 WHERE attempt_id=?4 AND owner=?5",
                params![result, step.request_id, now, attempt, owner],
            )
            .map_err(db_sql_error)?;
        }
        if let Some(plan) = &change.reader_plan {
            let json = serde_json::to_string(plan)
                .map_err(|_| SasooError::Internal("Failed to serialize reader plan".into()))?;
            tx.execute(
                "UPDATE reading_sessions SET reader_plan_json=?1 WHERE session_id=?2",
                params![json, sid],
            )
            .map_err(db_sql_error)?;
            if plan.source == "quick_check" {
                remember(tx, &owner, plan)?;
            }
        }
        for event in change.events {
            session = apply_transition_conn(tx, id, Some(&owner), session.revision, event)?;
        }
        if change.last_error.is_some() {
            tx.execute(
                "UPDATE reading_sessions SET last_error=?1 WHERE session_id=?2",
                params![change.last_error, sid],
            )
            .map_err(db_sql_error)?;
        }
        if let Some(payload) = &change.snapshot {
            tx.execute(
                "INSERT INTO reading_session_snapshots(snapshot_id,session_id,document_revision,kind,payload_json,immutable,created_at_ms) VALUES(?1,?2,?3,?4,?5,1,?6)",
                params![Uuid::new_v4().to_string(), sid, session.document_revision, SnapshotKind::DeepRun.as_str(), payload, now],
            )
            .map_err(db_sql_error)?;
        }
        tx.execute(
            "INSERT INTO reading_session_requests(owner,request_id,session_id,action,response_json,created_at_ms) VALUES(?1,?2,?3,?4,'{}',?5)",
            params![owner, step.request_id, sid, step.action, now],
        )
        .map_err(db_sql_error)?;
        load_session_for_owner_conn(tx, id, &owner)
    })
}

/// Latest (attempt id, public items, private key). The key stays inside the server.
pub fn latest_quiz(
    db: &Db,
    id: SessionId,
    owner: &str,
) -> Result<Option<(String, String, String)>> {
    let owner = owner.to_owned();
    db.blocking_call(move |conn| {
        conn.query_row(
            "SELECT attempt_id, public_items_json, private_key_json FROM quiz_attempts WHERE session_id=?1 AND owner=?2 ORDER BY version DESC LIMIT 1",
            params![id.to_string(), owner],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db_sql_error)
    })
}

/// Newest snapshot payload of one `type` for this session.
pub fn latest_snapshot(
    db: &Db,
    id: SessionId,
    owner: &str,
    kind: &str,
    reader_key: Option<&str>,
) -> Result<Option<String>> {
    let (owner, kind, key) = (
        owner.to_owned(),
        kind.to_owned(),
        reader_key.map(str::to_owned),
    );
    db.blocking_call(move |conn| {
        load_session_for_owner_conn(conn, id, &owner)?;
        conn.query_row(
            "SELECT payload_json FROM reading_session_snapshots WHERE session_id=?1 AND json_extract(payload_json,'$.type')=?2 AND (?3 IS NULL OR json_extract(payload_json,'$.reader_key')=?3) ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
            params![id.to_string(), kind, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_sql_error)
    })
}

#[derive(Serialize)]
pub struct ConceptRecord {
    pub concept_id: String,
    pub state: String,
    pub evidence_count: i64,
    pub updated_at_ms: i64,
}

#[derive(Serialize)]
pub struct Record {
    pub enabled: bool,
    pub concepts: Vec<ConceptRecord>,
}

fn enabled(conn: &Connection, owner: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT enabled FROM reading_record_settings WHERE owner=?1",
            [owner],
            |r| r.get::<_, bool>(0),
        )
        .optional()
        .map_err(db_sql_error)?
        .unwrap_or(false))
}

/// Only items with evidence are kept; "모르겠어요" and blanks teach the record nothing.
fn remember(conn: &Connection, owner: &str, plan: &ReaderPlan) -> Result<()> {
    if !enabled(conn, owner)? {
        return Ok(());
    }
    let now = now_ms()?;
    for (concept, assessment) in &plan.concepts {
        if assessment.evidence_count == 0 || assessment.state == ConceptMastery::Unknown {
            continue;
        }
        conn.execute(
            "INSERT INTO reading_concept_mastery(owner,concept_id,state,evidence_count,updated_at_ms) VALUES(?1,?2,?3,?4,?5) \
             ON CONFLICT(owner,concept_id) DO UPDATE SET state=excluded.state, evidence_count=evidence_count+excluded.evidence_count, updated_at_ms=excluded.updated_at_ms",
            params![owner, concept, assessment.state.as_str(), assessment.evidence_count, now],
        )
        .map_err(db_sql_error)?;
    }
    Ok(())
}

pub fn read_record(db: &Db, owner: &str) -> Result<Record> {
    let owner = owner.to_owned();
    db.blocking_call(move |conn| {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reading_concept_mastery')",
                [],
                |r| r.get(0),
            )
            .map_err(db_sql_error)?;
        if !exists {
            return Ok(Record { enabled: false, concepts: vec![] });
        }
        let mut statement = conn
            .prepare("SELECT concept_id,state,evidence_count,updated_at_ms FROM reading_concept_mastery WHERE owner=?1 ORDER BY concept_id")
            .map_err(db_sql_error)?;
        let concepts = statement
            .query_map([&owner], |r| {
                Ok(ConceptRecord {
                    concept_id: r.get(0)?,
                    state: r.get(1)?,
                    evidence_count: r.get(2)?,
                    updated_at_ms: r.get(3)?,
                })
            })
            .map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_sql_error)?;
        Ok(Record {
            enabled: enabled(conn, &owner)?,
            concepts,
        })
    })
}

pub fn set_record_enabled(db: &Db, owner: &str, on: bool) -> Result<()> {
    let owner = owner.to_owned();
    immediate(db, move |tx| {
        tx.execute(
            "INSERT INTO reading_record_settings(owner,enabled) VALUES(?1,?2) ON CONFLICT(owner) DO UPDATE SET enabled=excluded.enabled",
            params![owner, on],
        )
        .map_err(db_sql_error)?;
        Ok(())
    })
}

/// A correction by the reader. It is their own edit, so it also works while recording is off.
pub fn edit_concept(db: &Db, owner: &str, concept_id: &str, state: ConceptMastery) -> Result<()> {
    let (owner, concept) = (owner.to_owned(), concept_id.to_owned());
    immediate(db, move |tx| {
        let changed = tx
            .execute(
                "UPDATE reading_concept_mastery SET state=?1, updated_at_ms=?2 WHERE owner=?3 AND concept_id=?4",
                params![state.as_str(), now_ms()?, owner, concept],
            )
            .map_err(db_sql_error)?;
        if changed != 1 {
            return Err(SasooError::NotFound("Concept is not in the record".into()));
        }
        Ok(())
    })
}

pub fn reset_record(db: &Db, owner: &str) -> Result<()> {
    let owner = owner.to_owned();
    immediate(db, move |tx| {
        tx.execute(
            "DELETE FROM reading_concept_mastery WHERE owner=?1",
            [owner],
        )
        .map_err(db_sql_error)?;
        Ok(())
    })
}
