use sasoo_backend::{
    runtime::{
        recovery::recover_owner,
        supervisor::{QueuePolicy, claim_next},
    },
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use std::{fs, time::Duration};
use tempfile::TempDir;
use uuid::Uuid;

#[path = "support/synthetic_replay.rs"]
mod synthetic;

fn fixture() -> (TempDir, RuntimePaths, Db) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(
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
    let id = Uuid::new_v4().to_string();
    let config = synthetic::config();
    db.blocking_call(move |c| {
        let hash = config.snapshot().pdf_identity.source_sha256;
        c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'fixture','paper-1','analyzing')", []).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(1,'queued',0,0)", []).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![hash.as_slice(),id]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?4,0,'queued',1)", rusqlite::params![id,hash.as_slice(),config.canonical_bytes(),config.sha256().as_slice()]).unwrap();
        Ok(())
    }).unwrap();
    (dir, paths, db)
}

fn policy() -> QueuePolicy {
    QueuePolicy {
        max_active: 2,
        max_attempts: 3,
        backoff_ms: 100,
        lease_ms: 500,
        boot_id: "test".into(),
    }
}

async fn reopen(paths: &RuntimePaths) -> Db {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(db) = open_db(paths, DbAccess::ServerOwner) {
                return db;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("owner lock was not released")
}

#[cfg(any(unix, windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forced_worker_exit_during_dispatch_remains_fenced_across_two_reopens() {
    let (_dir, paths, db) = fixture();
    let root = &paths.app_data_root;
    let spool = root.join("replay-spool");
    let lease = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
    synthetic::prepare(root, lease.scope.clone(), synthetic::config()).await;
    let file = root
        .join("synthetic")
        .join(lease.scope.execution_id.0.to_string())
        .join("responses.json");
    let mut responses: serde_json::Value =
        serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    responses[0]["delay_ms"] = 5000.into();
    fs::write(&file, serde_json::to_vec(&responses).unwrap()).unwrap();
    let mut child = sasoo_backend::runtime::supervisor::spawn_replay_claim(
        &db,
        &lease,
        std::path::Path::new(env!("CARGO_BIN_EXE_sasoo-backend")),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !db
            .blocking_call(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE state='dispatched')",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap())
            })
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("worker did not dispatch");
    drop(db);
    let owner = reopen(&paths).await;
    assert!(
        recover_owner(&owner, &spool)
            .unwrap_err()
            .to_string()
            .contains("still alive")
    );
    child.kill().unwrap();
    child.wait().unwrap();
    drop(owner);
    for count in [1, 0] {
        let owner = reopen(&paths).await;
        let report = recover_owner(&owner, &spool).unwrap();
        assert_eq!(
            (report.recovered_runs, report.replayed_outcomes),
            (count, 0)
        );
        assert!(
            claim_next(&owner, 10000, &policy())
                .await
                .unwrap()
                .is_none()
        );
        owner
            .blocking_call(|c| {
                let fenced: bool = c
                    .query_row(
                        "SELECT (SELECT COUNT(*) FROM runtime_requests)=1
                AND (SELECT state FROM runtime_requests)='recovery_unknown'
                AND (SELECT COUNT(*) FROM runtime_attempts)=1
                AND (SELECT state FROM runtime_attempts)='needs_reconciliation'
                AND (SELECT state FROM runtime_executions)='needs_reconciliation'
                AND (SELECT status='needs_reconciliation' AND pid IS NULL FROM analysis_runs)
                AND NOT EXISTS(SELECT 1 FROM runtime_usage_events)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert!(fenced);
                Ok(())
            })
            .unwrap();
    }
}

