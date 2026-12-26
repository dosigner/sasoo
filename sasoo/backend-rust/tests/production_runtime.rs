#![cfg(feature = "pdf-xberg-native")]

use reqwest::StatusCode;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

const API_TOKEN: &str = "prod-test-api-token";
const STOP_TOKEN: &str = "prod-test-stop-token";
const SYNTHETIC_PDF: &[u8] = include_bytes!("fixtures/stage/synthetic-calculator.pdf");
const LEGACY_SCHEMA: &str = include_str!("fixtures/legacy/schema.sql");

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn start_production(root: &Path, http: &reqwest::Client) -> (Server, String) {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    cmd.env_clear()
        .env("HOME", root)
        .env("SASOO_ENV", "production")
        .env("SASOO_RUST_PRODUCTION", "1")
        .env("SASOO_APP_DATA_ROOT", root)
        .env("SASOO_API_TOKEN", API_TOKEN)
        .env("SASOO_SHUTDOWN_TOKEN", STOP_TOKEN)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .stdout(Stdio::null());
    #[cfg(windows)]
    {
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        cmd.env("TEMP", root).env("TMP", root);
    }
    let mut server = Server(cmd.spawn().unwrap());
    let base = format!("http://127.0.0.1:{port}");
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            assert!(
                server.0.try_wait().unwrap().is_none(),
                "Production Rust server exited before /health"
            );
            if http
                .get(format!("{base}/health"))
                .send()
                .await
                .is_ok_and(|res| res.status() == StatusCode::OK)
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

async fn shutdown(mut server: Server, http: &reqwest::Client, base: &str) {
    let res = http
        .post(format!("{base}/shutdown"))
        .bearer_auth(API_TOKEN)
        .header("x-shutdown-token", STOP_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let status = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(status) = server.0.try_wait().unwrap() {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        status.success(),
        "Expected clean shutdown exit, got {status}"
    );
}

async fn upload_synthetic_pdf(http: &reqwest::Client, base: &str) -> i64 {
    let boundary = "sasoo-prod-test-boundary";
    let mut payload = Vec::new();
    payload.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"synthetic-calculator.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"
        )
        .as_bytes(),
    );
    payload.extend_from_slice(SYNTHETIC_PDF);
    payload.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let res = http
        .post(format!("{base}/api/papers/upload"))
        .bearer_auth(API_TOKEN)
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(payload)
        .send()
        .await
        .unwrap();
    let status = res.status();
    let text = res.text().await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "upload failed: {text}");
    let body: Value = serde_json::from_str(&text).unwrap();
    body["id"].as_i64().unwrap()
}

