#[path = "support/synthetic_replay.rs"]
mod synthetic;
use sasoo_backend::{
    analysis::{
        config::resolve_config, pipeline::run_pipeline, pipeline_driver::RealDriver,
        stage::ChainSource, visualization,
    },
    error::{Result, SasooError},
    providers::transport::{BoxFuture, HttpRequest, HttpResponse, ResponseStream, Transport},
    runtime::{
        gateway::{GeminiFilesTransport, LedgerGateway},
        ledger::Ledger,
        publish::AnalysisPublisher,
        supervisor::{QueuePolicy, claim_next},
        validation_input::load_validation_input,
    },
    storage::{
        db::{DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{KeyEpoch, ProviderId, SecretRef},
};
use secrecy::SecretString;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tempfile::TempDir;
use uuid::Uuid;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn response(doc: &serde_json::Value, phase: &str, name: &str, id: &str) -> Vec<u8> {
    let case = doc[phase]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap();
    let mut body: serde_json::Value =
        serde_json::from_str(case["responses"][0].as_str().unwrap()).unwrap();
    body["id"] = json!(id);
    body.to_string().into_bytes()
}
struct Fake {
    responses: Mutex<Vec<Vec<u8>>>,
    calls: Mutex<Vec<serde_json::Value>>,
}
impl Transport for Fake {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            if req.url != sasoo_backend::providers::openai::RESPONSES_URL {
                return Err(SasooError::Forbidden("External host is blocked".into()));
            }
            self.calls
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&req.body).unwrap());
            let body = self.responses.lock().unwrap().remove(0);
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body,
            })
        })
    }
    fn send_stream(&self, _: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        unreachable!()
    }
}

struct GeminiFake {
    responses: Mutex<Vec<Vec<u8>>>,
    calls: Mutex<Vec<serde_json::Value>>,
    uploads: Mutex<u32>,
    polls: Mutex<u32>,
}
impl Transport for GeminiFake {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            if req.url == sasoo_backend::providers::gemini::INTERACTIONS_URL {
                self.calls
                    .lock()
                    .unwrap()
                    .push(serde_json::from_slice(&req.body).unwrap());
                return Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: self.responses.lock().unwrap().remove(0),
                });
            }
            if req
                .url
                .starts_with(sasoo_backend::providers::gemini::UPLOAD_URL)
            {
                let mut count = self.uploads.lock().unwrap();
                *count += 1;
                return Ok(if *count == 1 {
                    HttpResponse {
                        status: 200,
                        headers: vec![(
                            "x-goog-upload-url".into(),
                            format!(
                                "{}?upload_id=fixture",
                                sasoo_backend::providers::gemini::UPLOAD_URL
                            ),
                        )],
                        body: vec![],
                    }
                } else {
                    assert!(req.body.starts_with(b"%PDF-"));
                    HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: br#"{"file":{"name":"files/fixture","uri":"files/fixture"}}"#
                            .to_vec(),
                    }
                });
            }
            if req.url == format!("{}/fixture", sasoo_backend::providers::gemini::FILES_URL) {
                let mut count = self.polls.lock().unwrap();
                *count += 1;
                return Ok(HttpResponse {status:200,headers:vec![],body:json!({"name":"files/fixture","state":if *count==1 {"PROCESSING"} else {"ACTIVE"}}).to_string().into_bytes()});
            }
            Err(SasooError::Forbidden("External host is blocked".into()))
        })
    }
    fn send_stream(&self, _: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        unreachable!()
    }
}

#[test]
fn approval_config_templates_are_canonical_and_hash_stable() {
    for (name, expected) in [
        (
            "openai",
            "9ef65f75eae6eba8ed256aa18d0bd05307c64b237dcb7f1a663b71a75316cf28",
        ),
        (
            "gemini",
            "f2922b7f281c9e14eadd4c82ad3fd477b3ac469844d150e000204a57c85e39ab",
        ),
    ] {
        let path=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../docs/validation/rust-backend/remaining-work-20261117/task-d/config-{name}-epoch1.json"));
        let bytes = std::fs::read(path).unwrap();
        let input: sasoo_backend::analysis::config::ConfigInput =
            serde_json::from_slice(&bytes).unwrap();
        let snapshot = resolve_config(&input).unwrap();
        assert_eq!(snapshot.canonical_bytes(), bytes);
        assert_eq!(hex(&snapshot.sha256()), expected);
    }
}

#[tokio::test]
async fn validation_copy_is_distinct_from_synthetic_replay_and_hash_bound() {
    verify_saved_pdf(false).await;
}

