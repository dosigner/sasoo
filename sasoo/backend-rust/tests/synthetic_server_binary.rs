use std::{
    fs,
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use sasoo_backend::{
    storage::{
        db::{DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{AttemptId, CommitScope, ExecutionId, Generation, PaperId},
};
use serde_json::Value;
use tempfile::TempDir;
use uuid::Uuid;

#[path = "support/full_fixture.rs"]
mod full_fixture;
#[path = "support/synthetic_replay.rs"]
mod synthetic_replay;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn paths(root: &Path) -> RuntimePaths {
    RuntimePaths {
        app_data_root: root.into(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.into(),
        library_root: root.into(),
        library_search_roots: vec![root.into()],
        owner_lock_path: root.join("owner.lock"),
    }
}

async fn fixture_db(
    root: &Path,
    config: &sasoo_backend::analysis::config::ConfigSnapshot,
    initial_status: &str,
) {
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::create_dir(root.join("library")).unwrap();
    let paths = paths(root);
    let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    conn.execute(
        "INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','one',?1)",
        [initial_status],
    )
    .unwrap();
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let source = config.snapshot().pdf_identity.source_sha256;
    db.blocking_call(move |conn| {
        conn.execute(
            "INSERT INTO runtime_credential_epochs(provider,epoch) VALUES('openai',0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO settings(key,value) VALUES('openai_api_key','enc:v1:synthetic')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256) VALUES(1,3,?1)",
            [source.as_slice()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    drop(db);
    // Wait until the DB actor has released the owner lock before starting another process.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.db_path.with_extension("db.runtime-owner.lock"))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while lock.try_lock().is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    lock.unlock().unwrap();
}

async fn fixture(root: &Path) {
    let config = synthetic_replay::config();
    fixture_db(root, &config, "completed").await;
    let scope = CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(Uuid::new_v4()),
        attempt_id: AttemptId(Uuid::new_v4()),
        generation: Generation(1),
    };
    synthetic_replay::prepare(root, scope.clone(), config.clone()).await;
    let papers = root.join("synthetic/papers");
    fs::create_dir(&papers).unwrap();
    let paper = papers.join("1");
    fs::rename(
        root.join("synthetic")
            .join(scope.execution_id.0.to_string()),
        &paper,
    )
    .unwrap();
    fs::write(paper.join("config.json"), config.canonical_bytes()).unwrap();
}

fn paper_status(root: &Path) -> String {
    rusqlite::Connection::open(root.join("sasoo.db"))
        .unwrap()
        .query_row("SELECT status FROM papers WHERE id=1", [], |r| r.get(0))
        .unwrap()
}

fn spawn_server(root: &Path) -> (Server, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let server = Server(
        Command::new(env!("CARGO_BIN_EXE_sasoo-backend"))
            .env_clear()
            .env("SASOO_RUST_ISOLATED_ROOT", root)
            .env("SASOO_RUST_SYNTHETIC_REPLAY", "1")
            .env("SASOO_API_TOKEN", "synthetic-token")
            .env("SASOO_SHUTDOWN_TOKEN", "synthetic-shutdown")
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    (server, format!("http://127.0.0.1:{port}"))
}

async fn ready(server: &mut Server, client: &reqwest::Client, base: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(response) = client.get(format!("{base}/health")).send().await {
                if response.status().is_success() {
                    break;
                }
            }
            if let Some(status) = server.0.try_wait().unwrap() {
                use std::io::Read;
                let mut stderr = String::new();
                server
                    .0
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut stderr)
                    .unwrap();
                panic!("synthetic server exited before health check: {status}: {stderr}");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("synthetic server did not start");
}

async fn startup_failure(server: &mut Server) -> String {
    use std::io::Read;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(status) = server.0.try_wait().unwrap() {
                assert!(!status.success());
                let mut stderr = String::new();
                server
                    .0
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut stderr)
                    .unwrap();
                break stderr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("server should have refused startup")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn binary_serves_explicit_synthetic_replay_to_completion_or_partial() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    ready(&mut server, &client, &base).await;
    let url = format!("{base}/api/analysis/1");
    assert_eq!(
        client
            .post(format!("{url}/run"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let accepted = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 202);
    let accepted: Value = accepted.json().await.unwrap();
    assert_eq!(paper_status(&root), "completed");
    let execution = accepted["execution_id"].as_str().unwrap().to_owned();
    let result: Value = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let response = client
                .get(format!("{url}/results"))
                .bearer_auth("synthetic-token")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let value: Value = response.json().await.unwrap();
            match value["status"]["runtime_state"].as_str().unwrap_or("") {
                "partial" | "completed" => break value,
                "failed" | "needs_reconciliation" | "recovery_pending" => {
                    panic!("worker failed: {value}")
                }
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .expect("synthetic replay did not finish");
    assert_eq!(
        result["current_results"]["screening"]["summary"],
        "Synthetic test."
    );
    assert_eq!(result["current_results"]["recipe"]["skipped"], true);
    assert_eq!(result["current_results"]["deep_dive"]["skipped"], true);
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let evidence: (String, i64, i64) = conn.query_row(
        "SELECT e.state,(SELECT COUNT(*) FROM runtime_attempts a WHERE a.execution_id=e.execution_id AND a.state IN ('partial','completed')),(SELECT COUNT(*) FROM runtime_requests r WHERE r.execution_id=e.execution_id AND r.state='settled') FROM runtime_executions e WHERE e.execution_id=?1",
        [&execution], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert!(matches!(evidence.0.as_str(), "partial" | "completed"));
    assert_eq!((evidence.1, evidence.2), (1, 1));
    assert_eq!(paper_status(&root), "completed");
    drop(conn);
    let shutdown = client
        .post(format!("{base}/shutdown"))
        .bearer_auth("synthetic-token")
        .header("x-shutdown-token", "synthetic-shutdown")
        .send()
        .await
        .unwrap();
    assert_eq!(shutdown.status(), 200);
    tokio::time::timeout(Duration::from_secs(5), async {
        while server.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("server did not shut down");
}

async fn full_server_fixture(root: &Path) {
    use sha2::{Digest, Sha256};
    let (prepared, config) = full_fixture::full_fixture().await;
    fixture_db(root, &config, "pending").await;
    let paper = root.join("synthetic/papers/1");
    fs::create_dir_all(&paper).unwrap();
    for name in [
        "config.json",
        ".synthetic-replay",
        "source.pdf",
        "full_text.txt",
        "document.json",
        "responses.json",
        "options.json",
        "visual.json",
    ] {
        fs::copy(prepared.path().join(name), paper.join(name)).unwrap();
    }
    let results = root.join("analysis-artifacts/results");
    fs::create_dir_all(&results).unwrap();
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    for (phase, payload) in [
        ("screening", "{\"summary\":\"Previous success\"}"),
        (
            "visualization",
            "{\"items\":[{\"title\":\"Previous visualization\"}]}",
        ),
        ("synthesis", "{\"problem_sentence\":\"Previous synthesis\"}"),
    ] {
        let version = Uuid::new_v4();
        let relative = format!("results/{version}.json");
        let bytes =
            serde_json::to_vec(&serde_json::json!({"phase":phase,"result":payload})).unwrap();
        let hash = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        fs::write(root.join("analysis-artifacts").join(&relative), bytes).unwrap();
        let key = format!("analysis/{phase}");
        conn.execute("INSERT INTO runtime_artifact_versions(version_id,paper_id,execution_id,resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms) VALUES(?1,1,'previous-execution',?2,?3,?4,'ready','{\"verdict\":\"Valid\",\"publication\":\"latest\"}',1)", rusqlite::params![version.to_string(),key,hash,relative]).unwrap();
        conn.execute(
            "INSERT INTO runtime_latest(paper_id,resource_key,version_id) VALUES(1,?1,?2)",
            rusqlite::params![key, version.to_string()],
        )
        .unwrap();
    }
    drop(conn);
}

#[tokio::test]
#[ignore = "Manual React validation: exports a synthetic-only root without starting a server"]
async fn export_react_validation_fixture() {
    let temp = tempfile::Builder::new().prefix("sasoo-react-synthetic-").tempdir().unwrap();
    full_server_fixture(temp.path()).await;
    let root = temp.keep();
    println!("REACT_VALIDATION_ROOT={}", root.display());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn binary_publishes_a_completed_synthetic_analysis_core() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    full_server_fixture(&root).await;
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    ready(&mut server, &client, &base).await;
    let url = format!("{base}/api/analysis/1");
    let accepted = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 202);
    let accepted: Value = accepted.json().await.unwrap();
    assert_eq!(paper_status(&root), "pending");
    let execution = accepted["execution_id"].as_str().unwrap().to_owned();
    let result: Value = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let response = client
                .get(format!("{url}/results"))
                .bearer_auth("synthetic-token")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let value: Value = response.json().await.unwrap();
            match value["status"]["runtime_state"].as_str().unwrap_or("") {
                "completed" => break value,
                "partial" | "failed" | "needs_reconciliation" | "recovery_pending" => {
                    panic!("core not completed: {value}")
                }
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .expect("synthetic core did not complete");
    assert_eq!(result["status"]["analysis_core_status"], "completed");
    assert_eq!(result["status"]["completion_scope"], "analysis_core");
    assert_eq!(result["status"]["overall_status"], "partial");
    assert_eq!(
        result["status"]["completion_checks"][6]["status"],
        "unsupported"
    );
    assert!(
        result["visualization"].is_null(),
        "old visualization must not masquerade as part of the new run"
    );
    assert_eq!(
        result["previous_results"]["visualization"]["items"][0]["title"],
        "Previous visualization"
    );
    for (phase, key) in [
        ("screening", "summary"),
        ("recipe", "title"),
        ("synthesis", "problem_sentence"),
    ] {
        assert!(
            result[phase][key]
                .as_str()
                .is_some_and(|value| !value.trim().is_empty()),
            "{phase}.{key} missing"
        );
    }
    assert_ne!(result["screening"]["summary"], "Previous success");
    assert_ne!(
        result["synthesis"]["problem_sentence"],
        "Previous synthesis"
    );
    for phase in ["screening", "recipe", "synthesis"] {
        assert_eq!(result[phase], result["current_results"][phase], "{phase}");
    }
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let (attempts, requests, pointers): (i64, i64, i64) = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM runtime_attempts WHERE execution_id=?1 AND state='completed'),(SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1 AND state='settled'),(SELECT COUNT(*) FROM runtime_latest l JOIN runtime_artifact_versions a ON a.version_id=l.version_id WHERE a.execution_id=?1)",
        [&execution], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!((attempts, requests, pointers), (1, 5, 6));
    assert_eq!(paper_status(&root), "pending");
    let manifest: String = conn.query_row("SELECT relative_path FROM runtime_artifact_versions WHERE execution_id=?1 AND resource_key='analysis/core_completion'", [&execution], |r| r.get(0)).unwrap();
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM runtime_artifact_versions WHERE execution_id='previous-execution' AND resource_key='analysis/synthesis'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    let old_screening: String = conn.query_row("SELECT version_id FROM runtime_artifact_versions WHERE execution_id='previous-execution' AND resource_key='analysis/screening'", [], |r| r.get(0)).unwrap();
    let current_screening: String = conn.query_row("SELECT version_id FROM runtime_latest WHERE paper_id=1 AND resource_key='analysis/screening'", [], |r| r.get(0)).unwrap();
    conn.execute("UPDATE runtime_latest SET version_id=?1 WHERE paper_id=1 AND resource_key='analysis/screening'", [&old_screening]).unwrap();
    drop(conn);
    assert_eq!(
        client
            .get(format!("{url}/results"))
            .bearer_auth("synthetic-token")
            .send()
            .await
            .unwrap()
            .status(),
        503
    );
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    conn.execute("UPDATE runtime_latest SET version_id=?1 WHERE paper_id=1 AND resource_key='analysis/screening'", [&current_screening]).unwrap();
    drop(conn);
    assert_eq!(
        client
            .get(format!("{url}/results"))
            .bearer_auth("synthetic-token")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    fs::write(
        root.join("analysis-artifacts").join(manifest),
        b"tampered manifest",
    )
    .unwrap();
    assert_eq!(
        client
            .get(format!("{url}/results"))
            .bearer_auth("synthetic-token")
            .send()
            .await
            .unwrap()
            .status(),
        503
    );
}

#[test]
fn synthetic_binary_rejects_unmarked_root() {
    let temp = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"))
        .env_clear()
        .env("SASOO_RUST_ISOLATED_ROOT", temp.path())
        .env("SASOO_RUST_SYNTHETIC_REPLAY", "1")
        .env("SASOO_API_TOKEN", "synthetic-token")
        .args(["--host", "127.0.0.1", "--port", "7898"])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_rejects_other_owner_and_unresolved_ledger() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let db = open_db(&paths(&root), DbAccess::ServerOwner).unwrap();
    let (mut server, _) = spawn_server(&root);
    assert!(startup_failure(&mut server).await.contains("owner"));
    drop(db);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join("sasoo.db.runtime-owner.lock"))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while lock.try_lock().is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    lock.unlock().unwrap();
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    conn.execute("INSERT INTO runtime_requests(request_id,state,spec_json) VALUES('unresolved','dispatched','{}')", []).unwrap();
    let owner: String = conn
        .query_row(
            "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(conn);
    let (mut server, _) = spawn_server(&root);
    assert!(startup_failure(&mut server).await.contains("unresolved"));
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let preserved: String = conn
        .query_row(
            "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(preserved, owner);
    assert_eq!(
        conn.query_row(
            "SELECT state FROM runtime_requests WHERE request_id='unresolved'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "dispatched"
    );
    conn.execute(
        "UPDATE runtime_requests SET state='settled' WHERE request_id='unresolved'",
        [],
    )
    .unwrap();
    conn.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES('queued-test',1,3,zeroblob(32),'fixture',x'00',zeroblob(32),0,'queued',0)", []).unwrap();
    drop(conn);
    let (mut server, _) = spawn_server(&root);
    assert!(startup_failure(&mut server).await.contains("unresolved"));
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let preserved: String = conn
        .query_row(
            "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(preserved, owner);
    assert_eq!(
        conn.query_row(
            "SELECT state FROM runtime_executions WHERE execution_id='queued-test'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "queued"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_rejects_symlinked_synthetic_source() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let fixture_path = root.join("synthetic/papers/1/source.pdf");
    let outside = temp.path().join("outside.pdf");
    fs::rename(&fixture_path, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &fixture_path).unwrap();
    let (mut server, _) = spawn_server(&root);
    assert!(startup_failure(&mut server).await.contains("fixture"));
    assert_eq!(fs::read(&outside).unwrap(), synthetic_replay::SOURCE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_rejects_non_synthetic_credential_before_enqueue() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    conn.execute(
        "UPDATE settings SET value='other-test-marker' WHERE key='openai_api_key'",
        [],
    )
    .unwrap();
    drop(conn);
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    ready(&mut server, &client, &base).await;
    let response = client
        .post(format!("{base}/api/analysis/1/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM runtime_executions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_rejects_duplicate_while_previous_execution_is_unresolved() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    ready(&mut server, &client, &base).await;
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    conn.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES('pending-test',1,3,zeroblob(32),'fixture',x'00',zeroblob(32),0,'needs_reconciliation',0)", []).unwrap();
    drop(conn);
    let response = client
        .post(format!("{base}/api/analysis/1/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let (count, state): (i64, String) = conn
        .query_row(
            "SELECT COUNT(*),MIN(state) FROM runtime_executions",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((count, state.as_str()), (1, "needs_reconciliation"));
}
