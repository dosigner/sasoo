// The current PDF child sandbox is available on macOS only.
#![cfg(all(feature = "pdf-xberg-native", target_os = "macos"))]

#[path = "support/free_port.rs"]
mod free_port;
#[path = "support/full_fixture.rs"]
mod full_fixture;

use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::StatusCode;
use sasoo_backend::{
    analysis::{calculator, config::resolve_config, visualization},
    providers::{gemini, openai},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn start(root: &Path, http: &reqwest::Client) -> (Server, String) {
    let port = free_port::free_port();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_sasoo-backend"))
            .env_clear()
            .env("SASOO_RUST_ISOLATED_ROOT", root)
            .env("SASOO_RUST_DEV_RUNTIME", "1")
            .env("SASOO_API_TOKEN", "fixture-api")
            .env("SASOO_SHUTDOWN_TOKEN", "fixture-stop")
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{port}");
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                server.0.try_wait().unwrap().is_none(),
                "Rust server failed before health"
            );
            if http
                .get(format!("{base}/health"))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    (server, base)
}

async fn request(spec: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = spec.bearer_auth("fixture-api").send().await.unwrap();
    (response.status(), response.json().await.unwrap())
}

async fn stop(http: &reqwest::Client, base: &str, mut server: Server) {
    assert!(
        http.post(format!("{base}/shutdown"))
            .bearer_auth("fixture-api")
            .header("x-shutdown-token", "fixture-stop")
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let status = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = server.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("Rust server did not exit after shutdown");
    assert!(status.success());
}

async fn completed(
    http: &reqwest::Client,
    root: &Path,
    base: &str,
    api: &str,
    execution: &str,
) -> Value {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let (status, value) = request(http.get(format!("{base}{api}/results"))).await;
            assert_eq!(status, StatusCode::OK, "{value}");
            if value["status"]["analysis_core_status"] == "completed"
                && value["status"]["execution_id"] == execution
            {
                break value;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
        let state: String = db
            .query_row(
                "SELECT state FROM runtime_executions WHERE execution_id=?1",
                [execution],
                |r| r.get(0),
            )
            .unwrap();
        panic!("analysis did not complete, execution state {state}");
    })
}

