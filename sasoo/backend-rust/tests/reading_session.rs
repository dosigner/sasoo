use rusqlite::Connection;
use sasoo_backend::{
    error::SasooError,
    runtime::{
        accept::validate_session_for_deep_run,
        publish::{AnalysisPublisher, publish_session_core_fenced},
        recovery::recover_owner,
    },
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{
            create_backup, ensure_reading_sessions_schema, inspect_schema, migrate_owned_db,
            migrate_reading_sessions,
        },
        paths::RuntimePaths,
        reading_sessions::{
            ApplicationRunRecord, Event, NewReadingSession, QuizAttemptRecord, SessionId,
            SessionState, SnapshotKind, create_session, get_session, list_application_runs,
            list_quiz_attempts, list_reservations, list_snapshots, publish_if_fenced,
            record_snapshot, release_reservation, reserve_stage_once, save_application_run,
            save_quiz_attempt, transition, transition_for_owner, transition_idempotent,
        },
    },
    types::PaperId,
};
use std::{
    sync::{Arc, Barrier},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;

fn legacy_runtime_fixture() -> (TempDir, RuntimePaths, Db) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        b"synthetic-only\n",
    )
    .unwrap();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.join("library"),
        library_root: root.join("library"),
        library_search_roots: vec![root.join("library")],
        owner_lock_path: root.join("sasoo-runtime-owner.lock"),
    };
    let conn = Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    conn.execute(
        "INSERT INTO papers(id,title,folder_name,authors,status) VALUES(8,'Wavefront Paper','paper-8',NULL,'completed')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('gemini_api_key','enc:v1:fixture')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO analysis_results(id,paper_id,phase,result,cost_usd,created_at) VALUES(10,8,'recipe','{\"ok\":true}',1.25,'2026-12-20')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(8,'completed',1,1)",
        [],
    )
    .unwrap();
    drop(conn);

    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before-runtime.sqlite")).unwrap();
    let report = migrate_owned_db(&db, &backup).unwrap();
    assert_eq!(report.revision, 1);
    (dir, paths, db)
}

// The SQLite thread releases the owner lock shortly after the last handle drops.
fn reopen(paths: &RuntimePaths) -> Db {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match open_db(paths, DbAccess::ServerOwner) {
            Ok(db) => return db,
            Err(SasooError::Conflict(_)) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(error) => panic!("owner database did not reopen: {error}"),
        }
    }
}

fn migrated_fixture() -> (TempDir, RuntimePaths, Db) {
    let (dir, paths, db) = legacy_runtime_fixture();
    ensure_reading_sessions_schema(&db).unwrap();
    (dir, paths, db)
}

fn new_session(owner: &str, paper_id: i64, doc_rev: &str) -> NewReadingSession {
    NewReadingSession {
        owner: owner.to_owned(),
        paper_id,
        provider_profile: "neon_v1".to_owned(),
        policy_version: "reading-policy-v1".to_owned(),
        document_revision: doc_rev.to_owned(),
    }
}

