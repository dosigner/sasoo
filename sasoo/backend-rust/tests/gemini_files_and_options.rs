//! Contract tests for:
//! - Gemini Files API ACTIVE readiness polling, bounds, timeouts, and budget/ledger integration
//! - v1beta Decisions API (`gemini-decision-1`: noul / choice / score + 0-output usage)
//! - Nano Banana 3 image request options (`background: transparent`, `svg_layering`)
//! - Minimal `HttpsTransport` URL allowlist (GA v1 default, explicit v1beta-only surfaces)
use rust_decimal::Decimal;
use sasoo_backend::{
    analysis::pricing::{price, standard_rates},
    error::{Result, SasooError},
    providers::{
        gemini::{
            DECISION_MODEL, DECISIONS_URL, DecisionAnswer, DecisionQuestion, DecisionRequestSpec,
            FILES_URL, FilePollPolicy, INTERACTIONS_BETA_URL, INTERACTIONS_URL, ImageRequestSpec,
            ImageResponseFormatOptions, MAX_FILE_POLL_INTERVAL, MAX_FILE_POLL_TIMEOUT,
            MAX_FILE_POLLS, NANO_BANANA_3_MODEL, NoulCriteria, UPLOAD_URL, build_decision_request,
            build_image_request, create_decision, ensure_file_active, extract_output_images,
            parse_decision_response, poll_pdf_ready_with_policy, upload_pdf,
            upload_pdf_with_policy,
        },
        openai::RESPONSES_URL,
        transport::{
            BoxFuture, HttpRequest, HttpResponse, HttpsTransport, ResponseStream, Transport,
            is_allowed_provider_url,
        },
        types::{InputPart, PdfPart, ProviderFileRef, ProviderInput, RequestOutcome, UsageState},
    },
    runtime::{
        gateway::{GeminiFilesTransport, LedgerGateway},
        ledger::{Ledger, LiveBudget},
    },
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{AttemptId, CommitScope, ExecutionId, Generation, PaperId, ProviderId},
};
use secrecy::SecretString;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    str::FromStr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn tiny_pdf() -> (PathBuf, [u8; 32]) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/provider/tiny.pdf");
    let sha: [u8; 32] = Sha256::digest(std::fs::read(&path).unwrap()).into();
    (path, sha)
}

enum FakeAction {
    Response(HttpResponse),
    Delay(Duration, HttpResponse),
    Err(String),
}

struct ScriptedTransport {
    actions: Mutex<VecDeque<FakeAction>>,
    seen: Mutex<Vec<HttpRequest>>,
}

impl ScriptedTransport {
    fn new(actions: Vec<FakeAction>) -> Self {
        Self {
            actions: Mutex::new(actions.into()),
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl Transport for ScriptedTransport {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            self.seen.lock().unwrap().push(req);
            let action = self
                .actions
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra HTTP call");
            match action {
                FakeAction::Response(resp) => Ok(resp),
                FakeAction::Delay(d, resp) => {
                    tokio::time::sleep(d).await;
                    Ok(resp)
                }
                FakeAction::Err(msg) => Err(SasooError::OutcomeUnknown(msg)),
            }
        })
    }

    fn send_stream(&self, _: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        unreachable!()
    }
}

fn upload_start_ok() -> FakeAction {
    FakeAction::Response(HttpResponse {
        status: 200,
        headers: vec![(
            "x-goog-upload-url".into(),
            format!("{UPLOAD_URL}?upload_id=test"),
        )],
        body: vec![],
    })
}

fn json_ok(value: Value) -> FakeAction {
    FakeAction::Response(HttpResponse {
        status: 200,
        headers: vec![],
        body: serde_json::to_vec(&value).unwrap(),
    })
}

