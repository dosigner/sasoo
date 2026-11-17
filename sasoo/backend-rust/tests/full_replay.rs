#[path = "support/synthetic_replay.rs"]
mod synthetic;
use sasoo_backend::{
    analysis::{
        graph::{ProviderGateway, RunContext},
        pipeline::run_pipeline,
        pipeline_driver::RealDriver,
        visual::VisualSnapshot,
    },
    error::Result,
    pdf::DocumentArtifact,
    providers::{
        openai,
        transport::BoxFuture,
        types::{NewRequestSpec, ProviderOutcome},
    },
    runtime::{
        publish::AnalysisPublisher,
        supervisor::{QueuePolicy, claim_next, spawn_replay_claim},
    },
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{CommitScope, LocalRequestId},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn setup() -> (TempDir, Db, RuntimePaths) {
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
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let c = rusqlite::Connection::open(&paths.db_path).unwrap();
    c.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    drop(c);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let config = synthetic::config();
    let hash = config.snapshot().pdf_identity.source_sha256;
    let bytes = config.canonical_bytes().to_vec();
    let config_hash = config.sha256();
    let id = Uuid::new_v4().to_string();
    db.blocking_call(move |c| {c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','test','analyzing')",[]).unwrap();c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(1,'queued',0,0)",[]).unwrap();c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)",rusqlite::params![hash.as_slice(),id]).unwrap();c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?4,0,'queued',1)",rusqlite::params![id,hash.as_slice(),bytes,config_hash.as_slice()]).unwrap();Ok(())}).unwrap();
    (dir, db, paths)
}
fn policy() -> QueuePolicy {
    QueuePolicy {
        max_active: 1,
        max_attempts: 3,
        backoff_ms: 100,
        lease_ms: 30000,
        boot_id: "synthetic".into(),
    }
}
struct Capture {
    scope: CommitScope,
    entries: Mutex<Vec<Value>>,
    response: Vec<String>,
    previous: Mutex<Vec<Option<String>>>,
}
impl ProviderGateway for Capture {
    fn scope(&self) -> CommitScope {
        self.scope.clone()
    }
    fn call(
        &self,
        spec: NewRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
        Box::pin(async move {
            let req = openai::build_request(&spec, "synthetic")?;
            let i = self.entries.lock().unwrap().len();
            self.previous.lock().unwrap().push(spec.previous_id.clone());
            let body = &self.response[i];
            let hash = Sha256::digest(&req.body)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            self.entries
                .lock()
                .unwrap()
                .push(json!({"request_sha256":hash,"status":200,"body":body}));
            Ok((
                LocalRequestId(Uuid::new_v4()),
                openai::parse_response(&spec.model, 200, body.as_bytes(), 1),
            ))
        })
    }
}
fn fixture_response(doc: &Value, phase: &str, name: &str, id: &str) -> String {
    let case = doc[phase]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap();
    let mut body: Value = serde_json::from_str(case["responses"][0].as_str().unwrap()).unwrap();
    body["id"] = json!(id);
    body.to_string()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn article_replay_executes_chain_using_real_child() {
    exercise_replay(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_replay_executes_review_map_and_skips_synthesis() {
    exercise_replay(true).await;
}

async fn exercise_replay(review: bool) {
    let (target_dir, target_db, _) = setup();
    let target = claim_next(&target_db, 1000, &policy())
        .await
        .unwrap()
        .unwrap();
    let config = synthetic::config();
    synthetic::prepare(target_dir.path(), target.scope.clone(), config.clone()).await;
    let (prep_dir, prep_db, prep_paths) = setup();
    let prep = claim_next(&prep_db, 1000, &policy())
        .await
        .unwrap()
        .unwrap();
    let owner: String = prep_db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    let worker_id = Uuid::new_v4();
    let identity =
        json!({"owner_id":owner,"pid":std::process::id(),"instance_id":worker_id}).to_string();
    prep_db
        .blocking_call(move |c| {
            c.execute(
                "UPDATE runtime_attempts SET state='running',worker_identity_json=?1",
                [identity],
            )
            .unwrap();
            c.execute("UPDATE runtime_executions SET state='running'", [])
                .unwrap();
            c.execute("UPDATE analysis_runs SET pid=?1", [std::process::id()])
                .unwrap();
            Ok(())
        })
        .unwrap();
    let publisher = AnalysisPublisher::open(
        open_db(&prep_paths, DbAccess::Worker).unwrap(),
        prep_dir.path().join("analysis-artifacts"),
        owner,
        worker_id,
    )
    .unwrap();
    let doc_path = target_dir
        .path()
        .join("synthetic")
        .join(target.scope.execution_id.0.to_string())
        .join("document.json");
    let document: DocumentArtifact =
        serde_json::from_slice(&std::fs::read(doc_path).unwrap()).unwrap();
    let fixture: Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/stages-v1.json")).unwrap();
    let synth: Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/synthesis-v1.json")).unwrap();
    let mut response = vec![
        fixture_response(&fixture, "screening", "screening_openai_ok", "screening-1"),
        fixture_response(
            &fixture,
            "recipe",
            "recipe_openai_chain_restart_optics",
            "recipe-1",
        ),
        fixture_response(&fixture, "deep_dive", "deep_openai_ok_restart", "deep-1"),
        fixture_response(&synth, "synthesis", "synth_openai_restart", "synthesis-1"),
    ];
    if review {
        let mut screening: Value = serde_json::from_str(&response[0]).unwrap();
        let mut payload: Value = serde_json::from_str(
            screening["output"][0]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        payload["paper_type"] = json!("review");
        payload["recipe_applicable"] = json!(false);
        screening["output"][0]["content"][0]["text"] = json!(payload.to_string());
        response = vec![
            screening.to_string(),
            fixture_response(
                &fixture,
                "deep_dive",
                "deep_openai_review_map_ok",
                "review-map-1",
            ),
        ];
    }
    let capture = Arc::new(Capture {
        scope: prep.scope.clone(),
        entries: Mutex::new(vec![]),
        response,
        previous: Mutex::new(vec![]),
    });
    let cancel = CancellationToken::new();
    let ctx = RunContext {
        scope: prep.scope.clone(),
        snapshot: config,
        document: Arc::new(document),
        cancel: cancel.clone(),
    };
    let driver = RealDriver::new(
        ctx,
        capture.clone(),
        publisher,
        synthetic::TEXT.into(),
        VisualSnapshot {
            contract: json!({"visual_state":"unavailable"}),
            figures: vec![],
            tables: vec![],
        },
        false,
    )
    .unwrap();
    let result = run_pipeline(&driver, &cancel, true, true).await.unwrap();
    assert_eq!(result.stages.len(), 6);
    use sasoo_backend::analysis::graph::AnalysisPhase::*;
    assert_eq!(
        result
            .stages
            .iter()
            .map(|stage| stage.phase)
            .collect::<Vec<_>>(),
        if review {
            vec![Screening, Citation, Visual, Recipe, DeepDive, ReviewMap]
        } else {
            vec![Screening, Citation, Visual, Recipe, DeepDive, Synthesis]
        }
    );
    if review {
        assert!(result.synthesis_skipped);
        for stage in result
            .stages
            .iter()
            .filter(|stage| matches!(stage.phase, Recipe | DeepDive))
        {
            let payload: Value =
                serde_json::from_str(stage.payload["result"].as_str().unwrap()).unwrap();
            assert_eq!(payload["skipped"], true);
            assert_eq!(
                payload["reason"],
                if stage.phase == Recipe {
                    "not_applicable_recipe"
                } else {
                    "review_paper"
                }
            );
        }
    }
    assert_eq!(
        *capture.previous.lock().unwrap(),
        if review {
            vec![None, None]
        } else {
            vec![None, None, Some("recipe-1".into()), Some("deep-1".into())]
        }
    );
    let entries = capture.entries.lock().unwrap().clone();
    assert_eq!(entries.len(), if review { 2 } else { 4 });
    let path: PathBuf = target_dir
        .path()
        .join("synthetic")
        .join(target.scope.execution_id.0.to_string())
        .join("responses.json");
    std::fs::write(path, serde_json::to_vec(&entries).unwrap()).unwrap();
    let mut child = spawn_replay_claim(
        &target_db,
        &target,
        std::path::Path::new(env!("CARGO_BIN_EXE_sasoo-backend")),
    )
    .await
    .unwrap();
    let live = child.stdin.take();
    let output = tokio::task::spawn_blocking(move || child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    drop(live);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (state, versions, ledger): (String,Vec<String>,Vec<(String,String,Option<String>)>)=target_db.blocking_call(|c| {
   let state=c.query_row("SELECT state FROM runtime_executions",[],|r|r.get(0)).unwrap();
   let mut q=c.prepare("SELECT resource_key FROM runtime_artifact_versions ORDER BY resource_key").unwrap();
   let versions=q.query_map([],|r|r.get(0)).unwrap().map(|x|x.unwrap()).collect();
   let mut q=c.prepare("SELECT request_id,state,json_extract(spec_json,'$.spec.previous_id') FROM runtime_requests ORDER BY rowid").unwrap();
   let ledger=q.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().map(|x|x.unwrap()).collect();
   Ok((state,versions,ledger))
 }).unwrap();
    assert_eq!(state, "partial");
    if review {
        let persisted: Vec<(String, String)> = target_db.blocking_call(|c| {
            let mut q = c.prepare("SELECT resource_key,relative_path FROM runtime_artifact_versions ORDER BY rowid").unwrap();
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|row| row.unwrap()).collect();
            Ok(rows)
        }).unwrap();
        assert_eq!(
            persisted
                .iter()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            [
                "analysis/screening",
                "analysis/citation",
                "analysis/visual",
                "analysis/recipe",
                "analysis/deep_dive",
                "analysis/review_map"
            ]
        );
        for (key, path) in &persisted {
            let row: Value = serde_json::from_slice(
                &std::fs::read(target_dir.path().join("analysis-artifacts").join(path)).unwrap(),
            )
            .unwrap();
            let payload: Value = serde_json::from_str(row["result"].as_str().unwrap()).unwrap();
            match key.as_str() {
                "analysis/recipe" => {
                    assert_eq!(payload["skipped"], true);
                    assert_eq!(payload["reason"], "not_applicable_recipe");
                }
                "analysis/deep_dive" => {
                    assert_eq!(payload["skipped"], true);
                    assert_eq!(payload["reason"], "review_paper");
                }
                "analysis/review_map" => assert!(
                    payload["parts"]
                        .as_array()
                        .is_some_and(|parts| !parts.is_empty())
                ),
                _ => {}
            }
        }
    }
    assert_eq!(
        versions,
        if review {
            vec![
                "analysis/citation",
                "analysis/deep_dive",
                "analysis/recipe",
                "analysis/review_map",
                "analysis/screening",
                "analysis/visual",
            ]
        } else {
            vec![
                "analysis/citation",
                "analysis/deep_dive",
                "analysis/recipe",
                "analysis/screening",
                "analysis/synthesis",
                "analysis/visual",
            ]
        }
    );
    assert_eq!(ledger.len(), if review { 2 } else { 4 });
    assert!(ledger.iter().all(|(_, state, _)| state == "settled"));
    assert_eq!(
        ledger
            .iter()
            .map(|(_, _, id)| id.clone())
            .collect::<Vec<_>>(),
        if review {
            vec![None, None]
        } else {
            vec![None, None, Some("recipe-1".into()), Some("deep-1".into())]
        }
    );
    assert_eq!(
        ledger
            .iter()
            .map(|(id, _, _)| id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        if review { 2 } else { 4 }
    );
}
