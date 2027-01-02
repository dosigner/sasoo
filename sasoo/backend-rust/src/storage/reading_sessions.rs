use super::db::{Db, DbAccess, db_sql_error};
use crate::error::{Result, SasooError};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub Uuid);

impl SessionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for SessionId {
    type Err = SasooError;

    fn from_str(s: &str) -> Result<Self> {
        Uuid::parse_str(s)
            .map(Self)
            .map_err(|_| SasooError::InvalidInput("Invalid reading session id".into()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Skimmed,
    Screened,
    QuizReady,
    ReaderReady,
    Analyzing,
    Published,
    Cancelled,
    Failed,
    UsageUnknown,
}

impl SessionState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Skimmed => "skimmed",
            Self::Screened => "screened",
            Self::QuizReady => "quiz_ready",
            Self::ReaderReady => "reader_ready",
            Self::Analyzing => "analyzing",
            Self::Published => "published",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::UsageUnknown => "usage_unknown",
        }
    }
}

impl fmt::Display for SessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SessionState {
    type Err = SasooError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "skimmed" => Ok(Self::Skimmed),
            "screened" => Ok(Self::Screened),
            "quiz_ready" => Ok(Self::QuizReady),
            "reader_ready" => Ok(Self::ReaderReady),
            "analyzing" => Ok(Self::Analyzing),
            "published" => Ok(Self::Published),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            "usage_unknown" => Ok(Self::UsageUnknown),
            _ => Err(SasooError::Internal(format!(
                "Unknown reading session state: {s}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    ScreenCompleted,
    QuizPrepared,
    ReaderReady,
    SkipQuiz,
    StartAnalyzing { worker_id: String },
    PublishCore { core_ref: String, worker_id: String },
    Cancel,
    Fail { error: String },
    MarkUsageUnknown { reason: String },
    RecoverInterrupted,
    NewDocumentRevision { document_revision: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    QuizWait,
    DeepRun,
}

impl SnapshotKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::QuizWait => "quiz_wait",
            Self::DeepRun => "deep_run",
        }
    }
}

impl fmt::Display for SnapshotKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SnapshotKind {
    type Err = SasooError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "quiz_wait" => Ok(Self::QuizWait),
            "deep_run" => Ok(Self::DeepRun),
            _ => Err(SasooError::Internal(format!(
                "Unknown reading session snapshot kind: {s}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewReadingSession {
    pub owner: String,
    pub paper_id: i64,
    pub provider_profile: String,
    pub policy_version: String,
    pub document_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingSession {
    pub session_id: SessionId,
    pub owner: String,
    pub paper_id: i64,
    pub provider_profile: String,
    pub policy_version: String,
    pub document_revision: String,
    pub state: SessionState,
    pub revision: u64,
    pub profile_json: Option<String>,
    pub override_json: Option<String>,
    pub reader_plan_json: Option<String>,
    pub core_ref: Option<String>,
    pub usage_unknown: bool,
    pub last_error: Option<String>,
    pub active_worker_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdempotentTransitionOutcome {
    pub session: ReadingSession,
    pub replayed: bool,
    pub response_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReservation {
    pub reservation_id: Uuid,
    pub session_id: SessionId,
    pub owner: String,
    pub stage: String,
    pub request_id: String,
    pub estimated_usd: String,
    pub status: String,
    pub worker_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReservationOutcome {
    pub reservation: SessionReservation,
    pub newly_reserved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub snapshot_id: Uuid,
    pub session_id: SessionId,
    pub document_revision: String,
    pub kind: SnapshotKind,
    pub payload_json: String,
    pub immutable: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuizAttemptRecord {
    pub attempt_id: Uuid,
    pub session_id: SessionId,
    pub owner: String,
    pub version: i64,
    pub private_key_json: String,
    pub public_items_json: String,
    pub result_json: Option<String>,
    pub submission_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationRunRecord {
    pub run_id: Uuid,
    pub session_id: SessionId,
    pub owner: String,
    pub core_ref: String,
    pub kind: String,
    pub spec_json: String,
    pub evidence_json: String,
    pub status: String,
    pub artifact_hash: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub(crate) fn now_ms() -> Result<i64> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SasooError::Internal("Clock predates the Unix epoch".into()))?
            .as_millis(),
    )
    .map_err(|_| SasooError::Internal("Clock is outside the supported range".into()))
}

fn require_writable(db: &Db) -> Result<()> {
    if db.access() == DbAccess::ReadOnly {
        return Err(SasooError::Forbidden(
            "Reading session mutations require write access".into(),
        ));
    }
    Ok(())
}

fn require_non_empty<'a>(value: &'a str, field: &str) -> Result<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(SasooError::InvalidInput(format!(
            "{field} must not be empty"
        )));
    }
    Ok(trimmed)
}

fn validate_json(raw: &str, field: &str) -> Result<()> {
    serde_json::from_str::<serde_json::Value>(raw)
        .map(|_| ())
        .map_err(|_| SasooError::InvalidInput(format!("{field} must be valid JSON")))
}

fn parse_session_row(row: &Row<'_>) -> rusqlite::Result<ReadingSession> {
    let session_id_str: String = row.get(0)?;
    let state_str: String = row.get(6)?;
    let revision_raw: i64 = row.get(7)?;
    let usage_unknown_raw: i64 = row.get(12)?;

    let session_id = Uuid::parse_str(&session_id_str)
        .map(SessionId)
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
        })?;
    let state = SessionState::from_str(&state_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let revision = u64::try_from(revision_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Integer, Box::new(err))
    })?;

    Ok(ReadingSession {
        session_id,
        owner: row.get(1)?,
        paper_id: row.get(2)?,
        provider_profile: row.get(3)?,
        policy_version: row.get(4)?,
        document_revision: row.get(5)?,
        state,
        revision,
        profile_json: row.get(8)?,
        override_json: row.get(9)?,
        reader_plan_json: row.get(10)?,
        core_ref: row.get(11)?,
        usage_unknown: usage_unknown_raw != 0,
        last_error: row.get(13)?,
        active_worker_id: row.get(14)?,
        created_at_ms: row.get(15)?,
        updated_at_ms: row.get(16)?,
    })
}

fn parse_reservation_row(row: &Row<'_>) -> rusqlite::Result<SessionReservation> {
    let reservation_id_str: String = row.get(0)?;
    let session_id_str: String = row.get(1)?;
    let reservation_id = Uuid::parse_str(&reservation_id_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let session_id = Uuid::parse_str(&session_id_str)
        .map(SessionId)
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(err))
        })?;
    Ok(SessionReservation {
        reservation_id,
        session_id,
        owner: row.get(2)?,
        stage: row.get(3)?,
        request_id: row.get(4)?,
        estimated_usd: row.get(5)?,
        status: row.get(6)?,
        worker_id: row.get(7)?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

fn parse_snapshot_row(row: &Row<'_>) -> rusqlite::Result<SessionSnapshot> {
    let snapshot_id_str: String = row.get(0)?;
    let session_id_str: String = row.get(1)?;
    let kind_str: String = row.get(3)?;
    let immutable_raw: i64 = row.get(5)?;
    let snapshot_id = Uuid::parse_str(&snapshot_id_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let session_id = Uuid::parse_str(&session_id_str)
        .map(SessionId)
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(err))
        })?;
    let kind = SnapshotKind::from_str(&kind_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(SessionSnapshot {
        snapshot_id,
        session_id,
        document_revision: row.get(2)?,
        kind,
        payload_json: row.get(4)?,
        immutable: immutable_raw != 0,
        created_at_ms: row.get(6)?,
    })
}

fn parse_quiz_attempt_row(row: &Row<'_>) -> rusqlite::Result<QuizAttemptRecord> {
    let attempt_id_str: String = row.get(0)?;
    let session_id_str: String = row.get(1)?;
    let attempt_id = Uuid::parse_str(&attempt_id_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let session_id = Uuid::parse_str(&session_id_str)
        .map(SessionId)
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(err))
        })?;
    Ok(QuizAttemptRecord {
        attempt_id,
        session_id,
        owner: row.get(2)?,
        version: row.get(3)?,
        private_key_json: row.get(4)?,
        public_items_json: row.get(5)?,
        result_json: row.get(6)?,
        submission_id: row.get(7)?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

fn parse_application_run_row(row: &Row<'_>) -> rusqlite::Result<ApplicationRunRecord> {
    let run_id_str: String = row.get(0)?;
    let session_id_str: String = row.get(1)?;
    let run_id = Uuid::parse_str(&run_id_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let session_id = Uuid::parse_str(&session_id_str)
        .map(SessionId)
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(err))
        })?;
    Ok(ApplicationRunRecord {
        run_id,
        session_id,
        owner: row.get(2)?,
        core_ref: row.get(3)?,
        kind: row.get(4)?,
        spec_json: row.get(5)?,
        evidence_json: row.get(6)?,
        status: row.get(7)?,
        artifact_hash: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn load_session_conn(conn: &Connection, id: SessionId) -> Result<ReadingSession> {
    conn.query_row(
        "SELECT session_id, owner, paper_id, provider_profile, policy_version, document_revision, \
         state, revision, profile_json, override_json, reader_plan_json, core_ref, usage_unknown, \
         last_error, active_worker_id, created_at_ms, updated_at_ms \
         FROM reading_sessions WHERE session_id = ?1",
        [id.to_string()],
        parse_session_row,
    )
    .optional()
    .map_err(db_sql_error)?
    .ok_or_else(|| SasooError::NotFound(format!("Reading session {id} not found")))
}

pub(crate) fn load_session_for_owner_conn(
    conn: &Connection,
    id: SessionId,
    owner: &str,
) -> Result<ReadingSession> {
    let session = load_session_conn(conn, id)?;
    if session.owner != owner {
        return Err(SasooError::Forbidden(
            "Reading session belongs to a different owner".into(),
        ));
    }
    Ok(session)
}

pub(crate) fn apply_transition_conn(
    conn: &Connection,
    id: SessionId,
    expected_owner: Option<&str>,
    expected_revision: u64,
    event: Event,
) -> Result<ReadingSession> {
    let current = match expected_owner {
        Some(owner) => load_session_for_owner_conn(conn, id, owner)?,
        None => load_session_conn(conn, id)?,
    };

    // For fenced core publication, check fence authority before revision mismatch so late
    // workers after cancel/recovery/takeover consistently receive FenceLost.
    if let Event::PublishCore {
        ref core_ref,
        ref worker_id,
    } = event
    {
        require_non_empty(core_ref, "core_ref")?;
        require_non_empty(worker_id, "worker_id")?;
        if current.state == SessionState::Cancelled {
            return Err(SasooError::FenceLost(
                "Session was cancelled; late worker publication rejected".into(),
            ));
        }
        if current.state != SessionState::Analyzing {
            return Err(SasooError::FenceLost(
                "Session is not analyzing; worker publication rejected".into(),
            ));
        }
        if current.active_worker_id.as_deref() != Some(worker_id.as_str()) {
            return Err(SasooError::FenceLost(
                "Worker does not hold the active session fence".into(),
            ));
        }
    }

    if current.revision != expected_revision {
        return Err(SasooError::Conflict(format!(
            "Stale session revision: expected {expected_revision}, actual {}",
            current.revision
        )));
    }

    let now = now_ms()?;
    let next_revision = current
        .revision
        .checked_add(1)
        .ok_or_else(|| SasooError::Internal("Session revision overflow".into()))?;
    let next_revision_i64 = i64::try_from(next_revision)
        .map_err(|_| SasooError::Internal("Session revision exceeds SQLite range".into()))?;
    let expected_revision_i64 = i64::try_from(expected_revision)
        .map_err(|_| SasooError::Internal("Expected revision exceeds SQLite range".into()))?;

    let mut next = current.clone();
    next.revision = next_revision;
    next.updated_at_ms = now;

    let mut release_reservations_as: Option<&'static str> = None;

    match (current.state, event) {
        (SessionState::Skimmed, Event::ScreenCompleted) => {
            next.state = SessionState::Screened;
            next.last_error = None;
        }
        // No live screen stage yet: Quick Check and profile reuse may start from the local skim.
        (SessionState::Skimmed | SessionState::Screened, Event::QuizPrepared) => {
            next.state = SessionState::QuizReady;
            next.last_error = None;
        }
        (SessionState::Skimmed | SessionState::Screened, Event::SkipQuiz | Event::ReaderReady)
        | (SessionState::QuizReady, Event::ReaderReady | Event::SkipQuiz)
        | (
            SessionState::Published | SessionState::Cancelled | SessionState::Failed,
            Event::ReaderReady,
        ) => {
            next.state = SessionState::ReaderReady;
            next.active_worker_id = None;
            next.last_error = None;
        }
        (SessionState::ReaderReady, Event::StartAnalyzing { worker_id }) => {
            let worker_id = require_non_empty(&worker_id, "worker_id")?.to_owned();
            next.state = SessionState::Analyzing;
            next.active_worker_id = Some(worker_id);
            next.last_error = None;
        }
        (
            SessionState::Analyzing,
            Event::PublishCore {
                core_ref,
                worker_id,
            },
        ) => {
            let core_ref = require_non_empty(&core_ref, "core_ref")?.to_owned();
            let worker_id = require_non_empty(&worker_id, "worker_id")?;
            if current.active_worker_id.as_deref() != Some(worker_id) {
                return Err(SasooError::FenceLost(
                    "Worker does not hold the active session fence".into(),
                ));
            }
            next.state = SessionState::Published;
            next.core_ref = Some(core_ref);
            next.active_worker_id = None;
            next.last_error = None;
        }
        (
            SessionState::Skimmed
            | SessionState::Screened
            | SessionState::QuizReady
            | SessionState::ReaderReady
            | SessionState::Analyzing
            | SessionState::UsageUnknown,
            Event::Cancel,
        ) => {
            next.state = SessionState::Cancelled;
            next.active_worker_id = None;
            release_reservations_as = Some("released_cancel");
        }
        (
            SessionState::Skimmed
            | SessionState::Screened
            | SessionState::QuizReady
            | SessionState::ReaderReady
            | SessionState::Analyzing,
            Event::Fail { error },
        ) => {
            let error = require_non_empty(&error, "error")?.to_owned();
            next.state = SessionState::Failed;
            next.active_worker_id = None;
            next.last_error = Some(error);
        }
        (
            SessionState::Skimmed
            | SessionState::Screened
            | SessionState::QuizReady
            | SessionState::ReaderReady
            | SessionState::Analyzing,
            Event::MarkUsageUnknown { reason },
        ) => {
            let reason = require_non_empty(&reason, "reason")?.to_owned();
            next.state = SessionState::UsageUnknown;
            next.usage_unknown = true;
            next.active_worker_id = None;
            next.last_error = Some(reason);
        }
        (SessionState::Analyzing, Event::RecoverInterrupted) => {
            next.state = SessionState::ReaderReady;
            next.active_worker_id = None;
            next.last_error = Some("recovered_after_restart".into());
            release_reservations_as = Some("released_recovery");
        }
        (state, Event::NewDocumentRevision { document_revision })
            if state != SessionState::Analyzing =>
        {
            let doc_rev = require_non_empty(&document_revision, "document_revision")?.to_owned();
            next.state = SessionState::Skimmed;
            next.document_revision = doc_rev;
            next.profile_json = None;
            next.override_json = None;
            next.reader_plan_json = None;
            next.core_ref = None;
            next.active_worker_id = None;
            next.last_error = None;
        }
        (state, event) => {
            return Err(SasooError::Conflict(format!(
                "Invalid reading session transition from {state} via {event:?}"
            )));
        }
    }

    let changed = conn
        .execute(
            "UPDATE reading_sessions \
             SET document_revision = ?1, state = ?2, revision = ?3, profile_json = ?4, \
                 override_json = ?5, reader_plan_json = ?6, core_ref = ?7, usage_unknown = ?8, \
                 last_error = ?9, active_worker_id = ?10, updated_at_ms = ?11 \
             WHERE session_id = ?12 AND revision = ?13",
            params![
                next.document_revision,
                next.state.as_str(),
                next_revision_i64,
                next.profile_json,
                next.override_json,
                next.reader_plan_json,
                next.core_ref,
                if next.usage_unknown { 1 } else { 0 },
                next.last_error,
                next.active_worker_id,
                next.updated_at_ms,
                next.session_id.to_string(),
                expected_revision_i64,
            ],
        )
        .map_err(db_sql_error)?;
    if changed != 1 {
        return Err(SasooError::Conflict(
            "Reading session revision changed concurrently".into(),
        ));
    }

    if let Some(target_status) = release_reservations_as {
        conn.execute(
            "UPDATE reading_session_reservations \
             SET status = ?1, updated_at_ms = ?2 \
             WHERE session_id = ?3 AND status = 'reserved'",
            params![target_status, now, next.session_id.to_string()],
        )
        .map_err(db_sql_error)?;
    }

    Ok(next)
}

pub fn create_session(db: &Db, input: NewReadingSession) -> Result<ReadingSession> {
    require_writable(db)?;
    let owner = require_non_empty(&input.owner, "owner")?.to_owned();
    let provider_profile =
        require_non_empty(&input.provider_profile, "provider_profile")?.to_owned();
    let policy_version = require_non_empty(&input.policy_version, "policy_version")?.to_owned();
    let document_revision =
        require_non_empty(&input.document_revision, "document_revision")?.to_owned();
    if input.paper_id <= 0 {
        return Err(SasooError::InvalidInput("paper_id must be positive".into()));
    }
    let session_id = SessionId::new();
    let now = now_ms()?;
    let session = ReadingSession {
        session_id,
        owner,
        paper_id: input.paper_id,
        provider_profile,
        policy_version,
        document_revision,
        state: SessionState::Skimmed,
        revision: 1,
        profile_json: None,
        override_json: None,
        reader_plan_json: None,
        core_ref: None,
        usage_unknown: false,
        last_error: None,
        active_worker_id: None,
        created_at_ms: now,
        updated_at_ms: now,
    };
    let created = session.clone();
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        tx.execute(
            "INSERT INTO reading_sessions(\
                session_id, owner, paper_id, provider_profile, policy_version, document_revision, \
                state, revision, profile_json, override_json, reader_plan_json, core_ref, \
                usage_unknown, last_error, active_worker_id, created_at_ms, updated_at_ms\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL, NULL, NULL, 0, NULL, NULL, ?9, ?10)",
            params![
                created.session_id.to_string(),
                created.owner,
                created.paper_id,
                created.provider_profile,
                created.policy_version,
                created.document_revision,
                created.state.as_str(),
                1_i64,
                created.created_at_ms,
                created.updated_at_ms,
            ],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(created)
    })
}

pub fn get_session(db: &Db, id: SessionId, owner: &str) -> Result<ReadingSession> {
    let owner = require_non_empty(owner, "owner")?.to_owned();
    db.blocking_call(move |conn| load_session_for_owner_conn(conn, id, &owner))
}

pub fn transition(db: &Db, id: SessionId, expected: u64, event: Event) -> Result<ReadingSession> {
    require_writable(db)?;
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let updated = apply_transition_conn(&tx, id, None, expected, event)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(updated)
    })
}

pub fn transition_for_owner(
    db: &Db,
    id: SessionId,
    owner: &str,
    expected: u64,
    event: Event,
) -> Result<ReadingSession> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let updated = apply_transition_conn(&tx, id, Some(&owner), expected, event)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(updated)
    })
}