#[tokio::test]
async fn files_upload_verifies_active_without_duplicate_polls_and_handles_all_states() {
    let (pdf, sha) = tiny_pdf();
    let key = SecretString::from("fixture-key");
    let fast_policy = FilePollPolicy::bounded(3, Duration::ZERO, Duration::from_secs(5)).unwrap();

    // 1. Finalize already ACTIVE -> 0 GET polls (no redundant polling).
    let active_immediately = ScriptedTransport::new(vec![
        upload_start_ok(),
        json_ok(
            json!({"file": {"name": "files/fast1", "uri": "https://generativelanguage.googleapis.com/v1beta/files/fast1", "state": "ACTIVE"}}),
        ),
    ]);
    let file = upload_pdf_with_policy(&pdf, &sha, fast_policy, &active_immediately, &key)
        .await
        .unwrap();
    assert_eq!(
        file.uri,
        "https://generativelanguage.googleapis.com/v1beta/files/fast1"
    );
    assert_eq!(active_immediately.seen.lock().unwrap().len(), 2);

    // 2. Finalize PROCESSING -> poll PROCESSING -> ACTIVE -> succeeds with 2 GET polls.
    let processing_then_active = ScriptedTransport::new(vec![
        upload_start_ok(),
        json_ok(
            json!({"file": {"name": "files/wait1", "uri": "https://generativelanguage.googleapis.com/v1beta/files/wait1", "state": "PROCESSING"}}),
        ),
        json_ok(json!({"name": "files/wait1", "state": "PROCESSING"})),
        json_ok(json!({"name": "files/wait1", "state": "ACTIVE"})),
    ]);
    let file = upload_pdf_with_policy(&pdf, &sha, fast_policy, &processing_then_active, &key)
        .await
        .unwrap();
    assert_eq!(
        file.uri,
        "https://generativelanguage.googleapis.com/v1beta/files/wait1"
    );
    assert_eq!(processing_then_active.seen.lock().unwrap().len(), 4);

    // 3. Finalize FAILED -> fails immediately with 0 polls and surfaces message.
    let finalize_failed = ScriptedTransport::new(vec![
        upload_start_ok(),
        json_ok(
            json!({"file": {"name": "files/bad1", "uri": "files/bad1", "state": "FAILED", "error": {"message": "corrupt pdf"}}}),
        ),
    ]);
    let err = upload_pdf_with_policy(&pdf, &sha, fast_policy, &finalize_failed, &key)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("corrupt pdf"));
    assert_eq!(finalize_failed.seen.lock().unwrap().len(), 2);

    // 4. Poll returns FAILED.
    let poll_failed = ScriptedTransport::new(vec![
        json_ok(json!({"name": "files/f1", "state": "PROCESSING"})),
        json_ok(
            json!({"name": "files/f1", "state": "FAILED", "error": {"message": "too many pages"}}),
        ),
    ]);
    let err = poll_pdf_ready_with_policy("files/f1", fast_policy, &poll_failed, &key)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too many pages"));

    // 5. Poll returns unknown / unspecified state.
    for state in [json!("STATE_UNSPECIFIED"), json!("WEIRD"), Value::Null] {
        let unknown =
            ScriptedTransport::new(vec![json_ok(json!({"name": "files/u1", "state": state}))]);
        let err = poll_pdf_ready_with_policy("files/u1", fast_policy, &unknown, &key)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("unknown"));
    }

    // 6. Poll exceeds max_polls while stuck in PROCESSING.
    let stuck = ScriptedTransport::new(vec![
        json_ok(json!({"name": "files/s1", "state": "PROCESSING"})),
        json_ok(json!({"name": "files/s1", "state": "PROCESSING"})),
    ]);
    let cap2 = FilePollPolicy::bounded(2, Duration::ZERO, Duration::from_secs(5)).unwrap();
    let err = poll_pdf_ready_with_policy("files/s1", cap2, &stuck, &key)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("poll limit reached"));
    assert_eq!(stuck.seen.lock().unwrap().len(), 2);

    // 7. Poll HTTP error (500 / 404).
    let http_err = ScriptedTransport::new(vec![FakeAction::Response(HttpResponse {
        status: 503,
        headers: vec![],
        body: b"unavailable".to_vec(),
    })]);
    let err = poll_pdf_ready_with_policy("files/h1", fast_policy, &http_err, &key)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("HTTP 503"));

    // 8. Timeout fires when polling exceeds policy.timeout.
    let slow = ScriptedTransport::new(vec![FakeAction::Delay(
        Duration::from_millis(120),
        json_ok_response(json!({"name": "files/t1", "state": "ACTIVE"})),
    )]);
    let short_timeout =
        FilePollPolicy::bounded(2, Duration::from_millis(10), Duration::from_millis(25)).unwrap();
    let err = poll_pdf_ready_with_policy("files/t1", short_timeout, &slow, &key)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("timed out"));

    // 9. Existing ProviderFileRef verified via ensure_file_active.
    let verify_existing = ScriptedTransport::new(vec![json_ok(
        json!({"name": "files/cached9", "state": "ACTIVE"}),
    )]);
    let cached_ref = ProviderFileRef {
        provider: ProviderId::Gemini,
        uri: "https://generativelanguage.googleapis.com/v1beta/files/cached9".into(),
        expires_at: None,
        source_sha256: sha,
    };
    ensure_file_active(&cached_ref, fast_policy, &verify_existing, &key)
        .await
        .unwrap();
    assert_eq!(
        verify_existing.seen.lock().unwrap()[0].url,
        format!("{FILES_URL}/cached9")
    );

    // 10. Unbounded poll limits / intervals / timeouts are rejected before sending.
    assert!(FilePollPolicy::bounded(0, Duration::ZERO, Duration::from_secs(1)).is_err());
    assert!(
        FilePollPolicy::bounded(MAX_FILE_POLLS + 1, Duration::ZERO, Duration::from_secs(1))
            .is_err()
    );
    assert!(
        FilePollPolicy::bounded(
            1,
            MAX_FILE_POLL_INTERVAL + Duration::from_secs(1),
            Duration::from_secs(5)
        )
        .is_err()
    );
    assert!(FilePollPolicy::bounded(1, Duration::ZERO, Duration::ZERO).is_err());
    assert!(
        FilePollPolicy::bounded(
            1,
            Duration::ZERO,
            MAX_FILE_POLL_TIMEOUT + Duration::from_secs(1)
        )
        .is_err()
    );
}

