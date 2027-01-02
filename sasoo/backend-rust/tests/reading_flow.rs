//! Quick Check, reader explanation, Core/Reader isolation and the opt-in record, over HTTP
//! with a fake model. No provider is contacted.
use axum::{
    Extension,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use rusqlite::Connection;
use sasoo_backend::{
    analysis::config::{ConfigInput, FrozenAgent, PdfIdentity, resolve_config},
    http::{ApiState, analysis::AnalysisService, build_router, library::LibraryReader},
    runtime::{
        accept::{AcceptInput, PdfPreparationReceipt},
        interactive::InteractiveRequest,
        publish::{AnalysisPublisher, AnalysisReader, ArtifactProvenance, ArtifactValidator},
        reading::ReadingModel,
    },
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, ensure_reading_sessions_schema, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{
        AttemptId, CommitScope, ExecutionId, Generation, KeyEpoch, PaperEpoch, PaperId, ProviderId,
        SecretRef, StageVerdict,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tempfile::TempDir;
use tower::ServiceExt;

const SECRET_CONTEXT: &str = "SECRET_READER_CONTEXT_551";
const SECRET_KEY: &str = "SECRET_ANSWER_KEY_662";
const ANSWER_TEXT: &str = "Use a held-out turbulence set, SECRET_FREE_TEXT_773.";

struct Fixture {
    router: axum::Router,
    db: Db,
    paths: RuntimePaths,
    calls: Arc<Mutex<Vec<(String, String)>>>,
    replies: Arc<Mutex<HashMap<String, String>>>,
    direct: Arc<AtomicUsize>,
    core: Arc<AtomicUsize>,
    _dir: TempDir,
}

struct Valid;
impl ArtifactValidator for Valid {
    fn validate(&self, _: &Value) -> StageVerdict {
        StageVerdict::Valid
    }
}

fn quiz_reply() -> String {
    let stages = [
        "foundation",
        "mechanism",
        "interpretation",
        "application",
        "transfer",
    ];
    let items: Vec<Value> = stages
        .iter()
        .enumerate()
        .map(|(i, stage)| {
            json!({
                "item_id": format!("q{}", i + 1), "stage": stage,
                "concept_id": format!("concept {i}"),
                "prerequisite_source_ids": ["src:abstract"],
                "prompt": format!("question {i}?"), "choices": ["a","b","c","d"],
                "correct_index": 1, "misconceptions": ["","","",""], "supplement_module": "basics",
                "rubric": if i == 4 { json!([{"criterion_id":"c1","description":"held-out test","expected_key":SECRET_KEY}]) } else { json!([]) },
            })
        })
        .collect();
    json!({ "items": items }).to_string()
}

fn config() -> ConfigInput {
    ConfigInput {
        schema_version: 1,
        provider_roles: BTreeMap::from([("screening".into(), ProviderId::Gemini)]),
        models: BTreeMap::from([("screening".into(), "frozen-text-model".into())]),
        efforts: BTreeMap::from([("screening".into(), Some("low".into()))]),
        prompt_schema_hashes: BTreeMap::from([("screening-prompt".into(), [2; 32])]),
        raw_agent_hash: None,
        frozen_agent_catalog: vec![FrozenAgent {
            name: "photon".into(),
            enabled: true,
            keywords: vec![],
            raw_md: "# photon".into(),
            sha256: Sha256::digest(b"# photon").into(),
        }],
        agent_selection_policy_version: "legacy-policy-v1".into(),
        profile: json!({}),
        focus: json!({}),
        pdf_identity: PdfIdentity {
            source_sha256: [7; 32],
            engine: "legacy-explicit".into(),
            engine_revision: "fixture-v1".into(),
            options_hash: [8; 32],
        },
        limits: BTreeMap::from([("max_output_tokens".into(), 8192)]),
        cache_version: "legacy-v1".into(),
        secret_refs: vec![SecretRef {
            provider: ProviderId::Gemini,
            epoch: KeyEpoch(1),
        }],
    }
}

type Prepare = Arc<dyn Fn(PaperId) -> sasoo_backend::error::Result<AcceptInput> + Send + Sync>;

fn prepare_with(count: Arc<AtomicUsize>) -> Prepare {
    Arc::new(move |paper_id| {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(AcceptInput {
            paper_id,
            pdf_receipt: PdfPreparationReceipt {
                paper_id,
                paper_epoch: PaperEpoch(0),
                source_sha256: [7; 32],
                extraction_version: "fixture-v1".into(),
                ready: true,
            },
            config: resolve_config(&config())?,
            settings_revision: 0,
        })
    })
}

fn setup() -> Fixture {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    let paper_dir = root.join("library").join("paper-8");
    std::fs::create_dir_all(&paper_dir).unwrap();
    let pdf_path = paper_dir.join("paper.pdf");
    let pdf_bytes = b"%PDF-1.4\n%fixture\n%%EOF\n";
    std::fs::write(&pdf_path, pdf_bytes).unwrap();
    let meta = std::fs::metadata(&pdf_path).unwrap();
    let mtime_ns = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let pdf_sha = format!("{:x}", sha2::Sha256::digest(pdf_bytes));
    let full_text = "--- Page 1 ---\n\
         Wavefront Reconstruction with Diffractive Optical Neural Networks\n\
         Nature Photonics 2026\n\
         DOI: 10.1000/optics.2026\n\n\
         Abstract\n\
         We present an all-optical diffractive neural network for wavefront reconstruction at 532 nm wavelength.\n\n\
         1. Introduction\n\
         Phase retrieval from intensity measurements is critical in optical imaging and adaptive optics systems.\n\n\
         Figure 1. Experimental optical setup with spatial light modulator.\n\
         Table 1. Reconstruction RMSE across turbulence strengths.\n\n\
         --- Page 2 ---\n\
         2. Conclusion\n\
         Our method achieves real-time wavefront reconstruction with low alignment sensitivity across broad bandwidths.\n\n\
         References\n\
         [1] J. W. Goodman, Introduction to Fourier Optics, 3rd ed., Roberts and Company Publishers, 2005.\n\
         [2] X. Lin, Y. Rivenson, N. T. Yardimci, M. Veli, Y. Luo, M. Jarrahi, and A. Ozcan, All-optical machine learning using diffractive deep neural networks, Science 361, 1004-1008, 2018.\n";
    let manifest = json!({
        "parser_version": "legacy-v1",
        "pdf_sha256": pdf_sha,
        "pdf_size": meta.len(),
        "pdf_mtime_ns": mtime_ns,
        "full_text": full_text,
    });
    std::fs::write(
        paper_dir.join(".odl_manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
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
        "INSERT INTO papers(id,title,folder_name,authors,status) VALUES(8,'Wavefront Reconstruction','paper-8','Kim et al.','completed')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('ai_provider','gemini')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('gemini_model','gemini-helium')",
        [],
    )
    .unwrap();
    for (key, value) in [
        ("research_areas", r#"["bio_medical"]"#),
        ("research_context", SECRET_CONTEXT),
        ("default_explanation_level", "phd"),
    ] {
        conn.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2)",
            [key, value],
        )
        .unwrap();
    }
    drop(conn);

    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    ensure_reading_sessions_schema(&db).unwrap();
    db.blocking_call(|c| {
        c.execute_batch(
            "INSERT INTO runtime_credential_epochs(provider,epoch) VALUES('gemini',1);
             INSERT INTO settings(key,value) VALUES('gemini_api_key','enc:v1:synthetic');",
        )
        .unwrap();
        c.execute(
            "INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256) VALUES(8,0,?1)",
            [vec![7u8; 32]],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    let artifacts = root.join("artifacts");
    std::fs::create_dir_all(artifacts.join("results")).unwrap();
    let ro_db = open_db(&paths, DbAccess::ReadOnly).unwrap();
    let analysis_reader = AnalysisReader::open(ro_db, artifacts).unwrap();
    // The two prepare closures differ only in whether the reader may reach the Core config.
    let direct = Arc::new(AtomicUsize::new(0));
    let core = Arc::new(AtomicUsize::new(0));
    let service = AnalysisService::new(db.clone(), analysis_reader, prepare_with(direct.clone()))
        .unwrap()
        .with_core_prepare(prepare_with(core.clone()));
    let reader = LibraryReader::with_runtime(&root, Arc::new(service)).unwrap();

    let state = ApiState {
        api_token: Some("tok".into()),
        shutdown_token: None,
        production: false,
        library_path: root.join("library"),
        shutdown_signal: None,
        library: Some(Arc::new(reader)),
        paper_service: None,
        #[cfg(feature = "pdf-xberg-native")]
        pdf_candidate: None,
    };

    let calls: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let replies: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::from([
        ("quiz".to_owned(), quiz_reply()),
        ("grade".to_owned(), json!({"complete":true,"criteria":[{"criterion_id":"c1","supported":true,"quoted_span":"held-out"}]}).to_string()),
        ("explain".to_owned(), json!({"headline":"핵심","summary_ko":"요약","concept_notes":[],"next_step_ko":"다음"}).to_string()),
    ])));
    let (seen, answers) = (calls.clone(), replies.clone());
    let model = ReadingModel(Arc::new(move |request: InteractiveRequest| {
        let seen = seen.clone();
        let reply = answers.lock().unwrap()[&request.purpose].clone();
        Box::pin(async move {
            seen.lock().unwrap().push((
                request.purpose.clone(),
                format!(
                    "{}\n{}",
                    request.instructions.unwrap_or_default(),
                    request.prompt
                ),
            ));
            Ok(json!({"text": reply, "model": "gemini-helium"}))
        })
    }));
    Fixture {
        router: build_router(state).layer(Extension(model)),
        db,
        paths,
        calls,
        replies,
        direct,
        core,
        _dir: dir,
    }
}

async fn send(
    router: &axum::Router,
    method: &str,
    path: &str,
    owner: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("Authorization", "Bearer tok");
    if let Some(o) = owner {
        req = req.header("x-sasoo-owner", o);
    }
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&v).unwrap())
        }
        None => Body::empty(),
    };
    let resp = router
        .clone()
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes)}));
    (status, json)
}