#[test]
fn additive_migration_is_idempotent_preserves_legacy_rows_and_runtime_schema() {
    let (dir, paths, db) = legacy_runtime_fixture();

    let backup_1 = create_backup(&db, &dir.path().join("before-0003-first.sqlite")).unwrap();
    let report_1 = migrate_reading_sessions(&db, &backup_1).unwrap();
    assert_eq!(report_1.legacy_rows_changed, 0);

    let backup_2 = create_backup(&db, &dir.path().join("before-0003-second.sqlite")).unwrap();
    let report_2 = migrate_reading_sessions(&db, &backup_2).unwrap();
    assert_eq!(report_2.legacy_rows_changed, 0);
    assert_eq!(report_1.revision, report_2.revision);

    // runtime_server_state.schema_revision must remain untouched at 1, and validate_runtime_schema must still pass.
    assert_eq!(inspect_schema(&db).unwrap().runtime_revision, Some(1));
    let backup_3 = create_backup(&db, &dir.path().join("verify-runtime.sqlite")).unwrap();
    let verify_runtime = migrate_owned_db(&db, &backup_3).unwrap();
    assert_eq!(verify_runtime.revision, 1);
    assert_eq!(verify_runtime.legacy_rows_changed, 0);

    // Legacy rows remain intact.
    let conn = Connection::open(&paths.db_path).unwrap();
    let paper: (String, Option<String>, String) = conn
        .query_row(
            "SELECT title, authors, status FROM papers WHERE id=8",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(paper, ("Wavefront Paper".into(), None, "completed".into()));
    let setting: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key='gemini_api_key'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(setting, "enc:v1:fixture");
    let cost: f64 = conn
        .query_row(
            "SELECT cost_usd FROM analysis_results WHERE id=10",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!((cost - 1.25).abs() < 1e-9);

    // All 6 reading session tables exist and none use runtime_ / idx_runtime_ prefixes.
    for table in [
        "reading_sessions",
        "reading_session_requests",
        "quiz_attempts",
        "application_runs",
        "reading_session_reservations",
        "reading_session_snapshots",
    ] {
        assert!(!table.starts_with("runtime_"));
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists, "missing table {table}");
    }
}

#[test]
fn restart_recovery_releases_stale_reservations_and_recovers_analyzing_session() {
    let (dir, paths, db) = migrated_fixture();
    let spool = dir.path().join("spool");
    std::fs::create_dir_all(&spool).unwrap();

    // First run publishes core-v1 and records immutable snapshots.
    let s0 = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();
    let s1 = transition(&db, s0.session_id, s0.revision, Event::ScreenCompleted).unwrap();
    let s2 = transition(&db, s1.session_id, s1.revision, Event::QuizPrepared).unwrap();
    let quiz_snap = record_snapshot(
        &db,
        s2.session_id,
        "owner-a",
        SnapshotKind::QuizWait,
        r#"{"stage":"quiz_wait","items":5}"#,
    )
    .unwrap();
    let s3 = transition(&db, s2.session_id, s2.revision, Event::ReaderReady).unwrap();
    let deep_snap = record_snapshot(
        &db,
        s3.session_id,
        "owner-a",
        SnapshotKind::DeepRun,
        r#"{"stage":"deep_run","model":"gemini-4-neon"}"#,
    )
    .unwrap();
    let s4 = transition(
        &db,
        s3.session_id,
        s3.revision,
        Event::StartAnalyzing {
            worker_id: "worker-1".into(),
        },
    )
    .unwrap();
    let s5 = publish_if_fenced(
        &db,
        s4.session_id,
        "owner-a",
        s4.revision,
        "worker-1",
        "core-v1",
    )
    .unwrap();
    assert_eq!(s5.state, SessionState::Published);
    assert_eq!(s5.core_ref.as_deref(), Some("core-v1"));

    // Start a second analysis that crashes mid-flight while holding a reservation.
    let s6 = transition(&db, s5.session_id, s5.revision, Event::ReaderReady).unwrap();
    let s7 = transition(
        &db,
        s6.session_id,
        s6.revision,
        Event::StartAnalyzing {
            worker_id: "crashed-worker-2".into(),
        },
    )
    .unwrap();
    assert_eq!(s7.state, SessionState::Analyzing);
    let res = reserve_stage_once(
        &db,
        s7.session_id,
        "owner-a",
        "core",
        "req-crash-core",
        "0.0603",
        Some("crashed-worker-2"),
    )
    .unwrap();
    assert!(res.newly_reserved);
    assert_eq!(res.reservation.status, "reserved");

    // Simulate process restart by dropping old ServerOwner handle and opening a fresh one.
    drop(db);
    let restarted_db = reopen(&paths);
    let report = recover_owner(&restarted_db, &spool).unwrap();
    assert_eq!(report.recovered_sessions, 1);
    assert_eq!(report.released_reservations, 1);

    let recovered = get_session(&restarted_db, s7.session_id, "owner-a").unwrap();
    assert_eq!(recovered.state, SessionState::ReaderReady);
    assert_eq!(recovered.active_worker_id, None);
    assert_eq!(
        recovered.last_error.as_deref(),
        Some("recovered_after_restart")
    );
    assert_eq!(recovered.core_ref.as_deref(), Some("core-v1"));
    assert!(recovered.revision > s7.revision);

    let reservations = list_reservations(&restarted_db, s7.session_id, "owner-a").unwrap();
    assert_eq!(reservations.len(), 1);
    assert_eq!(reservations[0].status, "released_recovery");

    let snaps = list_snapshots(&restarted_db, s7.session_id, "owner-a", Some("doc-rev-1")).unwrap();
    assert_eq!(snaps.len(), 2);
    assert_eq!(snaps[0].snapshot_id, quiz_snap.snapshot_id);
    assert_eq!(snaps[1].snapshot_id, deep_snap.snapshot_id);

    // Crashed worker waking up late must be fenced out.
    let late = publish_if_fenced(
        &restarted_db,
        s7.session_id,
        "owner-a",
        s7.revision,
        "crashed-worker-2",
        "core-v2-stale",
    );
    assert!(matches!(late, Err(SasooError::FenceLost(_))));
    assert_eq!(
        get_session(&restarted_db, s7.session_id, "owner-a")
            .unwrap()
            .core_ref
            .as_deref(),
        Some("core-v1")
    );
}

#[test]
fn recover_owner_is_noop_when_reading_sessions_table_does_not_exist() {
    let (dir, paths, db) = legacy_runtime_fixture();
    let spool = dir.path().join("spool");
    std::fs::create_dir_all(&spool).unwrap();
    drop(db);

    let restarted = reopen(&paths);
    let report = recover_owner(&restarted, &spool).unwrap();
    assert_eq!(report.recovered_sessions, 0);
    assert_eq!(report.released_reservations, 0);
}

#[test]
fn concurrent_submissions_against_same_revision_allow_exactly_one_and_conflict_others() {
    let (_dir, _paths, db) = migrated_fixture();
    let created = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();
    let peer = db.owner_peer().unwrap();
    let barrier = Arc::new(Barrier::new(2));

    let h1 = {
        let db = db.clone();
        let barrier = barrier.clone();
        let id = created.session_id;
        let rev = created.revision;
        std::thread::spawn(move || {
            barrier.wait();
            transition(&db, id, rev, Event::ScreenCompleted)
        })
    };
    let h2 = {
        let barrier = barrier.clone();
        let id = created.session_id;
        let rev = created.revision;
        std::thread::spawn(move || {
            barrier.wait();
            transition(&peer, id, rev, Event::ScreenCompleted)
        })
    };

    let results = [h1.join().unwrap(), h2.join().unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(SasooError::Conflict(_))))
            .count(),
        1
    );

    let current = get_session(&db, created.session_id, "owner-a").unwrap();
    assert_eq!(current.state, SessionState::Screened);
    assert_eq!(current.revision, created.revision + 1);

    // Explicit stale revision check also fails with Conflict.
    assert!(matches!(
        transition(&db, created.session_id, created.revision, Event::SkipQuiz),
        Err(SasooError::Conflict(_))
    ));
}