fn json_ok_response(value: Value) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![],
        body: serde_json::to_vec(&value).unwrap(),
    }
}

#[tokio::test]
async fn files_upload_active_polling_honors_gemini_files_transport_budget_and_ledger() {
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
        default_library_root: root.join("library"),
        library_root: root.join("library"),
        library_search_roots: vec![root.join("library")],
        owner_lock_path: root.join("owner.lock"),
    };
    let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    drop(conn);
    let db: Db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let (pdf, sha) = tiny_pdf();
    let scope = CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(Uuid::new_v4()),
        attempt_id: AttemptId(Uuid::new_v4()),
        generation: Generation(1),
    };
    let instance = Uuid::new_v4();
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
    let identity =
        json!({"owner_id": owner, "pid": std::process::id(), "instance_id": instance.to_string()})
            .to_string();
    let s = scope.clone();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'s','s','analyzing')", []).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,cancel_requested,attempts) VALUES(1,'running',1,0,1)", []).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![sha.as_slice(), s.execution_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) VALUES(?1,1,1,?2,'s',?3,?4,0,'running',?5,1,1)", rusqlite::params![s.execution_id.0.to_string(), sha.as_slice(), b"s".as_slice(), vec![7u8;32], s.attempt_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) VALUES(?1,?2,1,1,'running','','s',?3,1)", rusqlite::params![s.attempt_id.0.to_string(), s.execution_id.0.to_string(), identity]).unwrap();
        Ok(())
    }).unwrap();

    // Allow only 1 poll; server stays PROCESSING -> budget blocks 2nd poll without bypassing ledger.
    let inner = Arc::new(ScriptedTransport::new(vec![
        upload_start_ok(),
        json_ok(json!({"file": {"name": "files/b1", "uri": "files/b1", "state": "PROCESSING"}})),
        json_ok(json!({"name": "files/b1", "state": "PROCESSING"})),
    ]));
    let budget = LiveBudget {
        one_shot_epoch: None,
        production: false,
        policy_version: "b".repeat(64),
        config_sha256: [7; 32],
        source_sha256: sha,
        provider: ProviderId::Gemini,
        model: "gemini-4-hydrogen".into(),
        max_requests: 5,
        max_input_tokens: 1_000_000,
        max_output_tokens: 4096,
        input_usd_per_million: Decimal::from_str("1.50").unwrap(),
        output_usd_per_million: Decimal::from_str("7.50").unwrap(),
        max_usd: Decimal::from_str("10.00").unwrap(),
    };
    let gateway = Arc::new(LedgerGateway {
        ledger: Arc::new(Ledger::open(db.clone(), root.join("spool")).unwrap()),
        scope,
        transport: inner.clone(),
        keys: HashMap::from([(ProviderId::Gemini, SecretString::from("k"))]),
        cancel: CancellationToken::new(),
        owner_id: owner,
        worker_instance_id: instance,
        live_budget: Some(budget),
    });
    let files = GeminiFilesTransport::new(gateway, 2, 1).unwrap();
    let policy = FilePollPolicy::bounded(3, Duration::ZERO, Duration::from_secs(5)).unwrap();
    let err = upload_pdf_with_policy(&pdf, &sha, policy, &files, &SecretString::from("k"))
        .await
        .unwrap_err();
    assert!(matches!(err, SasooError::BudgetBlocked(_)));
    assert_eq!(inner.seen.lock().unwrap().len(), 3); // 2 uploads + 1 poll
    let ledger_count: i64 = db
        .blocking_call(|c| {
            Ok(
                c.query_row("SELECT COUNT(*) FROM runtime_requests", [], |r| r.get(0))
                    .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(ledger_count, 3);
}

#[tokio::test]
async fn decisions_api_builds_and_parses_noul_choice_score_zero_output_usage_and_errors() {
    let mut questions = BTreeMap::new();
    questions.insert(
        "is_experimental".into(),
        DecisionQuestion::Noul {
            instructions: "Does the paper report physical experiments?".into(),
            criteria: Some(NoulCriteria {
                true_description: Some("Lab measurements present".into()),
                false_description: Some("Simulation or theory only".into()),
            }),
        },
    );
    questions.insert(
        "domain".into(),
        DecisionQuestion::Choice {
            instructions: "Select the primary research domain.".into(),
            criteria: BTreeMap::from([
                ("optics".into(), "Photonics and optical systems".into()),
                (
                    "ai_ml".into(),
                    "Machine learning and neural networks".into(),
                ),
            ]),
        },
    );
    questions.insert(
        "reproducibility".into(),
        DecisionQuestion::Score {
            instructions: "Rate reproducibility detail.".into(),
            criteria: vec![
                "No parameters listed".into(),
                "Partial setup described".into(),
                "Complete parameters and steps".into(),
            ],
        },
    );

    let spec = DecisionRequestSpec {
        model: DECISION_MODEL.into(),
        input: ProviderInput {
            parts: vec![InputPart::Text(
                "Laser wavelength 1550 nm measured in lab.".into(),
            )],
        },
        questions,
    };
    let req = build_decision_request(&spec, "fixture-key").unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.url, DECISIONS_URL);
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["model"], "gemini-decision-1");
    assert_eq!(body["questions"]["is_experimental"]["type"], "noul");
    assert_eq!(
        body["questions"]["is_experimental"]["criteria"]["true_description"],
        "Lab measurements present"
    );
    assert_eq!(body["questions"]["domain"]["type"], "choice");
    assert_eq!(body["questions"]["reproducibility"]["type"], "score");

    let transport = ScriptedTransport::new(vec![json_ok(json!({
        "answers": {
            "is_experimental": {"type": "noul", "noul": 0.96, "confidence": 0.96},
            "domain": {
                "type": "choice",
                "choice": "optics",
                "confidence": 0.92,
                "probabilities": {"optics": 0.92, "ai_ml": 0.08}
            },
            "reproducibility": {
                "type": "score",
                "score": 1.82,
                "confidence": 0.84,
                "probabilities": {"0": 0.02, "1": 0.14, "2": 0.84},
                "legend": {
                    "0": "No parameters listed",
                    "1": "Partial setup described",
                    "2": "Complete parameters and steps"
                }
            }
        },
        "usage": {
            "input_tokens_by_modality": [{"modality": "text", "tokens": 1000}],
            "total_input_tokens": 1000,
            "total_output_tokens": 0,
            "total_tokens": 1000
        }
    }))]);
    let outcome = create_decision(&spec, &transport, &SecretString::from("fixture-key"))
        .await
        .unwrap();
    assert_eq!(outcome.terminal, RequestOutcome::Completed);
    assert_eq!(
        outcome.answers["is_experimental"],
        DecisionAnswer::Noul {
            noul: 0.96,
            confidence: 0.96
        }
    );
    assert_eq!(outcome.answers["domain"].confidence(), 0.92);
    match &outcome.answers["reproducibility"] {
        DecisionAnswer::Score {
            score,
            confidence,
            probabilities,
            legend,
        } => {
            assert!((*score - 1.82).abs() < 1e-12);
            assert!((*confidence - 0.84).abs() < 1e-12);
            assert_eq!(probabilities["2"], 0.84);
            assert_eq!(legend["2"], "Complete parameters and steps");
        }
        other => panic!("unexpected answer: {other:?}"),
    }
    let UsageState::Known(known) = &outcome.usage else {
        panic!("expected known 0-output usage");
    };
    assert_eq!((known.tokens_in, known.tokens_out), (1000, 0));
    let at = 1797206400000i64;
    let rates = standard_rates(DECISION_MODEL, at, 1000).unwrap();
    // 1000 * $0.10 / 1e6 = $0.0001
    assert_eq!(
        price(known, &rates, at).unwrap(),
        Decimal::from_str("0.0001").unwrap()
    );

    // Blocked prompt feedback -> Incomplete, usage not confirmed.
    let blocked = parse_decision_response(
        DECISION_MODEL,
        200,
        br#"{"answers":{},"prompt_feedback":{"block_reason":"SAFETY","block_reason_message":"blocked"}}"#,
        1,
    );
    assert_eq!(blocked.terminal, RequestOutcome::Incomplete);
    assert!(
        matches!(blocked.usage, UsageState::Unknown { ref reason } if reason == "prompt_blocked")
    );

    // Non-zero output tokens on Decisions API -> rejected as inconsistent usage.
    let nonzero_out = parse_decision_response(
        DECISION_MODEL,
        200,
        br#"{"answers":{"q":{"type":"noul","noul":0.8,"confidence":0.8}},"usage":{"total_input_tokens":50,"total_output_tokens":3,"total_tokens":53}}"#,
        1,
    );
    assert_eq!(nonzero_out.terminal, RequestOutcome::Incomplete);
    assert!(matches!(nonzero_out.usage, UsageState::Unknown { .. }));

    // Out-of-range probability -> rejected.
    let bad_prob = parse_decision_response(
        DECISION_MODEL,
        200,
        br#"{"answers":{"q":{"type":"noul","noul":1.2,"confidence":0.9}},"usage":{"total_input_tokens":50,"total_output_tokens":0}}"#,
        1,
    );
    assert_eq!(bad_prob.terminal, RequestOutcome::Incomplete);

    // HTTP 400 error & transport error.
    let http_err = parse_decision_response(
        DECISION_MODEL,
        400,
        br#"{"error":{"message":"invalid"}}"#,
        1,
    );
    assert_eq!(http_err.terminal, RequestOutcome::Failed);
    assert_eq!(http_err.http_status, Some(400));

    let down = ScriptedTransport::new(vec![FakeAction::Err("network down".into())]);
    let down_outcome = create_decision(&spec, &down, &SecretString::from("k"))
        .await
        .unwrap();
    assert_eq!(down_outcome.terminal, RequestOutcome::OutcomeUnknown);

    // Invalid request specs rejected pre-dispatch.
    let mut bad_model = spec.clone();
    bad_model.model = "gemini-4-hydrogen".into();
    assert!(build_decision_request(&bad_model, "k").is_err());

    let mut bad_choice = spec.clone();
    bad_choice.questions = BTreeMap::from([(
        "c".into(),
        DecisionQuestion::Choice {
            instructions: "pick".into(),
            criteria: BTreeMap::from([("only_one".into(), "d".into())]),
        },
    )]);
    assert!(build_decision_request(&bad_choice, "k").is_err());

    let mut bad_option_ws = spec.clone();
    bad_option_ws.questions = BTreeMap::from([(
        "c".into(),
        DecisionQuestion::Choice {
            instructions: "pick".into(),
            criteria: BTreeMap::from([(" a ".into(), "d".into()), ("b".into(), "d".into())]),
        },
    )]);
    assert!(build_decision_request(&bad_option_ws, "k").is_err());
}