async fn post(f: &Fixture, path: &str, body: Value) -> (StatusCode, Value) {
    send(&f.router, "POST", path, None, Some(body)).await
}

async fn new_session(f: &Fixture, request_id: &str) -> (String, u64) {
    let (status, view) = post(
        f,
        "/api/papers/8/reading-sessions",
        json!({"request_id":request_id}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{view}");
    (
        view["session"]["session_id"].as_str().unwrap().to_owned(),
        view["session"]["revision"].as_u64().unwrap(),
    )
}

fn path(id: &str, action: &str) -> String {
    format!("/api/reading-sessions/{id}/{action}")
}

fn purposes(f: &Fixture) -> Vec<String> {
    f.calls
        .lock()
        .unwrap()
        .iter()
        .map(|c| c.0.clone())
        .collect()
}

fn answers() -> Value {
    json!([
        {"item_id":"q1","selected_index":1},
        {"item_id":"q2","selected_index":0},
        {"item_id":"q3","dont_know":true},
        {"item_id":"q5","short_answer":ANSWER_TEXT}
    ])
}

/// Accept has already happened; publish a deep_dive row and settle the execution.
fn finish_core(f: &Fixture, execution: &str) {
    let execution = uuid::Uuid::parse_str(execution).unwrap();
    let attempt = uuid::Uuid::new_v4();
    let instance = uuid::Uuid::new_v4();
    let owner: String =
        f.db.blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    let publisher = AnalysisPublisher::open(
        open_db(&f.paths, DbAccess::Worker).unwrap(),
        f.paths.app_data_root.join("artifacts"),
        owner,
        instance,
    )
    .unwrap();
    f.db.blocking_call(move |c| {
        c.execute("UPDATE runtime_executions SET state='running', current_attempt_id=?1, generation=1 WHERE execution_id=?2", rusqlite::params![attempt.to_string(), execution.to_string()]).unwrap();
        c.execute("UPDATE analysis_runs SET status='running',generation=1,pid=?1 WHERE paper_id=8", [std::process::id()]).unwrap();
        c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) SELECT ?1,?2,8,1,'running','fixture','fixture',json_object('owner_id',owner_id,'pid',?3,'instance_id',?4),1 FROM runtime_server_state WHERE singleton=1", rusqlite::params![attempt.to_string(), execution.to_string(), std::process::id(), instance.to_string()]).unwrap();
        Ok(())
    })
    .unwrap();
    let scope = CommitScope {
        paper_id: PaperId(8),
        execution_id: ExecutionId(execution),
        attempt_id: AttemptId(attempt),
        generation: Generation(1),
    };
    let row = json!({"phase":"deep_dive","result":"{\"detailed_analysis\":\"CORE_FINDING_884\"}","tokens_in":1,"tokens_out":1,"cost_usd":0.0});
    let staged = publisher
        .stage_artifact(
            &scope,
            "analysis/deep_dive",
            &serde_json::to_vec(&row).unwrap(),
            ArtifactProvenance {
                source_sha256: [7; 32],
                config_sha256: resolve_config(&config()).unwrap().sha256(),
                text_sha256: [8; 32],
                input_sha256: [9; 32],
            },
            &Valid,
        )
        .unwrap();
    let version = publisher.publish_checkpoint(&staged, &Valid).unwrap();
    // Settle as partial with the published row, as the pipeline does when a later stage fails.
    f.db.blocking_call(move |c| {
        c.execute("INSERT INTO runtime_latest(paper_id,resource_key,version_id) VALUES(8,'analysis/deep_dive',?1)", [version.0.to_string()]).unwrap();
        c.execute("UPDATE runtime_executions SET state='partial' WHERE execution_id=?1", [execution.to_string()]).unwrap();
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn quick_check_hides_the_key_scores_once_and_gates_core() {
    let f = setup();
    let (id, revision) = new_session(&f, "c1").await;

    let early = post(
        &f,
        &path(&id, "deep"),
        json!({"request_id":"d0","expected_revision":revision}),
    )
    .await;
    assert_eq!(early.0, StatusCode::CONFLICT);

    let quiz_body = json!({"request_id":"quiz-1","expected_revision":revision});
    let (status, view) = post(&f, &path(&id, "quiz"), quiz_body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["session"]["state"], "quiz_ready");
    assert_eq!(view["quiz"]["items"].as_array().unwrap().len(), 5);
    let text = view.to_string();
    assert!(!text.contains(SECRET_KEY) && !text.contains("correct_index"));
    // Same request_id replays without a second call.
    assert_eq!(
        post(&f, &path(&id, "quiz"), quiz_body).await.0,
        StatusCode::OK
    );
    assert_eq!(purposes(&f), ["quiz"]);
    assert!(!f.calls.lock().unwrap()[0].1.contains(SECRET_CONTEXT));
    // No Core while the quiz is open.
    let open = post(
        &f,
        &path(&id, "deep"),
        json!({"request_id":"d1","expected_revision":view["session"]["revision"]}),
    )
    .await;
    assert_eq!(open.0, StatusCode::CONFLICT);
    assert_eq!(
        f.core.load(Ordering::SeqCst) + f.direct.load(Ordering::SeqCst),
        0
    );

    let revision = view["session"]["revision"].as_u64().unwrap();
    let stale = post(
        &f,
        &path(&id, "submit"),
        json!({"request_id":"s0","expected_revision":revision - 1,"answers":answers()}),
    )
    .await;
    assert_eq!(stale.0, StatusCode::CONFLICT);
    let bad = post(&f, &path(&id, "submit"), json!({"request_id":"s1","expected_revision":revision,"answers":[{"item_id":"nope","selected_index":0}]})).await;
    assert_eq!(bad.0, StatusCode::UNPROCESSABLE_ENTITY);
    let other = send(
        &f.router,
        "POST",
        &path(&id, "submit"),
        Some("someone-else"),
        Some(json!({"request_id":"s2","expected_revision":revision,"answers":[]})),
    )
    .await;
    assert_eq!(other.0, StatusCode::FORBIDDEN);

    let submit = json!({"request_id":"s3","expected_revision":revision,"answers":answers()});
    let (status, view) = post(&f, &path(&id, "submit"), submit.clone()).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["session"]["state"], "reader_ready");
    assert_eq!(
        view["reader_plan"]["concepts"]["concept 0"]["state"],
        "demonstrated"
    );
    assert_eq!(
        view["reader_plan"]["concepts"]["concept 1"]["state"],
        "needs_support"
    );
    assert_eq!(
        view["reader_plan"]["concepts"]["concept 4"]["state"],
        "demonstrated"
    );
    assert!(!view.to_string().contains("SECRET_FREE_TEXT_773"));
    assert_eq!(
        post(&f, &path(&id, "submit"), submit).await.0,
        StatusCode::OK
    );
    assert_eq!(purposes(&f), ["quiz", "grade"]);
    // Long-term record is off by default, and free text is stored nowhere.
    let leaked: i64 =
        f.db.blocking_call(|c| {
            Ok(c.query_row(
                "SELECT (SELECT count(*) FROM reading_concept_mastery)
              + (SELECT count(*) FROM quiz_attempts WHERE result_json LIKE '%773%')
              + (SELECT count(*) FROM reading_sessions WHERE reader_plan_json LIKE '%773%')
              + (SELECT count(*) FROM reading_session_requests WHERE response_json LIKE '%773%')",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    assert_eq!(leaked, 0);
}

#[tokio::test]
async fn invalid_quiz_waits_and_can_be_skipped() {
    let f = setup();
    f.replies
        .lock()
        .unwrap()
        .insert("quiz".into(), json!({"items":[]}).to_string());
    let (id, revision) = new_session(&f, "c1").await;
    let (status, view) = post(
        &f,
        &path(&id, "quiz"),
        json!({"request_id":"q","expected_revision":revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["quiz_waiting"], true);
    assert_eq!(view["session"]["state"], "skimmed");
    let revision = view["session"]["revision"].as_u64().unwrap();
    let (status, view) = post(
        &f,
        &path(&id, "reuse"),
        json!({"request_id":"r","expected_revision":revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["session"]["state"], "reader_ready");
    assert_eq!(view["reader_plan"]["source"], "profile");
    assert_eq!(purposes(&f), ["quiz"]);
}

#[tokio::test]
async fn core_is_reader_free_and_explain_is_cached_per_reader_key() {
    let f = setup();
    let (id, revision) = new_session(&f, "c1").await;
    let (_, view) = post(
        &f,
        &path(&id, "reuse"),
        json!({"request_id":"r","expected_revision":revision}),
    )
    .await;
    let revision = view["session"]["revision"].as_u64().unwrap();
    let deep = json!({"request_id":"d","expected_revision":revision});
    let (status, view) = post(&f, &path(&id, "deep"), deep.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{view}");
    assert_eq!(view["session"]["state"], "analyzing");
    assert_eq!(
        post(&f, &path(&id, "deep"), deep).await.0,
        StatusCode::ACCEPTED
    );
    // A reading session only ever prepares the reader-free input, and prepares it once.
    assert_eq!(
        (
            f.core.load(Ordering::SeqCst),
            f.direct.load(Ordering::SeqCst)
        ),
        (1, 0)
    );

    let execution = view["core_execution_id"].as_str().unwrap().to_owned();
    finish_core(&f, &execution);
    let (status, view) = send(
        &f.router,
        "GET",
        &format!("/api/reading-sessions/{id}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["session"]["state"], "published", "{view}");
    assert_eq!(view["session"]["core_ref"], execution.as_str());

    let explain = |request: &str, goal: &str| json!({"request_id":request,"expected_revision":view["session"]["revision"],"goal":goal,"locale":"ko"});
    let (status, first) = post(&f, &path(&id, "explain"), explain("e1", "learn")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["explanation"]["content"]["headline"], "핵심");
    assert_eq!(
        post(&f, &path(&id, "explain"), explain("e2", "learn"))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(purposes(&f), ["explain"]);
    let sent = f.calls.lock().unwrap()[0].1.clone();
    assert!(sent.contains("CORE_FINDING_884") && sent.contains("phd"));
    // A different goal is a different reader key.
    assert_eq!(
        post(&f, &path(&id, "explain"), explain("e3", "critique"))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(purposes(&f), ["explain", "explain"]);
    let other = send(
        &f.router,
        "POST",
        &path(&id, "explain"),
        Some("someone-else"),
        Some(explain("e4", "learn")),
    )
    .await;
    assert_eq!(other.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn long_term_record_is_opt_in_editable_and_resettable() {
    let f = setup();
    let record = || send(&f.router, "GET", "/api/reading-record", None, None);
    assert_eq!(record().await.1["enabled"], false);
    assert_eq!(
        send(
            &f.router,
            "PUT",
            "/api/reading-record",
            None,
            Some(json!({"enabled":true}))
        )
        .await
        .0,
        StatusCode::OK
    );

    let run = |n: u32| {
        let f = &f;
        async move {
            let (id, revision) = new_session(f, &format!("c{n}")).await;
            let (_, view) = post(
                f,
                &path(&id, "quiz"),
                json!({"request_id":format!("q{n}"),"expected_revision":revision}),
            )
            .await;
            let (status, view) = post(f, &path(&id, "submit"), json!({"request_id":format!("s{n}"),"expected_revision":view["session"]["revision"],"answers":answers()})).await;
            assert_eq!(status, StatusCode::OK, "{view}");
        }
    };
    run(1).await;
    let (_, view) = record().await;
    let concepts = view["concepts"].as_array().unwrap();
    // "모르겠어요" and unanswered items add no long-term evidence.
    assert_eq!(concepts.len(), 3, "{view}");
    assert_eq!(concepts[0]["concept_id"], "concept 0");
    assert_eq!(concepts[0]["state"], "demonstrated");
    assert_eq!(concepts[0]["evidence_count"], 1);
    assert!(concepts[0]["updated_at_ms"].as_i64().unwrap() > 0);

    let (status, view) = send(
        &f.router,
        "PUT",
        "/api/reading-record/concept",
        None,
        Some(json!({"concept_id":"concept 0","state":"needs_support"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["concepts"][0]["state"], "needs_support");
    let other = send(
        &f.router,
        "GET",
        "/api/reading-record",
        Some("someone-else"),
        None,
    )
    .await;
    assert_eq!(other.1["concepts"], json!([]));

    send(
        &f.router,
        "PUT",
        "/api/reading-record",
        None,
        Some(json!({"enabled":false})),
    )
    .await;
    run(2).await;
    let (_, view) = record().await;
    assert_eq!(view["concepts"][0]["evidence_count"], 1);
    let (status, view) = send(&f.router, "DELETE", "/api/reading-record", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["concepts"], json!([]));
}