#[test]
fn duplicate_owner_request_id_is_idempotent_with_zero_double_transition_or_reservation() {
    let (_dir, _paths, db) = migrated_fixture();
    let s_a = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();
    let s_b = create_session(&db, new_session("owner-b", 8, "doc-rev-1")).unwrap();

    // First idempotent transition advances revision 1 -> 2.
    let first = transition_idempotent(
        &db,
        s_a.session_id,
        "owner-a",
        "req-screen-1",
        "screen",
        s_a.revision,
        Event::ScreenCompleted,
    )
    .unwrap();
    assert!(!first.replayed);
    assert_eq!(first.session.state, SessionState::Screened);
    assert_eq!(first.session.revision, 2);

    // Duplicate request_id for same owner replays stored response with zero double transition.
    let second = transition_idempotent(
        &db,
        s_a.session_id,
        "owner-a",
        "req-screen-1",
        "screen",
        s_a.revision,
        Event::ScreenCompleted,
    )
    .unwrap();
    assert!(second.replayed);
    assert_eq!(second.response_json, first.response_json);
    assert_eq!(second.session, first.session);
    assert_eq!(
        get_session(&db, s_a.session_id, "owner-a")
            .unwrap()
            .revision,
        2
    );

    // Different owner using the exact same request_id is isolated and succeeds independently.
    let other_owner = transition_idempotent(
        &db,
        s_b.session_id,
        "owner-b",
        "req-screen-1",
        "screen",
        s_b.revision,
        Event::ScreenCompleted,
    )
    .unwrap();
    assert!(!other_owner.replayed);
    assert_eq!(other_owner.session.session_id, s_b.session_id);
    assert_eq!(other_owner.session.state, SessionState::Screened);

    // Duplicate reservation with same (owner, request_id) produces 0 double reservations.
    let r1 = reserve_stage_once(
        &db,
        s_a.session_id,
        "owner-a",
        "screen",
        "req-res-1",
        "0.0150",
        None,
    )
    .unwrap();
    assert!(r1.newly_reserved);
    let r2 = reserve_stage_once(
        &db,
        s_a.session_id,
        "owner-a",
        "screen",
        "req-res-1",
        "0.0150",
        None,
    )
    .unwrap();
    assert!(!r2.newly_reserved);
    assert_eq!(r2.reservation.reservation_id, r1.reservation.reservation_id);
    assert_eq!(
        list_reservations(&db, s_a.session_id, "owner-a")
            .unwrap()
            .len(),
        1
    );

    // Different owner with same reservation request_id is isolated.
    let r_other = reserve_stage_once(
        &db,
        s_b.session_id,
        "owner-b",
        "screen",
        "req-res-1",
        "0.0150",
        None,
    )
    .unwrap();
    assert!(r_other.newly_reserved);
    assert_ne!(
        r_other.reservation.reservation_id,
        r1.reservation.reservation_id
    );

    // Release reservation cleanly.
    let settled =
        release_reservation(&db, r1.reservation.reservation_id, "owner-a", "settled").unwrap();
    assert_eq!(settled.status, "settled");
}

