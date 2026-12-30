//! End-to-end loopback HTTP & pipeline integration tests for:
//! - `POST /api/analysis/{paper_id}/chat` SSE wired to `LedgerGateway::call_stream_operation`
//! - `POST /api/analysis/{paper_id}/paperbanana` & `/visualizations/{viz_id}/regenerate`
//!   wired to Gemini Decisions API (`gemini-decision-1`) + Nano Banana 3 (`build_image_request`)
//! - `RealDriver::with_screening_decisions` & `RealDriver::with_visualization` pipeline stages
//!
//! Network: strictly loopback / in-memory scripted transport (zero external calls).
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use sasoo_backend::{
    analysis::{
        config::{ConfigInput, FrozenAgent, PdfIdentity, resolve_config},
        graph::{AnalysisPhase, RunContext},
        model_registry::{ALL_ROLES, ModelSettings, apply_role_registry},
        pipeline::PipelineDriver,
        pipeline_driver::RealDriver,
        visual::VisualSnapshot,
        visualization::{VisualizationRenderMode, VisualizationTarget},
    },
    error::{Result, SasooError},
    http::{
        ApiState, build_chat_router, build_diagram_router, chat::ChatService,
        diagram::DiagramService,
    },
    pdf::{DocumentArtifact, EngineIdentity},
    providers::{
        gemini::{DECISIONS_URL, INTERACTIONS_BETA_URL, INTERACTIONS_URL},
        transport::{BoxFuture, HttpRequest, HttpResponse, ResponseStream, Transport},
    },
    runtime::{gateway::LedgerGateway, ledger::Ledger, publish::AnalysisPublisher},
    storage::{
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{
        AttemptId, CommitScope, ExecutionId, Generation, KeyEpoch, PaperId, ProviderId, SecretRef,
    },
};
use secrecy::SecretString;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Minimal valid 2x3 PNG header + IHDR bytes (enough for `validate_and_measure_png`).
fn sample_png_b64() -> String {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    bytes.extend_from_slice(&13u32.to_be_bytes()); // IHDR length
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&2u32.to_be_bytes()); // width = 2
    bytes.extend_from_slice(&3u32.to_be_bytes()); // height = 3
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]); // RGBA, deflate, filter, interlace
    bytes.extend_from_slice(&[0, 0, 0, 0]); // crc placeholder
    B64.encode(bytes)
}

fn sample_svg_b64() -> String {
    B64.encode(b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"2\" height=\"3\"><rect width=\"2\" height=\"3\"/></svg>")
}

struct RecordedCall {
    url: String,
    body: Value,
}

enum ScriptedResp {
    Unary(u16, Value),
    Stream(u16, Vec<Result<Vec<u8>>>),
}

struct ScriptedProvider {
    queue: Mutex<VecDeque<ScriptedResp>>,
    seen: Mutex<Vec<RecordedCall>>,
}

impl ScriptedProvider {
    fn new(items: Vec<ScriptedResp>) -> Self {
        Self {
            queue: Mutex::new(items.into()),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn take_seen(&self) -> Vec<RecordedCall> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

impl Transport for ScriptedProvider {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            self.seen
                .lock()
                .unwrap()
                .push(RecordedCall { url: req.url, body });
            let next = self
                .queue
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected unary provider call");
            match next {
                ScriptedResp::Unary(status, json_body) => Ok(HttpResponse {
                    status,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: serde_json::to_vec(&json_body).unwrap(),
                }),
                ScriptedResp::Stream(_, _) => {
                    Err(SasooError::Internal("expected unary, got stream".into()))
                }
            }
        })
    }

    fn send_stream(&self, req: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        Box::pin(async move {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            self.seen
                .lock()
                .unwrap()
                .push(RecordedCall { url: req.url, body });
            let next = self
                .queue
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected stream provider call");
            match next {
                ScriptedResp::Stream(status, chunks) => {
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
                ScriptedResp::Unary(_, _) => {
                    Err(SasooError::Internal("expected stream, got unary".into()))
                }
            }
        })
    }
}

fn setup_runtime_db(settings: &[(&str, &str)]) -> (TempDir, RuntimePaths, Db, String) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("library/paper_one")).unwrap();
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
    conn.execute_batch(
        "ALTER TABLE discussion_messages ADD COLUMN context_json TEXT;
         INSERT INTO papers(id,title,folder_name,status) VALUES(1,'Adaptive Optics FSO','paper_one','completed');",
    )
    .unwrap();
    for (k, v) in settings {
        conn.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
            rusqlite::params![k, v],
        )
        .unwrap();
    }
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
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
    (dir, paths, db, owner)
}

