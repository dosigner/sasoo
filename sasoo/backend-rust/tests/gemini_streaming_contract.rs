//! Contract tests for Gemini Interactions SSE streaming, UTF-8/byte-boundary
//! framing, thought signatures, non-completed responses, and ledgered streaming.
use rust_decimal::Decimal;
use sasoo_backend::{
    analysis::{
        pricing::{price, standard_rates},
        stage::result_cost,
    },
    error::{Result, SasooError},
    providers::{
        gemini::{
            self, GeminiStreamAccumulator, INTERACTIONS_URL, StatelessStep,
            build_stateless_request, build_stream_request, extract_thought_signatures,
            stream_generate,
        },
        sse::SseParser,
        transport::{BoxFuture, HttpRequest, HttpResponse, ResponseStream, Transport},
        types::{
            InputPart, NewRequestSpec, ProviderEvent, ProviderInput, RequestOutcome, RequestSpec,
            UsageState, is_retryable,
        },
    },
    runtime::{
        gateway::LedgerGateway,
        ledger::{Ledger, LiveBudget},
    },
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{AttemptId, CommitScope, ExecutionId, Generation, LocalRequestId, PaperId, ProviderId},
};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    str::FromStr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn gemini_spec(model: &str, effort: Option<&str>) -> NewRequestSpec {
    NewRequestSpec {
        provider: ProviderId::Gemini,
        single_attempt: false,
        model: model.into(),
        input: ProviderInput {
            parts: vec![InputPart::Text("논문 핵심을 요약해줘".into())],
        },
        instructions: Some("sys".into()),
        schema: None,
        strict_schema: false,
        effort: effort.map(str::to_owned),
        previous_id: None,
        store: true,
        max_output_tokens: Some(4096),
        service_tier: None,
        source_identity: None,
    }
}

enum FakeStreamItem {
    Ok(u16, Vec<Result<Vec<u8>>>),
    Pending,
    Err(String),
}

struct StreamFake {
    responses: Mutex<VecDeque<FakeStreamItem>>,
    calls: AtomicUsize,
    entered: Arc<tokio::sync::Notify>,
}

impl StreamFake {
    fn new(items: Vec<FakeStreamItem>) -> Self {
        Self {
            responses: Mutex::new(items.into()),
            calls: AtomicUsize::new(0),
            entered: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

impl Transport for StreamFake {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        unreachable!("streaming tests use send_stream")
    }

    fn send_stream(&self, _: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let item = self.responses.lock().unwrap().pop_front().unwrap();
            match item {
                FakeStreamItem::Err(msg) => Err(SasooError::OutcomeUnknown(msg)),
                FakeStreamItem::Pending => {
                    let (tx, rx) = mpsc::channel(4);
                    let entered = self.entered.clone();
                    tokio::spawn(async move {
                        let _ = tx
                            .send(Ok(b"event: interaction.created\ndata: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_cancel\",\"status\":\"in_progress\"}}\n\n".to_vec()))
                            .await;
                        entered.notify_one();
                        std::future::pending::<()>().await;
                    });
                    Ok((200, rx))
                }
                FakeStreamItem::Ok(status, chunks) => {
                    let (tx, rx) = mpsc::channel(64);
                    tokio::spawn(async move {
                        for chunk in chunks {
                            if tx.send(chunk).await.is_err() {
                                break;
                            }
                        }
                    });
                    Ok((status, rx))
                }
            }
        })
    }
}