pub fn transition_idempotent(
    db: &Db,
    id: SessionId,
    owner: &str,
    request_id: &str,
    action: &str,
    expected: u64,
    event: Event,
) -> Result<IdempotentTransitionOutcome> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    let request_id = require_non_empty(request_id, "request_id")?.to_owned();
    let action = require_non_empty(action, "action")?.to_owned();

    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;

        let existing: Option<(String, String, String)> = tx
            .query_row(
                "SELECT session_id, action, response_json \
                 FROM reading_session_requests \
                 WHERE owner = ?1 AND request_id = ?2",
                params![&owner, &request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db_sql_error)?;

        if let Some((stored_session_id, stored_action, response_json)) = existing {
            if stored_session_id != id.to_string() || stored_action != action {
                return Err(SasooError::Conflict(
                    "request_id was already used for a different session or action".into(),
                ));
            }
            let session: ReadingSession = serde_json::from_str(&response_json).map_err(|_| {
                SasooError::Internal("Stored idempotent response JSON is invalid".into())
            })?;
            tx.commit().map_err(db_sql_error)?;
            return Ok(IdempotentTransitionOutcome {
                session,
                replayed: true,
                response_json,
            });
        }

        let updated = apply_transition_conn(&tx, id, Some(&owner), expected, event)?;
        let response_json = serde_json::to_string(&updated).map_err(|_| {
            SasooError::Internal("Failed to serialize reading session response".into())
        })?;
        let now = now_ms()?;
        tx.execute(
            "INSERT INTO reading_session_requests(\
                owner, request_id, session_id, action, response_json, created_at_ms\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                &owner,
                &request_id,
                id.to_string(),
                &action,
                &response_json,
                now
            ],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(IdempotentTransitionOutcome {
            session: updated,
            replayed: false,
            response_json,
        })
    })
}