async fn wait_for_state(http: &reqwest::Client, base: &str, api: &str, state: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (_, value) = request(http.get(format!("{base}{api}/status"))).await;
            if value["runtime_state"] == state {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

const FIXTURE_PNG: &[u8] = include_bytes!("fixtures/stage/synthetic-method-image.png");

fn add_visualization_responses(
    cassette: &Path,
    config: &sasoo_backend::analysis::config::ConfigSnapshot,
) {
    let mut input = config.snapshot().clone();
    input.limits.insert(visualization::IMAGE_LIMIT.into(), 1);
    input.limits.insert(calculator::MODE_LIMIT.into(), 1);
    let config = resolve_config(&input).unwrap();
    fs::write(cassette.join("config.json"), config.canonical_bytes()).unwrap();

    let path = cassette.join("responses.json");
    let mut entries: Vec<Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let recipe: Value = serde_json::from_str(entries[2]["body"].as_str().unwrap()).unwrap();
    let result = &recipe["output"][0]["content"][0]["text"];
    let plan = visualization::plan(&json!({"result": result}), &Value::Null, false).unwrap();
    let spec = visualization::image_request(&plan, input.pdf_identity.source_sha256).unwrap();
    let request = gemini::build_request(&spec, "synthetic").unwrap();
    let request_body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(request_body["model"], "gemini-nano-banana-3");
    assert_eq!(request_body["response_format"]["type"], "image");
    assert_eq!(request_body["response_format"]["image_size"], "1K");
    assert_eq!(request_body["store"], false);
    let image = STANDARD.encode(FIXTURE_PNG);
    let response = json!({"id":"method-image-fixture", "status":"completed",
        "usage":{"total_input_tokens":75,"total_output_tokens":1120,"total_thought_tokens":0,
            "output_tokens_by_modality":[{"modality":"image","tokens":1120}]},
        "steps":[{"type":"thought","content":[{"type":"image","mime_type":"image/png","data":"ignore"}]},
            {"type":"model_output","content":[{"type":"image","mime_type":"image/png","data":image}]}]
    });
    entries.push(
        json!({"request_sha256":format!("{:x}", Sha256::digest(request.body)),
        "status":200,"body":response.to_string()}),
    );
    let text = fs::read_to_string(cassette.join("full_text.txt")).unwrap();
    assert!(
        text.lines().any(|line| line.trim() == "y = 2 * x + 1"),
        "{text}"
    );
    let request =
        openai::build_request(&calculator::request(&config, &text).unwrap(), "synthetic").unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["text"]["format"]["strict"], true);
    assert_eq!(body["store"], false);
    let model_output = json!({"equation":"y = 2 * x + 1","min":0,"max":5,"initial":2});
    assert!(
        calculator::item(
            &config,
            &text,
            &json!({"equation":"y = 3 * x + 1","min":0,"max":5,"initial":2})
        )
        .is_err()
    );
    assert!(
        calculator::item(
            &config,
            &text,
            &json!({"equation":"y = 2 * x + 1","min":0,"max":5,"initial":6})
        )
        .is_err()
    );
    let response = json!({"id":"calculator-spec-fixture", "status":"completed",
        "usage":{"input_tokens":120,"output_tokens":43},
        "output":[{"type":"message","content":[{"type":"output_text","text":model_output.to_string()}]}]
    });
    entries.push(
        json!({"request_sha256":format!("{:x}", Sha256::digest(request.body)),
        "status":200,"body":response.to_string()}),
    );
    fs::write(path, serde_json::to_vec(&entries).unwrap()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn development_upload_completes_and_survives_normal_restart() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let (fixture, config) =
        full_fixture::native_fixture(include_bytes!("fixtures/stage/synthetic-calculator.pdf"))
            .await;
    let source = fs::read(fixture.path().join("source.pdf")).unwrap();
    let hash = format!("{:x}", Sha256::digest(&source));
    let cassette = root_path.join("synthetic/uploads").join(&hash);
    fs::create_dir_all(&cassette).unwrap();
    for entry in fs::read_dir(fixture.path()).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), cassette.join(entry.file_name())).unwrap();
    }
    add_visualization_responses(&cassette, &config);
    for (name, data) in [
        (".sasoo-rust-isolated-fixture", "synthetic-only\n"),
        (".sasoo-rust-development", "isolated-replay-v1\n"),
    ] {
        fs::write(root_path.join(name), data).unwrap();
    }
    if let Some(dir) = std::env::var_os("SASOO_EXPORT_UI_FIXTURE") {
        let dir = std::path::PathBuf::from(dir);
        fs::create_dir(&dir).unwrap();
        let target = dir.join("synthetic/uploads").join(&hash);
        fs::create_dir_all(&target).unwrap();
        for entry in fs::read_dir(&cassette).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
        }
        for name in [".sasoo-rust-isolated-fixture", ".sasoo-rust-development"] {
            fs::copy(root_path.join(name), dir.join(name)).unwrap();
        }
    }

    let http = reqwest::Client::new();
    let (server, base) = start(&root_path, &http).await;
    let operation = uuid::Uuid::new_v4().to_string();
    let mut body = b"--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"Synthetic.pdf\"\r\nContent-Type: application/pdf\r\n\r\n".to_vec();
    body.extend_from_slice(&source);
    body.extend(b"\r\n--fixture--\r\n");
    let (status, upload) = request(
        http.post(format!("{base}/api/papers/upload"))
            .header("content-type", "multipart/form-data; boundary=fixture")
            .header("x-sasoo-pdf-operation-id", &operation)
            .body(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{upload}");
    let id = upload["id"].as_i64().expect("uploaded paper ID");
    let (status, op) = request(http.get(format!("{base}/api/pdf-operations/{operation}"))).await;
    assert_eq!(status, StatusCode::OK, "{op}");
    let (status, cancelled) =
        request(http.post(format!("{base}/api/papers/upload/{operation}/cancel"))).await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled["cancel_requested"], false);
    let api = format!("/api/analysis/{id}");
    let held = root_path.join("cassette-held");
    fs::rename(&cassette, &held).unwrap();
    let (status, unavailable) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{unavailable}");
    {
        let db = rusqlite::Connection::open(root_path.join("sasoo.db")).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM runtime_executions", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    // No network or keychain access is allowed when preflight fails.
    let pending = root_path.join("live-analysis");
    fs::create_dir(&pending).unwrap();
    let approval = pending.join(format!("{hash}.json"));
    let template = include_bytes!(
        "../../../docs/validation/rust-backend/remaining-work-20261117/task-d/config-openai-epoch1.json"
    );
    let mut config: Value = serde_json::from_slice(template).unwrap();
    config["pdf_identity"]["source_sha256"] = json!(Sha256::digest(&source).to_vec());
    let mut grant = json!({"config":config,"approval_id":uuid::Uuid::new_v4(),
        "max_requests":6,"max_usd":"2","max_output_tokens":24000});
    fs::write(&approval, grant.to_string()).unwrap();
    let (status, error) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert!(error.to_string().contains("credential"), "{error}");
    grant["max_usd"] = json!("0");
    fs::write(&approval, grant.to_string()).unwrap();
    let (status, error) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{error}");
    fs::remove_file(approval).unwrap();
    let (status, extraction) =
        request(http.get(format!("{base}/api/papers/{id}/extraction"))).await;
    assert_eq!(status, StatusCode::OK, "{extraction}");
    fs::rename(held, &cassette).unwrap();
    // Valid approval with no installed key fails before creating an execution.
    let frozen_input: sasoo_backend::analysis::config::ConfigInput =
        serde_json::from_slice(&fs::read(cassette.join("config.json")).unwrap()).unwrap();
    let frozen = resolve_config(&frozen_input).unwrap();
    let text = fs::read_to_string(cassette.join("full_text.txt")).unwrap();
    let approved = sasoo_backend::runtime::calculator_live::Approval::new(
        &root_path,
        &frozen,
        &text,
        sasoo_backend::types::KeyEpoch(1),
    )
    .unwrap();
    let approval_path = cassette.join(sasoo_backend::runtime::calculator_live::FILE);
    fs::write(&approval_path, serde_json::to_vec(&approved).unwrap()).unwrap();
    let (status, unavailable) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{unavailable}");
    assert!(
        unavailable
            .to_string()
            .contains("isolated development library")
    );
    let db = rusqlite::Connection::open(root_path.join("sasoo.db")).unwrap();
    for table in ["runtime_requests", "runtime_permits", "runtime_executions"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    // Metadata is sufficient to reject rotation, without decrypting the test value.
    db.execute(
        "INSERT INTO runtime_credential_epochs(provider,epoch) VALUES('openai',2)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO settings(key,value) VALUES('openai_api_key','enc:v1:test-placeholder')",
        [],
    )
    .unwrap();
    drop(db);
    let (status, rotated) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rotated}");
    assert!(rotated.to_string().contains("credential changed"));
    fs::remove_file(approval_path).unwrap();
    let (status, run) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let execution = run["execution_id"].as_str().unwrap();
    let before = completed(&http, &root_path, &base, &api, execution).await;
    assert_eq!(before["status"]["overall_status"], "completed");
    let (status, plan) = request(http.get(format!("{base}{api}/visualizations"))).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["run_token"], execution);
    assert_eq!(plan.get("run_id"), Some(&Value::Null));
    for item in plan["items"].as_array().unwrap() {
        for field in [
            "mermaid_code",
            "image_url",
            "image_path",
            "html_code",
            "importance",
            "image_quality",
            "image_model",
            "difficulty",
            "model_used",
            "provider",
            "cost_usd",
            "duration_s",
            "execution_check",
            "error_message",
        ] {
            assert!(
                item.get(field).is_some(),
                "Missing {field} for {}",
                item["tool"]
            );
        }
    }
    assert_eq!(plan["total_count"], 4);
    assert_eq!(plan["items"][3]["diagram_type"], "calculator");
    assert_eq!(
        plan["items"][3]["calculator_spec"]["equation"],
        "y = 2 * x + 1"
    );
    let code = plan["items"][3]["html_code"].as_str().unwrap();
    assert!(code.contains(r#"min="0" max="5" value="2""#));
    let explorer = &plan["items"][2];
    assert_eq!(explorer["id"], 3);
    assert_eq!(explorer["tool"], "html");
    let html = explorer["html_code"].as_str().unwrap();
    assert!(html.contains("max=\"3\""));
    let align = html.find("광학 경로 정렬").unwrap();
    let reference = html.find("기준 파장 설정").unwrap();
    let output = html.find("출력 확인").unwrap();
    assert!(align < reference && reference < output);
    let image = &plan["items"][1];
    assert_eq!(image["tool"], "paperbanana");
    assert_eq!(image["image_model"], "gemini-nano-banana-3");
    let encoded = image["image_url"]
        .as_str()
        .unwrap()
        .strip_prefix("data:image/png;base64,")
        .unwrap();
    assert_eq!(STANDARD.decode(encoded).unwrap(), FIXTURE_PNG);
    assert_eq!(plan["items"][0]["tool"], "mermaid");
    let mermaid = plan["items"][0]["mermaid_code"].as_str().unwrap();
    assert!(mermaid.contains("s0 --> s1") && mermaid.contains("s1 --> s2"));
    assert!(
        plan["items"][0]["mermaid_code"]
            .as_str()
            .unwrap()
            .starts_with("flowchart TD\n")
    );

    stop(&http, &base, server).await;
    for _ in 0..2 {
        let rollback = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"))
            .arg("--prepare-python-rollback")
            .env("SASOO_RUST_ISOLATED_ROOT", &root_path)
            .env("SASOO_APP_DATA_ROOT", &root_path)
            .env("SASOO_ENV", "development")
            .status()
            .unwrap();
        assert!(rollback.success());
        let db = rusqlite::Connection::open(root_path.join("sasoo.db")).unwrap();
        let (count, summary): (i64, String) = db
            .query_row(
                "SELECT count(*), max(CASE WHEN phase='synthesis' THEN result END)
             FROM analysis_results WHERE paper_id=?1 AND input_hash LIKE 'rust-export:%'",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(count, 7);
        let raw: String = db
            .query_row(
                "SELECT result FROM analysis_results WHERE paper_id=?1 AND phase='visualization'",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        let exported: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(exported["planned_items"].as_array().unwrap().len(), 4);
        let image_path = Path::new(exported["items"][1]["image_path"].as_str().unwrap());
        assert!(image_path.starts_with(root_path.join("library")));
        assert_eq!(fs::read(image_path).unwrap(), FIXTURE_PNG);
        assert_eq!(
            serde_json::from_str::<Value>(&summary).unwrap(),
            before["current_results"]["synthesis"]
        );
    }
    let (server, base) = start(&root_path, &http).await;
    let (status, after) = request(http.get(format!("{base}{api}/results"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(before, after);
    let (status, reopened_plan) = request(http.get(format!("{base}{api}/visualizations"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(plan, reopened_plan);
    let (status, library) = request(http.get(format!("{base}/api/papers?status=completed"))).await;
    assert_eq!(status, StatusCode::OK, "{library}");
    assert_eq!(library["completed_count"], 1);
    assert_eq!(library["papers"][0]["id"], id);
    assert_eq!(library["papers"][0]["status"], "completed");
    let (status, detail) = request(http.get(format!("{base}/api/papers/{id}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["text_ready"], true);
    assert_eq!(
        detail["extraction"]["version"],
        upload["extraction"]["version"]
    );
    assert_eq!(detail["status"], "completed");
    let db = rusqlite::Connection::open(root_path.join("sasoo.db")).unwrap();
    let (state, version, current): (String, String, String) = db.query_row(
        "SELECT e.state,e.extraction_version,c.version FROM runtime_executions e JOIN pdf_candidate_current c USING(paper_id) WHERE e.execution_id=?1", [execution], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).unwrap();
    assert_eq!(state, "completed");
    assert_eq!(
        db.query_row("SELECT status FROM papers WHERE id=?1", [id], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "completed"
    );
    assert_eq!(version, current);
    assert_eq!(
        db.query_row("SELECT count(*) FROM runtime_executions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM runtime_requests WHERE execution_id=?1 AND json_extract(spec_json,'$.spec.model')='gemini-nano-banana-3' AND terminal='complete'",
            [execution], |r| r.get::<_, i64>(0)).unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM runtime_requests WHERE execution_id=?1",
            [execution],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        7
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM runtime_requests WHERE execution_id=?1 AND remote_id='calculator-spec-fixture' AND terminal='complete'", [execution],
            |r| r.get::<_, i64>(0)).unwrap(),
        1
    );
    drop(db);
    let (status, synthesis) = request(http.post(format!("{base}{api}/synthesis"))).await;
    assert_eq!(status, StatusCode::OK, "{synthesis}");
    assert_eq!(
        synthesis["problem_sentence"],
        before["current_results"]["synthesis"]["problem_sentence"]
    );
    let (status, kept) = request(http.get(format!("{base}{api}/visualizations"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        kept, plan,
        "Standalone synthesis must preserve all visualization items and their original run token"
    );
    let (status, diagram) = request(http.get(format!("{base}{api}/mermaid"))).await;
    assert_eq!(status, StatusCode::OK, "{diagram}");
    assert_eq!(diagram["mermaid_code"], mermaid);
    let check_url = format!("{base}{api}/visualizations/3/html-check");
    let mut check = json!({"run_token":execution,"status":"failed","issues":["blank frame"],
        "html_sha256":format!("{:x}",Sha256::digest(html.as_bytes()))});
    let (status, checked) = request(http.post(&check_url).json(&check)).await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    assert_eq!(checked["execution_check"]["issues"][0], "blank frame");
    assert_eq!(checked.get("image_url"), Some(&Value::Null));
    assert_eq!(checked.get("cost_usd"), Some(&Value::Null));
    let (_, failed) = request(http.get(format!("{base}{api}/results"))).await;
    assert_eq!(failed["status"]["overall_status"], "error");
    assert_eq!(
        failed["status"]["completion_checks"][6]["status"],
        "partial"
    );
    assert_eq!(failed["status"]["progress_pct"], 87.5);
    assert_eq!(
        failed["current_results"]["visualization"]["items"][2]["execution_check"]["status"],
        "failed"
    );
    let (_, filtered) = request(http.get(format!("{base}/api/papers?status=error"))).await;
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["completed_count"], 0);
    check["html_sha256"] = json!("0".repeat(64));
    assert_eq!(
        request(http.post(&check_url).json(&check)).await.0,
        StatusCode::CONFLICT
    );
    let regen = format!("{base}{api}/visualizations/3/regenerate");
    assert_eq!(
        request(http.post(format!("{regen}?run_token=stale")))
            .await
            .0,
        StatusCode::CONFLICT
    );
    let (status, restored) = request(http.post(format!("{regen}?run_token={execution}"))).await;
    assert_eq!(status, StatusCode::OK, "{restored}");
    assert_eq!(&restored, explorer);
    let (_, recovered) = request(http.get(format!("{base}{api}/status"))).await;
    assert_eq!(recovered["overall_status"], "partial");
    assert_eq!(recovered["completion_checks"][6]["status"], "completed");
    assert_eq!(recovered["progress_pct"], 99.0);
    for url in ["visualizations/1/regenerate", "visualizations/2/regenerate"] {
        let (status, result) =
            request(http.post(format!("{base}{api}/{url}?run_token={execution}"))).await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{result}");
    }
    let repair_url = format!("{base}{api}/mermaid/repair");
    let mut repair =
        json!({"viz_id":1,"run_token":execution,"mermaid_code":"old","error_message":"syntax"});
    assert_eq!(
        request(http.post(&repair_url).json(&repair)).await.0,
        StatusCode::CONFLICT
    );
    repair["mermaid_code"] = json!(mermaid);
    assert_eq!(
        request(http.post(&repair_url).json(&repair)).await.0,
        StatusCode::PAYMENT_REQUIRED
    );
    let image_url = format!("{base}{api}/paperbanana");
    assert_eq!(
        request(
            http.post(&image_url)
                .json(&json!({"run_token":execution,"style":"invalid"}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            http.post(&image_url)
                .json(&json!({"run_token":execution,"style":"minimal","language":"ko"}))
        )
        .await
        .0,
        StatusCode::PAYMENT_REQUIRED
    );
    let (_, unchanged) = request(http.get(format!("{base}{api}/visualizations"))).await;
    assert_eq!(unchanged, plan);
    let (status, rerun) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{rerun}");
    let new_execution = rerun["execution_id"].as_str().unwrap();
    assert_ne!(execution, new_execution);
    let result = completed(&http, &root_path, &base, &api, new_execution).await;
    assert_eq!(
        result["current_results"]["synthesis"],
        before["current_results"]["synthesis"]
    );
    let options_path = cassette.join("options.json");
    let original = fs::read(&options_path).unwrap();
    let mut delayed: Value = serde_json::from_slice(&original).unwrap();
    delayed["pre_dispatch_delay_ms"] = 5000.into();
    fs::write(&options_path, serde_json::to_vec(&delayed).unwrap()).unwrap();
    let (status, second_paper) = request(
        http.post(format!("{base}/api/papers/upload"))
            .header("content-type", "multipart/form-data; boundary=fixture")
            .body(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second_paper}");
    let second_api = format!("/api/analysis/{}", second_paper["id"]);
    let (status, running) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    wait_for_state(&http, &base, &api, "running").await;
    let (status, queued) = request(http.post(format!("{base}{second_api}/run"))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{queued}");
    wait_for_state(&http, &base, &second_api, "queued").await;
    let responses = cassette.join("responses.json");
    let saved_responses = fs::read(&responses).unwrap();
    let mut revised = saved_responses.clone();
    revised.push(b'\n');
    fs::write(&responses, revised).unwrap();
    completed(
        &http,
        &root_path,
        &base,
        &api,
        running["execution_id"].as_str().unwrap(),
    )
    .await;
    wait_for_state(&http, &base, &second_api, "failed").await;
    let db = rusqlite::Connection::open(root_path.join("sasoo.db")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM runtime_requests WHERE execution_id=?1",
            [queued["execution_id"].as_str().unwrap()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    drop(db);
    fs::write(responses, saved_responses).unwrap();
    delayed["pre_dispatch_delay_ms"] = 3000.into();
    fs::write(&options_path, serde_json::to_vec(&delayed).unwrap()).unwrap();
    let (status, started) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let interrupt = started["execution_id"].as_str().unwrap();
    wait_for_state(&http, &base, &api, "running").await;
    stop(&http, &base, server).await;
    fs::write(options_path, original).unwrap();
    let (server, base) = start(&root_path, &http).await;
    let (_, result) = request(http.get(format!("{base}{api}/results"))).await;
    assert_eq!(result["status"]["execution_id"], interrupt);
    assert_eq!(result["status"]["runtime_state"], "cancelled");
    assert_eq!(
        result["previous_results"]["synthesis"],
        before["current_results"]["synthesis"]
    );
    let (status, retry) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{retry}");
    completed(
        &http,
        &root_path,
        &base,
        &api,
        retry["execution_id"].as_str().unwrap(),
    )
    .await;
    let focus = json!({"chips": ["theory"], "note": "offline paper focus"});
    let (status, updated) = request(
        http.patch(format!("{base}/api/papers/{id}"))
            .json(&json!({"analysis_focus": focus, "explanation_level": "phd"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    let (status, started) = request(http.post(format!("{base}{api}/run"))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let execution_id = started["execution_id"].as_str().unwrap();
    let db = rusqlite::Connection::open(root_path.join("sasoo.db")).unwrap();
    let config_bytes: Vec<u8> = db
        .query_row(
            "SELECT config_bytes FROM runtime_executions WHERE execution_id=?1",
            [execution_id],
            |row| row.get(0),
        )
        .unwrap();
    let config: Value = serde_json::from_slice(&config_bytes).unwrap();
    assert_eq!(config["focus"], focus);
    assert_eq!(config["profile"]["explanation_level"], "phd");
    stop(&http, &base, server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn development_agents_merge_markdown_and_saved_stage_prompts() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start(&root, &http).await;
    let api = format!("{base}/api/agents");
    let (status, list) = request(http.get(&api)).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 5);
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .all(|v| v["builtin"] == true && v.get("raw_md").is_none())
    );
    let (status, photon) = request(http.get(format!("{api}/photon"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(photon["domain"], "optics");
    assert_eq!(photon["openalex_subfields"], json!([3107]));
    assert_eq!(
        photon["raw_md"],
        include_str!("../../backend/agents/photon.md")
    );
    assert_eq!(
        request(http.get(format!("{api}/unknown"))).await.0,
        StatusCode::NOT_FOUND
    );

    let dir = root.join("agents");
    fs::create_dir_all(&dir).unwrap();
    let raw =
        "---\nname: photon\ndomain: optics\n---\n# Visual\nfrom file\n# Recipe\noriginal recipe";
    fs::write(dir.join("override.md"), raw).unwrap();
    std::os::unix::fs::symlink(root.join("sasoo.db"), dir.join("ignored.md")).unwrap();
    let (status, result) = request(http.put(format!("{base}/api/settings")).json(&json!({
        "agent_overrides":{"photon":{"visual":"custom visual\n# Recipe\nnot a recipe","deep_dive":"new deep"}}
    }))).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let (status, updated) = request(http.get(format!("{api}/photon"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["builtin"], false);
    assert_eq!(updated["raw_md"], raw);
    assert_eq!(updated["prompts"]["recipe"], "original recipe");
    assert_eq!(
        updated["prompts"]["visual"],
        "custom visual\n# Recipe\nnot a recipe"
    );
    assert_eq!(updated["prompts"]["deepdive"], "new deep");
    stop(&http, &base, server).await;
}

#[path = "support/chat_http.rs"]
mod chat_http;

#[path = "support/cancel_delete.rs"]
mod cancel_delete;

#[tokio::test]
async fn native_figures_expose_null_resolver_version_without_the_storage_hash() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    fs::write(
        path.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(path.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start(&path, &http).await;
    let mut body = b"--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"chart.pdf\"\r\nContent-Type: application/pdf\r\n\r\n".to_vec();
    body.extend_from_slice(include_bytes!("fixtures/native-chart.pdf"));
    body.extend_from_slice(b"\r\n--fixture--\r\n");
    let (status, paper) = request(
        http.post(format!("{base}/api/papers/upload"))
            .header("content-type", "multipart/form-data; boundary=fixture")
            .header("x-sasoo-pdf-operation-id", uuid::Uuid::new_v4().to_string())
            .body(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{paper}");
    let (status, response) =
        request(http.get(format!("{base}/api/analysis/{}/figures", paper["id"]))).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let figure = &response["figures"][0];
    assert_eq!(figure["extraction_engine"], "xberg-embedded-image");
    assert_eq!(figure.get("resolver_version"), Some(&Value::Null));
    stop(&http, &base, server).await;
}

#[tokio::test]
async fn native_tables_serve_their_image_text_and_csv() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    fs::write(
        path.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(path.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start(&path, &http).await;
    let mut body = b"--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"table.pdf\"\r\nContent-Type: application/pdf\r\n\r\n".to_vec();
    body.extend_from_slice(include_bytes!("fixtures/native-table.pdf"));
    body.extend_from_slice(b"\r\n--fixture--\r\n");
    let (status, paper) = request(
        http.post(format!("{base}/api/papers/upload"))
            .header("content-type", "multipart/form-data; boundary=fixture")
            .header("x-sasoo-pdf-operation-id", uuid::Uuid::new_v4().to_string())
            .body(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{paper}");
    let tables = format!("{base}/api/analysis/{}/tables", paper["id"]);
    let (status, before) = request(http.get(&tables)).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before["total"], 1);
    let table = &before["tables"][0];
    assert_eq!(table["table_num"], "Table II");
    assert_eq!(table["extraction_status"], "partial");
    assert_eq!(table["review_required"], false);
    assert_eq!(
        table["markdown_text"],
        "| Model | Score \\[%\\] | Open |\n| --- | --- | --- |\n| Base | 71.3 |  |\n| Large | 86.4 | \u{2713} |"
    );
    for (field, kind, start) in [
        ("image_path", "image/png", b"\x89PNG".as_slice()),
        ("csv_path", "text/csv", b"\xef\xbb\xbf\"Model\"".as_slice()),
    ] {
        let url = format!("{base}{}", table[field].as_str().unwrap());
        let response = http
            .get(url)
            .bearer_auth("fixture-api")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{field}");
        let content_type = response.headers()["content-type"].to_str().unwrap();
        assert!(content_type.starts_with(kind), "{content_type}");
        assert!(response.bytes().await.unwrap().starts_with(start));
    }
    stop(&http, &base, server).await;
}