#[test]
fn nano_banana_3_image_requests_enforce_v1beta_routing_casing_and_constraints() {
    // 1. Standard image request without beta fields routes to GA v1.
    let standard = ImageRequestSpec {
        model: NANO_BANANA_3_MODEL.into(),
        input: ProviderInput {
            parts: vec![InputPart::Text("optical setup diagram".into())],
        },
        instructions: None,
        thinking_level: Some("high".into()),
        previous_id: None,
        store: false,
        max_output_tokens: None,
        response_modalities: Some(vec!["image".into()]),
        response_format: Some(ImageResponseFormatOptions {
            aspect_ratio: Some("16:9".into()),
            image_size: Some("2K".into()),
            mime_type: Some("image/png".into()),
            delivery: Some("inline".into()),
            background: None,
        }),
        task: None,
    };
    let req = build_image_request(&standard, "k").unwrap();
    assert_eq!(req.url, INTERACTIONS_URL);
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["response_format"]["type"], "image");
    assert_eq!(body["response_format"]["aspect_ratio"], "16:9");
    assert_eq!(body["generation_config"]["thinking_level"], "high");

    // 2. Transparent PNG request routes explicitly to v1beta with lowercase wire values.
    let transparent = ImageRequestSpec::transparent_png("isolated glass lens icon");
    let req = build_image_request(&transparent, "k").unwrap();
    assert_eq!(req.url, INTERACTIONS_BETA_URL);
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["model"], "gemini-nano-banana-3");
    assert_eq!(body["response_format"]["type"], "image");
    assert_eq!(body["response_format"]["background"], "transparent");
    assert_eq!(body["response_format"]["mime_type"], "image/png");
    assert_eq!(body["response_format"]["image_size"], "2K");
    assert_eq!(body["generation_config"]["thinking_level"], "medium");

    // 3. SVG_LAYERING request routes explicitly to v1beta with Interactions snake_case `svg_layering`.
    let svg = ImageRequestSpec::svg_layering("clean scientific schematic with labels");
    let req = build_image_request(&svg, "k").unwrap();
    assert_eq!(req.url, INTERACTIONS_BETA_URL);
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["model"], "gemini-nano-banana-3");
    assert_eq!(body["response_modalities"], json!(["text", "image"]));
    assert_eq!(
        body["generation_config"]["image_config"]["task"],
        "svg_layering"
    );
    assert_eq!(body["response_format"]["image_size"], "2K");

    // 4. Image thinking_level rules: minimal/medium/high ok; low/xhigh rejected.
    for level in ["minimal", "medium", "high"] {
        let mut s = ImageRequestSpec::transparent_png("x");
        s.thinking_level = Some(level.into());
        assert!(build_image_request(&s, "k").is_ok(), "{level}");
    }
    for level in ["low", "xhigh", "HIGH", ""] {
        let mut s = ImageRequestSpec::transparent_png("x");
        s.thinking_level = Some(level.into());
        assert!(build_image_request(&s, "k").is_err(), "{level}");
    }

    // 5. Combination constraints rejected before dispatch.
    let mut transparent_jpeg = ImageRequestSpec::transparent_png("x");
    transparent_jpeg.response_format.as_mut().unwrap().mime_type = Some("image/jpeg".into());
    assert!(build_image_request(&transparent_jpeg, "k").is_err());

    let mut svg_multi_turn = ImageRequestSpec::svg_layering("x");
    svg_multi_turn.store = true;
    svg_multi_turn.previous_id = Some("int_prev".into());
    assert!(build_image_request(&svg_multi_turn, "k").is_err());

    let mut svg_4k = ImageRequestSpec::svg_layering("x");
    svg_4k.response_format.as_mut().unwrap().image_size = Some("4K".into());
    assert!(build_image_request(&svg_4k, "k").is_err());

    let mut svg_jpeg = ImageRequestSpec::svg_layering("x");
    svg_jpeg.response_format.as_mut().unwrap().mime_type = Some("image/jpeg".into());
    assert!(build_image_request(&svg_jpeg, "k").is_err());

    let mut nb21_transparent = ImageRequestSpec::transparent_png("x");
    nb21_transparent.model = "gemini-nano-banana-2.1".into();
    assert!(build_image_request(&nb21_transparent, "k").is_err());

    let mut nb21_svg = ImageRequestSpec::svg_layering("x");
    nb21_svg.model = "gemini-nano-banana-2.1".into();
    assert!(build_image_request(&nb21_svg, "k").is_err());

    // 6. Companion SVG + PNG output extraction.
    let svg_resp = json!({
        "id": "v1_svg",
        "status": "completed",
        "steps": [{
            "type": "model_output",
            "content": [
                {"type": "image", "mime_type": "image/svg+xml", "data": "PHN2Zz48L3N2Zz4="},
                {"type": "image", "mime_type": "image/png", "data": "iVBORw0KGgo="}
            ]
        }]
    });
    let images = extract_output_images(&svg_resp);
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].mime_type, "image/svg+xml");
    assert_eq!(images[1].mime_type, "image/png");
}