pub(crate) fn publish_if_fenced_conn(
    conn: &Connection,
    id: SessionId,
    owner: &str,
    expected_revision: u64,
    worker_id: &str,
    core_ref: &str,
) -> Result<ReadingSession> {
    let owner = require_non_empty(owner, "owner")?;
    let worker_id = require_non_empty(worker_id, "worker_id")?.to_owned();
    let core_ref = require_non_empty(core_ref, "core_ref")?.to_owned();
    apply_transition_conn(
        conn,
        id,
        Some(owner),
        expected_revision,
        Event::PublishCore {
            core_ref,
            worker_id,
        },
    )
}

pub fn publish_if_fenced(
    db: &Db,
    id: SessionId,
    owner: &str,
    expected_revision: u64,
    worker_id: &str,
    core_ref: &str,
) -> Result<ReadingSession> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    let worker_id = require_non_empty(worker_id, "worker_id")?.to_owned();
    let core_ref = require_non_empty(core_ref, "core_ref")?.to_owned();
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let updated =
            publish_if_fenced_conn(&tx, id, &owner, expected_revision, &worker_id, &core_ref)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(updated)
    })
}

pub fn reserve_stage_once(
    db: &Db,
    session_id: SessionId,
    owner: &str,
    stage: &str,
    request_id: &str,
    estimated_usd: &str,
    worker_id: Option<&str>,
) -> Result<ReservationOutcome> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    let stage = require_non_empty(stage, "stage")?.to_owned();
    let request_id = require_non_empty(request_id, "request_id")?.to_owned();
    let estimated_usd = require_non_empty(estimated_usd, "estimated_usd")?.to_owned();
    let worker_id = match worker_id {
        Some(value) => Some(require_non_empty(value, "worker_id")?.to_owned()),
        None => None,
    };

    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        load_session_for_owner_conn(&tx, session_id, &owner)?;

        let existing: Option<SessionReservation> = tx
            .query_row(
                "SELECT reservation_id, session_id, owner, stage, request_id, estimated_usd, \
                 status, worker_id, created_at_ms, updated_at_ms \
                 FROM reading_session_reservations \
                 WHERE owner = ?1 AND request_id = ?2",
                params![&owner, &request_id],
                parse_reservation_row,
            )
            .optional()
            .map_err(db_sql_error)?;

        if let Some(reservation) = existing {
            if reservation.session_id != session_id || reservation.stage != stage {
                return Err(SasooError::Conflict(
                    "Reservation request_id already bound to a different session or stage".into(),
                ));
            }
            tx.commit().map_err(db_sql_error)?;
            return Ok(ReservationOutcome {
                reservation,
                newly_reserved: false,
            });
        }

        let now = now_ms()?;
        let reservation = SessionReservation {
            reservation_id: Uuid::new_v4(),
            session_id,
            owner: owner.clone(),
            stage: stage.clone(),
            request_id: request_id.clone(),
            estimated_usd: estimated_usd.clone(),
            status: "reserved".into(),
            worker_id: worker_id.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        tx.execute(
            "INSERT INTO reading_session_reservations(\
                reservation_id, session_id, owner, stage, request_id, estimated_usd, \
                status, worker_id, created_at_ms, updated_at_ms\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'reserved', ?7, ?8, ?9)",
            params![
                reservation.reservation_id.to_string(),
                reservation.session_id.to_string(),
                &reservation.owner,
                &reservation.stage,
                &reservation.request_id,
                &reservation.estimated_usd,
                &reservation.worker_id,
                reservation.created_at_ms,
                reservation.updated_at_ms,
            ],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(ReservationOutcome {
            reservation,
            newly_reserved: true,
        })
    })
}