#[test]
fn sse_parser_handles_one_byte_utf8_splits_crlf_bom_comments_and_multiline_data() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&[0xEF, 0xBB, 0xBF]); // UTF-8 BOM
    payload.extend_from_slice(
        concat!(
            ": keep-alive comment\r\n",
            "id: evt_1\r\n",
            "event: step.delta\r\n",
            "data: {\"index\":0,\r\n",
            "data: \"delta\":{\"type\":\"text\",\"text\":\"한글🚀\"},\r\n",
            "data: \"event_type\":\"step.delta\"}\r\n",
            "\r\n",
            "event: step.stop\n",
            "data: {\"index\":0,\"event_type\":\"step.stop\"}\n\n",
        )
        .as_bytes(),
    );
    let mut parser = SseParser::new();
    let mut events = Vec::new();
    for byte in &payload {
        events.extend(parser.push(std::slice::from_ref(byte)).unwrap());
    }
    assert!(!parser.finish().unwrap());
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].event.as_deref(), Some("step.delta"));
    assert_eq!(events[0].id.as_deref(), Some("evt_1"));
    let parsed: Value = serde_json::from_str(&events[0].data).unwrap();
    assert_eq!(parsed["delta"]["text"], "한글🚀");
    assert_eq!(events[1].event.as_deref(), Some("step.stop"));
    assert_eq!(events[1].id.as_deref(), Some("evt_1"));

    // Unterminated frame without blank line is flagged as truncated.
    let mut truncated = SseParser::new();
    assert!(
        truncated
            .push(b"event: step.delta\ndata: {\"a\":1}\n")
            .unwrap()
            .is_empty()
    );
    assert!(truncated.finish().unwrap());

    // Invalid UTF-8 bytes are rejected.
    let mut bad_utf8 = SseParser::new();
    assert!(
        bad_utf8
            .push(&[b'd', b'a', b't', b'a', b':', 0xFF, b'\n'])
            .is_err()
    );
}