fn api_state(library_path: PathBuf) -> ApiState {
    ApiState {
        api_token: Some("test-local-token".into()),
        shutdown_token: None,
        production: true,
        library_path,
        shutdown_signal: None,
        library: None,
        paper_service: None,
        #[cfg(feature = "pdf-xberg-native")]
        pdf_candidate: None,
    }
}

fn parse_sse_json_frames(body: &str) -> Vec<Value> {
    body.split("\n\n")
        .filter_map(|frame| {
            let line = frame.trim();
            let json_str = line.strip_prefix("data: ")?;
            Some(serde_json::from_str::<Value>(json_str).expect("valid SSE JSON"))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_http_sse_streams_through_ledger_gateway_and_persists_discussion() {
    let (dir, paths, db, owner) = setup_runtime_db(&[
        ("ai_provider", "gemini"),
        ("image_provider", "gemini"),
        ("gemini_model", "gemini-4-neon"),
    ]);
    let sse_wire = concat!(
        "event: interaction.created\n",
        "data: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_chat_1\",\"status\":\"in_progress\"}}\n\n",
        "event: step.start\n",
        "data: {\"event_type\":\"step.start\",\"index\":0,\"step\":{\"type\":\"model_output\"}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":0,\"delta\":{\"type\":\"text\",\"text\":\"핵심 기여는 적응광학 보정입니다.\"}}\n\n",
        "event: step.stop\n",
        "data: {\"event_type\":\"step.stop\",\"index\":0}\n\n",
        "event: interaction.completed\n",
        "data: {\"event_type\":\"interaction.completed\",\"interaction\":{\"id\":\"int_chat_1\",\"status\":\"completed\",\"usage\":{\"total_input_tokens\":1000,\"total_output_tokens\":200,\"total_thought_tokens\":50,\"output_tokens_by_modality\":[{\"modality\":\"text\",\"tokens\":200}]}}}\n\n",
    );
    // Split UTF-8 payload every 3 bytes to prove chunked streaming over HTTP.
    let chunks: Vec<Result<Vec<u8>>> = sse_wire
        .as_bytes()
        .chunks(3)
        .map(|c| Ok(c.to_vec()))
        .collect();
    let provider = Arc::new(ScriptedProvider::new(vec![ScriptedResp::Stream(
        200, chunks,
    )]));
    let ledger = Arc::new(Ledger::open(db.clone(), dir.path().join("spool")).unwrap());
    let chat_service = Arc::new(ChatService {
        db: db.clone(),
        ledger,
        transport: provider.clone(),
        keys: HashMap::from([(ProviderId::Gemini, SecretString::from("fixture-gemini-key"))]),
        owner_id: owner,
        worker_instance_id: Uuid::new_v4(),
        live_budget: None,
    });
    let app = build_chat_router(api_state(paths.library_root.clone()), chat_service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://{addr}/api/analysis/1/chat"))
        .header("Authorization", "Bearer test-local-token")
        .json(&json!({"message": "이 논문의 핵심 기여는 무엇인가요?", "persist": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers()["content-type"].to_str().unwrap(),
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(
        resp.headers()["cache-control"].to_str().unwrap(),
        "no-cache"
    );
    assert_eq!(resp.headers()["x-accel-buffering"].to_str().unwrap(), "no");

    let raw_sse = resp.text().await.unwrap();
    let frames = parse_sse_json_frames(&raw_sse);
    assert_eq!(frames.first().unwrap()["type"], "meta");
    assert!(frames.first().unwrap()["user_message_id"].as_i64().unwrap() > 0);

    let streamed_text: String = frames
        .iter()
        .filter(|f| f["type"] == "token")
        .filter_map(|f| f["content"].as_str())
        .collect();
    assert_eq!(streamed_text, "핵심 기여는 적응광학 보정입니다.");

    let done = frames.last().unwrap();
    assert_eq!(done["type"], "done");
    assert_eq!(done["model_used"], "gemini-4-neon");
    assert_eq!(done["tokens_in"], 1000);
    assert_eq!(done["tokens_out"], 250);
    // gemini-4-neon: (1000 * 3.00 + (200 + 50) * 15.00) / 1e6 = 0.00675
    assert!((done["cost_usd"].as_f64().unwrap() - 0.00675).abs() < 1e-12);
    assert!(done["message_id"].as_i64().unwrap() > 0);

    // Outgoing wire request used GA v1 Interactions with persisted gemini-4-neon & stream=true.
    let seen = provider.take_seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].url, INTERACTIONS_URL);
    assert_eq!(seen[0].body["model"], "gemini-4-neon");
    assert_eq!(seen[0].body["stream"], true);

    // Discussion API reflects persisted complete answer with cost & request_id context.
    let disc: Value = client
        .get(format!("http://{addr}/api/analysis/1/discussion"))
        .header("Authorization", "Bearer test-local-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msgs = disc["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["kind"], "user");
    assert_eq!(msgs[1]["kind"], "sasoo");
    assert_eq!(msgs[1]["status"], "complete");
    assert_eq!(msgs[1]["content"], "핵심 기여는 적응광학 보정입니다.");
    assert!((msgs[1]["cost_usd"].as_f64().unwrap() - 0.00675).abs() < 1e-12);

    // Ledger recorded durable OperationScope request and settled usage event.
    let (state, terminal, has_op): (String, Option<String>, bool) = db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT state, terminal, operation_id IS NOT NULL FROM runtime_requests",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap())
        })
        .unwrap();
    assert_eq!(
        (state.as_str(), terminal.as_deref(), has_op),
        ("settled", Some("complete"), true)
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_http_sse_never_confirms_incomplete_stream_and_persists_interrupted() {
    let (dir, paths, db, owner) = setup_runtime_db(&[
        ("ai_provider", "gemini"),
        ("gemini_model", "gemini-4-hydrogen"),
    ]);
    let incomplete_sse = concat!(
        "event: interaction.created\n",
        "data: {\"event_type\":\"interaction.created\",\"interaction\":{\"id\":\"int_chat_inc\",\"status\":\"in_progress\"}}\n\n",
        "event: step.start\n",
        "data: {\"event_type\":\"step.start\",\"index\":0,\"step\":{\"type\":\"model_output\"}}\n\n",
        "event: step.delta\n",
        "data: {\"event_type\":\"step.delta\",\"index\":0,\"delta\":{\"type\":\"text\",\"text\":\"중단된 답변...\"}}\n\n",
        "event: interaction.incomplete\n",
        "data: {\"event_type\":\"interaction.incomplete\",\"interaction\":{\"id\":\"int_chat_inc\",\"status\":\"incomplete\",\"usage\":{\"total_input_tokens\":500,\"total_output_tokens\":10,\"total_thought_tokens\":0}}}\n\n",
    );
    let provider = Arc::new(ScriptedProvider::new(vec![ScriptedResp::Stream(
        200,
        vec![Ok(incomplete_sse.as_bytes().to_vec())],
    )]));
    let ledger = Arc::new(Ledger::open(db.clone(), dir.path().join("spool")).unwrap());
    let chat_service = Arc::new(ChatService {
        db: db.clone(),
        ledger,
        transport: provider,
        keys: HashMap::from([(ProviderId::Gemini, SecretString::from("fixture-gemini-key"))]),
        owner_id: owner,
        worker_instance_id: Uuid::new_v4(),
        live_budget: None,
    });
    let app = build_chat_router(api_state(paths.library_root.clone()), chat_service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let client = reqwest::Client::new();
    let raw_sse = client
        .post(format!("http://{addr}/api/analysis/1/chat"))
        .header("Authorization", "Bearer test-local-token")
        .json(&json!({"message": "세부식을 설명해줘", "persist": true}))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let frames = parse_sse_json_frames(&raw_sse);
    assert!(!frames.iter().any(|f| f["type"] == "done"));
    let last = frames.last().unwrap();
    assert_eq!(last["type"], "error");
    assert!(last["cost_usd"].is_null());
    assert!(last["tokens_in"].is_null());
    assert!(last["tokens_out"].is_null());

    // Discussion saved `interrupted` without confirming usage or cost.
    let disc: Value = client
        .get(format!("http://{addr}/api/analysis/1/discussion"))
        .header("Authorization", "Bearer test-local-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msgs = disc["messages"].as_array().unwrap();
    assert_eq!(msgs[1]["status"], "interrupted");
    assert!(msgs[1]["cost_usd"].is_null());

    // Manual reset route works cleanly.
    let reset_resp: Value = client
        .post(format!("http://{addr}/api/analysis/1/discussion/reset"))
        .header("Authorization", "Bearer test-local-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reset_resp["reason"], "manual");
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paperbanana_and_regenerate_http_routes_wire_decisions_and_nano_banana_3() {
    let (dir, paths, db, owner) = setup_runtime_db(&[
        ("ai_provider", "gemini"),
        ("image_provider", "gemini"),
        ("gemini_model", "gemini-4-hydrogen"),
    ]);
    let png_b64 = sample_png_b64();
    let svg_b64 = sample_svg_b64();

    let provider = Arc::new(ScriptedProvider::new(vec![
        // Call 1 (Auto mode PaperBanana): Decisions API picks svg_layering.
        ScriptedResp::Unary(
            200,
            json!({
                "answers": {
                    "diagram_purpose": {
                        "type": "choice",
                        "choice": "structure",
                        "confidence": 0.94,
                        "probabilities": {"structure": 0.94, "process": 0.04, "comparison": 0.02}
                    },
                    "needs_svg_layering": {"type": "noul", "noul": 0.91, "confidence": 0.91},
                    "needs_transparent_background": {"type": "noul", "noul": 0.20, "confidence": 0.80}
                },
                "usage": {
                    "total_input_tokens": 500,
                    "total_output_tokens": 0,
                    "total_tokens": 500
                }
            }),
        ),
        // Call 2 (Auto mode PaperBanana): Nano Banana 3 svg_layering returns PNG + SVG.
        ScriptedResp::Unary(
            200,
            json!({
                "id": "int_nb3_svg",
                "status": "completed",
                "steps": [{
                    "type": "model_output",
                    "content": [
                        {"type": "image", "mime_type": "image/svg+xml", "data": svg_b64},
                        {"type": "image", "mime_type": "image/png", "data": png_b64}
                    ]
                }],
                "usage": {
                    "total_input_tokens": 400,
                    "total_output_tokens": 1170,
                    "total_thought_tokens": 30,
                    "output_tokens_by_modality": [
                        {"modality": "text", "tokens": 50},
                        {"modality": "image", "tokens": 1120}
                    ]
                }
            }),
        ),
        // Call 3 (Explicit transparent PaperBanana): skips Decisions, hits v1beta transparent PNG.
        ScriptedResp::Unary(
            200,
            json!({
                "id": "int_nb3_trans",
                "status": "completed",
                "steps": [{
                    "type": "model_output",
                    "content": [{"type": "image", "mime_type": "image/png", "data": png_b64}]
                }],
                "usage": {
                    "total_input_tokens": 300,
                    "total_output_tokens": 1120,
                    "total_thought_tokens": 0,
                    "output_tokens_by_modality": [{"modality": "image", "tokens": 1120}]
                }
            }),
        ),
        // Call 4 (Visualization regenerate opaque PNG).
        ScriptedResp::Unary(
            200,
            json!({
                "id": "int_nb3_regen",
                "status": "completed",
                "steps": [{
                    "type": "model_output",
                    "content": [{"type": "image", "mime_type": "image/png", "data": png_b64}]
                }],
                "usage": {
                    "total_input_tokens": 200,
                    "total_output_tokens": 1120,
                    "total_thought_tokens": 0,
                    "output_tokens_by_modality": [{"modality": "image", "tokens": 1120}]
                }
            }),
        ),
    ]));

    let ledger = Arc::new(Ledger::open(db.clone(), dir.path().join("spool")).unwrap());
    let diagram_service = Arc::new(DiagramService {
        db: db.clone(),
        library_root: paths.library_root.clone(),
        ledger,
        transport: provider.clone(),
        keys: HashMap::from([(ProviderId::Gemini, SecretString::from("fixture-gemini-key"))]),
        owner_id: owner,
        worker_instance_id: Uuid::new_v4(),
        live_budget: None,
    });
    let app = build_diagram_router(api_state(paths.library_root.clone()), diagram_service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();

    // 1. Default Auto PaperBanana (OpenAPI request shape) -> Decisions API + NB3 svg_layering.
    let pb_auto: Value = client
        .post(format!("http://{addr}/api/analysis/1/paperbanana"))
        .header("Authorization", "Bearer test-local-token")
        .json(&json!({"style": "default", "language": "ko", "include_figures": true, "include_recipe": true}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pb_auto["paper_id"], 1);
    assert_eq!(pb_auto["width"], 2);
    assert_eq!(pb_auto["height"], 3);
    assert_eq!(pb_auto["model_used"], "gemini-nano-banana-3");
    assert_eq!(pb_auto["render_mode"], "svg_layering");
    assert!(
        pb_auto["image_url"]
            .as_str()
            .unwrap()
            .starts_with("/static/library/paper_one/paperbanana/")
    );
    assert!(pb_auto["svg_url"].as_str().unwrap().ends_with(".svg"));
    assert!(PathBuf::from(pb_auto["image_path"].as_str().unwrap()).is_file());
    assert!(PathBuf::from(pb_auto["svg_path"].as_str().unwrap()).is_file());
    assert_eq!(pb_auto["request_ids"].as_array().unwrap().len(), 2);
    // Combined cost: decision (500 * 0.10 / 1e6 = 0.00005) + NB3 ((400*1.50 + 80*7.50 + 1120*30.00)/1e6 = 0.0348) = 0.03485
    assert!((pb_auto["cost_usd"].as_f64().unwrap() - 0.03485).abs() < 1e-12);

    // 2. Explicit transparent PaperBanana -> skips Decisions API, routes directly to NB3 transparent PNG.
    let pb_trans: Value = client
        .post(format!("http://{addr}/api/analysis/1/paperbanana"))
        .header("Authorization", "Bearer test-local-token")
        .json(&json!({"style": "slide", "render_mode": "transparent", "title": "Optical Setup"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pb_trans["render_mode"], "transparent");
    assert!(pb_trans["svg_path"].is_null());
    assert_eq!(pb_trans["request_ids"].as_array().unwrap().len(), 1);
    // NB3 transparent: (300*1.50 + 1120*30.00)/1e6 = 0.03405
    assert!((pb_trans["cost_usd"].as_f64().unwrap() - 0.03405).abs() < 1e-12);

    // 3. Visualization regenerate route -> returns OpenAPI VisualizationItem.
    let regen: Value = client
        .post(format!(
            "http://{addr}/api/analysis/1/visualizations/42/regenerate"
        ))
        .header("Authorization", "Bearer test-local-token")
        .json(&json!({"title": "Beam Path", "render_mode": "opaque"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(regen["id"], 42);
    assert_eq!(regen["tool"], "paperbanana");
    assert_eq!(regen["status"], "completed");
    assert_eq!(regen["provider"], "gemini");
    assert_eq!(regen["image_model"], "gemini-nano-banana-3");
    assert!(
        regen["image_url"]
            .as_str()
            .unwrap()
            .starts_with("/static/library/paper_one/visualizations/")
    );
    assert!(PathBuf::from(regen["image_path"].as_str().unwrap()).is_file());

    // Verify exact wire URLs and payloads across all 4 calls.
    let seen = provider.take_seen();
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[0].url, DECISIONS_URL);
    assert_eq!(seen[0].body["model"], "gemini-decision-1");
    assert_eq!(seen[1].url, INTERACTIONS_BETA_URL);
    assert_eq!(seen[1].body["model"], "gemini-nano-banana-3");
    assert_eq!(
        seen[1].body["generation_config"]["image_config"]["task"],
        "svg_layering"
    );
    assert_eq!(seen[2].url, INTERACTIONS_BETA_URL);
    assert_eq!(seen[2].body["response_format"]["background"], "transparent");
    assert_eq!(seen[3].url, INTERACTIONS_BETA_URL);
    assert_eq!(seen[3].body["response_format"]["background"], "opaque");

    // Verify 4 ledger rows recorded under OperationScope.
    let count: i64 = db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM runtime_requests WHERE state='settled' AND terminal='complete' AND operation_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    assert_eq!(count, 4);
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipeline_driver_wires_screening_decisions_and_nano_banana_3_visualization_stage() {
    let (dir, paths, db, owner) = setup_runtime_db(&[
        ("ai_provider", "gemini"),
        ("image_provider", "gemini"),
        ("gemini_model", "gemini-4-hydrogen"),
    ]);
    let instance = Uuid::new_v4();
    let scope = CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(Uuid::new_v4()),
        attempt_id: AttemptId(Uuid::new_v4()),
        generation: Generation(1),
    };
    let agent = "# photon\noptics specialist".to_owned();
    let agent_sha: [u8; 32] = Sha256::digest(agent.as_bytes()).into();
    let mut cfg_input = ConfigInput {
        schema_version: 1,
        provider_roles: BTreeMap::new(),
        models: BTreeMap::new(),
        efforts: BTreeMap::new(),
        prompt_schema_hashes: BTreeMap::from([("stage_schemas_rs".into(), [1; 32])]),
        raw_agent_hash: None,
        frozen_agent_catalog: vec![FrozenAgent {
            name: "photon".into(),
            enabled: true,
            keywords: vec!["optics".into()],
            raw_md: agent,
            sha256: agent_sha,
        }],
        agent_selection_policy_version: "v1".into(),
        profile: json!({}),
        focus: json!({}),
        pdf_identity: PdfIdentity {
            source_sha256: [7; 32],
            engine: "fixture".into(),
            engine_revision: "v1".into(),
            options_hash: [8; 32],
        },
        limits: BTreeMap::from([("single_attempt".into(), 1)]),
        cache_version: "v1".into(),
        secret_refs: vec![SecretRef {
            provider: ProviderId::Gemini,
            epoch: KeyEpoch(0),
        }],
    };
    let settings = ModelSettings::from_stored_rows(&BTreeMap::from([
        ("ai_provider".into(), "gemini".into()),
        ("image_provider".into(), "gemini".into()),
        ("gemini_model".into(), "gemini-4-hydrogen".into()),
    ]))
    .unwrap();
    apply_role_registry(&mut cfg_input, &ALL_ROLES, &settings).unwrap();
    let snapshot = resolve_config(&cfg_input).unwrap();

    // Seed execution + attempt ownership rows for LedgerGateway & AnalysisPublisher.
    let identity = json!({
        "owner_id": owner,
        "pid": std::process::id(),
        "instance_id": instance.to_string(),
    })
    .to_string();
    let s = scope.clone();
    let cfg_bytes = snapshot.canonical_bytes().to_vec();
    let cfg_hash = snapshot.sha256().to_vec();
    db.blocking_call(move |c| {
        c.execute(
            "INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)",
            rusqlite::params![vec![7u8; 32], s.execution_id.0.to_string()],
        )
        .unwrap();
        c.execute(
            "INSERT INTO analysis_runs(paper_id,status,generation,cancel_requested,pid) VALUES(1,'running',1,0,?1)",
            [std::process::id()],
        )
        .unwrap();
        c.execute(
            "INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) VALUES(?1,1,1,?2,'v1',?3,?4,0,'running',?5,1,1)",
            rusqlite::params![s.execution_id.0.to_string(), vec![7u8; 32], cfg_bytes, cfg_hash, s.attempt_id.0.to_string()],
        )
        .unwrap();
        c.execute(
            "INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) VALUES(?1,?2,1,1,'running','','boot',?3,1)",
            rusqlite::params![s.attempt_id.0.to_string(), s.execution_id.0.to_string(), identity],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();

    let screening_json = json!({
        "domain": "optics",
        "agent_recommended": "photon",
        "relevance_score": 0.92,
        "recipe_applicable": true,
        "deep_dive_applicable": true,
        "applicability_reason": "실험 광학 절차가 명시되어 있음.",
        "key_topics": ["FSO", "Adaptive Optics"],
        "methodology_type": "experimental",
        "paper_type": "article",
        "summary": "자유공간 광통신 적응광학 논문 요약.",
        "is_experimental": true,
        "has_figures": true,
        "estimated_complexity": "medium",
        "confidence": 0.9
    });
    let png_b64 = sample_png_b64();
    let provider = Arc::new(ScriptedProvider::new(vec![
        // 1. Screening stage main call (gemini-4-hydrogen on GA v1).
        ScriptedResp::Unary(
            200,
            json!({
                "id": "int_pipe_screen",
                "status": "completed",
                "steps": [{"type": "model_output", "content": [{"type": "text", "text": screening_json.to_string()}]}],
                "usage": {"total_input_tokens": 1000, "total_output_tokens": 150, "total_thought_tokens": 50}
            }),
        ),
        // 2. Screening Decisions sidecar (gemini-decision-1 on v1beta).
        ScriptedResp::Unary(
            200,
            json!({
                "answers": {
                    "domain": {"type": "choice", "choice": "optics", "confidence": 0.97, "probabilities": {"optics": 0.97, "general": 0.03}},
                    "paper_type": {"type": "choice", "choice": "article", "confidence": 0.95, "probabilities": {"article": 0.95, "review": 0.05}},
                    "recipe_applicable": {"type": "noul", "noul": 0.93, "confidence": 0.93},
                    "deep_dive_applicable": {"type": "noul", "noul": 0.96, "confidence": 0.96},
                    "is_experimental": {"type": "noul", "noul": 0.91, "confidence": 0.91},
                    "relevance": {"type": "score", "score": 1.9, "confidence": 0.9, "probabilities": {"0": 0.01, "1": 0.08, "2": 0.91}, "legend": {"0": "none", "1": "partial", "2": "full"}},
                    "complexity": {"type": "score", "score": 1.2, "confidence": 0.8, "probabilities": {"0": 0.1, "1": 0.6, "2": 0.3}, "legend": {"0": "low", "1": "medium", "2": "high"}}
                },
                "usage": {"total_input_tokens": 1000, "total_output_tokens": 0, "total_tokens": 1000}
            }),
        ),
        // 3. Visualization Auto Decisions (gemini-decision-1 picks transparent PNG).
        ScriptedResp::Unary(
            200,
            json!({
                "answers": {
                    "diagram_purpose": {"type": "choice", "choice": "process", "confidence": 0.89, "probabilities": {"process": 0.89, "structure": 0.11}},
                    "needs_svg_layering": {"type": "noul", "noul": 0.30, "confidence": 0.70},
                    "needs_transparent_background": {"type": "noul", "noul": 0.88, "confidence": 0.88}
                },
                "usage": {"total_input_tokens": 300, "total_output_tokens": 0, "total_tokens": 300}
            }),
        ),
        // 4. Visualization Nano Banana 3 transparent PNG on v1beta.
        ScriptedResp::Unary(
            200,
            json!({
                "id": "int_pipe_viz",
                "status": "completed",
                "steps": [{"type": "model_output", "content": [{"type": "image", "mime_type": "image/png", "data": png_b64}]}],
                "usage": {
                    "total_input_tokens": 250,
                    "total_output_tokens": 1120,
                    "total_thought_tokens": 20,
                    "output_tokens_by_modality": [{"modality": "image", "tokens": 1120}]
                }
            }),
        ),
    ]));

    let ledger = Arc::new(Ledger::open(db.clone(), dir.path().join("spool")).unwrap());
    let gateway = Arc::new(LedgerGateway {
        ledger,
        scope: scope.clone(),
        transport: provider.clone(),
        keys: HashMap::from([(ProviderId::Gemini, SecretString::from("fixture-gemini-key"))]),
        cancel: CancellationToken::new(),
        owner_id: owner.clone(),
        worker_instance_id: instance,
        live_budget: None,
    });
    let pub_db = open_db(&paths, DbAccess::Worker).unwrap();
    let publisher =
        AnalysisPublisher::open(pub_db, dir.path().join("artifacts"), owner, instance).unwrap();
    let ctx = RunContext {
        scope,
        snapshot,
        document: Arc::new(DocumentArtifact {
            source_sha256: [7; 32],
            engine: EngineIdentity {
                name: "fixture".into(),
                version: "1".into(),
                revision: Some("v1".into()),
                resource_manifest_sha256: None,
            },
            extraction_options_sha256: Some([8; 32]),
            pages: vec![],
            blocks: vec![],
            assets: vec![],
            warnings: vec![],
            references: vec![],
        }),
        cancel: CancellationToken::new(),
    };

    let viz_dir = paths.library_root.join("paper_one/visualizations");
    let driver = RealDriver::new(
        ctx,
        gateway,
        publisher,
        "Abstract: Free-space optical communication with adaptive optics wave-front correction."
            .into(),
        VisualSnapshot {
            contract: json!({"visual_state": "ready"}),
            figures: vec![],
            tables: vec![],
        },
        true,
    )
    .unwrap()
    .with_screening_decisions(true)
    .with_visualization(
        vec![VisualizationTarget {
            id: 1,
            title: "Wavefront Correction Loop".into(),
            description: "Isolated adaptive optics loop for slide overlay.".into(),
            diagram_type: "process".into(),
            style: "slide".into(),
            aspect_ratio: "3:2".into(),
            image_size: "1K".into(),
            render_mode: VisualizationRenderMode::Auto,
        }],
        Some(viz_dir.clone()),
        Some("/static/library/paper_one/visualizations".into()),
    );
    assert!(driver.visualization_supported());

    // Run Screening stage with Decisions API sidecar.
    let screening_stage = match driver.run(AnalysisPhase::Screening, &[], None).await {
        Ok(stage) => stage,
        Err(sasoo_backend::analysis::pipeline::StageFailure::Other(e))
        | Err(sasoo_backend::analysis::pipeline::StageFailure::ProviderTransport(e)) => {
            panic!("screening failed: {e}")
        }
    };
    assert_eq!(screening_stage.payload["model_used"], "gemini-4-hydrogen");
    assert_eq!(screening_stage.payload["decisions"]["domain"], "optics");
    assert_eq!(
        screening_stage.payload["decisions"]["recipe_applicable"],
        true
    );
    assert_eq!(screening_stage.payload["decisions"]["tokens_out"], 0);
    // Decision cost: 1000 * 0.10 / 1e6 = 0.0001
    assert!(
        (screening_stage.payload["decisions"]["cost_usd"]
            .as_f64()
            .unwrap()
            - 0.0001)
            .abs()
            < 1e-12
    );

    // Run Visualization stage wired to Decisions API + Nano Banana 3.
    let viz_stage = match driver
        .run(AnalysisPhase::Visualization, &[screening_stage], None)
        .await
    {
        Ok(stage) => stage,
        Err(sasoo_backend::analysis::pipeline::StageFailure::Other(e))
        | Err(sasoo_backend::analysis::pipeline::StageFailure::ProviderTransport(e)) => {
            panic!("visualization failed: {e}")
        }
    };
    assert_eq!(viz_stage.payload["model_used"], "gemini-nano-banana-3");
    let viz_result: Value =
        serde_json::from_str(viz_stage.payload["result"].as_str().unwrap()).unwrap();
    let item = &viz_result["items"][0];
    assert_eq!(item["render_mode"], "transparent");
    assert_eq!(item["diagram_type"], "process");
    assert_eq!(item["width"], 2);
    assert_eq!(item["height"], 3);
    assert!(PathBuf::from(item["image_path"].as_str().unwrap()).is_file());
    // Decision (300*0.10/1e6 = 0.00003) + NB3 ((250*1.50 + 20*7.50 + 1120*30.00)/1e6 = 0.034125) = 0.034155
    assert!((viz_stage.payload["cost_usd"].as_f64().unwrap() - 0.034155).abs() < 1e-12);

    let seen = provider.take_seen();
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[0].url, INTERACTIONS_URL);
    assert_eq!(seen[1].url, DECISIONS_URL);
    assert_eq!(seen[2].url, DECISIONS_URL);
    assert_eq!(seen[3].url, INTERACTIONS_BETA_URL);
    assert_eq!(seen[3].body["model"], "gemini-nano-banana-3");
    assert_eq!(seen[3].body["response_format"]["background"], "transparent");
}