#[tokio::test]
async fn only_unstarted_claims_with_no_request_history_are_requeued() {
    for sent in [false, true] {
        let (_dir, paths, db) = fixture();
        claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
        if sent {
            db.blocking_call(|c| {
                c.execute_batch("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json)
                    SELECT 'r',paper_id,execution_id,attempt_id,generation,'dispatched','{}' FROM runtime_attempts;
                    INSERT INTO runtime_permits VALUES('r','openai','live_validation','1','test','reserved',1);").unwrap();
                Ok(())
            }).unwrap();
        }
        drop(db);
        let owner = reopen(&paths).await;
        recover_owner(&owner, &paths.app_data_root.join("replay-spool")).unwrap();
        assert_eq!(
            claim_next(&owner, 10000, &policy())
                .await
                .unwrap()
                .is_some(),
            !sent
        );
        if sent {
            owner
                .blocking_call(|c| {
                    let state: String = c
                        .query_row("SELECT state FROM runtime_permits", [], |r| r.get(0))
                        .unwrap();
                    assert_eq!(state, "remote_unknown");
                    Ok(())
                })
                .unwrap();
        }
    }
}

#[tokio::test]
async fn deleted_execution_and_interactive_dispatch_keep_charge_evidence() {
    let (_dir, paths, db) = fixture();
    db.blocking_call(|c|{
        c.execute_batch("INSERT INTO runtime_requests(request_id,paper_id,execution_id,state,spec_json)
            SELECT 'a',paper_id,execution_id,'dispatched','{}' FROM runtime_executions;
            INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json) VALUES('b',1,'op','dispatched','{}');
            INSERT INTO runtime_permits VALUES('b','openai','interactive','1','test','reserved',1);
            UPDATE runtime_executions SET state='deleted',cancel_requested=1;
            INSERT INTO runtime_tombstones VALUES(1,2,1);
            DELETE FROM analysis_runs;
            DELETE FROM runtime_paper_epochs;
            DELETE FROM papers;").unwrap();
        Ok(())
    }).unwrap();
    drop(db);
    let db = reopen(&paths).await;
    recover_owner(&db, &paths.app_data_root.join("replay-spool")).unwrap();
    db.blocking_call(|c| {
        let preserved: bool = c
            .query_row(
                "SELECT (SELECT COUNT(*) FROM runtime_requests WHERE state='recovery_unknown')=2
            AND (SELECT state FROM runtime_permits)='remote_unknown'
            AND (SELECT state FROM runtime_executions)='deleted'
            AND NOT EXISTS(SELECT 1 FROM papers)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(preserved);
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn interactive_spool_is_settled_once_before_classifying_unknown_dispatches() {
    use sha2::{Digest, Sha256};
    let (_dir, paths, db) = fixture();
    let id = Uuid::new_v4();
    db.blocking_call(move |c|{
        c.execute("INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json) VALUES(?1,1,'op','dispatched','{}')",[id.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_permits VALUES(?1,'openai','interactive','1','test','reserved',1)",[id.to_string()]).unwrap();
        Ok(())
    }).unwrap();
    let interactive = paths.app_data_root.join("interactive-spool");
    fs::create_dir(&interactive).unwrap();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "request_id":id,"remote_id":"synthetic","terminal":"complete","content":null,
        "usage":{"state":"reported","tokens_in":3,"tokens_out":1},"raw_response_b64":"","permit":["interactive","settled_known"]
    }))
    .unwrap();
    fs::write(
        interactive.join(format!("{id}-{:x}.json", Sha256::digest(&bytes))),
        bytes,
    )
    .unwrap();
    drop(db);
    for expected in [1, 0] {
        let owner = reopen(&paths).await;
        let report = recover_owner(&owner, &paths.app_data_root.join("replay-spool")).unwrap();
        assert_eq!(report.replayed_outcomes, expected);
        owner
            .blocking_call(|c| {
                let settled: bool = c
                    .query_row(
                        "SELECT (SELECT state FROM runtime_requests)='settled'
                AND (SELECT state FROM runtime_permits)='settled_known'
                AND (SELECT COUNT(*) FROM runtime_usage_events)=1",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert!(settled);
                Ok(())
            })
            .unwrap();
    }
}
