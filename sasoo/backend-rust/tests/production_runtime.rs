#![cfg(feature = "pdf-xberg-native")]

#[path = "support/free_port.rs"]
mod free_port;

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
    let port = free_port::free_port();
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

/// Settings never show the Windows verbatim prefix that `canonicalize` adds.
fn shown_path(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    raw.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(raw)
}

fn prepare_python_rollback(root: &Path) -> std::process::Output {
    run_backend(root, &["--prepare-python-rollback"])
}

/// Run a command that ends by itself, including a server that refuses to start.
fn run_backend(root: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    cmd.env_clear()
        .env("HOME", root)
        .env("SASOO_ENV", "production")
        .env("SASOO_RUST_PRODUCTION", "1")
        .env("SASOO_APP_DATA_ROOT", root)
        .env("SASOO_API_TOKEN", API_TOKEN)
        .env("SASOO_SHUTDOWN_TOKEN", STOP_TOKEN)
        .args(args);
    #[cfg(windows)]
    {
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        cmd.env("TEMP", root).env("TMP", root);
    }
    cmd.output().unwrap()
}

/// Insert an analysis execution whose remote outcome is unknown and whose worker is gone.
fn insert_stuck_execution(conn: &Connection, paper: i64) -> (String, String) {
    let (execution, request) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    conn.execute_batch(&format!(
        "INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id)
             VALUES({paper},1,zeroblob(32),'{execution}');
         INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms)
             VALUES('{execution}',{paper},1,zeroblob(32),'v1',x'00',zeroblob(32),0,'needs_reconciliation','a-{paper}',1,1);
         INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,started_at_ms)
             VALUES('a-{paper}','{execution}',{paper},1,'needs_reconciliation','n','b',1);
         INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES({paper},'needs_reconciliation',1,1);
         UPDATE papers SET status='analyzing' WHERE id={paper};
         INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('{request}',{paper},'{execution}','a-{paper}',1,'outcome_unknown','{{}}',1,1);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('{request}','openai','live_validation','1.25','p1','remote_unknown',1);"
    ))
    .unwrap();
    (execution, request)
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
async fn production_registers_api_keys_saved_by_v130_and_keeps_known_epochs() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("library")).unwrap();
    let db_path = dir.path().join("sasoo.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    // v1.3.0 stores the key but knows no epoch. An empty value means no key.
    conn.execute_batch(
        "INSERT OR REPLACE INTO settings(key,value) VALUES('openai_api_key','enc:v1:saved-by-v130'),('gemini_api_key','');",
    )
    .unwrap();
    drop(conn);
    let epochs = || -> Vec<(String, i64)> {
        let conn = Connection::open(&db_path).unwrap();
        let mut stmt = conn
            .prepare("SELECT provider,epoch FROM runtime_credential_epochs ORDER BY provider")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };

    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    shutdown(server, &http, &base).await;
    assert_eq!(epochs(), [("openai".to_owned(), 1)]);

    // A Python session can add another key later. The known epoch must not change.
    Connection::open(&db_path)
        .unwrap()
        .execute_batch(
            "UPDATE runtime_credential_epochs SET epoch=3 WHERE provider='openai';
             UPDATE settings SET value='enc:v1:added-in-python' WHERE key='gemini_api_key';",
        )
        .unwrap();
    let (server, base) = start_production(dir.path(), &http).await;
    shutdown(server, &http, &base).await;
    assert_eq!(
        epochs(),
        [("gemini".to_owned(), 1), ("openai".to_owned(), 3)]
    );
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
    assert!(
        chat_text.contains("\"type\":\"done\""),
        "chat output: {chat_text}"
    );

    let conn = Connection::open(&db_path).unwrap();
    let adopted: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pdf_candidate_current WHERE paper_id = 1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        adopted,
        "Legacy paper should have been adopted into pdf_candidate_current"
    );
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

    // 4. Extracting again replaces figures that have a successor and keeps the saved results.
    let new_res = http
        .post(format!("{base}/api/papers/1/visuals"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(new_res.status(), StatusCode::OK);
    let list: Value = http
        .get(format!("{base}/api/analysis/1/figures"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        list["figures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["detailed_explanation"] == "Saved legacy explanation."),
        "{list}"
    );
    let conn = Connection::open(&db_path).unwrap();
    let saved: (String, i64) = conn
        .query_row(
            "SELECT status,(SELECT COUNT(*) FROM analysis_results WHERE paper_id=1) FROM papers WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(saved, ("completed".into(), 1));
    drop(conn);

    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn production_reconciles_stuck_execution_and_allows_rollback_and_other_papers() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;

    let stuck_paper = upload_synthetic_pdf(&http, &base).await;
    let other_paper = upload_synthetic_pdf(&http, &base).await;
    let stuck_exec = uuid::Uuid::new_v4().to_string();
    let stuck_attempt = uuid::Uuid::new_v4().to_string();
    let stuck_req = uuid::Uuid::new_v4().to_string();
    let db_path = dir.path().join("sasoo.db");

    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO runtime_paper_epochs(paper_id, paper_epoch, source_sha256, current_execution_id)
             VALUES(?1, 1, zeroblob(32), ?2)",
            rusqlite::params![stuck_paper, stuck_exec],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runtime_executions(execution_id, paper_id, paper_epoch, source_sha256, extraction_version, config_bytes, config_hash, settings_revision, state, current_attempt_id, generation, created_at_ms)
             VALUES(?1, ?2, 1, zeroblob(32), 'v1', x'00', zeroblob(32), 0, 'needs_reconciliation', ?3, 1, 1)",
            rusqlite::params![stuck_exec, stuck_paper, stuck_attempt],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runtime_attempts(attempt_id, execution_id, paper_id, generation, state, claim_nonce, boot_id, started_at_ms)
             VALUES(?1, ?2, ?3, 1, 'needs_reconciliation', 'n', 'b', 1)",
            rusqlite::params![stuck_attempt, stuck_exec, stuck_paper],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO analysis_runs(paper_id, status, generation, attempts, pid)
             VALUES(?1, 'needs_reconciliation', 1, 1, NULL)",
            [stuck_paper],
        )
        .unwrap();
        conn.execute(
            "UPDATE papers SET status='analyzing' WHERE id=?1",
            [stuck_paper],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runtime_requests(request_id, paper_id, execution_id, attempt_id, generation, state, spec_json, created_at_ms, dispatched_at_ms)
             VALUES(?1, ?2, ?3, ?4, 1, 'outcome_unknown', '{\"spec\":{\"provider\":\"openai\",\"model\":\"gpt-6-luna\"}}', 1, 1)",
            rusqlite::params![stuck_req, stuck_paper, stuck_exec, stuck_attempt],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runtime_permits(request_id, provider, class, reservation_decimal, policy_version, state, created_at_ms)
             VALUES(?1, 'openai', 'live_validation', '1.25', 'p1', 'remote_unknown', 1)",
            [&stuck_req],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runtime_operations(operation_id, paper_id, paper_epoch, kind, expected_versions_json, state, created_at_ms)
             VALUES('fig-op-1', ?1, 1, 'FigureInteractive', '{\"figure_id\":99}', 'recovery_unknown', 1)",
            [stuck_paper],
        )
        .unwrap();
    }

    // Before reconciliation, a second paper is NOT blocked by the stuck paper's exited execution (returns 400 missing key, not wedged queue).
    let other_run = http
        .post(format!("{base}/api/analysis/{other_paper}/run"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(other_run.status(), StatusCode::BAD_REQUEST);

    // Explicitly reconcile the stuck paper.
    let rec_res = http
        .post(format!("{base}/api/analysis/{stuck_paper}/reconcile"))
        .bearer_auth(API_TOKEN)
        .json(&json!({ "execution_id": stuck_exec }))
        .send()
        .await
        .unwrap();
    assert_eq!(rec_res.status(), StatusCode::OK);
    let rec_body: Value = rec_res.json().await.unwrap();
    assert_eq!(rec_body["reconciled"], true);
    assert_eq!(rec_body["runtime_state"], "failed");
    assert_eq!(rec_body["settled_permits"], 1);
    assert_eq!(rec_body["settled_figure_operations"], 1);

    let conn = Connection::open(&db_path).unwrap();
    let (exec_state, permit_state, req_state, paper_status, op_state): (
        String,
        String,
        String,
        String,
        String,
    ) = conn
        .query_row(
            "SELECT
                (SELECT state FROM runtime_executions WHERE execution_id=?1),
                (SELECT state FROM runtime_permits WHERE request_id=?2),
                (SELECT state FROM runtime_requests WHERE request_id=?2),
                (SELECT status FROM papers WHERE id=?3),
                (SELECT state FROM runtime_operations WHERE operation_id='fig-op-1')",
            rusqlite::params![stuck_exec, stuck_req, stuck_paper],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    drop(conn);
    assert_eq!(exec_state, "failed");
    assert_eq!(permit_state, "settled_usage_unknown");
    assert_eq!(req_state, "settled");
    assert_eq!(paper_status, "error");
    assert_eq!(op_state, "failed");

    // Cost summary must handle settled_usage_unknown without error.
    let cost_res = http
        .get(format!("{base}/api/settings/cost"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(cost_res.status(), StatusCode::OK);

    // Rollback must succeed after reconciliation.
    shutdown(server, &http, &base).await;
    let mut rollback = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    rollback
        .env_clear()
        .env("HOME", dir.path())
        .env("SASOO_ENV", "production")
        .env("SASOO_RUST_PRODUCTION", "1")
        .env("SASOO_APP_DATA_ROOT", dir.path())
        .arg("--prepare-python-rollback");
    #[cfg(windows)]
    {
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(val) = std::env::var_os(key) {
                rollback.env(key, val);
            }
        }
        rollback.env("TEMP", dir.path()).env("TMP", dir.path());
    }
    let output = rollback.output().unwrap();
    assert!(
        output.status.success(),
        "rollback failed after reconcile: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn production_upgrades_legacy_v130_queued_running_and_partial_dbs_safely() {
    for (paper_status, run_status, pid, expected_paper, expected_run) in [
        ("pending", "queued", None, "pending", "cancelled"),
        (
            "analyzing",
            "running",
            Some(999_999_i64),
            "cancelled",
            "cancelled",
        ),
        ("completed", "partial", None, "completed", "partial"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("library")).unwrap();
        let db_path = dir.path().join("sasoo.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(LEGACY_SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO papers(id, title, folder_name, status, domain) VALUES(1, 'Upgrade Paper', 'upgrade_paper', ?1, 'optics')",
            [paper_status],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO analysis_runs(paper_id, status, pid) VALUES(1, ?1, ?2)",
            rusqlite::params![run_status, pid],
        )
        .unwrap();
        drop(conn);

        let http = reqwest::Client::new();
        let (server, base) = start_production(dir.path(), &http).await;

        let conn = Connection::open(&db_path).unwrap();
        let (actual_paper, actual_run, actual_pid): (String, String, Option<i64>) = conn
            .query_row(
                "SELECT (SELECT status FROM papers WHERE id=1), status, pid FROM analysis_runs WHERE paper_id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        drop(conn);
        assert_eq!(actual_paper, expected_paper, "run_status={run_status}");
        assert_eq!(actual_run, expected_run, "run_status={run_status}");
        assert_eq!(actual_pid, None, "run_status={run_status}");

        shutdown(server, &http, &base).await;
    }

    // A live legacy Python PID must fail closed instead of clobbering the running analysis.
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("library")).unwrap();
    let db_path = dir.path().join("sasoo.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO papers(id, title, folder_name, status, domain) VALUES(1, 'Live Legacy Paper', 'live_legacy', 'analyzing', 'optics')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO analysis_runs(paper_id, status, pid) VALUES(1, 'running', ?1)",
        [i64::from(std::process::id())],
    )
    .unwrap();
    drop(conn);

    let port = free_port::free_port();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    cmd.env_clear()
        .env("HOME", dir.path())
        .env("SASOO_ENV", "production")
        .env("SASOO_RUST_PRODUCTION", "1")
        .env("SASOO_APP_DATA_ROOT", dir.path())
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
        cmd.env("TEMP", dir.path()).env("TMP", dir.path());
    }
    let output = cmd.output().unwrap();
    assert!(!output.status.success(), "Live legacy PID must fail closed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("이전 Python 분석 프로세스가 아직 실행 중"),
        "unexpected stderr: {stderr}"
    );
}

#[tokio::test]
async fn production_serves_legacy_visualizations_read_only() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("library/legacy_viz")).unwrap();
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO papers(id, title, folder_name, status, domain) VALUES(1, 'Legacy Viz Paper', 'legacy_viz', 'completed', 'optics')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO analysis_results(paper_id, phase, result, model_used, cost_usd)
         VALUES(1, 'visualization', '{\"total_count\":1,\"items\":[{\"id\":1,\"tool\":\"mermaid\",\"title\":\"Saved Flow\",\"mermaid_code\":\"graph TD; A-->B;\"}]}', 'gpt-6-luna', 0.01)",
        [],
    )
    .unwrap();
    drop(conn);

    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;

    let res = http
        .get(format!("{base}/api/analysis/1/visualizations"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["title"], "Saved Flow");
    assert_eq!(body["can_edit_html"], false);
    assert_eq!(body["can_regenerate"], false);
    assert_eq!(body["can_generate_image"], false);

    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn production_preserves_pending_library_path_supports_custom_delete_and_rejects_missing_root()
{
    let dir = tempfile::tempdir().unwrap();
    let custom_lib = tempfile::tempdir().unwrap();
    let custom_path = custom_lib.path().canonicalize().unwrap();
    let next_lib = tempfile::tempdir().unwrap();
    let next_path = next_lib.path().canonicalize().unwrap();

    // Pre-configure custom_lib before boot so production runs on it.
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    let key = if cfg!(target_os = "macos") {
        "library_path_darwin"
    } else if cfg!(target_os = "windows") {
        "library_path_win32"
    } else {
        "library_path_linux"
    };
    conn.execute(
        "INSERT INTO settings(key, value) VALUES(?1, ?2)",
        rusqlite::params![key, custom_path.to_string_lossy().as_ref()],
    )
    .unwrap();
    drop(conn);

    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;

    // P1-3a: upload and delete inside custom library must return 204 (not 403).
    let paper_id = upload_synthetic_pdf(&http, &base).await;
    let del = http
        .delete(format!("{base}/api/papers/{paper_id}"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::NO_CONTENT);

    // P1-2: update library_path, then save theme while echoing the saved path — must keep next_path.
    let settings: Value = http
        .get(format!("{base}/api/settings"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let updated: Value = http
        .put(format!("{base}/api/settings"))
        .bearer_auth(API_TOKEN)
        .json(&json!({
            "settings_revision": settings["settings_revision"],
            "library_path": next_path.to_string_lossy(),
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated["library_path"], shown_path(&next_path));
    assert_eq!(updated["active_library_path"], shown_path(&custom_path));
    assert_eq!(updated["library_restart_required"], true);

    let after_theme: Value = http
        .put(format!("{base}/api/settings"))
        .bearer_auth(API_TOKEN)
        .json(&json!({
            "settings_revision": updated["settings_revision"],
            "library_path": updated["library_path"],
            "theme": "dark",
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_theme["library_path"], shown_path(&next_path));
    assert_eq!(after_theme["library_restart_required"], true);

    shutdown(server, &http, &base).await;

    // P1-3b: missing configured custom library must fail explicitly (no silent fallback).
    let missing_dir = dir.path().join("definitely-missing-library");
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO settings(key, value) VALUES(?1, ?2)",
        rusqlite::params![key, missing_dir.to_string_lossy().as_ref()],
    )
    .unwrap();
    drop(conn);

    let port = free_port::free_port();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    cmd.env_clear()
        .env("HOME", dir.path())
        .env("SASOO_ENV", "production")
        .env("SASOO_RUST_PRODUCTION", "1")
        .env("SASOO_APP_DATA_ROOT", dir.path())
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
        cmd.env("TEMP", dir.path()).env("TMP", dir.path());
    }
    let output = cmd.output().unwrap();
    assert!(
        !output.status.success(),
        "Missing custom library must fail closed"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("설정된 보관함 폴더를 찾을 수 없습니다"),
        "unexpected stderr: {stderr}"
    );
}

#[tokio::test]
async fn a_moved_library_folder_can_be_selected_again_while_the_server_cannot_start() {
    const LIBRARY_UNAVAILABLE: Option<i32> = Some(78);
    let dir = tempfile::tempdir().unwrap();
    let drives = tempfile::tempdir().unwrap();
    let drives = drives.path().canonicalize().unwrap();
    let (before, after) = (drives.join("before"), drives.join("새 드라이브"));
    fs::create_dir(&before).unwrap();
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let port = free_port::free_port().to_string();
    let start = ["--host", "127.0.0.1", "--port", &port];
    // A database that Rust never opened: v1.3.0 users can meet this on their first start.
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('library_path', ?1)",
        [text(&drives.join("unplugged"))],
    )
    .unwrap();
    drop(conn);
    let refused = run_backend(dir.path(), &start);
    assert_eq!(refused.status.code(), LIBRARY_UNAVAILABLE);
    let saved = run_backend(dir.path(), &["--set-library", &text(&before)]);
    assert!(saved.status.success(), "{saved:?}");

    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper = upload_synthetic_pdf(&http, &base).await;
    shutdown(server, &http, &base).await;

    fs::rename(&before, &after).unwrap();
    for args in [&start[..], &["--prepare-python-rollback"]] {
        let refused = run_backend(dir.path(), args);
        assert_eq!(refused.status.code(), LIBRARY_UNAVAILABLE, "{refused:?}");
    }
    // A wrong choice changes nothing, so the next start still names the old folder.
    let wrong = run_backend(dir.path(), &["--set-library", &text(&before)]);
    assert_eq!(wrong.status.code(), Some(1));
    let refused = run_backend(dir.path(), &start);
    assert_eq!(refused.status.code(), LIBRARY_UNAVAILABLE);

    let saved = run_backend(dir.path(), &["--set-library", &text(&after)]);
    assert!(saved.status.success(), "{saved:?}");
    let (server, base) = start_production(dir.path(), &http).await;
    let settings: Value = http
        .get(format!("{base}/api/settings"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(settings["active_library_path"], shown_path(&after));
    assert_eq!(settings["library_restart_required"], false);
    let pdf = http
        .get(format!("{base}/api/papers/{paper}/pdf"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(pdf.status(), StatusCode::OK);
    assert_eq!(pdf.bytes().await.unwrap(), SYNTHETIC_PDF);
    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn production_blocks_analysis_when_monthly_budget_is_exhausted() {
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(LEGACY_SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('openai_api_key', 'sk-test-monthly-budget'), ('ai_provider', 'openai'), ('monthly_budget_usd', '2.00')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO papers(id, title, folder_name, status, domain) VALUES(99, 'Prior', 'prior', 'completed', 'optics')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO analysis_results(paper_id, phase, result, model_used, cost_usd, created_at)
         VALUES(99, 'screening', '{}', 'gpt-6-luna', 2.50, strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
        [],
    )
    .unwrap();
    drop(conn);

    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper_id = upload_synthetic_pdf(&http, &base).await;

    let run_res = http
        .post(format!("{base}/api/analysis/{paper_id}/run"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(run_res.status(), StatusCode::PAYMENT_REQUIRED);
    let body: Value = run_res.json().await.unwrap();
    assert!(
        body["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("월간 예산 한도"),
        "unexpected body: {body}"
    );

    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn production_cancels_runs_that_a_python_rollback_left_active() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("sasoo.db");
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let queued = upload_synthetic_pdf(&http, &base).await;
    let running = upload_synthetic_pdf(&http, &base).await;
    let rust_failed = upload_synthetic_pdf(&http, &base).await;
    let rust_stuck = upload_synthetic_pdf(&http, &base).await;
    shutdown(server, &http, &base).await;
    let rollback = prepare_python_rollback(dir.path());
    assert!(rollback.status.success(), "{rollback:?}");

    // Python v1.3.0 requeues on quit and leaves `running` after a crash. The PID now belongs to
    // a process that started long after the last heartbeat.
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO analysis_runs(paper_id,status,generation) VALUES({queued},'queued',2),({rust_failed},'failed',1);
         INSERT INTO analysis_runs(paper_id,status,generation,pid,heartbeat_at)
             VALUES({running},'running',2,{},'2026-01-01T00:00:00+00:00');
         UPDATE papers SET status='analyzing' WHERE id IN ({queued},{running});",
        std::process::id()
    ))
    .unwrap();
    insert_stuck_execution(&conn, rust_stuck);

    let (server, base) = start_production(dir.path(), &http).await;
    let status = |paper: i64| -> (String, String) {
        conn.query_row(
            "SELECT r.status,p.status FROM analysis_runs r JOIN papers p ON p.id=r.paper_id WHERE p.id=?1",
            [paper],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    let cancelled = ("cancelled".to_owned(), "cancelled".to_owned());
    assert_eq!(status(queued), cancelled);
    assert_eq!(status(running), cancelled);
    assert_eq!(status(rust_failed).0, "failed");
    assert_eq!(status(rust_stuck).0, "needs_reconciliation");
    assert_eq!(status(rust_stuck).1, "analyzing");
    let deleted = http
        .delete(format!("{base}/api/papers/{queued}"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn interrupted_chat_is_charged_and_does_not_block_a_python_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper = upload_synthetic_pdf(&http, &base).await;
    let stuck = upload_synthetic_pdf(&http, &base).await;
    shutdown(server, &http, &base).await;
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    for (request, state, permit) in [
        ("quit", "dispatched", "reserved"),
        ("cancelled", "outcome_unknown", "remote_unknown"),
    ] {
        conn.execute(
            "INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES(?1,?2,?1,?3,'{\"purpose\":\"chat\"}',1,1)",
            rusqlite::params![request, paper, state],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES(?1,'openai','interactive','0.50','p1',?2,1)",
            [request, permit],
        )
        .unwrap();
    }
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();

    // An unconfirmed analysis still refuses the switch.
    insert_stuck_execution(&conn, stuck);
    let refused = prepare_python_rollback(dir.path());
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("미확인 상태 정리"));
    assert_eq!(
        count(
            "SELECT count(*) FROM runtime_permits WHERE class='live_validation' AND state='remote_unknown'"
        ),
        1
    );
    conn.execute_batch(
        "DELETE FROM runtime_permits WHERE class='live_validation'; DELETE FROM runtime_requests WHERE execution_id IS NOT NULL;
         DELETE FROM analysis_runs; UPDATE runtime_attempts SET state='failed'; UPDATE runtime_executions SET state='failed';",
    )
    .unwrap();

    let rollback = prepare_python_rollback(dir.path());
    assert!(rollback.status.success(), "{rollback:?}");
    assert_eq!(
        count(
            "SELECT count(*) FROM runtime_permits WHERE state='settled_usage_unknown' AND reservation_decimal='0.50'"
        ),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM runtime_requests WHERE state='settled'"),
        2
    );
}

#[tokio::test]
async fn late_response_after_reconciliation_corrects_the_charge_and_does_not_stop_startup() {
    use sha2::{Digest, Sha256};
    for (terminal, usage, permit, expected) in [
        (
            "complete",
            json!({"state":"reported","tokens_in":10,"tokens_out":5}),
            "settled_known",
            "settled_known",
        ),
        (
            "unknown",
            json!({"state":"unknown"}),
            "remote_unknown",
            "settled_usage_unknown",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let http = reqwest::Client::new();
        let (server, base) = start_production(dir.path(), &http).await;
        let paper = upload_synthetic_pdf(&http, &base).await;
        let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
        let (execution, request) = insert_stuck_execution(&conn, paper);
        let reconcile = |body: Value| {
            http.post(format!("{base}/api/analysis/{paper}/reconcile"))
                .bearer_auth(API_TOKEN)
                .json(&body)
                .send()
        };
        let state = || -> (String, String) {
            conn.query_row(
                "SELECT p.state,r.state FROM runtime_permits p JOIN runtime_requests r USING(request_id) WHERE request_id=?1",
                [&request],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };

        // A malformed identity must not settle the current execution.
        let invalid = reconcile(json!({"execution_id": 7})).await.unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert_eq!(state().0, "remote_unknown");
        let settled = reconcile(json!({"execution_id": execution})).await.unwrap();
        assert_eq!(settled.status(), StatusCode::OK);
        assert_eq!(state().0, "settled_usage_unknown");
        shutdown(server, &http, &base).await;

        // The worker saved this response, then died before its database commit.
        let record = serde_json::to_vec(&json!({
            "request_id": request, "remote_id": null, "terminal": terminal, "content": {},
            "usage": usage, "raw_response_b64": "", "permit": ["live_validation", permit],
        }))
        .unwrap();
        let hash: String = Sha256::digest(&record)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        fs::write(
            dir.path()
                .join("replay-spool")
                .join(format!("{request}-{hash}.json")),
            &record,
        )
        .unwrap();
        let (server, base) = start_production(dir.path(), &http).await;
        assert_eq!(state(), (expected.to_owned(), "settled".to_owned()));
        shutdown(server, &http, &base).await;
    }
}

#[tokio::test]
async fn quitting_during_a_figure_explanation_can_be_reconciled_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper = upload_synthetic_pdf(&http, &base).await;
    shutdown(server, &http, &base).await;
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
             VALUES('fig-op',{paper},0,'FigureInteractive','{{\"figure_id\":3}}','active',1);
         INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('fig-req',{paper},'r-op','dispatched','{{\"purpose\":\"figure\"}}',1,1);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('fig-req','openai','interactive','0.50','p1','reserved',1);"
    ))
    .unwrap();

    let (server, base) = start_production(dir.path(), &http).await;
    let reply: Value = http
        .post(format!(
            "{base}/api/analysis/{paper}/figures/3/explain/reconcile"
        ))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reply["reconciled"], true, "{reply}");
    let states: (String, String, String) = conn
        .query_row(
            "SELECT (SELECT state FROM runtime_operations WHERE operation_id='fig-op'),
                    (SELECT state FROM runtime_requests WHERE request_id='fig-req'),
                    (SELECT state FROM runtime_permits WHERE request_id='fig-req')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        states,
        (
            "failed".into(),
            "settled".into(),
            "settled_usage_unknown".into()
        )
    );
    let deleted = http
        .delete(format!("{base}/api/papers/{paper}"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn figure_reconcile_only_settles_target_figure_permits() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper = upload_synthetic_pdf(&http, &base).await;
    shutdown(server, &http, &base).await;
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
             VALUES('fig-op-3',{paper},0,'FigureInteractive','{{\"figure_id\":3}}','active',1);
         INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('fig-req-3',{paper},'fig-op-3','dispatched','{{\"purpose\":\"figure\"}}',1,1);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('fig-req-3','openai','interactive','0.50','p1','reserved',1);
         INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
             VALUES('fig-op-4',{paper},0,'FigureInteractive','{{\"figure_id\":4}}','active',1);
         INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('fig-req-4',{paper},'fig-op-4','dispatched','{{\"purpose\":\"figure\"}}',1,1);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('fig-req-4','openai','interactive','0.50','p1','reserved',1);"
    ))
    .unwrap();

    let (server, base) = start_production(dir.path(), &http).await;
    let states = |op: &str, req: &str| -> (String, String, String) {
        conn.query_row(
            "SELECT (SELECT state FROM runtime_operations WHERE operation_id=?1),
                    (SELECT state FROM runtime_requests WHERE request_id=?2),
                    (SELECT state FROM runtime_permits WHERE request_id=?2)",
            rusqlite::params![op, req],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };

    let res3 = http
        .post(format!(
            "{base}/api/analysis/{paper}/figures/3/explain/reconcile"
        ))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res3.status(), StatusCode::OK);
    let reply3: Value = res3.json().await.unwrap();
    assert_eq!(reply3["reconciled"], true, "{reply3}");
    assert_eq!(
        states("fig-op-3", "fig-req-3"),
        (
            "failed".into(),
            "settled".into(),
            "settled_usage_unknown".into()
        )
    );
    assert_eq!(
        states("fig-op-4", "fig-req-4"),
        (
            "recovery_unknown".into(),
            "recovery_unknown".into(),
            "remote_unknown".into()
        )
    );

    let res4 = http
        .post(format!(
            "{base}/api/analysis/{paper}/figures/4/explain/reconcile"
        ))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res4.status(), StatusCode::OK);
    let reply4: Value = res4.json().await.unwrap();
    assert_eq!(reply4["reconciled"], true, "{reply4}");
    assert_eq!(
        states("fig-op-4", "fig-req-4"),
        (
            "failed".into(),
            "settled".into(),
            "settled_usage_unknown".into()
        )
    );

    let deleted = http
        .delete(format!("{base}/api/papers/{paper}"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn legacy_unlinked_figure_reconcile_settles_permit_while_another_figure_is_active() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper = upload_synthetic_pdf(&http, &base).await;
    shutdown(server, &http, &base).await;
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
             VALUES('fig-op-legacy',{paper},0,'FigureInteractive','{{\"figure_id\":3}}','active',1);
         INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('fig-req-legacy',{paper},'r-legacy-random','dispatched','{{\"purpose\":\"figure\"}}',1,1);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('fig-req-legacy','openai','interactive','0.50','p1','reserved',1);"
    ))
    .unwrap();

    let (server, base) = start_production(dir.path(), &http).await;
    conn.execute_batch(&format!(
        "INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
             VALUES('fig-op-active',{paper},0,'FigureInteractive','{{\"figure_id\":4}}','active',2);
         INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('fig-req-active',{paper},'fig-op-active','dispatched','{{\"purpose\":\"figure\"}}',2,2);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('fig-req-active','openai','interactive','0.50','p1','reserved',2);"
    ))
    .unwrap();

    let states = |op: &str, req: &str| -> (String, String, String) {
        conn.query_row(
            "SELECT (SELECT state FROM runtime_operations WHERE operation_id=?1),
                    (SELECT state FROM runtime_requests WHERE request_id=?2),
                    (SELECT state FROM runtime_permits WHERE request_id=?2)",
            rusqlite::params![op, req],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };

    let res = http
        .post(format!(
            "{base}/api/analysis/{paper}/figures/3/explain/reconcile"
        ))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let reply: Value = res.json().await.unwrap();
    assert_eq!(reply["reconciled"], true, "{reply}");
    assert_eq!(
        states("fig-op-legacy", "fig-req-legacy"),
        (
            "failed".into(),
            "settled".into(),
            "settled_usage_unknown".into()
        )
    );
    assert_eq!(
        states("fig-op-active", "fig-req-active"),
        ("active".into(), "dispatched".into(), "reserved".into())
    );
    shutdown(server, &http, &base).await;
}

#[tokio::test]
async fn legacy_unlinked_figure_reconcile_settles_permit_without_touching_linked_unknown_figure() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start_production(dir.path(), &http).await;
    let paper = upload_synthetic_pdf(&http, &base).await;
    shutdown(server, &http, &base).await;
    let conn = Connection::open(dir.path().join("sasoo.db")).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
             VALUES('fig-op-legacy',{paper},0,'FigureInteractive','{{\"figure_id\":3}}','active',1);
         INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('fig-req-legacy',{paper},'r-legacy-random','dispatched','{{\"purpose\":\"figure\"}}',1,1);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('fig-req-legacy','openai','interactive','0.50','p1','reserved',1);
         INSERT INTO runtime_operations(operation_id,paper_id,paper_epoch,kind,expected_versions_json,state,created_at_ms)
             VALUES('fig-op-linked',{paper},0,'FigureInteractive','{{\"figure_id\":4}}','active',2);
         INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
             VALUES('fig-req-linked',{paper},'fig-op-linked','dispatched','{{\"purpose\":\"figure\"}}',2,2);
         INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
             VALUES('fig-req-linked','openai','interactive','0.50','p1','reserved',2);"
    ))
    .unwrap();

    let (server, base) = start_production(dir.path(), &http).await;
    let states = |op: &str, req: &str| -> (String, String, String) {
        conn.query_row(
            "SELECT (SELECT state FROM runtime_operations WHERE operation_id=?1),
                    (SELECT state FROM runtime_requests WHERE request_id=?2),
                    (SELECT state FROM runtime_permits WHERE request_id=?2)",
            rusqlite::params![op, req],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };

    let res3 = http
        .post(format!(
            "{base}/api/analysis/{paper}/figures/3/explain/reconcile"
        ))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res3.status(), StatusCode::OK);
    let reply3: Value = res3.json().await.unwrap();
    assert_eq!(reply3["reconciled"], true, "{reply3}");
    assert_eq!(
        states("fig-op-legacy", "fig-req-legacy"),
        (
            "failed".into(),
            "settled".into(),
            "settled_usage_unknown".into()
        )
    );
    assert_eq!(
        states("fig-op-linked", "fig-req-linked"),
        (
            "recovery_unknown".into(),
            "recovery_unknown".into(),
            "remote_unknown".into()
        )
    );

    let res4 = http
        .post(format!(
            "{base}/api/analysis/{paper}/figures/4/explain/reconcile"
        ))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res4.status(), StatusCode::OK);
    let reply4: Value = res4.json().await.unwrap();
    assert_eq!(reply4["reconciled"], true, "{reply4}");
    assert_eq!(
        states("fig-op-linked", "fig-req-linked"),
        (
            "failed".into(),
            "settled".into(),
            "settled_usage_unknown".into()
        )
    );

    let deleted = http
        .delete(format!("{base}/api/papers/{paper}"))
        .bearer_auth(API_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    shutdown(server, &http, &base).await;
}