#[test]
fn cross_owner_access_and_mutations_are_rejected_with_forbidden() {
    let (_dir, _paths, db) = migrated_fixture();
    let session = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();

    assert!(matches!(
        get_session(&db, session.session_id, "owner-b"),
        Err(SasooError::Forbidden(_))
    ));
    assert!(matches!(
        transition_for_owner(
            &db,
            session.session_id,
            "owner-b",
            session.revision,
            Event::ScreenCompleted
        ),
        Err(SasooError::Forbidden(_))
    ));
    assert!(matches!(
        record_snapshot(
            &db,
            session.session_id,
            "owner-b",
            SnapshotKind::QuizWait,
            "{}"
        ),
        Err(SasooError::Forbidden(_))
    ));
    assert!(matches!(
        list_snapshots(&db, session.session_id, "owner-b", None),
        Err(SasooError::Forbidden(_))
    ));
    assert!(matches!(
        reserve_stage_once(
            &db,
            session.session_id,
            "owner-b",
            "screen",
            "req-xowner",
            "0.01",
            None
        ),
        Err(SasooError::Forbidden(_))
    ));

    // Owner-a session remains completely untouched.
    let intact = get_session(&db, session.session_id, "owner-a").unwrap();
    assert_eq!(intact.state, SessionState::Skimmed);
    assert_eq!(intact.revision, 1);
}