#[tokio::test]
async fn stream_generate_assembles_lifecycle_thought_signatures_and_modality_usage() {
    let spec = gemini_spec("gemini-4-hydrogen", Some("high"));
    let req = build_stream_request(&spec, "fixture-key").unwrap();
    assert_eq!(req.url, INTERACTIONS_URL);
    assert!(
        req.headers
            .iter()
            .any(|(k, v)| k == "accept" && v == "text/event-stream")
    );
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["stream"], true);
    assert_eq!(body["model"], "gemini-4-hydrogen");
    assert_eq!(body["generation_config"]["thinking_level"], "high");

    let sse = concat!(
        "event: interaction.created\n",
        "data: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"v1_stream_1\",\"model\":\"gemini-4-hydrogen\",\"status\":\"in_progress\"}}\n\n",
        "event: interaction.status_update\n",
        "data: {\"event_type\":\"interaction.status_update\",\"interaction_id\":\"v1_stream_1\",\"status\":\"in_progress\"}\n\n",
        "event: step.start\n",
        "data: {\"event_type\":\"step.start\",\"index\":0,\"step\":{\"type\":\"model_output\"}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":0,\"delta\":{\"type\":\"text\",\"text\":\"버려질 이전 텍스트\"}}\n\n",
        "event: step.stop\n",
        "data: {\"event_type\":\"step.stop\",\"index\":0}\n\n",
        "event: step.start\n",
        "data: {\"event_type\":\"step.start\",\"index\":1,\"step\":{\"type\":\"thought\"}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":1,\"delta\":{\"type\":\"thought_summary\",\"content\":{\"type\":\"text\",\"text\":\"핵심 정리 중\"}}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":1,\"delta\":{\"type\":\"thought_signature\",\"signature\":\"sig_encrypted_abc\"}}\n\n",
        "event: step.stop\n",
        "data: {\"event_type\":\"step.stop\",\"index\":1,\"usage\":{\"total_input_tokens\":5,\"total_output_tokens\":1,\"total_thought_tokens\":2}}\n\n",
        "event: step.start\n",
        "data: {\"event_type\":\"step.start\",\"index\":2,\"step\":{\"type\":\"model_output\"}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":2,\n",
        "data: \"delta\":{\"type\":\"text\",\"text\":\"안녕 \"}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":2,\"delta\":{\"type\":\"text\",\"text\":\"사수!\"}}\n\n",
        "event: step.stop\n",
        "data: {\"event_type\":\"step.stop\",\"index\":2}\n\n",
        "event: interaction.completed\n",
        "data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"id\":\"v1_stream_1\",\"status\":\"completed\",\"usage\":{\"total_input_tokens\":1000,\"total_output_tokens\":200,\"total_thought_tokens\":300,\"total_tokens\":1500,\"output_tokens_by_modality\":[{\"modality\":\"text\",\"tokens\":200}]}}}\n\n",
    );
    // Split every 3 bytes to cut directly through Korean UTF-8 sequences and JSON keys.
    let chunks: Vec<Result<Vec<u8>>> = sse.as_bytes().chunks(3).map(|c| Ok(c.to_vec())).collect();
    let transport = StreamFake::new(vec![FakeStreamItem::Ok(200, chunks)]);
    let mut events = Vec::new();
    let outcome = stream_generate(
        &RequestSpec {
            id: LocalRequestId(Uuid::new_v4()),
            new: spec,
        },
        &transport,
        &SecretString::from("fixture-key"),
        |ev| events.push(ev),
    )
    .await
    .unwrap();

    assert_eq!(outcome.terminal, RequestOutcome::Completed);
    assert_eq!(outcome.remote_id.as_deref(), Some("v1_stream_1"));
    let content = outcome.content.as_ref().unwrap();
    // Trailing consecutive model_output run only (pre-thought text excluded).
    assert_eq!(content["text"], "안녕 사수!");
    assert_eq!(content["thought_signatures"], json!(["sig_encrypted_abc"]));
    assert_eq!(content["tokens_in"], 1000);
    assert_eq!(content["tokens_out"], 500);
    assert_eq!(content["tokens_thought"], 300);
    assert_eq!(content["usage_complete"], true);

    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProviderEvent::StatusUpdate(s) if s == "in_progress"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProviderEvent::ThoughtSummary(s) if s == "핵심 정리 중"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProviderEvent::ThoughtSignature(s) if s == "sig_encrypted_abc"))
    );
    let streamed_tokens: String = events
        .iter()
        .filter_map(|e| match e {
            ProviderEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(streamed_tokens.ends_with("안녕 사수!"));

    let UsageState::Known(known) = &outcome.usage else {
        panic!("expected known usage");
    };
    let m = known.output_modalities.as_ref().unwrap();
    assert_eq!(
        (
            m.total_output_tokens,
            m.thought_tokens,
            m.text_tokens,
            m.image_tokens
        ),
        (200, 300, 200, 0)
    );
    let at = 1797206400000i64; // 2026-12-14 UTC
    let rates = standard_rates("gemini-4-hydrogen", at, 1000).unwrap();
    // (1000 * 1.50 + (200 + 300) * 7.50) / 1e6 = (1500 + 3750) / 1e6 = 0.00525
    assert_eq!(
        price(known, &rates, at).unwrap(),
        Decimal::from_str("0.00525").unwrap()
    );
    assert!((result_cost(content, at).unwrap() - 0.00525).abs() < 1e-12);
}

#[test]
fn thought_signatures_extract_from_unary_and_round_trip_in_stateless_history() {
    let unary = json!({
        "id": "v1_u",
        "status": "completed",
        "steps": [
            {"type": "thought", "signature": "sig_1", "summary": [{"type": "text", "text": "plan"}]},
            {"type": "google_search_call", "signature": "sig_search"},
            {"type": "model_output", "content": [{"type": "text", "text": "done"}]}
        ]
    });
    assert_eq!(
        extract_thought_signatures(&unary),
        vec!["sig_1", "sig_search"]
    );

    let req = build_stateless_request(
        "gemini-4-neon",
        &[
            StatelessStep::UserInput(ProviderInput {
                parts: vec![InputPart::Text("first".into())],
            }),
            StatelessStep::Thought {
                signature: "sig_1".into(),
                summary: vec!["plan".into()],
            },
            StatelessStep::ModelOutputText("done".into()),
            StatelessStep::UserInput(ProviderInput {
                parts: vec![InputPart::Text("follow-up".into())],
            }),
        ],
        Some("sys"),
        Some("xhigh"),
        Some(2048),
        false,
        "fixture-key",
    )
    .unwrap();
    assert_eq!(req.url, INTERACTIONS_URL);
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["store"], false);
    assert_eq!(body["input"][1]["type"], "thought");
    assert_eq!(body["input"][1]["signature"], "sig_1");
    assert_eq!(body["generation_config"]["thinking_level"], "xhigh");

    assert!(
        build_stateless_request(
            "gemini-4-neon",
            &[StatelessStep::Thought {
                signature: "  ".into(),
                summary: vec![],
            }],
            None,
            None,
            None,
            false,
            "k",
        )
        .is_err()
    );
}