pub fn release_reservation(
    db: &Db,
    reservation_id: Uuid,
    owner: &str,
    status: &str,
) -> Result<SessionReservation> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    let status = match status {
        "settled" | "released" | "released_cancel" | "released_recovery" | "failed" => {
            status.to_owned()
        }
        _ => {
            return Err(SasooError::InvalidInput(format!(
                "Unsupported reservation release status: {status}"
            )));
        }
    };

    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let mut reservation: SessionReservation = tx
            .query_row(
                "SELECT reservation_id, session_id, owner, stage, request_id, estimated_usd, \
                 status, worker_id, created_at_ms, updated_at_ms \
                 FROM reading_session_reservations WHERE reservation_id = ?1",
                [reservation_id.to_string()],
                parse_reservation_row,
            )
            .optional()
            .map_err(db_sql_error)?
            .ok_or_else(|| SasooError::NotFound("Reservation not found".into()))?;
        if reservation.owner != owner {
            return Err(SasooError::Forbidden(
                "Reservation belongs to a different owner".into(),
            ));
        }
        if reservation.status != status {
            if reservation.status != "reserved" {
                return Err(SasooError::Conflict(format!(
                    "Reservation is already in terminal status {}",
                    reservation.status
                )));
            }
            let now = now_ms()?;
            tx.execute(
                "UPDATE reading_session_reservations SET status = ?1, updated_at_ms = ?2 \
                 WHERE reservation_id = ?3 AND status = 'reserved'",
                params![&status, now, reservation_id.to_string()],
            )
            .map_err(db_sql_error)?;
            reservation.status = status;
            reservation.updated_at_ms = now;
        }
        tx.commit().map_err(db_sql_error)?;
        Ok(reservation)
    })
}