#[tokio::test]
async fn transport_allowlist_permits_only_minimal_v1_and_v1beta_endpoints() {
    for allowed in [
        RESPONSES_URL,
        INTERACTIONS_URL,
        INTERACTIONS_BETA_URL,
        DECISIONS_URL,
        UPLOAD_URL,
        "https://generativelanguage.googleapis.com/upload/v1beta/files?upload_id=abc",
        "https://generativelanguage.googleapis.com/v1beta/files/abc",
    ] {
        assert!(is_allowed_provider_url(allowed), "should allow {allowed}");
    }
    let transport = HttpsTransport::new().unwrap();
    for denied in [
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-4-hydrogen:generateContent",
        "https://generativelanguage.googleapis.com/v1/decisions",
        "https://generativelanguage.googleapis.com/v1beta/agents",
        "https://generativelanguage.googleapis.com/v1beta/interactions/extra",
        "https://example.com/v1/interactions",
    ] {
        assert!(!is_allowed_provider_url(denied), "should deny {denied}");
        let err = transport
            .send(HttpRequest {
                method: "POST".into(),
                url: denied.into(),
                headers: vec![],
                body: vec![],
            })
            .await;
        assert!(matches!(err, Err(SasooError::Forbidden(_))), "{denied}");
    }
    // Verify default `upload_pdf` entrypoint guarantees ACTIVE readiness too
    // (0 extra polls when finalize already returns ACTIVE).
    let (pdf, sha) = tiny_pdf();
    let default_transport = ScriptedTransport::new(vec![
        FakeAction::Response(HttpResponse {
            status: 200,
            headers: vec![(
                "x-goog-upload-url".into(),
                "https://generativelanguage.googleapis.com/upload/v1beta/files?upload_id=def"
                    .into(),
            )],
            body: Vec::new(),
        }),
        FakeAction::Response(HttpResponse {
            status: 200,
            headers: vec![],
            body: br#"{"file":{"name":"files/def1","uri":"https://generativelanguage.googleapis.com/v1beta/files/def1","state":"ACTIVE"}}"#.to_vec(),
        }),
    ]);
    let uploaded = upload_pdf(&pdf, &sha, &default_transport, &SecretString::from("k"))
        .await
        .unwrap();
    assert_eq!(
        uploaded.uri,
        "https://generativelanguage.googleapis.com/v1beta/files/def1"
    );
    assert_eq!(default_transport.seen.lock().unwrap().len(), 2);

    // Multimodal PDF file input in Decisions API request uses Gemini document wire shape.
    let pdf_decision = DecisionRequestSpec {
        model: DECISION_MODEL.into(),
        input: ProviderInput {
            parts: vec![
                InputPart::Pdf(PdfPart::File(uploaded)),
                InputPart::Text("Does this paper report an ablation study?".into()),
            ],
        },
        questions: BTreeMap::from([(
            "ablation".into(),
            DecisionQuestion::Noul {
                instructions: "Paper includes an ablation study.".into(),
                criteria: Some(NoulCriteria {
                    true_description: Some("Explicit ablation table or experiment".into()),
                    false_description: Some("No ablation study reported".into()),
                }),
            },
        )]),
    };
    let req = build_decision_request(&pdf_decision, "k").unwrap();
    assert_eq!(req.url, DECISIONS_URL);
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["input"][0]["type"], "document");
    assert_eq!(body["input"][0]["mime_type"], "application/pdf");
    assert_eq!(body["input"][1]["type"], "text");
}