#[tokio::test]
async fn incomplete_failed_cancelled_error_missing_completion_and_disconnect_never_confirm_usage() {
    let cases: [(&str, &str, RequestOutcome); 8] = [
        (
            "missing_final_even_with_step_stop_usage",
            concat!(
                "event: interaction.created\n",
                "data: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_1\",\"status\":\"in_progress\"}}\n\n",
                "event: step.start\n",
                "data: {\"event_type\":\"step.start\",\"index\":0,\"step\":{\"type\":\"model_output\"}}\n\n",
                "event: step.delta\n",
                "data: {\"event_type\":\"step.delta\",\"index\":0,\"delta\":{\"type\":\"text\",\"text\":\"partial\"}}\n\n",
                "event: step.stop\n",
                "data: {\"event_type\":\"step.stop\",\"index\":0,\"usage\":{\"total_input_tokens\":10,\"total_output_tokens\":5,\"total_thought_tokens\":1}}\n\n",
            ),
            RequestOutcome::Incomplete,
        ),
        (
            "interaction_incomplete_event",
            concat!(
                "event: interaction.created\n",
                "data: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_2\",\"status\":\"in_progress\"}}\n\n",
                "event: interaction.incomplete\n",
                "data: {\"event_type\":\"interaction.incomplete\",\"interaction\":{\"id\":\"int_2\",\"status\":\"incomplete\",\"usage\":{\"total_input_tokens\":10,\"total_output_tokens\":5,\"total_thought_tokens\":1}}}\n\n",
            ),
            RequestOutcome::Incomplete,
        ),
        (
            "interaction_failed_event",
            concat!(
                "event: interaction.failed\n",
                "data: {\"event_type\":\"interaction.failed\",\"interaction\":{\"id\":\"int_3\",\"status\":\"failed\"},\"error\":{\"code\":\"internal\",\"message\":\"boom\"}}\n\n",
            ),
            RequestOutcome::Failed,
        ),
        (
            "interaction_cancelled_event",
            concat!(
                "event: interaction.cancelled\n",
                "data: {\"event_type\":\"interaction.cancelled\",\"usage\":{\"total_input_tokens\":10,\"total_output_tokens\":5,\"total_thought_tokens\":1}}\n\n",
            ),
            RequestOutcome::Incomplete,
        ),
        (
            "sse_error_event",
            concat!(
                "event: error\n",
                "data: {\"event_type\":\"error\",\"error\":{\"code\":\"gateway_timeout\",\"message\":\"Deadline expired\"}}\n\n",
            ),
            RequestOutcome::Failed,
        ),
        (
            "completed_event_with_incomplete_status",
            concat!(
                "event: interaction.completed\n",
                "data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"id\":\"int_6\",\"status\":\"incomplete\",\"usage\":{\"total_input_tokens\":10,\"total_output_tokens\":5,\"total_thought_tokens\":1}}}\n\n",
            ),
            RequestOutcome::Incomplete,
        ),
        (
            "completed_event_with_failed_status",
            concat!(
                "event: interaction.completed\n",
                "data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"id\":\"int_7\",\"status\":\"failed\",\"usage\":{\"total_input_tokens\":10,\"total_output_tokens\":5,\"total_thought_tokens\":1}}}\n\n",
            ),
            RequestOutcome::Failed,
        ),
        (
            "completed_event_missing_usage",
            concat!(
                "event: interaction.completed\n",
                "data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"id\":\"int_8\",\"status\":\"completed\"}}\n\n",
            ),
            RequestOutcome::Incomplete,
        ),
    ];

    for (name, sse, expected_terminal) in cases {
        let transport = StreamFake::new(vec![FakeStreamItem::Ok(
            200,
            vec![Ok(sse.as_bytes().to_vec())],
        )]);
        let outcome = stream_generate(
            &RequestSpec {
                id: LocalRequestId(Uuid::new_v4()),
                new: gemini_spec("gemini-4-hydrogen", Some("low")),
            },
            &transport,
            &SecretString::from("k"),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(outcome.terminal, expected_terminal, "{name}");
        assert_ne!(outcome.terminal, RequestOutcome::Completed, "{name}");
        assert!(
            matches!(outcome.usage, UsageState::Unknown { .. }),
            "{name}"
        );
        assert!(!is_retryable(&outcome), "{name} must not blindly retry");
        let content = outcome.content.as_ref().unwrap();
        assert_eq!(content["usage_complete"], false, "{name}");
        assert_eq!(content["incomplete"], true, "{name}");
        assert!(
            result_cost(content, 1797206400000).is_err(),
            "{name} must not finalize cost"
        );
    }

    // Mid-stream transport disconnect -> OutcomeUnknown, unknown usage, never retryable.
    let disconnected = StreamFake::new(vec![FakeStreamItem::Ok(
        200,
        vec![
            Ok(b"event: interaction.created\ndata: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_drop\",\"status\":\"in_progress\"}}\n\n".to_vec()),
            Err(SasooError::OutcomeUnknown("tcp reset".into())),
        ],
    )]);
    let outcome = stream_generate(
        &RequestSpec {
            id: LocalRequestId(Uuid::new_v4()),
            new: gemini_spec("gemini-4-hydrogen", Some("low")),
        },
        &disconnected,
        &SecretString::from("k"),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(outcome.terminal, RequestOutcome::OutcomeUnknown);
    assert!(matches!(outcome.usage, UsageState::Unknown { .. }));
    assert!(!is_retryable(&outcome));
}

#[test]
fn unary_non_completed_statuses_never_report_completed_or_confirm_usage() {
    for status in [
        "in_progress",
        "queued",
        "requires_action",
        "requires_continuation",
        "failed",
        "cancelled",
    ] {
        let body = json!({
            "id": "int_non_final",
            "status": status,
            "steps": [{"type": "model_output", "content": [{"type": "text", "text": "draft"}]}],
            "usage": {"total_input_tokens": 100, "total_output_tokens": 20, "total_thought_tokens": 5}
        })
        .to_string();
        let outcome = gemini::parse_response("gemini-4-hydrogen", 200, body.as_bytes(), 1);
        assert_eq!(outcome.terminal, RequestOutcome::Incomplete, "{status}");
        assert!(
            matches!(outcome.usage, UsageState::Unknown { .. }),
            "{status}"
        );
        assert_eq!(
            outcome.content.as_ref().unwrap()["usage_complete"],
            false,
            "{status}"
        );
    }

    // Missing status field altogether.
    let no_status = json!({
        "id": "int_no_status",
        "steps": [{"type": "model_output", "content": [{"type": "text", "text": "x"}]}],
        "usage": {"total_input_tokens": 10, "total_output_tokens": 5, "total_thought_tokens": 1}
    })
    .to_string();
    let outcome = gemini::parse_response("gemini-4-hydrogen", 200, no_status.as_bytes(), 1);
    assert_eq!(outcome.terminal, RequestOutcome::Incomplete);
    assert!(matches!(outcome.usage, UsageState::Unknown { .. }));
}

#[test]
fn stream_accumulator_rejects_mismatched_event_header_and_payload_type() {
    let mut parser = SseParser::new();
    let events = parser
        .push(b"event: step.delta\ndata: {\"event_type\":\"interaction.completed\"}\n\n")
        .unwrap();
    let mut acc = GeminiStreamAccumulator::new("gemini-4-hydrogen");
    assert!(acc.push_sse_event(&events[0]).is_err());
}

fn setup_gateway_db() -> (TempDir, Db, CommitScope, String, Uuid) {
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
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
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
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)", rusqlite::params![vec![7u8;32], s.execution_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) VALUES(?1,1,1,?2,'s',?3,?2,0,'running',?4,1,1)", rusqlite::params![s.execution_id.0.to_string(), vec![7u8;32], b"s".as_slice(), s.attempt_id.0.to_string()]).unwrap();
        c.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) VALUES(?1,?2,1,1,'running','','s',?3,1)", rusqlite::params![s.attempt_id.0.to_string(), s.execution_id.0.to_string(), identity]).unwrap();
        Ok(())
    }).unwrap();
    (dir, db, scope, owner, instance)
}