pub fn list_reservations(
    db: &Db,
    session_id: SessionId,
    owner: &str,
) -> Result<Vec<SessionReservation>> {
    let owner = require_non_empty(owner, "owner")?.to_owned();
    db.blocking_call(move |conn| {
        load_session_for_owner_conn(conn, session_id, &owner)?;
        let mut stmt = conn
            .prepare(
                "SELECT reservation_id, session_id, owner, stage, request_id, estimated_usd, \
                 status, worker_id, created_at_ms, updated_at_ms \
                 FROM reading_session_reservations \
                 WHERE session_id = ?1 AND owner = ?2 \
                 ORDER BY created_at_ms ASC, rowid ASC",
            )
            .map_err(db_sql_error)?;
        stmt.query_map(
            params![session_id.to_string(), &owner],
            parse_reservation_row,
        )
        .map_err(db_sql_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_sql_error)
    })
}

pub fn record_snapshot(
    db: &Db,
    session_id: SessionId,
    owner: &str,
    kind: SnapshotKind,
    payload_json: &str,
) -> Result<SessionSnapshot> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    validate_json(payload_json, "payload_json")?;
    let payload_json = payload_json.to_owned();

    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        let session = load_session_for_owner_conn(&tx, session_id, &owner)?;
        let now = now_ms()?;
        let snapshot = SessionSnapshot {
            snapshot_id: Uuid::new_v4(),
            session_id,
            document_revision: session.document_revision,
            kind,
            payload_json,
            immutable: true,
            created_at_ms: now,
        };
        tx.execute(
            "INSERT INTO reading_session_snapshots(\
                snapshot_id, session_id, document_revision, kind, payload_json, immutable, created_at_ms\
             ) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
            params![
                snapshot.snapshot_id.to_string(),
                snapshot.session_id.to_string(),
                &snapshot.document_revision,
                snapshot.kind.as_str(),
                &snapshot.payload_json,
                snapshot.created_at_ms,
            ],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(snapshot)
    })
}

