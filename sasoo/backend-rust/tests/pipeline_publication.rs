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

#[tokio::test]
async fn synthesis_transport_failure_is_stored_while_injected_visualization_finishes() {
    use sasoo_backend::{
        analysis::{
            graph::{AnalysisPhase, PriorStage},
            pipeline::{PipelineDriver, StageFailure, VisualLease, run_pipeline},
            visual::VisualSnapshot,
        },
        providers::transport::BoxFuture,
        types::VersionId,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::sync::Barrier;
    use tokio_util::sync::CancellationToken;
    struct Lease(VisualSnapshot);
    impl VisualLease for Lease {
        fn snapshot(&self) -> &VisualSnapshot {
            &self.0
        }
        fn refresh_running(&self) -> bool {
            false
        }
        fn parallel_safe(&self) -> bool {
            false
        }
    }
    struct TestDriver {
        publisher: AnalysisPublisher,
        scope: CommitScope,
        barrier: Arc<Barrier>,
        visual_done: AtomicBool,
    }
    impl PipelineDriver for TestDriver {
        fn visual_lease(
            &self,
        ) -> BoxFuture<'_, sasoo_backend::error::Result<Box<dyn VisualLease>>> {
            Box::pin(async {
                Ok(Box::new(Lease(VisualSnapshot {
                    contract: serde_json::json!({"visual_state":"pending"}),
                    figures: vec![],
                    tables: vec![],
                })) as Box<dyn VisualLease>)
            })
        }
        fn run<'a>(
            &'a self,
            phase: AnalysisPhase,
            _: &'a [PriorStage],
            _: Option<&'a VisualSnapshot>,
        ) -> BoxFuture<'a, std::result::Result<PriorStage, StageFailure>> {
            Box::pin(async move {
                if matches!(
                    phase,
                    AnalysisPhase::Synthesis | AnalysisPhase::Visualization
                ) {
                    self.barrier.wait().await;
                }
                if phase == AnalysisPhase::Synthesis {
                    return Err(StageFailure::ProviderTransport(
                        SasooError::ProviderTransport("synthetic".into()),
                    ));
                }
                if phase == AnalysisPhase::Visualization {
                    self.visual_done.store(true, Ordering::SeqCst);
                }
                Ok(PriorStage {
                    phase,
                    version_id: VersionId(Uuid::new_v4()),
                    payload: serde_json::json!({"result":"{}"}),
                    remote_id: None,
                    in_chain: false,
                })
            })
        }
        fn save_synthesis_transport_error<'a>(
            &'a self,
            _: SasooError,
            _: &'a [PriorStage],
        ) -> BoxFuture<'a, sasoo_backend::error::Result<PriorStage>> {
            Box::pin(async move {
                let row = serde_json::json!({"phase":"synthesis","result":"{\"error\":\"synthetic transport\"}","model_used":"system","tokens_in":null,"tokens_out":null,"cost_usd":null,"interaction_id":null});
                let bytes = serde_json::to_vec(&row).unwrap();
                let staged = self.publisher.stage_artifact(
                    &self.scope,
                    "analysis/synthesis",
                    &bytes,
                    provenance(),
                    &Valid,
                )?;
                let version_id = self
                    .publisher
                    .publish_synthesis_transport_error(&staged, &Valid)?;
                Ok(PriorStage {
                    phase: AnalysisPhase::Synthesis,
                    version_id,
                    payload: row,
                    remote_id: None,
                    in_chain: false,
                })
            })
        }
        fn visualization_supported(&self) -> bool {
            true
        }
    }
    let (_dir, db, publisher, scope) = fixture();
    let driver = TestDriver {
        publisher,
        scope,
        barrier: Arc::new(Barrier::new(2)),
        visual_done: AtomicBool::new(false),
    };
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        run_pipeline(&driver, &CancellationToken::new(), true, true),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(driver.visual_done.load(Ordering::SeqCst));
    let version = result
        .stages
        .iter()
        .find(|p| p.phase == AnalysisPhase::Synthesis)
        .unwrap()
        .version_id;
    let saved: Json =
        serde_json::from_slice(&driver.publisher.read_version(version).unwrap()).unwrap();
    assert_eq!(saved["result"], "{\"error\":\"synthetic transport\"}");
    let count=db.blocking_call(move |c| Ok(c.query_row("SELECT COUNT(*) FROM runtime_artifact_versions WHERE version_id=?1 AND resource_key='analysis/synthesis'",[version.0.to_string()],|r|r.get::<_,i64>(0)).unwrap())).unwrap();
    assert_eq!(count, 1);
}