#[tokio::test]
async fn ledger_gateway_call_stream_preserves_cancellation_unknown_and_retry_contracts() {
    // 1. Mid-stream cancellation records outcome_unknown + remote_unknown and never resends.
    {
        let (dir, db, scope, owner, instance) = setup_gateway_db();
        let transport = Arc::new(StreamFake::new(vec![FakeStreamItem::Pending]));
        let cancel = CancellationToken::new();
        let budget = LiveBudget {
            one_shot_epoch: None,
            production: false,
            policy_version: "a".repeat(64),
            config_sha256: [7; 32],
            source_sha256: [7; 32],
            provider: ProviderId::Gemini,
            model: "gemini-4-hydrogen".into(),
            max_requests: 2,
            max_input_tokens: 1_000_000,
            max_output_tokens: 4096,
            input_usd_per_million: Decimal::from_str("1.50").unwrap(),
            output_usd_per_million: Decimal::from_str("7.50").unwrap(),
            max_usd: Decimal::from_str("5.00").unwrap(),
        };
        let gateway = LedgerGateway {
            ledger: Arc::new(Ledger::open(db.clone(), dir.path().join("spool")).unwrap()),
            scope,
            transport: transport.clone(),
            keys: HashMap::from([(ProviderId::Gemini, SecretString::from("secret-key"))]),
            cancel: cancel.clone(),
            owner_id: owner,
            worker_instance_id: instance,
            live_budget: Some(budget),
        };
        let mut spec = gemini_spec("gemini-4-hydrogen", Some("low"));
        spec.single_attempt = true;
        let ready = transport.entered.notified();
        let task = tokio::spawn(async move { gateway.call_stream(spec, |_| {}).await });
        tokio::time::timeout(std::time::Duration::from_secs(2), ready)
            .await
            .unwrap();
        cancel.cancel();
        assert!(matches!(
            task.await.unwrap(),
            Err(SasooError::ProviderTransport(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        let row: (String, String) = db
            .blocking_call(|c| {
                Ok(c.query_row(
                    "SELECT r.state, p.state FROM runtime_requests r JOIN runtime_permits p ON p.request_id=r.request_id",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap())
            })
            .unwrap();
        assert_eq!(row, ("outcome_unknown".into(), "remote_unknown".into()));
        let events: i64 = db
            .blocking_call(|c| {
                Ok(
                    c.query_row("SELECT COUNT(*) FROM runtime_usage_events", [], |r| {
                        r.get(0)
                    })
                    .unwrap(),
                )
            })
            .unwrap();
        assert_eq!(events, 1, "One dispatch must produce one usage event");
    }

    // 2. HTTP 503 before stream opens retries with distinct ledger IDs; complete stream settles cleanly.
    {
        let (dir, db, scope, owner, instance) = setup_gateway_db();
        let ok_sse = concat!(
            "event: interaction.created\n",
            "data: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_retry_ok\",\"status\":\"in_progress\"}}\n\n",
            "event: step.start\n",
            "data: {\"event_type\":\"step.start\",\"index\":0,\"step\":{\"type\":\"model_output\"}}\n\n",
            "event: step.delta\n",
            "data: {\"event_type\":\"step.delta\",\"index\":0,\"delta\":{\"type\":\"text\",\"text\":\"ok\"}}\n\n",
            "event: step.stop\n",
            "data: {\"event_type\":\"step.stop\",\"index\":0}\n\n",
            "event: interaction.completed\n",
            "data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"id\":\"int_retry_ok\",\"status\":\"completed\",\"usage\":{\"total_input_tokens\":10,\"total_output_tokens\":2,\"total_thought_tokens\":1}}}\n\n",
        );
        let transport = Arc::new(StreamFake::new(vec![
            FakeStreamItem::Ok(503, vec![Ok(br#"{"error":{"message":"busy"}}"#.to_vec())]),
            FakeStreamItem::Ok(200, vec![Ok(ok_sse.as_bytes().to_vec())]),
        ]));
        let gateway = LedgerGateway {
            ledger: Arc::new(Ledger::open(db.clone(), dir.path().join("spool")).unwrap()),
            scope,
            transport: transport.clone(),
            keys: HashMap::from([(ProviderId::Gemini, SecretString::from("secret-key"))]),
            cancel: CancellationToken::new(),
            owner_id: owner,
            worker_instance_id: instance,
            live_budget: None,
        };
        let (_id, outcome) = gateway
            .call_stream(gemini_spec("gemini-4-hydrogen", Some("low")), |_| {})
            .await
            .unwrap();
        assert_eq!(outcome.terminal, RequestOutcome::Completed);
        assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
        let rows: Vec<(String, String, Option<String>)> = db
            .blocking_call(|c| {
                let mut st = c
                    .prepare(
                        "SELECT request_id, state, terminal FROM runtime_requests ORDER BY rowid",
                    )
                    .unwrap();
                Ok(st
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .unwrap()
                    .map(std::result::Result::unwrap)
                    .collect())
            })
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].0, rows[1].0);
        assert_eq!(rows[0].1, "settled");
        assert_eq!(rows[0].2.as_deref(), Some("incomplete"));
        assert_eq!(rows[1].1, "settled");
        assert_eq!(rows[1].2.as_deref(), Some("complete"));
    }

    // 3. Transport error opening stream records outcome_unknown and never blindly retries
    //    even when retries are enabled (`single_attempt = false`).
    {
        let (dir, db, scope, owner, instance) = setup_gateway_db();
        let transport = Arc::new(StreamFake::new(vec![FakeStreamItem::Err(
            "connection reset before headers".into(),
        )]));
        let gateway = LedgerGateway {
            ledger: Arc::new(Ledger::open(db.clone(), dir.path().join("spool")).unwrap()),
            scope,
            transport: transport.clone(),
            keys: HashMap::from([(ProviderId::Gemini, SecretString::from("secret-key"))]),
            cancel: CancellationToken::new(),
            owner_id: owner,
            worker_instance_id: instance,
            live_budget: None,
        };
        let err = gateway
            .call_stream(gemini_spec("gemini-4-hydrogen", Some("low")), |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, SasooError::ProviderTransport(_)));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
        let state: String = db
            .blocking_call(|c| {
                Ok(
                    c.query_row("SELECT state FROM runtime_requests", [], |r| r.get(0))
                        .unwrap(),
                )
            })
            .unwrap();
        assert_eq!(state, "outcome_unknown");
    }
}

#[tokio::test]
async fn loopback_http_chunked_sse_streams_through_reqwest_and_gemini_stream_generate() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let sse_payload = concat!(
        "event: interaction.created\n",
        "data: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_http_1\",\"status\":\"in_progress\"}}\n\n",
        "event: step.start\n",
        "data: {\"event_type\":\"step.start\",\"index\":0,\"step\":{\"type\":\"model_output\"}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":0,\"delta\":{\"type\":\"text\",\"text\":\"루프백 스트리밍 완료\"}}\n\n",
        "event: step.stop\n",
        "data: {\"event_type\":\"step.stop\",\"index\":0}\n\n",
        "event: interaction.completed\n",
        "data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"id\":\"int_http_1\",\"status\":\"completed\",\"usage\":{\"total_input_tokens\":50,\"total_output_tokens\":10,\"total_thought_tokens\":5,\"output_tokens_by_modality\":[{\"modality\":\"text\",\"tokens\":10}]}}}\n\n",
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut req_buf = vec![0u8; 8192];
        let mut total = 0usize;
        loop {
            let n = socket.read(&mut req_buf[total..]).await.unwrap();
            total += n;
            if let Some(pos) = req_buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                let header_text = std::str::from_utf8(&req_buf[..pos]).unwrap();
                assert!(header_text.starts_with("POST /v1/interactions "));
                let content_len: usize = header_text
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                let body_start = pos + 4;
                while total < body_start + content_len {
                    let n = socket.read(&mut req_buf[total..]).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    total += n;
                }
                let parsed: Value =
                    serde_json::from_slice(&req_buf[body_start..body_start + content_len]).unwrap();
                assert_eq!(parsed["stream"], true);
                assert_eq!(parsed["model"], "gemini-4-hydrogen");
                break;
            }
        }
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        // Flush every 7 bytes as a separate HTTP chunk so multi-byte Korean UTF-8 splits over TCP.
        for chunk in sse_payload.as_bytes().chunks(7) {
            let header = format!("{:x}\r\n", chunk.len());
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(chunk).await.unwrap();
            socket.write_all(b"\r\n").await.unwrap();
            socket.flush().await.unwrap();
        }
        socket.write_all(b"0\r\n\r\n").await.unwrap();
        socket.flush().await.unwrap();
    });

    struct LoopbackStreamTransport {
        base: String,
        client: reqwest::Client,
    }
    impl Transport for LoopbackStreamTransport {
        fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
            unreachable!()
        }
        fn send_stream(&self, req: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
            Box::pin(async move {
                let path = req
                    .url
                    .strip_prefix("https://generativelanguage.googleapis.com")
                    .filter(|p| *p == "/v1/interactions")
                    .ok_or_else(|| SasooError::Forbidden("loopback only".into()))?;
                let mut builder = self
                    .client
                    .post(format!("{}{path}", self.base))
                    .body(req.body);
                for (k, v) in req.headers {
                    builder = builder.header(k, v);
                }
                let mut resp = builder
                    .send()
                    .await
                    .map_err(|e| SasooError::OutcomeUnknown(e.to_string()))?;
                let status = resp.status().as_u16();
                let (tx, rx) = mpsc::channel(32);
                tokio::spawn(async move {
                    loop {
                        match resp.chunk().await {
                            Ok(Some(c)) => {
                                if tx.send(Ok(c.to_vec())).await.is_err() {
                                    break;
                                }
                            }
                            Ok(None) => break,
                            Err(e) => {
                                let _ = tx
                                    .send(Err(SasooError::OutcomeUnknown(e.to_string())))
                                    .await;
                                break;
                            }
                        }
                    }
                });
                Ok((status, rx))
            })
        }
    }

    let transport = LoopbackStreamTransport {
        base: format!("http://{addr}"),
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
    };
    let req_spec = RequestSpec {
        id: LocalRequestId(Uuid::new_v4()),
        new: gemini_spec("gemini-4-hydrogen", Some("low")),
    };
    let mut tokens = String::new();
    let outcome = stream_generate(
        &req_spec,
        &transport,
        &SecretString::from("fixture-key"),
        |ev| {
            if let ProviderEvent::Token(t) = ev {
                tokens.push_str(&t);
            }
        },
    )
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(outcome.terminal, RequestOutcome::Completed);
    assert_eq!(outcome.remote_id.as_deref(), Some("int_http_1"));
    assert_eq!(tokens, "루프백 스트리밍 완료");
    assert_eq!(
        outcome.content.as_ref().unwrap()["text"].as_str(),
        Some("루프백 스트리밍 완료")
    );
}

#[test]
fn helium_stream_preserves_implicit_cache_and_checks_shared_context() {
    for (input, valid) in [
        (10000, true),
        (1_048_576 - 500, true),
        (1_048_576 - 499, false),
    ] {
        let payload = serde_json::json!({"event_type":"interaction.completed","interaction":{"id":"helium_fixture","status":"completed","usage":{
            "total_input_tokens":input,"total_output_tokens":400,"total_thought_tokens":100,"total_cached_tokens":8000
        }}});
        let mut parser = SseParser::new();
        let events = parser
            .push(format!("event: interaction.completed\ndata: {payload}\n\n").as_bytes())
            .unwrap();
        let mut acc = GeminiStreamAccumulator::new(gemini::HELIUM);
        acc.push_sse_event(&events[0]).unwrap();
        let outcome = acc.finish(false, 0);
        assert_eq!(outcome.terminal == RequestOutcome::Completed, valid);
        if valid {
            let content = outcome.content.unwrap();
            assert_eq!(content["tokens_cached"], 8000);
            assert_eq!(content["tokens_out"], 500);
            if input == 10000 {
                assert_eq!(result_cost(&content, 0).unwrap(), 0.00735);
            }
        } else {
            assert!(matches!(outcome.usage, UsageState::Unknown { .. }));
        }
    }
}