#[tokio::test]
async fn production_boots_without_markers_serves_settings_and_uploads_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;

    let settings: Value = http
        .get(format!("{base}/api/settings"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(settings["backend_mode"], "rust");
    assert_eq!(settings["mutation_supported"], true);
    assert_eq!(settings["generation_supported"], true);
    assert_eq!(settings["interactive_supported"], true);
    assert_eq!(settings["upload_analysis_supported"], true);

    assert!(!dir.path().join(".sasoo-rust-isolated-fixture").exists());
    assert!(!dir.path().join(".sasoo-rust-development").exists());
    assert!(!dir.path().join(".sasoo-rust-pdf-candidate").exists());

    let paper_id = upload_synthetic_pdf(&http, &base).await;
    let paper_res = http
        .get(format!("{base}/api/papers/{paper_id}"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(paper_res.status(), StatusCode::OK);
    let paper: Value = paper_res.json().await.unwrap();
    assert_eq!(paper["backend_mode"], "rust");
    assert_eq!(paper["text_ready"], true);

    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn production_backs_up_and_preserves_legacy_v130_database() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("library")).unwrap();
    let db_path = dir.path().join("sasoo.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO papers(title, folder_name, status, domain) VALUES('Legacy Optics Paper', 'legacy_optics', 'pending', 'optics')",
        [],
    )
    .unwrap();
    drop(conn);

    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;

    let backup_dir = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("before-rust-"))
        })
        .expect("Expected automatic before-rust-* backup directory");
    let receipt: Value =
        serde_json::from_slice(&fs::read(backup_dir.join("receipt.json")).unwrap()).unwrap();
    assert_eq!(receipt["target"], "rust");
    let backup_conn = Connection::open(backup_dir.join("sasoo.db")).unwrap();
    let check: String = backup_conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    drop(backup_conn);

    let papers: Value = http
        .get(format!("{base}/api/papers"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let list = papers["papers"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["title"], "Legacy Optics Paper");

    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn production_missing_api_key_returns_korean_credential_guidance_without_approval_gate() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper_id = upload_synthetic_pdf(&http, &base).await;

    let run_res = http
        .post(format!("{base}/api/analysis/{paper_id}/run"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(run_res.status(), StatusCode::BAD_REQUEST);
    let body: Value = run_res.json().await.unwrap();
    let detail = body["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("API 키가 설정되지 않았습니다"),
        "Unexpected run detail: {detail}"
    );
    assert!(!detail.contains("offline provider cassette"));
    assert!(!detail.contains("live analysis approval"));

    // Chat without a configured API key stays in local-source mode (never demands approval JSON).
    let chat_res = http
        .post(format!("{base}/api/analysis/{paper_id}/chat"))
        .bearer_auth(API_TOKEN)
        .json(&json!({ "message": "핵심 내용 요약", "persist": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(chat_res.status(), StatusCode::OK);
    let chat_text = chat_res.text().await.unwrap();
    assert!(!chat_text.contains("Interactive approval is absent"));
    assert!(chat_text.contains("\"type\":\"done\""));

    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn production_prepare_python_rollback_requires_production_flag() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    shutdown(server, &http, &base).await;

    // Missing SASOO_RUST_PRODUCTION=1 must still fail closed under SASOO_ENV=production.
    let mut blocked = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    blocked
        .env_clear()
        .env("HOME", dir.path())
        .env("SASOO_ENV", "production")
        .env("SASOO_APP_DATA_ROOT", dir.path())
        .arg("--prepare-python-rollback");
    #[cfg(windows)]
    {
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(val) = std::env::var_os(key) {
                blocked.env(key, val);
            }
        }
        blocked.env("TEMP", dir.path()).env("TMP", dir.path());
    }
    assert!(!blocked.status().unwrap().success());

    // Explicit production flag prepares Python rollback cleanly.
    let mut ok = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    ok.env_clear()
        .env("HOME", dir.path())
        .env("SASOO_ENV", "production")
        .env("SASOO_RUST_PRODUCTION", "1")
        .env("SASOO_APP_DATA_ROOT", dir.path())
        .arg("--prepare-python-rollback");
    #[cfg(windows)]
    {
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(val) = std::env::var_os(key) {
                ok.env(key, val);
            }
        }
        ok.env("TEMP", dir.path()).env("TMP", dir.path());
    }
    let output = ok.output().unwrap();
    assert!(
        output.status.success(),
        "rollback failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let backup_dir = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("before-python-"))
        })
        .expect("Expected before-python-* backup directory");
    let receipt: Value =
        serde_json::from_slice(&fs::read(backup_dir.join("receipt.json")).unwrap()).unwrap();
    assert_eq!(receipt["target"], "python");
}

#[tokio::test]
async fn production_adopts_legacy_v130_paper_and_reads_saved_figure_explanation() {
    let dir = tempfile::tempdir().unwrap();
    let paper_dir = dir.path().join("library/legacy_optics");
    fs::create_dir_all(&paper_dir).unwrap();
    fs::write(paper_dir.join("legacy.pdf"), SYNTHETIC_PDF).unwrap();
    let db_path = dir.path().join("sasoo.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO papers(id, title, folder_name, status, domain) VALUES(1, 'Legacy Optics Paper', 'legacy_optics', 'completed', 'optics')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO figures(id, paper_id, figure_num, caption, file_path, detailed_explanation, extraction_engine)
         VALUES(10, 1, 'Fig. 1', 'Legacy chart', 'legacy_optics/figures/fig1.png', 'Saved legacy explanation.', 'legacy_python')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO analysis_results(paper_id, phase, result, model_used, cost_usd)
         VALUES(1, 'screening', '{\"domain\":\"optics\",\"summary\":\"Legacy summary\"}', 'gpt-6-luna', 0.01)",
        [],
    )
    .unwrap();
    drop(conn);

    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;

    // 1. Saved legacy figure explanation returns 200 without requiring xberg-embedded-image.
    let fig_res = http
        .post(format!("{base}/api/analysis/1/figures/10/explain"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(fig_res.status(), StatusCode::OK);
    let fig_body: Value = fig_res.json().await.unwrap();
    assert_eq!(fig_body["explanation"], "Saved legacy explanation.");

    // 2. Chat auto-adopts the legacy PDF into pdf_candidate_current without clobbering legacy rows.
    let chat_res = http
        .post(format!("{base}/api/analysis/1/chat"))
        .bearer_auth(API_TOKEN)
        .json(&json!({ "message": "핵심 내용 요약", "persist": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(chat_res.status(), StatusCode::OK);
    let chat_text = chat_res.text().await.unwrap();
    assert!(chat_text.contains("\"type\":\"done\""), "chat output: {chat_text}");

    let conn = Connection::open(&db_path).unwrap();
    let adopted: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pdf_candidate_current WHERE paper_id = 1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(adopted, "Legacy paper should have been adopted into pdf_candidate_current");
    let title: String = conn
        .query_row("SELECT title FROM papers WHERE id = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "Legacy Optics Paper");
    let saved_exp: String = conn
        .query_row(
            "SELECT detailed_explanation FROM figures WHERE id = 10",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(saved_exp, "Saved legacy explanation.");
    let saved_results: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM analysis_results WHERE paper_id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(saved_results, 1);
    drop(conn);

    // 3. Re-analysis returns 400 (missing API key), NOT 404.
    let run_res = http
        .post(format!("{base}/api/analysis/1/run"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(run_res.status(), StatusCode::BAD_REQUEST);
    let run_body: Value = run_res.json().await.unwrap();
    assert!(
        run_body["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("API 키가 설정되지 않았습니다")
    );

    shutdown(server, &http, &base).await;
}