#[test]
fn cancel_and_superseded_worker_fence_out_late_publish_and_preserve_prior_core() {
    let (_dir, _paths, db) = migrated_fixture();
    let s0 = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();

    // Cannot skip directly into Analyzing from Skimmed, Screened, or QuizReady.
    assert!(matches!(
        transition(
            &db,
            s0.session_id,
            s0.revision,
            Event::StartAnalyzing {
                worker_id: "w0".into()
            }
        ),
        Err(SasooError::Conflict(_))
    ));
    let s1 = transition(&db, s0.session_id, s0.revision, Event::ScreenCompleted).unwrap();
    assert!(matches!(
        transition(
            &db,
            s1.session_id,
            s1.revision,
            Event::StartAnalyzing {
                worker_id: "w0".into()
            }
        ),
        Err(SasooError::Conflict(_))
    ));
    assert!(matches!(
        validate_session_for_deep_run(&db, s1.session_id, "owner-a", PaperId(8), s1.revision),
        Err(SasooError::Conflict(_))
    ));

    // SkipQuiz transitions Screened -> ReaderReady directly.
    let s2 = transition(&db, s1.session_id, s1.revision, Event::SkipQuiz).unwrap();
    assert_eq!(s2.state, SessionState::ReaderReady);
    validate_session_for_deep_run(&db, s2.session_id, "owner-a", PaperId(8), s2.revision).unwrap();

    // Publish initial core-v1 with worker-1.
    let s3 = transition(
        &db,
        s2.session_id,
        s2.revision,
        Event::StartAnalyzing {
            worker_id: "worker-1".into(),
        },
    )
    .unwrap();
    let s4 = publish_session_core_fenced(
        &db,
        s3.session_id,
        "owner-a",
        s3.revision,
        "worker-1",
        "core-v1",
    )
    .unwrap();
    assert_eq!(s4.state, SessionState::Published);
    assert_eq!(s4.core_ref.as_deref(), Some("core-v1"));

    // Start a re-analysis with worker-2, then cancel it.
    let s5 = transition(&db, s4.session_id, s4.revision, Event::ReaderReady).unwrap();
    let s6 = transition(
        &db,
        s5.session_id,
        s5.revision,
        Event::StartAnalyzing {
            worker_id: "worker-2".into(),
        },
    )
    .unwrap();
    let res = reserve_stage_once(
        &db,
        s6.session_id,
        "owner-a",
        "core",
        "req-run-2",
        "0.0603",
        Some("worker-2"),
    )
    .unwrap();
    assert!(res.newly_reserved);

    // Wrong worker cannot publish even while Analyzing.
    assert!(matches!(
        publish_if_fenced(
            &db,
            s6.session_id,
            "owner-a",
            s6.revision,
            "wrong-worker",
            "core-bad"
        ),
        Err(SasooError::FenceLost(_))
    ));

    // Cancel transitions Analyzing -> Cancelled, releasing active reservation while preserving core-v1.
    let cancelled = transition(&db, s6.session_id, s6.revision, Event::Cancel).unwrap();
    assert_eq!(cancelled.state, SessionState::Cancelled);
    assert_eq!(cancelled.active_worker_id, None);
    assert_eq!(cancelled.core_ref.as_deref(), Some("core-v1"));
    assert_eq!(
        list_reservations(&db, s6.session_id, "owner-a").unwrap()[0].status,
        "released_cancel"
    );

    // Late worker-2 response after cancel is rejected with FenceLost, preserving Cancelled & core-v1.
    assert!(matches!(
        publish_if_fenced(
            &db,
            s6.session_id,
            "owner-a",
            s6.revision,
            "worker-2",
            "core-v2-late"
        ),
        Err(SasooError::FenceLost(_))
    ));
    let after_late = get_session(&db, s6.session_id, "owner-a").unwrap();
    assert_eq!(after_late.state, SessionState::Cancelled);
    assert_eq!(after_late.core_ref.as_deref(), Some("core-v1"));
}

#[test]
fn quiz_wait_and_deep_run_snapshots_are_separate_and_immutable_and_app_runs_persist() {
    let (_dir, _paths, db) = migrated_fixture();
    let s0 = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();
    let s1 = transition(&db, s0.session_id, s0.revision, Event::ScreenCompleted).unwrap();
    let s2 = transition(&db, s1.session_id, s1.revision, Event::QuizPrepared).unwrap();

    // QuizReady cannot jump straight to Analyzing.
    assert!(matches!(
        transition(
            &db,
            s2.session_id,
            s2.revision,
            Event::StartAnalyzing {
                worker_id: "w1".into()
            }
        ),
        Err(SasooError::Conflict(_))
    ));

    let quiz_wait = record_snapshot(
        &db,
        s2.session_id,
        "owner-a",
        SnapshotKind::QuizWait,
        r#"{"questions":5,"policy":"neon_v1"}"#,
    )
    .unwrap();
    let s3 = transition(&db, s2.session_id, s2.revision, Event::ReaderReady).unwrap();
    let deep_run = record_snapshot(
        &db,
        s3.session_id,
        "owner-a",
        SnapshotKind::DeepRun,
        r#"{"strategy":"deep_dive","budget_usd":"0.50"}"#,
    )
    .unwrap();

    assert_ne!(quiz_wait.snapshot_id, deep_run.snapshot_id);
    assert_eq!(quiz_wait.kind, SnapshotKind::QuizWait);
    assert_eq!(deep_run.kind, SnapshotKind::DeepRun);
    assert!(quiz_wait.immutable);
    assert!(deep_run.immutable);

    let all = list_snapshots(&db, s3.session_id, "owner-a", None).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].kind, SnapshotKind::QuizWait);
    assert_eq!(all[0].payload_json, r#"{"questions":5,"policy":"neon_v1"}"#);
    assert_eq!(all[1].kind, SnapshotKind::DeepRun);
    assert_eq!(
        all[1].payload_json,
        r#"{"strategy":"deep_dive","budget_usd":"0.50"}"#
    );

    // Application runs persist cleanly for T09/T10.
    let run = ApplicationRunRecord {
        run_id: Uuid::new_v4(),
        session_id: s3.session_id,
        owner: "owner-a".into(),
        core_ref: "core-v1".into(),
        kind: "simulate".into(),
        spec_json: r#"{"solver":"single_slit"}"#.into(),
        evidence_json: r#"{"status":"planned"}"#.into(),
        status: "planned".into(),
        artifact_hash: None,
        created_at_ms: 100,
        updated_at_ms: 100,
    };
    save_application_run(&db, &run).unwrap();
    let runs = list_application_runs(&db, s3.session_id, "owner-a").unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, run.run_id);
    assert_eq!(runs[0].kind, "simulate");
}