pub fn list_snapshots(
    db: &Db,
    session_id: SessionId,
    owner: &str,
    document_revision: Option<&str>,
) -> Result<Vec<SessionSnapshot>> {
    let owner = require_non_empty(owner, "owner")?.to_owned();
    let document_revision = match document_revision {
        Some(rev) => Some(require_non_empty(rev, "document_revision")?.to_owned()),
        None => None,
    };

    db.blocking_call(move |conn| {
        load_session_for_owner_conn(conn, session_id, &owner)?;
        if let Some(rev) = document_revision {
            let mut stmt = conn
                .prepare(
                    "SELECT snapshot_id, session_id, document_revision, kind, payload_json, \
                     immutable, created_at_ms \
                     FROM reading_session_snapshots \
                     WHERE session_id = ?1 AND document_revision = ?2 \
                     ORDER BY created_at_ms ASC, rowid ASC",
                )
                .map_err(db_sql_error)?;
            stmt.query_map(params![session_id.to_string(), rev], parse_snapshot_row)
                .map_err(db_sql_error)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db_sql_error)
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT snapshot_id, session_id, document_revision, kind, payload_json, \
                     immutable, created_at_ms \
                     FROM reading_session_snapshots \
                     WHERE session_id = ?1 \
                     ORDER BY created_at_ms ASC, rowid ASC",
                )
                .map_err(db_sql_error)?;
            stmt.query_map([session_id.to_string()], parse_snapshot_row)
                .map_err(db_sql_error)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db_sql_error)
        }
    })
}

