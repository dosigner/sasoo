-- Additive reading sessions schema (no runtime_ or idx_runtime_ prefixes).
CREATE TABLE IF NOT EXISTS reading_sessions (
    session_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    paper_id INTEGER NOT NULL,
    provider_profile TEXT NOT NULL,
    policy_version TEXT NOT NULL,
    document_revision TEXT NOT NULL,
    state TEXT NOT NULL,
    revision INTEGER NOT NULL,
    profile_json TEXT,
    override_json TEXT,
    reader_plan_json TEXT,
    core_ref TEXT,
    usage_unknown INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    active_worker_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS reading_session_requests (
    owner TEXT NOT NULL,
    request_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    action TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (owner, request_id)
);

CREATE TABLE IF NOT EXISTS quiz_attempts (
    attempt_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    owner TEXT NOT NULL,
    version INTEGER NOT NULL,
    private_key_json TEXT NOT NULL,
    public_items_json TEXT NOT NULL,
    result_json TEXT,
    submission_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(session_id, version)
);

CREATE TABLE IF NOT EXISTS application_runs (
    run_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    owner TEXT NOT NULL,
    core_ref TEXT NOT NULL,
    kind TEXT NOT NULL,
    spec_json TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    status TEXT NOT NULL,
    artifact_hash TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS reading_session_reservations (
    reservation_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    owner TEXT NOT NULL,
    stage TEXT NOT NULL,
    request_id TEXT NOT NULL,
    estimated_usd TEXT NOT NULL,
    status TEXT NOT NULL,
    worker_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(owner, request_id)
);

CREATE TABLE IF NOT EXISTS reading_session_snapshots (
    snapshot_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    document_revision TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    immutable INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_reading_sessions_owner_paper
    ON reading_sessions(owner, paper_id, updated_at_ms);
CREATE INDEX IF NOT EXISTS idx_quiz_attempts_session
    ON quiz_attempts(session_id, version);
CREATE INDEX IF NOT EXISTS idx_reading_snapshots_session_rev
    ON reading_session_snapshots(session_id, document_revision, kind);
CREATE INDEX IF NOT EXISTS idx_reading_reservations_session_status
    ON reading_session_reservations(session_id, status);
CREATE INDEX IF NOT EXISTS idx_application_runs_session
    ON application_runs(session_id, kind, created_at_ms);