#[tokio::test]
async fn completed_pdf_result_survives_reopening_the_validation_library() {
    verify_saved_pdf(true).await;
}

async fn verify_saved_pdf(complete: bool) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(
        root.join(".sasoo-rust-validation-root"),
        b"isolated-validation-v1\n",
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
    let source = include_bytes!("fixtures/stage/synthetic-figure.pdf");
    let mut input = synthetic::config().snapshot().clone();
    input.pdf_identity.source_sha256 = Sha256::digest(source).into();
    input.limits.insert("single_attempt".into(), 1);
    if complete {
        visualization::enable(&mut input.limits);
    }
    let config = resolve_config(&input).unwrap();
    let config_bytes = config.canonical_bytes().to_vec();
    let config_hash = config.sha256();
    let source_hash = input.pdf_identity.source_sha256;
    let execution = Uuid::new_v4().to_string();
    db.blocking_call(move |c| {c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'fixture','fixture','analyzing')",[]).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(1,'queued',0,0)",[]).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)",rusqlite::params![source_hash.as_slice(),execution]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?4,0,'queued',1)",rusqlite::params![execution,source_hash.as_slice(),config_bytes,config_hash.as_slice()]).unwrap(); Ok(())}).unwrap();
    let lease = claim_next(
        &db,
        1000,
        &QueuePolicy {
            max_active: 1,
            max_attempts: 1,
            backoff_ms: 0,
            lease_ms: 30_000,
            boot_id: "fixture".into(),
        },
    )
    .await
    .unwrap()
    .unwrap();
    synthetic::prepare_with_source(&root, lease.scope.clone(), config.clone(), source).await;
    assert!(sasoo_backend::http::papers::validate_isolated_root(&root).is_err());
    let origin = root
        .join("synthetic")
        .join(lease.scope.execution_id.0.to_string());
    let validation = root
        .join("validation")
        .join(lease.scope.execution_id.0.to_string());
    std::fs::create_dir_all(&validation).unwrap();
    for name in ["source.pdf", "full_text.txt", "document.json"] {
        std::fs::copy(origin.join(name), validation.join(name)).unwrap();
    }
    let pdf = std::fs::read(validation.join("source.pdf")).unwrap();
    let text = std::fs::read(validation.join("full_text.txt")).unwrap();
    let document = std::fs::read(validation.join("document.json")).unwrap();
    let manifest = json!({"approval_ref":"fixture-only-no-provider-approval","source_sha256":hex(&Sha256::digest(&pdf)),"text_sha256":hex(&Sha256::digest(&text)),"document_sha256":hex(&Sha256::digest(&document)),
        "config_sha256":hex(&config.sha256()),"provider":"OpenAi","model":"gpt-6-luna","max_requests":8,"max_input_tokens":1050000,"max_output_tokens":24000,
        "input_usd_per_million":"0.20","output_usd_per_million":"0.75","max_usd":"2.00","max_upload_requests":0,"max_poll_requests":0});
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let manifest_hash = Sha256::digest(&bytes).into();
    std::fs::write(validation.join("manifest.json"), bytes).unwrap();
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
    let instance = Uuid::new_v4();
    let identity =
        json!({"owner_id":owner,"pid":std::process::id(),"instance_id":instance}).to_string();
    db.blocking_call(move |c| {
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
    let worker = open_db(&paths, DbAccess::Worker).unwrap();
    let prepared = load_validation_input(
        &worker,
        &root,
        &lease.scope,
        &owner,
        instance,
        manifest_hash,
    )
    .unwrap();
    assert_eq!(
        prepared.budget.source_sha256.as_slice(),
        Sha256::digest(&pdf).as_slice()
    );
    assert_eq!(prepared.full_text.as_bytes(), text);
    std::fs::write(validation.join("full_text.txt"), b"changed").unwrap();
    assert!(matches!(
        load_validation_input(
            &worker,
            &root,
            &lease.scope,
            &owner,
            instance,
            manifest_hash
        ),
        Err(SasooError::Incomplete(_))
    ));
    std::fs::write(validation.join("full_text.txt"), &text).unwrap();
    let prepared = load_validation_input(
        &worker,
        &root,
        &lease.scope,
        &owner,
        instance,
        manifest_hash,
    )
    .unwrap();
    let stages: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/stages-v1.json")).unwrap();
    let synth: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/synthesis-v1.json")).unwrap();
    let mut responses = vec![
        response(&stages, "screening", "screening_openai_ok", "screening-1"),
        response(
            &stages,
            "visual",
            "visual_openai_pdf_chain_start",
            "visual-1",
        ),
        response(
            &stages,
            "recipe",
            "recipe_openai_chain_continue",
            "recipe-1",
        ),
        response(&stages, "deep_dive", "deep_openai_continue", "deep-1"),
        response(&synth, "synthesis", "synth_openai_continue", "synthesis-1"),
    ];
    for (index, fields) in [
        (
            2,
            json!({"safety_notes":"fixture","steps":["Split 80% of the data","Train","Test"],"flow":{
                "nodes":[{"step":1,"title":"Split","group":"Data","inputs":[],"outputs":["training set"],"source_tag":"explicit","evidence_quote":"not in the paper","evidence_page":1}],
                "edges":[{"from":1,"to":2,"label":"80%","kind":"flow"},{"from":1,"to":3,"label":"","kind":"flow"}]}}),
        ),
        (
            3,
            json!({"solution":"fixture","strengths":["fixture"],"weaknesses":["fixture"],"comparison_scope":"in_paper_only","novelty_assessment":"fixture","comparison_to_prior_work":"fixture","suggested_improvements":["fixture"],"follow_up_questions":["fixture"],"practical_applications":["fixture"]}),
        ),
    ] {
        let mut wire: serde_json::Value = serde_json::from_slice(&responses[index]).unwrap();
        let content = &mut wire["output"][0]["content"][0]["text"];
        let mut payload: serde_json::Value =
            serde_json::from_str(content.as_str().unwrap()).unwrap();
        payload
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        *content = json!(payload.to_string());
        responses[index] = wire.to_string().into_bytes();
    }
    let fake = Arc::new(Fake {
        responses: Mutex::new(responses),
        calls: Mutex::new(vec![]),
    });
    let ledger = Arc::new(Ledger::open(worker.clone(), root.join("validation-spool")).unwrap());
    let gateway = Arc::new(LedgerGateway {
        ledger,
        scope: lease.scope.clone(),
        transport: fake.clone(),
        keys: HashMap::from([(ProviderId::OpenAi, SecretString::from("fixture-only"))]),
        cancel: prepared.context.cancel.clone(),
        owner_id: owner.clone(),
        worker_instance_id: instance,
        live_budget: Some(prepared.budget.clone()),
    });
    let cancel = prepared.context.cancel.clone();
    let publisher = AnalysisPublisher::open(
        worker.clone(),
        root.join("analysis-artifacts"),
        owner,
        instance,
    )
    .unwrap();
    let driver = RealDriver::new(
        prepared.context,
        gateway,
        publisher,
        prepared.full_text,
        prepared.visual,
        true,
    )
    .unwrap()
    .with_validation_pdf(ChainSource::OpenAiPdf {
        path: prepared.pdf_path,
        sha256: Sha256::digest(&pdf).into(),
    })
    .unwrap();
    let result = run_pipeline(&driver, &cancel, true, true).await.unwrap();
    // The diagram is a seventh stage without a sixth provider call.
    assert_eq!(result.stages.len(), if complete { 7 } else { 6 });
    assert_eq!(fake.calls.lock().unwrap().len(), 5);
    let versions = result
        .stages
        .iter()
        .map(|s| s.version_id)
        .collect::<Vec<_>>();
    if complete {
        assert!(driver.finish_validated_pdf(&versions, [0; 32]).is_err());
        // The data root of an installed app has no marker file.
        let marker = root.join(".sasoo-rust-validation-root");
        std::fs::remove_file(&marker).unwrap();
        driver
            .finish_validated_pdf(&versions, manifest_hash)
            .unwrap();
        std::fs::write(&marker, b"isolated-validation-v1\n").unwrap();
        std::fs::create_dir_all(root.join("library/fixture")).unwrap();
        std::fs::write(root.join("library/fixture/paper.pdf"), source).unwrap();
        for _ in 0..2 {
            let reader =
                sasoo_backend::http::library::LibraryReader::open_validation(&root).unwrap();
            assert_eq!(
                reader.papers(Default::default()).unwrap()["papers"][0]["backend_mode"],
                "rust-validation-results"
            );
            let saved = reader
                .analysis(sasoo_backend::types::PaperId(1), "results")
                .unwrap();
            assert_eq!(saved["status"]["runtime_state"], "completed");
            assert_eq!(saved["status"]["overall_status"], "completed");
            assert!(saved["current_results"]["synthesis"]["problem_sentence"].is_string());
            assert_eq!(
                saved["current_results"]["recipe"]["flow"]["nodes"][0]["evidence_status"],
                "unverified"
            );
            assert_eq!(
                saved["current_results"]["visualization"]["items"][0]["mermaid_code"],
                "flowchart TD\n  subgraph g0[\"Data\"]\n    s0[\"Split\"]\n  end\n  s1[\"Train\"]\n  s2[\"Test\"]\n  s0 -->|\"80%\"| s1\n  s0 --> s2\n"
            );
        }
        return;
    }
    driver.finish_partial(&versions).unwrap();
    let state: String = db
        .blocking_call(|c| {
            Ok(
                c.query_row("SELECT state FROM runtime_executions", [], |r| r.get(0))
                    .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(state, "partial");
}

#[tokio::test]
async fn gemini_validation_upload_poll_and_pdf_chain_use_one_budgeted_driver() {
    verify_gemini_pdf("gemini-3.8-flash").await;
}

#[tokio::test]
async fn hydrogen_pdf_publishes_with_metered_generation_and_unmetered_files() {
    verify_gemini_pdf(sasoo_backend::providers::gemini::HYDROGEN).await;
}

#[tokio::test]
async fn helium_pdf_publishes_with_metered_generation_and_unmetered_files() {
    verify_gemini_pdf(sasoo_backend::providers::gemini::HELIUM).await;
}

async fn verify_gemini_pdf(model: &str) {
    let modern = model != "gemini-3.8-flash";
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(
        root.join(".sasoo-rust-validation-root"),
        b"isolated-validation-v1\n",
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
    let pdf = include_bytes!("fixtures/stage/synthetic-figure.pdf");
    let mut cfg = synthetic::config().snapshot().clone();
    cfg.pdf_identity.source_sha256 = Sha256::digest(pdf).into();
    cfg.limits.insert("single_attempt".into(), 1);
    for provider in cfg.provider_roles.values_mut() {
        *provider = ProviderId::Gemini;
    }
    for role_model in cfg.models.values_mut() {
        *role_model = model.into();
    }
    cfg.secret_refs = vec![SecretRef {
        provider: ProviderId::Gemini,
        epoch: KeyEpoch(0),
    }];
    let config = resolve_config(&cfg).unwrap();
    let config_bytes = config.canonical_bytes().to_vec();
    let config_hash = config.sha256();
    let source_hash = cfg.pdf_identity.source_sha256;
    let execution = Uuid::new_v4().to_string();
    db.blocking_call(move |c| {c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'fixture','fixture','analyzing')",[]).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(1,'queued',0,0)",[]).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)",rusqlite::params![source_hash.as_slice(),execution]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?4,0,'queued',1)",rusqlite::params![execution,source_hash.as_slice(),config_bytes,config_hash.as_slice()]).unwrap();Ok(())}).unwrap();
    let lease = claim_next(
        &db,
        1000,
        &QueuePolicy {
            max_active: 1,
            max_attempts: 1,
            backoff_ms: 0,
            lease_ms: 30_000,
            boot_id: "fixture".into(),
        },
    )
    .await
    .unwrap()
    .unwrap();
    synthetic::prepare_with_source(&root, lease.scope.clone(), config.clone(), pdf).await;
    let origin = root
        .join("synthetic")
        .join(lease.scope.execution_id.0.to_string());
    let input = root
        .join("validation")
        .join(lease.scope.execution_id.0.to_string());
    std::fs::create_dir_all(&input).unwrap();
    for name in ["source.pdf", "full_text.txt", "document.json"] {
        std::fs::copy(origin.join(name), input.join(name)).unwrap();
    }
    let text = std::fs::read(input.join("full_text.txt")).unwrap();
    let document = std::fs::read(input.join("document.json")).unwrap();
    let manifest = json!({"approval_ref":"fixture-only-no-provider-approval","source_sha256":hex(&Sha256::digest(pdf)),"text_sha256":hex(&Sha256::digest(&text)),"document_sha256":hex(&Sha256::digest(&document)),
        "config_sha256":hex(&config.sha256()),"provider":"Gemini","model":model,"max_requests":11,"max_input_tokens":1048576,"max_output_tokens":24000,
        "input_usd_per_million":if modern {"1.5"} else {"0.75"},"output_usd_per_million":if modern {"7.5"} else {"3.75"},"max_usd":if modern {"20"} else {"9.65"},"max_upload_requests":2,"max_poll_requests":2});
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let manifest_hash = Sha256::digest(&bytes).into();
    std::fs::write(input.join("manifest.json"), bytes).unwrap();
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
    let instance = Uuid::new_v4();
    let identity =
        json!({"owner_id":owner,"pid":std::process::id(),"instance_id":instance}).to_string();
    db.blocking_call(move |c| {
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
    let worker = open_db(&paths, DbAccess::Worker).unwrap();
    let prepared = load_validation_input(
        &worker,
        &root,
        &lease.scope,
        &owner,
        instance,
        manifest_hash,
    )
    .unwrap();
    let stages: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/stages-v1.json")).unwrap();
    let synth: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/stage/synthesis-v1.json")).unwrap();
    let mut responses = vec![
        response(&stages, "screening", "screening_gemini_ok", "screening-1"),
        response(
            &stages,
            "visual",
            "visual_gemini_pdf_chain_start",
            "visual-1",
        ),
        response(
            &stages,
            "recipe",
            "recipe_gemini_chain_continue",
            "recipe-1",
        ),
        response(&stages, "deep_dive", "deep_gemini_continue", "deep-1"),
        response(&synth, "synthesis", "synth_gemini_continue", "synthesis-1"),
    ];
    for (index, fields) in [
        (2, json!({"safety_notes":"fixture"})),
        (
            3,
            json!({"solution":"fixture","strengths":["fixture"],"weaknesses":["fixture"],"comparison_scope":"in_paper_only","novelty_assessment":"fixture","comparison_to_prior_work":"fixture","suggested_improvements":["fixture"],"follow_up_questions":["fixture"],"practical_applications":["fixture"]}),
        ),
    ] {
        let mut wire: serde_json::Value = serde_json::from_slice(&responses[index]).unwrap();
        let content = &mut wire["steps"][0]["content"][0]["text"];
        let mut payload: serde_json::Value =
            serde_json::from_str(content.as_str().unwrap()).unwrap();
        payload
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        *content = json!(payload.to_string());
        responses[index] = wire.to_string().into_bytes();
    }
    let fake = Arc::new(GeminiFake {
        responses: Mutex::new(responses),
        calls: Mutex::new(vec![]),
        uploads: Mutex::new(0),
        polls: Mutex::new(0),
    });
    let ledger = Arc::new(Ledger::open(worker.clone(), root.join("validation-spool")).unwrap());
    let gateway = Arc::new(LedgerGateway {
        ledger,
        scope: lease.scope.clone(),
        transport: fake.clone(),
        keys: HashMap::from([(ProviderId::Gemini, SecretString::from("fixture-only"))]),
        cancel: prepared.context.cancel.clone(),
        owner_id: owner.clone(),
        worker_instance_id: instance,
        live_budget: Some(prepared.budget.clone()),
    });
    let files = GeminiFilesTransport::new(gateway.clone(), 2, 2).unwrap();
    let key = SecretString::from("fixture-only");
    let policy = sasoo_backend::providers::gemini::FilePollPolicy::bounded(
        2,
        std::time::Duration::ZERO,
        std::time::Duration::from_secs(5),
    )
    .unwrap();
    let file = sasoo_backend::providers::gemini::upload_pdf_with_policy(
        &prepared.pdf_path,
        &prepared.budget.source_sha256,
        policy,
        &files,
        &key,
    )
    .await
    .unwrap();
    let cancel = prepared.context.cancel.clone();
    let publisher = AnalysisPublisher::open(
        worker.clone(),
        root.join("analysis-artifacts"),
        owner,
        instance,
    )
    .unwrap();
    let driver = RealDriver::new(
        prepared.context,
        gateway,
        publisher,
        prepared.full_text,
        prepared.visual,
        true,
    )
    .unwrap()
    .with_validation_pdf(ChainSource::GeminiFile(file))
    .unwrap();
    let result = run_pipeline(&driver, &cancel, true, true).await.unwrap();
    assert_eq!(result.stages.len(), 6);
    assert_eq!(fake.calls.lock().unwrap().len(), 5);
    assert_eq!(
        (*fake.uploads.lock().unwrap(), *fake.polls.lock().unwrap()),
        (2, 2)
    );
    if modern {
        let versions = result
            .stages
            .iter()
            .map(|s| s.version_id)
            .collect::<Vec<_>>();
        driver
            .finish_validated_pdf(&versions, manifest_hash)
            .unwrap();
        return;
    }
    driver
        .finish_partial(
            &result
                .stages
                .iter()
                .map(|s| s.version_id)
                .collect::<Vec<_>>(),
        )
        .unwrap();
}