pub fn save_quiz_attempt(db: &Db, record: &QuizAttemptRecord) -> Result<QuizAttemptRecord> {
    require_writable(db)?;
    require_non_empty(&record.owner, "owner")?;
    validate_json(&record.private_key_json, "private_key_json")?;
    validate_json(&record.public_items_json, "public_items_json")?;
    if let Some(ref result_json) = record.result_json {
        validate_json(result_json, "result_json")?;
    }
    let record = record.clone();
    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        load_session_for_owner_conn(&tx, record.session_id, &record.owner)?;
        let existing_owner: Option<String> = tx
            .query_row(
                "SELECT owner FROM quiz_attempts WHERE attempt_id = ?1",
                [record.attempt_id.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_sql_error)?;
        if let Some(existing) = existing_owner
            && existing != record.owner
        {
            return Err(SasooError::Forbidden(
                "Quiz attempt belongs to a different owner".into(),
            ));
        }
        tx.execute(
            "INSERT INTO quiz_attempts(\
                attempt_id, session_id, owner, version, private_key_json, public_items_json, \
                result_json, submission_id, created_at_ms, updated_at_ms\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT(attempt_id) DO UPDATE SET \
                result_json = excluded.result_json, \
                submission_id = excluded.submission_id, \
                updated_at_ms = excluded.updated_at_ms",
            params![
                record.attempt_id.to_string(),
                record.session_id.to_string(),
                &record.owner,
                record.version,
                &record.private_key_json,
                &record.public_items_json,
                &record.result_json,
                &record.submission_id,
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(record)
    })
}

pub fn list_quiz_attempts(
    db: &Db,
    session_id: SessionId,
    owner: &str,
) -> Result<Vec<QuizAttemptRecord>> {
    let owner = require_non_empty(owner, "owner")?.to_owned();
    db.blocking_call(move |conn| {
        load_session_for_owner_conn(conn, session_id, &owner)?;
        let mut stmt = conn
            .prepare(
                "SELECT attempt_id, session_id, owner, version, private_key_json, \
                 public_items_json, result_json, submission_id, created_at_ms, updated_at_ms \
                 FROM quiz_attempts \
                 WHERE session_id = ?1 AND owner = ?2 \
                 ORDER BY version ASC",
            )
            .map_err(db_sql_error)?;
        stmt.query_map(
            params![session_id.to_string(), &owner],
            parse_quiz_attempt_row,
        )
        .map_err(db_sql_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_sql_error)
    })
}

pub fn save_application_run(
    db: &Db,
    record: &ApplicationRunRecord,
) -> Result<ApplicationRunRecord> {
    require_writable(db)?;
    require_non_empty(&record.owner, "owner")?;
    require_non_empty(&record.core_ref, "core_ref")?;
    require_non_empty(&record.kind, "kind")?;
    require_non_empty(&record.status, "status")?;
    validate_json(&record.spec_json, "spec_json")?;
    validate_json(&record.evidence_json, "evidence_json")?;
    let record = record.clone();

    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;
        load_session_for_owner_conn(&tx, record.session_id, &record.owner)?;
        let existing_owner: Option<String> = tx
            .query_row(
                "SELECT owner FROM application_runs WHERE run_id = ?1",
                [record.run_id.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_sql_error)?;
        if let Some(existing) = existing_owner
            && existing != record.owner
        {
            return Err(SasooError::Forbidden(
                "Application run belongs to a different owner".into(),
            ));
        }
        tx.execute(
            "INSERT INTO application_runs(\
                run_id, session_id, owner, core_ref, kind, spec_json, evidence_json, \
                status, artifact_hash, created_at_ms, updated_at_ms\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT(run_id) DO UPDATE SET \
                spec_json = excluded.spec_json, \
                evidence_json = excluded.evidence_json, \
                status = excluded.status, \
                artifact_hash = excluded.artifact_hash, \
                updated_at_ms = excluded.updated_at_ms",
            params![
                record.run_id.to_string(),
                record.session_id.to_string(),
                &record.owner,
                &record.core_ref,
                &record.kind,
                &record.spec_json,
                &record.evidence_json,
                &record.status,
                &record.artifact_hash,
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(record)
    })
}

pub fn list_application_runs(
    db: &Db,
    session_id: SessionId,
    owner: &str,
) -> Result<Vec<ApplicationRunRecord>> {
    let owner = require_non_empty(owner, "owner")?.to_owned();
    db.blocking_call(move |conn| {
        load_session_for_owner_conn(conn, session_id, &owner)?;
        let mut stmt = conn
            .prepare(
                "SELECT run_id, session_id, owner, core_ref, kind, spec_json, evidence_json, \
                 status, artifact_hash, created_at_ms, updated_at_ms \
                 FROM application_runs \
                 WHERE session_id = ?1 AND owner = ?2 \
                 ORDER BY created_at_ms ASC, rowid ASC",
            )
            .map_err(db_sql_error)?;
        stmt.query_map(
            params![session_id.to_string(), &owner],
            parse_application_run_row,
        )
        .map_err(db_sql_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_sql_error)
    })
}

pub fn list_sessions_for_paper(db: &Db, paper_id: i64, owner: &str) -> Result<Vec<ReadingSession>> {
    let owner = require_non_empty(owner, "owner")?.to_owned();
    db.blocking_call(move |conn| {
        let mut stmt = conn
            .prepare(
                "SELECT session_id, owner, paper_id, provider_profile, policy_version, \
                 document_revision, state, revision, profile_json, override_json, \
                 reader_plan_json, core_ref, usage_unknown, last_error, active_worker_id, \
                 created_at_ms, updated_at_ms \
                 FROM reading_sessions \
                 WHERE paper_id = ?1 AND owner = ?2 \
                 ORDER BY updated_at_ms DESC, rowid DESC",
            )
            .map_err(db_sql_error)?;
        stmt.query_map(params![paper_id, &owner], parse_session_row)
            .map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_sql_error)
    })
}

/// Persists `profile_json` for a reading session idempotently by `(owner, request_id)` and
/// optionally advances `Skimmed -> Screened` in the same immediate transaction.
#[allow(clippy::too_many_arguments)]
pub fn save_profile_json_idempotent(
    db: &Db,
    id: SessionId,
    owner: &str,
    request_id: &str,
    action: &str,
    expected_revision: u64,
    profile_json: &str,
    advance_to_screened: bool,
) -> Result<IdempotentTransitionOutcome> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    let request_id = require_non_empty(request_id, "request_id")?.to_owned();
    let action = require_non_empty(action, "action")?.to_owned();
    validate_json(profile_json, "profile_json")?;
    let profile_json = profile_json.to_owned();

    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;

        let existing: Option<(String, String, String)> = tx
            .query_row(
                "SELECT session_id, action, response_json \
                 FROM reading_session_requests \
                 WHERE owner = ?1 AND request_id = ?2",
                params![&owner, &request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db_sql_error)?;
        if let Some((stored_session_id, stored_action, response_json)) = existing {
            if stored_session_id != id.to_string() || stored_action != action {
                return Err(SasooError::Conflict(
                    "request_id was already used for a different session or action".into(),
                ));
            }
            let session: ReadingSession = serde_json::from_str(&response_json).map_err(|_| {
                SasooError::Internal("Stored idempotent response JSON is invalid".into())
            })?;
            tx.commit().map_err(db_sql_error)?;
            return Ok(IdempotentTransitionOutcome {
                session,
                replayed: true,
                response_json,
            });
        }

        let current = load_session_for_owner_conn(&tx, id, &owner)?;
        if current.revision != expected_revision {
            return Err(SasooError::Conflict(format!(
                "Stale session revision: expected {expected_revision}, actual {}",
                current.revision
            )));
        }
        let next_state = if advance_to_screened {
            match current.state {
                SessionState::Skimmed | SessionState::Screened => SessionState::Screened,
                other => {
                    return Err(SasooError::Conflict(format!(
                        "Cannot save screening profile while session is in state {other}"
                    )));
                }
            }
        } else {
            current.state
        };

        let now = now_ms()?;
        let next_revision = current
            .revision
            .checked_add(1)
            .ok_or_else(|| SasooError::Internal("Session revision overflow".into()))?;
        let next_revision_i64 = i64::try_from(next_revision)
            .map_err(|_| SasooError::Internal("Session revision exceeds SQLite range".into()))?;
        let expected_revision_i64 = i64::try_from(expected_revision)
            .map_err(|_| SasooError::Internal("Expected revision exceeds SQLite range".into()))?;

        let mut next = current;
        next.state = next_state;
        next.revision = next_revision;
        next.profile_json = Some(profile_json);
        next.last_error = None;
        next.updated_at_ms = now;

        let changed = tx
            .execute(
                "UPDATE reading_sessions \
                 SET state = ?1, revision = ?2, profile_json = ?3, last_error = NULL, updated_at_ms = ?4 \
                 WHERE session_id = ?5 AND revision = ?6",
                params![
                    next.state.as_str(),
                    next_revision_i64,
                    &next.profile_json,
                    next.updated_at_ms,
                    next.session_id.to_string(),
                    expected_revision_i64,
                ],
            )
            .map_err(db_sql_error)?;
        if changed != 1 {
            return Err(SasooError::Conflict(
                "Reading session revision changed concurrently".into(),
            ));
        }

        let response_json = serde_json::to_string(&next).map_err(|_| {
            SasooError::Internal("Failed to serialize reading session response".into())
        })?;
        tx.execute(
            "INSERT INTO reading_session_requests(\
                owner, request_id, session_id, action, response_json, created_at_ms\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![&owner, &request_id, id.to_string(), &action, &response_json, now],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(IdempotentTransitionOutcome {
            session: next,
            replayed: false,
            response_json,
        })
    })
}

