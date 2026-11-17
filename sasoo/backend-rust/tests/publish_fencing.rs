use sasoo_backend::runtime::publish::{AnalysisPublisher, ArtifactProvenance, ArtifactValidator};
use sasoo_backend::{
    error::SasooError,
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{AttemptId, CommitScope, ExecutionId, Generation, Json, PaperId, StageVerdict},
};
use tempfile::TempDir;
use uuid::Uuid;

struct Valid;
impl ArtifactValidator for Valid {
    fn validate(&self, value: &Json) -> StageVerdict {
        if value.get("result").and_then(Json::as_str).is_some() {
            StageVerdict::Valid
        } else {
            StageVerdict::Invalid {
                reason: "result missing".into(),
            }
        }
    }
}

fn fixture() -> (TempDir, Db, AnalysisPublisher, CommitScope) {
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
    let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let scope = CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(Uuid::new_v4()),
        attempt_id: AttemptId(Uuid::new_v4()),
        generation: Generation(3),
    };
    let inserted = scope.clone();
    let instance = Uuid::new_v4();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','fixture','analyzing')", []).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts,pid) VALUES(1,'running',3,1,?1)", [std::process::id()]).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![vec![7u8;32], inserted.execution_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?2,0,'running',?4,3,1)",rusqlite::params![inserted.execution_id.0.to_string(),vec![7u8;32],b"fixture".as_slice(),inserted.attempt_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) SELECT ?1,?2,1,3,'running','nonce','boot',json_object('owner_id',owner_id,'pid',?3,'instance_id',?4),1 FROM runtime_server_state WHERE singleton=1",rusqlite::params![inserted.attempt_id.0.to_string(),inserted.execution_id.0.to_string(),std::process::id(),instance.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json) VALUES('request-1',1,?1,?2,3,'completed','{}')",rusqlite::params![inserted.execution_id.0.to_string(),inserted.attempt_id.0.to_string()]).unwrap();
        Ok(())
    }).unwrap();
    let owner: String = db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    let worker_db = open_db(&paths, DbAccess::Worker).unwrap();
    let publisher =
        AnalysisPublisher::open(worker_db, root.join("artifacts"), owner, instance).unwrap();
    (dir, db, publisher, scope)
}
fn provenance() -> ArtifactProvenance {
    ArtifactProvenance {
        source_sha256: [7; 32],
        config_sha256: [7; 32],
        text_sha256: [8; 32],
        input_sha256: [9; 32],
    }
}
fn old_result(dir: &TempDir, db: &Db, resource: &str) -> sasoo_backend::types::VersionId {
    use sha2::{Digest, Sha256};
    let version = sasoo_backend::types::VersionId(Uuid::new_v4());
    let bytes = br#"{"result":"previous"}"#;
    let hash = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let path = format!("results/{}.json", version.0);
    std::fs::write(dir.path().join("artifacts").join(&path), bytes).unwrap();
    let resource = resource.to_owned();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO runtime_artifact_versions(version_id,paper_id,resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms) VALUES(?1,1,?2,?3,?4,'ready','{}',0)", rusqlite::params![version.0.to_string(),resource,hash,path]).unwrap();
        c.execute("INSERT INTO runtime_latest(paper_id,resource_key,version_id) VALUES(1,?1,?2)",rusqlite::params![resource,version.0.to_string()]).unwrap();
        Ok(())
    }).unwrap();
    version
}
fn latest(db: &Db, resource: &str) -> Option<String> {
    use rusqlite::OptionalExtension;
    let resource = resource.to_owned();
    db.blocking_call(move |c| {
        Ok(c.query_row(
            "SELECT version_id FROM runtime_latest WHERE paper_id=1 AND resource_key=?1",
            [resource],
            |r| r.get(0),
        )
        .optional()
        .unwrap())
    })
    .unwrap()
}
fn checkpoint(
    p: &AnalysisPublisher,
    s: &CommitScope,
    resource: &str,
) -> sasoo_backend::types::VersionId {
    let staged = p
        .stage_artifact(s, resource, br#"{"result":"new"}"#, provenance(), &Valid)
        .unwrap();
    p.publish_checkpoint(&staged, &Valid).unwrap()
}
fn checkpoints(p: &AnalysisPublisher, s: &CommitScope) -> Vec<sasoo_backend::types::VersionId> {
    [
        "analysis/screening",
        "analysis/citation",
        "analysis/visual",
        "analysis/recipe",
        "analysis/deep_dive",
    ]
    .iter()
    .map(|key| checkpoint(p, s, key))
    .collect()
}
#[test]
fn checkpoint_only_and_completion_failure_preserve_all_previous_latest() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let versions = checkpoints(&p, &scope);
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
    db.blocking_call(|c| { c.execute_batch("CREATE TRIGGER reject_latest BEFORE UPDATE ON analysis_runs BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap(); Ok(()) }).unwrap();
    assert!(p.finish_partial(&scope, &versions).is_err());
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
    assert_eq!(p.read_version(old).unwrap(), br#"{"result":"previous"}"#);
    db.blocking_call(|c| {
        c.execute_batch("DROP TRIGGER reject_latest").unwrap();
        Ok(())
    })
    .unwrap();
    p.finish_partial(&scope, &versions).unwrap();
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/screening"), None);
    db.blocking_call(|c| { let states: (String,String,String,i64) = c.query_row("SELECT e.state,a.state,r.status,(SELECT COUNT(*) FROM runtime_requests WHERE request_id='request-1') FROM runtime_executions e JOIN runtime_attempts a ON a.execution_id=e.execution_id JOIN analysis_runs r ON r.paper_id=e.paper_id", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap(); assert_eq!(states,("partial".into(),"partial".into(),"partial".into(),1)); Ok(()) }).unwrap();
}
#[test]
fn cancel_stale_fence_and_missing_checkpoint_cannot_promote_partial_results() {
    for mutation in [
        "UPDATE runtime_executions SET cancel_requested=1",
        "UPDATE runtime_executions SET generation=4",
        "UPDATE runtime_server_state SET quiescing=1",
        "UPDATE runtime_server_state SET owner_id='new-owner'",
        "UPDATE runtime_attempts SET worker_identity_json=json_set(worker_identity_json,'$.pid',0)",
        "UPDATE runtime_attempts SET worker_identity_json=json_set(worker_identity_json,'$.instance_id','other')",
        "UPDATE analysis_runs SET pid=0",
        "UPDATE runtime_paper_epochs SET source_sha256=zeroblob(32)",
        "INSERT INTO runtime_tombstones(paper_id,paper_epoch,deleted_at_ms) VALUES(1,2,10)",
    ] {
        let (dir, db, p, scope) = fixture();
        let old = old_result(&dir, &db, "analysis/recipe");
        let versions = checkpoints(&p, &scope);
        assert!(matches!(
            p.finish_partial(&scope, &versions[..4]),
            Err(SasooError::Incomplete(_))
        ));
        db.blocking_call(move |c| {
            c.execute_batch(mutation).unwrap();
            Ok(())
        })
        .unwrap();
        assert!(
            matches!(
                p.finish_partial(&scope, &versions),
                Err(SasooError::FenceLost(_))
            ),
            "{mutation}"
        );
        assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
        assert_eq!(latest(&db, "analysis/screening"), None);
    }
}
#[test]
fn synthesis_transport_error_is_history_and_previous_synthesis_survives_partial_completion() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/synthesis");
    let mut versions = checkpoints(&p, &scope);
    let row = br#"{"phase":"synthesis","result":"{\"error\":\"provider transport\"}","model_used":"system","tokens_in":null,"tokens_out":null,"cost_usd":null,"interaction_id":null}"#;
    let error = p
        .stage_artifact(&scope, "analysis/synthesis", row, provenance(), &Valid)
        .unwrap();
    let version = p.publish_synthesis_transport_error(&error, &Valid).unwrap();
    assert_eq!(p.read_version(version).unwrap(), row);
    assert_eq!(
        p.publish_synthesis_transport_error(&error, &Valid).unwrap(),
        version
    );
    assert!(p.publish_checkpoint(&error, &Valid).is_err());
    versions.push(version);
    p.finish_partial(&scope, &versions).unwrap();
    assert_eq!(latest(&db, "analysis/synthesis"), Some(old.0.to_string()));
    assert_eq!(latest(&db, "analysis/recipe"), None);
}
#[test]
fn storage_failure_retry_and_tampering_do_not_trigger_publication() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let staged = p
        .stage_artifact(
            &scope,
            "analysis/recipe",
            br#"{"result":"new"}"#,
            provenance(),
            &Valid,
        )
        .unwrap();
    db.blocking_call(|c| { c.execute_batch("CREATE TRIGGER reject_result BEFORE INSERT ON runtime_artifact_versions BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap(); Ok(()) }).unwrap();
    assert!(p.publish_checkpoint(&staged, &Valid).is_err());
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    db.blocking_call(|c| {
        c.execute_batch("DROP TRIGGER reject_result").unwrap();
        Ok(())
    })
    .unwrap();
    let version = p.publish_checkpoint(&staged, &Valid).unwrap();
    assert_eq!(p.publish_checkpoint(&staged, &Valid).unwrap(), version);
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    std::fs::write(
        dir.path()
            .join(format!("artifacts/results/{}.json", version.0)),
        b"tampered",
    )
    .unwrap();
    assert!(matches!(
        p.read_version(version),
        Err(SasooError::Incomplete(_))
    ));
}
#[test]
fn database_busy_preserves_previous_and_allows_storage_only_retry() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    let staged = p
        .stage_artifact(
            &scope,
            "analysis/recipe",
            br#"{"result":"new"}"#,
            provenance(),
            &Valid,
        )
        .unwrap();
    let locker = rusqlite::Connection::open(dir.path().join("sasoo.db")).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(matches!(
        p.publish_checkpoint(&staged, &Valid),
        Err(SasooError::StorageBusy(_))
    ));
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
    locker.execute_batch("ROLLBACK").unwrap();
    p.publish_checkpoint(&staged, &Valid).unwrap();
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
}

#[test]
fn read_only_reader_rejects_changed_artifact_bytes() {
    use sasoo_backend::runtime::publish::AnalysisReader;
    let (dir, _db, p, scope) = fixture();
    let version = checkpoint(&p, &scope, "analysis/recipe");
    let root = dir.path().to_path_buf();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let reader = AnalysisReader::open(
        open_db(&paths, DbAccess::ReadOnly).unwrap(),
        root.join("artifacts"),
    )
    .unwrap();
    assert_eq!(
        reader.read_version(version).unwrap(),
        br#"{"result":"new"}"#
    );
    std::fs::write(
        root.join(format!("artifacts/results/{}.json", version.0)),
        b"tampered",
    )
    .unwrap();
    assert!(matches!(
        reader.read_version(version),
        Err(SasooError::Incomplete(_))
    ));
}

#[test]
fn invalid_result_and_modified_staging_are_rejected() {
    let (dir, db, p, scope) = fixture();
    let old = old_result(&dir, &db, "analysis/recipe");
    assert!(matches!(
        p.stage_artifact(&scope, "analysis/recipe", br#"{}"#, provenance(), &Valid),
        Err(SasooError::Incomplete(_))
    ));
    let staged = p
        .stage_artifact(
            &scope,
            "analysis/recipe",
            br#"{"result":"new"}"#,
            provenance(),
            &Valid,
        )
        .unwrap();
    let path = std::fs::read_dir(dir.path().join("artifacts/staging"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(path, br#"{"result":"tampered"}"#).unwrap();
    assert!(matches!(
        p.publish_checkpoint(&staged, &Valid),
        Err(SasooError::Incomplete(_))
    ));
    assert_eq!(latest(&db, "analysis/recipe"), Some(old.0.to_string()));
}
