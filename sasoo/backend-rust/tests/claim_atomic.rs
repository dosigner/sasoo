use sasoo_backend::{
    error::SasooError,
    runtime::supervisor::{QueuePolicy, claim_next},
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use tempfile::TempDir;
use uuid::Uuid;

fn fixture() -> (TempDir, Db) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    (dir, db)
}
fn add(db: &Db, paper: i64) -> String {
    let id = Uuid::new_v4().to_string();
    let saved = id.clone();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(?1,'fixture',?2,'analyzing')", rusqlite::params![paper, format!("paper-{paper}")]).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(?1,'queued',7,0)", [paper]).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(?1,1,?2,?3)", rusqlite::params![paper,vec![7u8;32],id]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,?2,1,?3,'fixture',?4,?3,0,'queued',?2)",rusqlite::params![id,paper,vec![7u8;32],b"fixture".as_slice()]).unwrap();
        Ok(())
    }).unwrap();
    saved
}
fn policy() -> QueuePolicy {
    QueuePolicy {
        max_active: 1,
        max_attempts: 3,
        backoff_ms: 100,
        lease_ms: 500,
        boot_id: "fixture-boot".into(),
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_claims_respect_global_cap_and_advance_legacy_generation() {
    let (_dir, db) = fixture();
    add(&db, 1);
    add(&db, 2);
    let peer = db.owner_peer().unwrap();
    let policy = policy();
    let (first, second) = tokio::join!(
        claim_next(&db, 1000, &policy),
        claim_next(&peer, 1000, &policy)
    );
    let leases: Vec<_> = [first.unwrap(), second.unwrap()]
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].scope.generation.0, 8);
    assert_eq!(leases[0].deadline_ms, 1500);
    db.blocking_call(|c| {
        let claimed: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM runtime_attempts WHERE state='claimed'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let queued: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM runtime_executions WHERE state='queued'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!((claimed, queued), (1, 1));
        Ok(())
    })
    .unwrap();
}
#[tokio::test]
async fn stale_owner_cancel_and_unknown_backoff_never_claim() {
    let (_dir, db) = fixture();
    add(&db, 1);
    db.blocking_call(|c| {
        c.execute(
            "UPDATE analysis_runs SET last_attempt_at='2026-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(claim_next(&db, 1000, &policy()).await.unwrap().is_none());
    db.blocking_call(|c| {
        c.execute(
            "UPDATE analysis_runs SET attempts=3,last_attempt_at=NULL",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(claim_next(&db, 1000, &policy()).await.unwrap().is_none());
    db.blocking_call(|c| {
        c.execute(
            "UPDATE analysis_runs SET attempts=0,last_attempt_at=NULL,cancel_requested=1",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(claim_next(&db, 1000, &policy()).await.unwrap().is_none());
    db.blocking_call(|c| {
        c.execute("UPDATE runtime_server_state SET quiescing=1", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        claim_next(&db, 1000, &policy()).await,
        Err(SasooError::FenceLost(_))
    ));
}
#[tokio::test]
async fn retry_waits_for_confirmed_spawn_failure_and_backoff() {
    let (_dir, db) = fixture();
    let id = add(&db, 1);
    db.blocking_call(move |c| {
        c.execute("UPDATE analysis_runs SET attempts=1,last_attempt_at='previous' WHERE paper_id=1",[]).unwrap();
        c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,started_at_ms) VALUES(?1,?2,1,7,'claimed','nonce','boot',900)",rusqlite::params![Uuid::new_v4().to_string(),id]).unwrap();
        Ok(())
    }).unwrap();
    assert!(claim_next(&db, 1200, &policy()).await.unwrap().is_none());
    db.blocking_call(|c| {
        c.execute("UPDATE runtime_attempts SET state='spawn_failed'", [])
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(claim_next(&db, 1000, &policy()).await.unwrap().is_none());
    assert!(claim_next(&db, 1001, &policy()).await.unwrap().is_some());
}
#[tokio::test]
async fn attempt_insert_failure_rolls_back_both_queue_rows() {
    let (_dir, db) = fixture();
    add(&db, 1);
    db.blocking_call(|c| { c.execute_batch("CREATE TRIGGER reject_attempt BEFORE INSERT ON runtime_attempts BEGIN SELECT RAISE(ABORT, 'fixture'); END;").unwrap(); Ok(()) }).unwrap();
    assert!(claim_next(&db, 1000, &policy()).await.is_err());
    db.blocking_call(|c| {
        let row: (String, i64, i64) = c
            .query_row(
                "SELECT status,generation,attempts FROM analysis_runs WHERE paper_id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let state: String = c
            .query_row(
                "SELECT state FROM runtime_executions WHERE paper_id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(row, ("queued".into(), 7, 0));
        assert_eq!(state, "queued");
        Ok(())
    })
    .unwrap();
}
#[tokio::test]
async fn stale_source_and_tombstone_never_claim() {
    let (_dir, db) = fixture();
    add(&db, 1);
    db.blocking_call(|c| {
        c.execute(
            "UPDATE runtime_paper_epochs SET source_sha256=?1",
            [vec![9u8; 32]],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(claim_next(&db, 1000, &policy()).await.unwrap().is_none());
    db.blocking_call(|c| {
        c.execute(
            "UPDATE runtime_paper_epochs SET source_sha256=?1",
            [vec![7u8; 32]],
        )
        .unwrap();
        c.execute(
            "INSERT INTO runtime_tombstones(paper_id,paper_epoch,deleted_at_ms) VALUES(1,1,900)",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    assert!(claim_next(&db, 1000, &policy()).await.unwrap().is_none());
}