/// Persists a user's classification override separately from the original `profile_json`
/// and invalidates downstream plans (`reader_plan_json`, `core_ref`), returning to `Screened`
/// when the session was already beyond `Screened` (except while actively `Analyzing`).
pub fn save_override_json_idempotent(
    db: &Db,
    id: SessionId,
    owner: &str,
    request_id: &str,
    expected_revision: u64,
    override_json: &str,
) -> Result<IdempotentTransitionOutcome> {
    require_writable(db)?;
    let owner = require_non_empty(owner, "owner")?.to_owned();
    let request_id = require_non_empty(request_id, "request_id")?.to_owned();
    validate_json(override_json, "override_json")?;
    let override_json = override_json.to_owned();

    db.blocking_call(move |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_sql_error)?;

        let existing: Option<(String, String, String)> = tx
            .query_row(
                "SELECT session_id, action, response_json \
                 FROM reading_session_requests \
                 WHERE owner = ?1 AND request_id = ?2",
                params![&owner, &request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db_sql_error)?;
        if let Some((stored_session_id, stored_action, response_json)) = existing {
            if stored_session_id != id.to_string() || stored_action != "override" {
                return Err(SasooError::Conflict(
                    "request_id was already used for a different session or action".into(),
                ));
            }
            let session: ReadingSession = serde_json::from_str(&response_json).map_err(|_| {
                SasooError::Internal("Stored idempotent response JSON is invalid".into())
            })?;
            tx.commit().map_err(db_sql_error)?;
            return Ok(IdempotentTransitionOutcome {
                session,
                replayed: true,
                response_json,
            });
        }

        let current = load_session_for_owner_conn(&tx, id, &owner)?;
        if current.state == SessionState::Analyzing {
            return Err(SasooError::Conflict(
                "Cannot override classification while analysis is actively running".into(),
            ));
        }
        if current.revision != expected_revision {
            return Err(SasooError::Conflict(format!(
                "Stale session revision: expected {expected_revision}, actual {}",
                current.revision
            )));
        }

        let now = now_ms()?;
        let next_revision = current
            .revision
            .checked_add(1)
            .ok_or_else(|| SasooError::Internal("Session revision overflow".into()))?;
        let next_revision_i64 = i64::try_from(next_revision)
            .map_err(|_| SasooError::Internal("Session revision exceeds SQLite range".into()))?;
        let expected_revision_i64 = i64::try_from(expected_revision)
            .map_err(|_| SasooError::Internal("Expected revision exceeds SQLite range".into()))?;

        let mut next = current;
        next.revision = next_revision;
        next.override_json = Some(override_json);
        // Preserve original profile_json; invalidate downstream plans only.
        next.reader_plan_json = None;
        next.core_ref = None;
        if matches!(
            next.state,
            SessionState::QuizReady | SessionState::ReaderReady | SessionState::Published
        ) {
            next.state = SessionState::Screened;
        }
        next.updated_at_ms = now;

        let changed = tx
            .execute(
                "UPDATE reading_sessions \
                 SET state = ?1, revision = ?2, override_json = ?3, reader_plan_json = NULL, \
                     core_ref = NULL, updated_at_ms = ?4 \
                 WHERE session_id = ?5 AND revision = ?6",
                params![
                    next.state.as_str(),
                    next_revision_i64,
                    &next.override_json,
                    next.updated_at_ms,
                    next.session_id.to_string(),
                    expected_revision_i64,
                ],
            )
            .map_err(db_sql_error)?;
        if changed != 1 {
            return Err(SasooError::Conflict(
                "Reading session revision changed concurrently".into(),
            ));
        }

        let response_json = serde_json::to_string(&next).map_err(|_| {
            SasooError::Internal("Failed to serialize reading session response".into())
        })?;
        tx.execute(
            "INSERT INTO reading_session_requests(\
                owner, request_id, session_id, action, response_json, created_at_ms\
             ) VALUES (?1, ?2, ?3, 'override', ?4, ?5)",
            params![&owner, &request_id, id.to_string(), &response_json, now],
        )
        .map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(IdempotentTransitionOutcome {
            session: next,
            replayed: false,
            response_json,
        })
    })
}