#[test]
fn document_revision_update_preserves_previous_snapshots_without_mixing_versions() {
    let (_dir, _paths, db) = migrated_fixture();
    let s0 = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();
    let s1 = transition(&db, s0.session_id, s0.revision, Event::ScreenCompleted).unwrap();
    let s2 = transition(&db, s1.session_id, s1.revision, Event::SkipQuiz).unwrap();
    let rev1_snap = record_snapshot(
        &db,
        s2.session_id,
        "owner-a",
        SnapshotKind::DeepRun,
        r#"{"doc_rev":"doc-rev-1","summary":"v1"}"#,
    )
    .unwrap();
    let s3 = transition(
        &db,
        s2.session_id,
        s2.revision,
        Event::StartAnalyzing {
            worker_id: "w1".into(),
        },
    )
    .unwrap();
    let s4 = publish_if_fenced(
        &db,
        s3.session_id,
        "owner-a",
        s3.revision,
        "w1",
        "core-rev1",
    )
    .unwrap();
    assert_eq!(s4.core_ref.as_deref(), Some("core-rev1"));

    // Updating to doc-rev-2 resets live session to Skimmed with cleared core_ref, preserving doc-rev-1 snapshots.
    let s5 = transition(
        &db,
        s4.session_id,
        s4.revision,
        Event::NewDocumentRevision {
            document_revision: "doc-rev-2".into(),
        },
    )
    .unwrap();
    assert_eq!(s5.state, SessionState::Skimmed);
    assert_eq!(s5.document_revision, "doc-rev-2");
    assert_eq!(s5.core_ref, None);

    let rev2_snap = record_snapshot(
        &db,
        s5.session_id,
        "owner-a",
        SnapshotKind::QuizWait,
        r#"{"doc_rev":"doc-rev-2","summary":"v2"}"#,
    )
    .unwrap();

    let rev1_list = list_snapshots(&db, s5.session_id, "owner-a", Some("doc-rev-1")).unwrap();
    assert_eq!(rev1_list.len(), 1);
    assert_eq!(rev1_list[0].snapshot_id, rev1_snap.snapshot_id);
    assert_eq!(rev1_list[0].document_revision, "doc-rev-1");
    assert_eq!(
        rev1_list[0].payload_json,
        r#"{"doc_rev":"doc-rev-1","summary":"v1"}"#
    );

    let rev2_list = list_snapshots(&db, s5.session_id, "owner-a", Some("doc-rev-2")).unwrap();
    assert_eq!(rev2_list.len(), 1);
    assert_eq!(rev2_list[0].snapshot_id, rev2_snap.snapshot_id);
    assert_eq!(rev2_list[0].document_revision, "doc-rev-2");

    // Non-existent session id returns NotFound.
    assert!(matches!(
        get_session(&db, SessionId(Uuid::new_v4()), "owner-a"),
        Err(SasooError::NotFound(_))
    ));
}

