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
    setup_with_config(synthetic::config())
}
fn setup_with_config(
    config: sasoo_backend::analysis::config::ConfigSnapshot,
) -> (TempDir, Db, RuntimePaths) {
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
fn test_publisher(
    prep_db: &Db,
    prep_paths: &RuntimePaths,
    prep_dir: &TempDir,
) -> AnalysisPublisher {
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
    AnalysisPublisher::open(
        open_db(prep_paths, DbAccess::Worker).unwrap(),
        prep_dir.path().join("analysis-artifacts"),
        owner,
        worker_id,
    )
    .unwrap()
}

struct Capture {
    scope: CommitScope,
    entries: Mutex<Vec<Value>>,
    response: Vec<String>,
    previous: Mutex<Vec<Option<String>>>,
    pdfs: Mutex<Vec<Vec<u8>>>,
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
            if spec.provider == sasoo_backend::types::ProviderId::Gemini {
                use sasoo_backend::providers::{gemini, types::InputPart};
                assert!(spec.previous_id.is_none());
                assert!(
                    matches!(spec.input.parts.as_slice(),[InputPart::Text(text)] if text.contains(synthetic::TEXT) && text.contains("위 논문 추출 텍스트"))
                );
                let body = &self.response[self.entries.lock().unwrap().len()];
                self.entries
                    .lock()
                    .unwrap()
                    .push(json!({"independent":true}));
                return Ok((
                    LocalRequestId(Uuid::new_v4()),
                    gemini::parse_response(&spec.model, 200, body.as_bytes(), 1),
                ));
            }
            let req = openai::build_request(&spec, "synthetic")?;
            let request_json: Value = serde_json::from_slice(&req.body).unwrap();
            if let Some(data) = request_json["input"][0]["content"]
                .as_array()
                .and_then(|parts| {
                    parts
                        .iter()
                        .find_map(|part| part.get("file_data").and_then(Value::as_str))
                })
            {
                use base64::Engine;
                let data = data.strip_prefix("data:application/pdf;base64,").unwrap();
                self.pdfs.lock().unwrap().push(
                    base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .unwrap(),
                );
            }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn article_pdf_fixture_runs_all_analysis_core_stages_in_child() {
    use sasoo_backend::analysis::config::resolve_config;
    let source = include_bytes!("fixtures/stage/synthetic-figure.pdf");
    let mut config_input = synthetic::config().snapshot().clone();
    config_input.pdf_identity.source_sha256 = Sha256::digest(source).into();
    config_input.limits.insert("synthetic_pdf_input".into(), 1);
    let config = resolve_config(&config_input).unwrap();
    let (target_dir, target_db, _) = setup_with_config(config.clone());
    let target = claim_next(&target_db, 1000, &policy())
        .await
        .unwrap()
        .unwrap();
    synthetic::prepare_with_source(
        target_dir.path(),
        target.scope.clone(),
        config.clone(),
        source,
    )
    .await;
    let (prep_dir, prep_db, prep_paths) = setup_with_config(config.clone());
    let prep = claim_next(&prep_db, 1000, &policy())
        .await
        .unwrap()
        .unwrap();
    synthetic::prepare_with_source(prep_dir.path(), prep.scope.clone(), config.clone(), source)
        .await;
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mk_visual = |root: &std::path::Path, scope: &CommitScope| {
        let dir = root
            .join("synthetic")
            .join(scope.execution_id.0.to_string());
        let path = dir.join("document.json");
        let mut document: DocumentArtifact =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        document.pages[0].media_box = [0., 0., 400., 400.];
        document.pages[0].crop_box = [0., 0., 400., 400.];
        // Not in `synthetic::TEXT`: the citation stage and the final input check must both read it.
        document.references = (1..=3)
            .map(|n| format!("{n}. A. Author, Extracted entry number {n}, Optica {n}, 1 (2020)."))
            .collect();
        let document = serde_json::to_vec(&document).unwrap();
        std::fs::write(path, &document).unwrap();
        let bytes = serde_json::to_vec(&json!({
            "origin":"synthetic_manual_fixture",
            "source_sha256":hex(&Sha256::digest(source)),
            "document_sha256":hex(&Sha256::digest(&document)),
            "contract":{"visual_state":"ready","origin":"synthetic_manual_fixture"},
            "figures":[{"figure_num":"Figure 1","quality":"synthetic","confidence":1.0,"resolver_version":"manual-synthetic-v1"}],
            "tables":[]
        })).unwrap();
        std::fs::write(dir.join("visual.json"), &bytes).unwrap();
        std::fs::write(
            dir.join("options.json"),
            br#"{"single_attempt":false,"pdf_input":true}"#,
        )
        .unwrap();
        bytes
    };
    let target_visual = mk_visual(target_dir.path(), &target.scope);
    let prep_visual = mk_visual(prep_dir.path(), &prep.scope);
    assert_eq!(target_visual, prep_visual);
    let visual_value: Value = serde_json::from_slice(&prep_visual).unwrap();
    let visual = VisualSnapshot {
        contract: visual_value["contract"].clone(),
        figures: visual_value["figures"].as_array().unwrap().clone(),
        tables: vec![],
    };
    let publisher = test_publisher(&prep_db, &prep_paths, &prep_dir);
    let fixture: Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/stages-v1.json")).unwrap();
    let synth: Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/synthesis-v1.json")).unwrap();
    let mut response = vec![
        fixture_response(&fixture, "screening", "screening_openai_ok", "screening-1"),
        fixture_response(
            &fixture,
            "visual",
            "visual_openai_pdf_chain_start",
            "visual-1",
        ),
        fixture_response(
            &fixture,
            "recipe",
            "recipe_openai_chain_continue",
            "recipe-1",
        ),
        fixture_response(&fixture, "deep_dive", "deep_openai_continue", "deep-1"),
        fixture_response(&synth, "synthesis", "synth_openai_continue", "synthesis-1"),
    ];
    for (index, fields) in [
        (2, json!({"safety_notes":"합성 fixture"})),
        (
            3,
            json!({"solution":"합성 방법", "strengths":["fixture"], "weaknesses":["fixture"], "comparison_scope":"in_paper_only", "novelty_assessment":"fixture", "comparison_to_prior_work":"fixture", "suggested_improvements":["fixture"], "follow_up_questions":["fixture"], "practical_applications":["fixture"]}),
        ),
    ] {
        let mut wire: Value = serde_json::from_str(&response[index]).unwrap();
        let content = &mut wire["output"][0]["content"][0]["text"];
        let mut payload: Value = serde_json::from_str(content.as_str().unwrap()).unwrap();
        payload
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        *content = json!(payload.to_string());
        response[index] = wire.to_string();
    }
    let citation: Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/citation-v1.json")).unwrap();
    response.insert(
        1,
        fixture_response(
            &citation,
            "citation",
            "citation_openai_numbered_ok",
            "citation-1",
        ),
    );
    let capture = Arc::new(Capture {
        scope: prep.scope.clone(),
        entries: Mutex::new(vec![]),
        response,
        previous: Mutex::new(vec![]),
        pdfs: Mutex::new(vec![]),
    });
    let document_path = prep_dir
        .path()
        .join("synthetic")
        .join(prep.scope.execution_id.0.to_string())
        .join("document.json");
    let document: DocumentArtifact =
        serde_json::from_slice(&std::fs::read(document_path).unwrap()).unwrap();
    let cancel = CancellationToken::new();
    let ctx = RunContext {
        scope: prep.scope.clone(),
        snapshot: config,
        document: Arc::new(document),
        cancel: cancel.clone(),
    };
    let source_path = prep_dir
        .path()
        .join("synthetic")
        .join(prep.scope.execution_id.0.to_string())
        .join("source.pdf");
    let driver = RealDriver::new(
        ctx,
        capture.clone(),
        publisher,
        synthetic::TEXT.into(),
        visual,
        false,
    )
    .unwrap()
    .with_synthetic_pdf(source_path, Sha256::digest(&prep_visual).into())
    .unwrap();
    let result = run_pipeline(&driver, &cancel, true, true).await.unwrap();
    assert_eq!(result.stages.len(), 6);
    let citation: Value =
        serde_json::from_str(result.stages[1].payload["result"].as_str().unwrap()).unwrap();
    assert_eq!(citation["total_references"], 3);
    assert_eq!(capture.pdfs.lock().unwrap().as_slice(), &[source.to_vec()]);
    let verdicts: Vec<(String,String)> = prep_db.blocking_call(|c| {
        let mut q = c.prepare("SELECT resource_key,json_extract(metadata_json,'$.verdict') FROM runtime_artifact_versions ORDER BY rowid").unwrap();
        let rows = q.query_map([], |r| Ok((r.get(0)?,r.get(1)?))).unwrap().map(|r|r.unwrap()).collect();
        Ok(rows)
    }).unwrap();
    assert!(
        verdicts
            .iter()
            .all(|(_, v)| v == "\"Valid\"" || v == "Valid"),
        "{verdicts:?}"
    );
    assert_eq!(
        *capture.previous.lock().unwrap(),
        vec![
            None,
            None,
            None,
            Some("visual-1".into()),
            Some("recipe-1".into()),
            Some("deep-1".into())
        ]
    );
    let dir = target_dir
        .path()
        .join("synthetic")
        .join(target.scope.execution_id.0.to_string());
    std::fs::write(
        dir.join("responses.json"),
        serde_json::to_vec(&*capture.entries.lock().unwrap()).unwrap(),
    )
    .unwrap();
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
    let state: String = target_db
        .blocking_call(|c| {
            Ok(
                c.query_row("SELECT state FROM runtime_executions", [], |r| r.get(0))
                    .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(state, "completed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synthetic_pdf_visual_snapshot_rejects_wrong_source_and_document() {
    use sasoo_backend::{
        analysis::config::resolve_config, runtime::replay_input::load_replay_input,
    };
    let source = include_bytes!("fixtures/stage/synthetic-figure.pdf");
    let mut config = synthetic::config().snapshot().clone();
    config.pdf_identity.source_sha256 = Sha256::digest(source).into();
    config.limits.insert("synthetic_pdf_input".into(), 1);
    let config = resolve_config(&config).unwrap();
    let (root, owner_db, paths) = setup_with_config(config.clone());
    let lease = claim_next(&owner_db, 1000, &policy())
        .await
        .unwrap()
        .unwrap();
    synthetic::prepare_with_source(root.path(), lease.scope.clone(), config, source).await;
    let owner: String = owner_db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    let instance = Uuid::new_v4();
    let identity =
        json!({"owner_id":owner,"pid":std::process::id(),"instance_id":instance}).to_string();
    owner_db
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
    let dir = root
        .path()
        .join("synthetic")
        .join(lease.scope.execution_id.0.to_string());
    let doc = std::fs::read(dir.join("document.json")).unwrap();
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    std::fs::write(
        dir.join("options.json"),
        br#"{"single_attempt":false,"pdf_input":true}"#,
    )
    .unwrap();
    let mut visual = json!({"origin":"synthetic_manual_fixture", "source_sha256":hex(&Sha256::digest(source)), "document_sha256":hex(&Sha256::digest(doc)), "contract":{"visual_state":"ready"}, "figures":[{"figure_num":"Figure 1"}], "tables":[]});
    let write = |value: &Value| {
        std::fs::write(dir.join("visual.json"), serde_json::to_vec(value).unwrap()).unwrap()
    };
    let worker_db = open_db(&paths, DbAccess::Worker).unwrap();
    write(&visual);
    assert!(
        load_replay_input(&worker_db, root.path(), &lease.scope, &owner, instance)
            .unwrap()
            .visual
            .is_some()
    );
    visual["source_sha256"] = json!("00".repeat(32));
    write(&visual);
    assert!(load_replay_input(&worker_db, root.path(), &lease.scope, &owner, instance).is_err());
    visual["source_sha256"] = json!(hex(&Sha256::digest(source)));
    visual["document_sha256"] = json!("00".repeat(32));
    write(&visual);
    assert!(load_replay_input(&worker_db, root.path(), &lease.scope, &owner, instance).is_err());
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
    let publisher = test_publisher(&prep_db, &prep_paths, &prep_dir);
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
        // A contradictory applicability flag must not schedule a recipe for a review.
        payload["recipe_applicable"] = json!(true);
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
        pdfs: Mutex::new(vec![]),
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
    type RequestRow = (String, String, Option<String>);
    let (state, versions, ledger): (String, Vec<String>, Vec<RequestRow>)=target_db.blocking_call(|c| {
   let state=c.query_row("SELECT state FROM runtime_executions",[],|r|r.get(0)).unwrap();
   let mut q=c.prepare("SELECT resource_key FROM runtime_artifact_versions ORDER BY resource_key").unwrap();
   let versions=q.query_map([],|r|r.get(0)).unwrap().map(|x|x.unwrap()).collect();
   let mut q=c.prepare("SELECT request_id,state,json_extract(spec_json,'$.spec.previous_id') FROM runtime_requests ORDER BY rowid").unwrap();
   let ledger=q.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().map(|x|x.unwrap()).collect();
   Ok((state,versions,ledger))
 }).unwrap();
    assert_eq!(state, "partial");
    if !review {
        let path: String = target_db.blocking_call(|c| {
            Ok(c.query_row("SELECT relative_path FROM runtime_artifact_versions WHERE resource_key='analysis/recipe'", [], |r| r.get(0)).unwrap())
        }).unwrap();
        let row: Value = serde_json::from_slice(
            &std::fs::read(target_dir.path().join("analysis-artifacts").join(path)).unwrap(),
        )
        .unwrap();
        let recipe: Value = serde_json::from_str(row["result"].as_str().unwrap()).unwrap();
        assert_eq!(recipe["parameters"][0]["evidence_status"], "unverified");
    }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_deep_dive_and_review_use_text_and_reconstruct_provenance() {
    use sasoo_backend::{
        analysis::{
            config::resolve_config, core_inputs::verify_core_inputs, graph::AnalysisPhase,
            stage::ChainSource,
        },
        types::{KeyEpoch, ProviderId, SecretRef},
    };
    let pdf = include_bytes!("fixtures/stage/synthetic-figure.pdf");
    let mut cfg = synthetic::config().snapshot().clone();
    cfg.pdf_identity.source_sha256 = Sha256::digest(pdf).into();
    cfg.provider_roles
        .insert("deep_dive".into(), ProviderId::Gemini);
    cfg.models
        .insert("deep_dive".into(), "gemini-3.8-flash".into());
    cfg.secret_refs.push(SecretRef {
        provider: ProviderId::Gemini,
        epoch: KeyEpoch(1),
    });
    cfg.prompt_schema_hashes
        .insert("development_analysis_approval".into(), [4; 32]);
    cfg.limits.insert("single_attempt".into(), 1);
    let config = resolve_config(&cfg).unwrap();
    let fixture: Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/stages-v1.json")).unwrap();
    let synth: Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/synthesis-v1.json")).unwrap();
    for review in [false, true] {
        let (dir, db, paths) = setup_with_config(config.clone());
        let prep = claim_next(&db, 1000, &policy()).await.unwrap().unwrap();
        synthetic::prepare_with_source(dir.path(), prep.scope.clone(), config.clone(), pdf).await;
        let input_dir = dir
            .path()
            .join("synthetic")
            .join(prep.scope.execution_id.0.to_string());
        let document: DocumentArtifact =
            serde_json::from_slice(&std::fs::read(input_dir.join("document.json")).unwrap())
                .unwrap();
        let publisher = test_publisher(&db, &paths, &dir);
        let mut response = vec![
            fixture_response(&fixture, "screening", "screening_openai_ok", "screen-1"),
            fixture_response(
                &fixture,
                "visual",
                "visual_openai_pdf_chain_start",
                "visual-1",
            ),
        ];
        if review {
            let mut screening: Value = serde_json::from_str(&response[0]).unwrap();
            let content = &mut screening["output"][0]["content"][0]["text"];
            let mut data: Value = serde_json::from_str(content.as_str().unwrap()).unwrap();
            data["paper_type"] = json!("review");
            *content = json!(data.to_string());
            response[0] = screening.to_string();
            response.push(fixture_response(
                &fixture,
                "deep_dive",
                "deep_gemini_review_map_ok",
                "review-1",
            ));
        } else {
            response.extend([
                fixture_response(
                    &fixture,
                    "recipe",
                    "recipe_openai_chain_continue",
                    "recipe-1",
                ),
                fixture_response(&fixture, "deep_dive", "deep_gemini_ok_restart", "deep-1"),
                fixture_response(&synth, "synthesis", "synth_openai_restart", "synthesis-1"),
            ]);
        }
        let phase = if review {
            AnalysisPhase::ReviewMap
        } else {
            AnalysisPhase::DeepDive
        };
        response.push(response[if review { 2 } else { 3 }].clone());
        let capture = Arc::new(Capture {
            scope: prep.scope.clone(),
            entries: Mutex::new(vec![]),
            response,
            previous: Mutex::new(vec![]),
            pdfs: Mutex::new(vec![]),
        });
        let cancel = CancellationToken::new();
        let ctx = RunContext {
            scope: prep.scope,
            snapshot: config.clone(),
            document: Arc::new(document),
            cancel: cancel.clone(),
        };
        let visual = VisualSnapshot {
            contract: json!({"visual_state":"unavailable"}),
            figures: vec![],
            tables: vec![],
        };
        let source = ChainSource::OpenAiPdf {
            path: input_dir.join("source.pdf"),
            sha256: cfg.pdf_identity.source_sha256,
        };
        let driver = RealDriver::new(
            ctx,
            capture.clone(),
            publisher,
            synthetic::TEXT.into(),
            visual.clone(),
            true,
        )
        .unwrap()
        .with_validation_pdf(source)
        .unwrap();
        let mut result = run_pipeline(&driver, &cancel, true, false).await.unwrap();
        assert_eq!(
            capture.pdfs.lock().unwrap().len(),
            if review { 1 } else { 2 }
        );
        assert!(
            capture
                .previous
                .lock()
                .unwrap()
                .iter()
                .flatten()
                .all(|id| id == "visual-1")
        );
        let mut stages = std::collections::HashMap::new();
        for stage in &result.stages {
            let version = stage.version_id.0.to_string();
            let hash: String = db.blocking_call(move |c| {
                Ok(c.query_row(
                    "SELECT json_extract(metadata_json,'$.input_sha256') FROM runtime_artifact_versions WHERE version_id=?1",
                    [version], |r| r.get(0),
                ).unwrap())
            }).unwrap();
            stages.insert(stage.phase, (stage.version_id, stage.payload.clone(), hash));
        }
        let source_hash = format!("{:x}", Sha256::digest(pdf));
        verify_core_inputs(
            synthetic::TEXT,
            &config,
            &visual,
            None,
            &source_hash,
            &stages,
        )
        .unwrap();
        // A live rerun restarts from saved rows with no remote references.
        let end = result.stages.iter().position(|s| s.phase == phase).unwrap();
        let prior = &mut result.stages[..end];
        for stage in prior.iter_mut() {
            stage.remote_id = None;
            stage.in_chain = false;
        }
        let mut driver = driver;
        for target in [AnalysisPhase::Screening, AnalysisPhase::Citation, phase] {
            driver = driver
                .with_validation_source(Some(target), || {
                    panic!("unexpected PDF load for {target:?}")
                })
                .unwrap();
        }
        let rerun =
            sasoo_backend::analysis::pipeline::run_stage_only(&driver, &cancel, phase, prior)
                .await
                .unwrap();
        assert_eq!(rerun.stages.len(), 1);
        assert_eq!(rerun.stages[0].phase, phase);
        assert_eq!(
            capture.entries.lock().unwrap().len(),
            capture.response.len()
        );
        let row = &mut stages.get_mut(&phase).unwrap().1;
        let mut data: Value = serde_json::from_str(row["result"].as_str().unwrap()).unwrap();
        assert_eq!(data["_input_coverage"]["status"], "provided_text");
        data["_input_coverage"]["text_sha256"] = json!("wrong");
        row["result"] = json!(data.to_string());
        assert!(
            verify_core_inputs(
                synthetic::TEXT,
                &config,
                &visual,
                None,
                &source_hash,
                &stages
            )
            .is_err()
        );
    }
}