#[test]
fn analysis_publisher_fences_reading_session_core_against_owner_change_and_quiescing() {
    let (dir, paths, db) = migrated_fixture();
    let runtime_owner: String = db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton = 1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    let worker_id = Uuid::new_v4();
    let worker_db = open_db(&paths, DbAccess::Worker).unwrap();
    let publisher = AnalysisPublisher::open(
        worker_db,
        dir.path().join("artifacts"),
        runtime_owner,
        worker_id,
    )
    .unwrap();

    let s0 = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();
    let s1 = transition(&db, s0.session_id, s0.revision, Event::ScreenCompleted).unwrap();
    let s2 = transition(&db, s1.session_id, s1.revision, Event::SkipQuiz).unwrap();
    let s3 = transition(
        &db,
        s2.session_id,
        s2.revision,
        Event::StartAnalyzing {
            worker_id: worker_id.to_string(),
        },
    )
    .unwrap();
    let s4 = publisher
        .publish_reading_session_core(s3.session_id, "owner-a", s3.revision, "core-pub-1")
        .unwrap();
    assert_eq!(s4.state, SessionState::Published);
    assert_eq!(s4.core_ref.as_deref(), Some("core-pub-1"));

    // Start another run and set runtime_server_state.quiescing = 1: publisher must lose fence.
    let s5 = transition(&db, s4.session_id, s4.revision, Event::ReaderReady).unwrap();
    let s6 = transition(
        &db,
        s5.session_id,
        s5.revision,
        Event::StartAnalyzing {
            worker_id: worker_id.to_string(),
        },
    )
    .unwrap();
    db.blocking_call(|c| {
        c.execute(
            "UPDATE runtime_server_state SET quiescing = 1 WHERE singleton = 1",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    assert!(matches!(
        publisher.publish_reading_session_core(s6.session_id, "owner-a", s6.revision, "core-pub-2"),
        Err(SasooError::FenceLost(_))
    ));
    let preserved = get_session(&db, s6.session_id, "owner-a").unwrap();
    assert_eq!(preserved.state, SessionState::Analyzing);
    assert_eq!(preserved.core_ref.as_deref(), Some("core-pub-1"));
}

#[test]
fn quiz_attempts_and_error_states_persist_and_enforce_owner_boundaries() {
    let (_dir, _paths, db) = migrated_fixture();
    let s0 = create_session(&db, new_session("owner-a", 8, "doc-rev-1")).unwrap();
    let s1 = transition(&db, s0.session_id, s0.revision, Event::ScreenCompleted).unwrap();
    let s2 = transition(&db, s1.session_id, s1.revision, Event::QuizPrepared).unwrap();

    let attempt = QuizAttemptRecord {
        attempt_id: Uuid::new_v4(),
        session_id: s2.session_id,
        owner: "owner-a".into(),
        version: 1,
        private_key_json: r#"{"answers":["A","B","C","D","A"]}"#.into(),
        public_items_json: r#"{"items":[1,2,3,4,5]}"#.into(),
        result_json: None,
        submission_id: None,
        created_at_ms: 1000,
        updated_at_ms: 1000,
    };
    save_quiz_attempt(&db, &attempt).unwrap();
    let attempts = list_quiz_attempts(&db, s2.session_id, "owner-a").unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].attempt_id, attempt.attempt_id);
    assert!(matches!(
        list_quiz_attempts(&db, s2.session_id, "owner-b"),
        Err(SasooError::Forbidden(_))
    ));

    // MarkUsageUnknown records usage_unknown=true and prevents late publication.
    let unknown = transition(
        &db,
        s2.session_id,
        s2.revision,
        Event::MarkUsageUnknown {
            reason: "missing_usage_tokens".into(),
        },
    )
    .unwrap();
    assert_eq!(unknown.state, SessionState::UsageUnknown);
    assert!(unknown.usage_unknown);
    assert_eq!(unknown.last_error.as_deref(), Some("missing_usage_tokens"));
}

#[test]
fn migrate_reading_sessions_rejects_tampered_or_stale_backup() {
    let (dir, paths, db) = legacy_runtime_fixture();
    let stale_backup = create_backup(&db, &dir.path().join("stale.sqlite")).unwrap();
    let conn = Connection::open(&paths.db_path).unwrap();
    conn.execute("UPDATE papers SET notes='edited' WHERE id=8", [])
        .unwrap();
    assert!(matches!(
        migrate_reading_sessions(&db, &stale_backup),
        Err(SasooError::Conflict(_))
    ));

    let tampered = create_backup(&db, &dir.path().join("tampered.sqlite")).unwrap();
    std::fs::write(&tampered.destination, b"corrupted").unwrap();
    assert!(matches!(
        migrate_reading_sessions(&db, &tampered),
        Err(SasooError::Conflict(_))
    ));
}
