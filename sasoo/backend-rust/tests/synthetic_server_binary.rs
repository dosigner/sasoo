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
use full_fixture::synthetic as synthetic_replay;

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

fn isolated_backend_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sasoo-backend"));
    command.env_clear();
    // Winsock needs SystemRoot even when the application environment is isolated.
    #[cfg(windows)]
    command.env(
        "SystemRoot",
        std::env::var_os("SystemRoot").expect("Windows SystemRoot is required"),
    );
    command
}

fn spawn_server(root: &Path) -> (Server, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let server = Server(
        isolated_backend_command()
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
            if let Ok(response) = client.get(format!("{base}/health")).send().await
                && response.status().is_success()
            {
                break;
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
    let library = root.join("library/one");
    fs::create_dir(&library).unwrap();
    let pdf = library.join("paper.pdf");
    fs::copy(paper.join("source.pdf"), &pdf).unwrap();
    let metadata = pdf.metadata().unwrap();
    let text = fs::read_to_string(paper.join("full_text.txt")).unwrap();
    fs::write(library.join(".odl_manifest.json"), serde_json::to_vec(&serde_json::json!({
        "parser_version":"odl-v3", "full_text":text, "visual_artifacts_ready":false,
        "pdf_size":metadata.len(),
        "pdf_mtime_ns":metadata.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64,
        "figures":[], "tables":[]
    })).unwrap()).unwrap();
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
    let temp = tempfile::Builder::new()
        .prefix("sasoo-react-synthetic-")
        .tempdir()
        .unwrap();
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
    // A completed core without required diagrams is incomplete in the Python API.
    assert_eq!(result["status"]["overall_status"], "error");
    assert_eq!(
        result["status"]["completion_checks"][6]["status"],
        "missing"
    );
    assert_eq!(result["status"]["progress_pct"], 87.5);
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
    let output = isolated_backend_command()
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_cancels_only_the_observed_queued_execution_without_a_child() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::new();
    ready(&mut server, &client, &base).await;
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let blocker = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO papers(id,title,folder_name,status) VALUES(2,'blocker','blocker','analyzing')",
        [],
    )
    .unwrap();
    conn.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(2,1,zeroblob(32),?1)", [&blocker]).unwrap();
    conn.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,2,1,zeroblob(32),'fixture',x'00',zeroblob(32),0,'needs_reconciliation',1)", [&blocker]).unwrap();
    drop(conn);
    let url = format!("{base}/api/analysis/1");
    let accepted: Value = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let execution = accepted["execution_id"].as_str().unwrap();
    let status: Value = client
        .get(format!("{url}/status"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["execution_id"], execution);
    assert_eq!(status["runtime_state"], "queued");
    let stale = client
        .post(format!("{url}/cancel"))
        .bearer_auth("synthetic-token")
        .json(&serde_json::json!({"execution_id":Uuid::new_v4()}))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), 409);
    let cancel = client
        .post(format!("{url}/cancel"))
        .bearer_auth("synthetic-token")
        .json(&serde_json::json!({"execution_id":execution}))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel.status(), 200);
    let cancelled: Value = cancel.json().await.unwrap();
    assert_eq!(cancelled["runtime_state"], "cancelled");
    assert_eq!(cancelled["cancel_requested"], true);
    let repeat: Value = client
        .post(format!("{url}/cancel"))
        .bearer_auth("synthetic-token")
        .json(&serde_json::json!({"execution_id":execution}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repeat, cancelled);
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let (attempts, requests): (i64, i64) = conn.query_row("SELECT (SELECT COUNT(*) FROM runtime_attempts WHERE execution_id=?1),(SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1)", [execution], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!((attempts, requests), (0, 0));
    drop(conn);
    let new: Value = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(new["execution_id"], execution);
    let stale = client
        .post(format!("{url}/cancel"))
        .bearer_auth("synthetic-token")
        .json(&serde_json::json!({"execution_id":execution}))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), 409);
    let current: Value = client
        .get(format!("{url}/status"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(current["execution_id"], new["execution_id"]);
    assert_eq!(current["runtime_state"], "queued");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_cancels_owned_worker_after_dispatch_and_keeps_unknown_outcome() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let response_file = root.join("synthetic/papers/1/responses.json");
    let mut responses: Value = serde_json::from_slice(&fs::read(&response_file).unwrap()).unwrap();
    responses.as_array_mut().unwrap()[0]["delay_ms"] = 5_000.into();
    fs::write(&response_file, serde_json::to_vec(&responses).unwrap()).unwrap();
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::new();
    ready(&mut server, &client, &base).await;
    let url = format!("{base}/api/analysis/1");
    let accepted: Value = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let execution = accepted["execution_id"].as_str().unwrap().to_owned();
    let pid = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
            let dispatched: Option<i64> = conn.query_row("SELECT ar.pid FROM runtime_requests r JOIN analysis_runs ar ON ar.paper_id=r.paper_id WHERE r.execution_id=?1 AND r.state='dispatched'", [&execution], |r| r.get(0)).ok();
            if let Some(pid) = dispatched { break pid; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("worker did not dispatch the fake request");
    let cancel = client
        .post(format!("{url}/cancel"))
        .bearer_auth("synthetic-token")
        .json(&serde_json::json!({"execution_id":execution}))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel.status(), 200);
    let cancelling: Value = cancel.json().await.unwrap();
    assert_eq!(cancelling["runtime_state"], "cancelling");
    let status = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status: Value = client
                .get(format!("{url}/status"))
                .bearer_auth("synthetic-token")
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if matches!(
                status["runtime_state"].as_str(),
                Some("cancelled" | "needs_reconciliation")
            ) {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("worker did not settle after cancellation");
    assert_eq!(status["execution_id"], execution);
    assert_eq!(status["runtime_state"], "needs_reconciliation");
    assert_eq!(status["usage_unknown"], true);
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let (request_count, unknown_count, latest_count): (i64, i64, i64) = conn.query_row("SELECT (SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1),(SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1 AND state IN ('outcome_unknown','recovery_unknown')),(SELECT COUNT(*) FROM runtime_latest WHERE paper_id=1)", [&execution], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!((request_count, unknown_count, latest_count), (1, 1, 0));
    let alive = Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(
        !alive,
        "owned worker must exit before the runtime leaves cancelling"
    );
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
    assert_eq!(
        conn.query_row(
            "SELECT quiescing FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_restarts_after_worker_kill_and_replays_durable_outcome_without_dispatch() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let response_file = root.join("synthetic/papers/1/responses.json");
    let mut responses: Value = serde_json::from_slice(&fs::read(&response_file).unwrap()).unwrap();
    responses.as_array_mut().unwrap()[0]["delay_ms"] = 1_500.into();
    fs::write(&response_file, serde_json::to_vec(&responses).unwrap()).unwrap();
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::new();
    ready(&mut server, &client, &base).await;
    let url = format!("{base}/api/analysis/1");
    let accepted: Value = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let execution = accepted["execution_id"].as_str().unwrap().to_owned();
    let pid = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
            let dispatched: Option<i64> = conn.query_row("SELECT ar.pid FROM runtime_requests r JOIN analysis_runs ar ON ar.paper_id=r.paper_id WHERE r.execution_id=?1 AND r.state='dispatched'", [&execution], |r| r.get(0)).ok();
            if let Some(pid) = dispatched { break pid; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("worker did not dispatch the fake request");
    let lock = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fs::read_dir(root.join("replay-spool"))
            .unwrap()
            .filter_map(std::result::Result::ok)
            .all(|entry| !entry.file_name().to_string_lossy().ends_with(".json"))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("worker did not durably spool the fake response");
    let in_flight: (String, i64) = lock.query_row("SELECT r.state,(SELECT COUNT(*) FROM runtime_usage_events WHERE request_id=r.request_id) FROM runtime_requests r WHERE r.execution_id=?1", [&execution], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(in_flight, ("dispatched".into(), 0));
    assert!(
        Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    lock.execute_batch("COMMIT").unwrap();
    let state = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
            let state: String = conn
                .query_row(
                    "SELECT state FROM runtime_executions WHERE execution_id=?1",
                    [&execution],
                    |r| r.get(0),
                )
                .unwrap();
            if state != "running" {
                break state;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("server did not record killed child");
    assert_eq!(state, "needs_reconciliation");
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
    .expect("first server did not shut down");
    let before: (i64, i64) = rusqlite::Connection::open(root.join("sasoo.db")).unwrap().query_row("SELECT (SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1),(SELECT COUNT(*) FROM runtime_usage_events WHERE request_id IN (SELECT request_id FROM runtime_requests WHERE execution_id=?1))", [&execution], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(before, (1, 0));
    let (mut restarted, next_base) = spawn_server(&root);
    ready(&mut restarted, &client, &next_base).await;
    let status: Value = client
        .get(format!("{next_base}/api/analysis/1/status"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["execution_id"], execution);
    assert_eq!(status["runtime_state"], "needs_reconciliation");
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let recovered: (String, i64, i64, i64) = conn.query_row("SELECT r.state,(SELECT COUNT(*) FROM runtime_usage_events WHERE request_id=r.request_id),(SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1),(SELECT COUNT(*) FROM runtime_attempts WHERE execution_id=?1) FROM runtime_requests r WHERE r.execution_id=?1", [&execution], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(recovered, ("settled".into(), 1, 1, 1));
    let shutdown = client
        .post(format!("{next_base}/shutdown"))
        .bearer_auth("synthetic-token")
        .header("x-shutdown-token", "synthetic-shutdown")
        .send()
        .await
        .unwrap();
    assert_eq!(shutdown.status(), 200);
    tokio::time::timeout(Duration::from_secs(5), async {
        while restarted.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("restarted server did not shut down");
    let (mut third, third_base) = spawn_server(&root);
    ready(&mut third, &client, &third_base).await;
    let unchanged: (String, i64, i64) = rusqlite::Connection::open(root.join("sasoo.db")).unwrap().query_row("SELECT r.state,(SELECT COUNT(*) FROM runtime_usage_events WHERE request_id=r.request_id),(SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1) FROM runtime_requests r WHERE r.execution_id=?1", [&execution], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(unchanged, ("settled".into(), 1, 1));
    assert_eq!(
        client
            .post(format!("{third_base}/shutdown"))
            .bearer_auth("synthetic-token")
            .header("x-shutdown-token", "synthetic-shutdown")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while third.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("third server did not shut down");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_refuses_takeover_while_previous_worker_pid_is_alive() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let mut child = Command::new("sleep")
        .arg("10")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let execution = Uuid::new_v4().to_string();
    let attempt = Uuid::new_v4().to_string();
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let owner: String = conn
        .query_row(
            "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let source = synthetic_replay::config()
        .snapshot()
        .pdf_identity
        .source_sha256;
    conn.execute("UPDATE papers SET status='analyzing' WHERE id=1", [])
        .unwrap();
    conn.execute(
        "UPDATE runtime_paper_epochs SET paper_epoch=4,current_execution_id=?1 WHERE paper_id=1",
        [&execution],
    )
    .unwrap();
    conn.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms) VALUES(?1,1,4,?2,'fixture',x'00',zeroblob(32),0,'running',?3,1,1)", rusqlite::params![execution,source.as_slice(),attempt]).unwrap();
    conn.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts,pid) VALUES(1,'running',1,1,?1)", [child.id()]).unwrap();
    conn.execute("INSERT INTO runtime_attempts(attempt_id,execution_id,paper_id,generation,state,claim_nonce,boot_id,worker_identity_json,started_at_ms) VALUES(?1,?2,1,1,'running','prior','prior',?3,1)", rusqlite::params![attempt,execution,serde_json::json!({"owner_id":owner,"pid":child.id(),"instance_id":Uuid::new_v4()}).to_string()]).unwrap();
    drop(conn);
    let (mut rejected, _) = spawn_server(&root);
    assert!(startup_failure(&mut rejected).await.contains("still alive"));
    child.kill().unwrap();
    child.wait().unwrap();
    let prepared = Uuid::new_v4().to_string();
    rusqlite::Connection::open(root.join("sasoo.db")).unwrap().execute(
        "INSERT INTO runtime_requests(request_id,paper_id,execution_id,attempt_id,generation,state,spec_json,created_at_ms) VALUES(?1,1,?2,?3,1,'prepared','{}',1)",
        rusqlite::params![prepared,execution,attempt],
    ).unwrap();
    let (mut restarted, base) = spawn_server(&root);
    let client = reqwest::Client::new();
    ready(&mut restarted, &client, &base).await;
    let status: Value = client
        .get(format!("{base}/api/analysis/1/status"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["runtime_state"], "recovery_pending");
    assert_eq!(status["execution_id"], execution);
    let prepared_state: (String, String, i64) = rusqlite::Connection::open(root.join("sasoo.db")).unwrap().query_row(
        "SELECT r.state,r.terminal,(SELECT COUNT(*) FROM runtime_usage_events WHERE request_id=r.request_id) FROM runtime_requests r WHERE r.request_id=?1",
        [&prepared], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).unwrap();
    assert_eq!(prepared_state, ("settled".into(), "incomplete".into(), 0));
    assert_eq!(
        client
            .post(format!("{base}/shutdown"))
            .bearer_auth("synthetic-token")
            .header("x-shutdown-token", "synthetic-shutdown")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while restarted.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("server did not shut down");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_shutdown_fences_new_work_and_reaps_owned_worker() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let response_file = root.join("synthetic/papers/1/responses.json");
    let mut responses: Value = serde_json::from_slice(&fs::read(&response_file).unwrap()).unwrap();
    responses.as_array_mut().unwrap()[0]["delay_ms"] = 5_000.into();
    fs::write(&response_file, serde_json::to_vec(&responses).unwrap()).unwrap();
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::new();
    ready(&mut server, &client, &base).await;
    let accepted: Value = client
        .post(format!("{base}/api/analysis/1/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let execution = accepted["execution_id"].as_str().unwrap().to_owned();
    let pid = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
            let dispatched: Option<i64> = conn.query_row("SELECT ar.pid FROM runtime_requests r JOIN analysis_runs ar ON ar.paper_id=r.paper_id WHERE r.execution_id=?1 AND r.state='dispatched'", [&execution], |r| r.get(0)).ok();
            if let Some(pid) = dispatched { break pid; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("worker did not dispatch");
    let shutdown = client
        .post(format!("{base}/shutdown"))
        .bearer_auth("synthetic-token")
        .header("x-shutdown-token", "synthetic-shutdown")
        .send()
        .await
        .unwrap();
    assert_eq!(shutdown.status(), 200);
    expect_closed(&mut server, &base).await;
    let messages = std::io::read_to_string(server.0.stderr.take().unwrap()).unwrap();
    let receipt: Value = serde_json::from_str(
        messages
            .lines()
            .find_map(|line| line.strip_prefix("Runtime shutdown "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(receipt["revoked_attempts"], 1);
    assert_eq!(receipt["workers_observed_exited"], 1);
    assert!(receipt["preserved_unknown"].as_i64().unwrap() >= 1);
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let (quiescing, state): (i64, String) = conn.query_row("SELECT s.quiescing,e.state FROM runtime_server_state s JOIN runtime_executions e ON e.execution_id=?1 WHERE s.singleton=1", [&execution], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(quiescing, 1);
    assert_eq!(state, "needs_reconciliation");
    assert!(
        !Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_cancels_registered_worker_before_fake_dispatch() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    fs::write(
        root.join("synthetic/papers/1/options.json"),
        serde_json::json!({
            "single_attempt": false, "pdf_input": false, "pre_dispatch_delay_ms": 2_000,
        })
        .to_string(),
    )
    .unwrap();
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::new();
    ready(&mut server, &client, &base).await;
    let url = format!("{base}/api/analysis/1");
    let accepted: Value = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let execution = accepted["execution_id"].as_str().unwrap().to_owned();
    let pid = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
            let registered: Option<i64> = conn.query_row("SELECT ar.pid FROM runtime_executions e JOIN runtime_attempts a ON a.attempt_id=e.current_attempt_id JOIN analysis_runs ar ON ar.paper_id=e.paper_id WHERE e.execution_id=?1 AND a.state='running'", [&execution], |r| r.get(0)).ok();
            if let Some(pid) = registered { break pid; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("worker did not register");
    let cancel = client
        .post(format!("{url}/cancel"))
        .bearer_auth("synthetic-token")
        .json(&serde_json::json!({"execution_id":execution}))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel.status(), 200);
    let status = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let status: Value = client
                .get(format!("{url}/status"))
                .bearer_auth("synthetic-token")
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if status["runtime_state"] == "cancelled" {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("registered worker was not cancelled");
    assert_eq!(status["execution_id"], execution);
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let (requests, attempts): (i64, i64) = conn.query_row("SELECT (SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1),(SELECT COUNT(*) FROM runtime_attempts WHERE execution_id=?1 AND state='cancelled')", [&execution], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!((requests, attempts), (0, 1));
    assert!(
        !Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        client
            .post(format!("{base}/shutdown"))
            .bearer_auth("synthetic-token")
            .header("x-shutdown-token", "synthetic-shutdown")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while server.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("server did not shut down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_cancellation_before_publication_preserves_previous_latest() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    full_server_fixture(&root).await;
    let previous: Vec<(String, String)> = {
        let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
        conn.prepare("SELECT resource_key,version_id FROM runtime_latest WHERE paper_id=1 ORDER BY resource_key").unwrap()
            .query_map([], |r| Ok((r.get(0)?,r.get(1)?))).unwrap().map(std::result::Result::unwrap).collect()
    };
    assert!(!previous.is_empty());
    let options_path = root.join("synthetic/papers/1/options.json");
    let mut options: Value = serde_json::from_slice(&fs::read(&options_path).unwrap()).unwrap();
    options["pre_publication_delay_ms"] = 3_000.into();
    fs::write(&options_path, serde_json::to_vec(&options).unwrap()).unwrap();
    let client = reqwest::Client::new();
    let (mut second, base) = spawn_server(&root);
    ready(&mut second, &client, &base).await;
    let url = format!("{base}/api/analysis/1");
    let accepted: Value = client
        .post(format!("{url}/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let execution = accepted["execution_id"].as_str().unwrap().to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
            let checkpoints: i64 = conn.query_row("SELECT COUNT(*) FROM runtime_artifact_versions WHERE execution_id=?1 AND json_valid(metadata_json) AND json_extract(metadata_json,'$.publication')='checkpoint'", [&execution], |r| r.get(0)).unwrap();
            if checkpoints >= 6 { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("second replay did not reach the publication gate");
    let cancel = client
        .post(format!("{url}/cancel"))
        .bearer_auth("synthetic-token")
        .json(&serde_json::json!({"execution_id":execution}))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel.status(), 200);
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let status: Value = client
                .get(format!("{url}/status"))
                .bearer_auth("synthetic-token")
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if status["runtime_state"] == "cancelled" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("second replay was not cancelled");
    let after: Vec<(String, String)> = {
        let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
        conn.prepare("SELECT resource_key,version_id FROM runtime_latest WHERE paper_id=1 ORDER BY resource_key").unwrap()
            .query_map([], |r| Ok((r.get(0)?,r.get(1)?))).unwrap().map(std::result::Result::unwrap).collect()
    };
    assert_eq!(after, previous);
    let results: Value = client
        .get(format!("{url}/results"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(results["status"]["runtime_state"], "cancelled");
    assert_eq!(
        results["previous_results"]["screening"]["summary"],
        "Previous success"
    );
    assert_eq!(
        client
            .post(format!("{base}/shutdown"))
            .bearer_auth("synthetic-token")
            .header("x-shutdown-token", "synthetic-shutdown")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while second.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("second server did not shut down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workbench_reads_share_runtime_owner_and_keep_current_status() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    full_server_fixture(&root).await;
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    ready(&mut server, &client, &base).await;
    assert_eq!(
        client
            .get(format!("{base}/api/papers"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for path in [
        "/api/papers",
        "/api/papers/1",
        "/api/settings",
        "/api/settings/cost",
        "/api/agents",
        "/api/analysis/1/figures",
        "/api/analysis/1/tables",
        "/api/analysis/1/discussion",
    ] {
        let response = client
            .get(format!("{base}{path}"))
            .bearer_auth("synthetic-token")
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            200,
            "{path}: {}",
            response.text().await.unwrap()
        );
    }
    let pdf = client
        .get(format!("{base}/api/papers/1/pdf"))
        .bearer_auth("synthetic-token")
        .header("range", "bytes=0-4")
        .send()
        .await
        .unwrap();
    assert_eq!(pdf.status(), 206);
    assert_eq!(pdf.bytes().await.unwrap().as_ref(), b"%PDF-");
    for path in [
        "/static/library/one/%2e%2e/%2e%2e/sasoo.db",
        "/static/library/one/.odl_manifest.json",
    ] {
        let response = client
            .get(format!("{base}{path}"))
            .bearer_auth("synthetic-token")
            .send()
            .await
            .unwrap();
        assert!(!response.status().is_success(), "{path}");
    }
    let run = client
        .post(format!("{base}/api/analysis/1/run"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap();
    assert_eq!(run.status(), 202);
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let paper: Value = client
                .get(format!("{base}/api/papers/1"))
                .bearer_auth("synthetic-token")
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(paper["backend_mode"], "rust-synthetic");
            assert_eq!(paper["generation_supported"], false);
            assert_eq!(paper["mutation_supported"], false);
            assert_eq!(paper["text_ready"], true);
            assert_ne!(paper["status"], "completed");
            if paper["runtime_state"] == "completed" {
                assert_eq!(paper["status"], "error");
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let list: Value = client
        .get(format!("{base}/api/papers?status=error"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["total"], 1);
    assert_eq!(list["completed_count"], 0);
    let costs: Value = client
        .get(format!("{base}/api/settings/cost"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(costs["accounting_state"], "unknown");
    assert_eq!(costs["totals"]["unknown_cost_count"], 5);
    assert!(costs["totals"]["total_cost_usd"].is_null());
    assert!(costs["totals"]["total_tokens_in"].is_null());
    assert!(costs["totals"]["total_tokens_out"].is_null());
    assert!(costs["efficiency"].is_null());
    let results: Value = client
        .get(format!("{base}/api/analysis/1/results"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Replay estimates are visible for this execution, never billed as live usage.
    let status = &results["status"];
    assert_eq!(status["usage_unknown"], false);
    assert_eq!(status["total_tokens_in"], 5000);
    assert_eq!(status["total_tokens_out"], 1000);
    assert!((status["total_cost_usd"].as_f64().unwrap() - 0.000955).abs() < 1e-12);
    let synthesis: Value = client
        .get(format!("{base}/api/analysis/1/synthesis"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        synthesis["problem_sentence"],
        results["current_results"]["synthesis"]["problem_sentence"]
    );
    let recipe: Value = client
        .get(format!("{base}/api/analysis/1/recipe"))
        .bearer_auth("synthetic-token")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(recipe["recipe"], results["current_results"]["recipe"]);
    // The old isolated service still refuses runtime history.
    let preview = sasoo_backend::http::papers::PaperService::open_isolated(&root)
        .and_then(|service| service.get_paper(PaperId(1)));
    assert!(preview.is_err());
    let (mut duplicate, _) = spawn_server(&root);
    assert!(startup_failure(&mut duplicate).await.contains("owner"));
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
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn binary_stage_retry_and_standalone_synthesis_preserve_other_versions() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    full_server_fixture(&root).await;
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    ready(&mut server, &client, &base).await;
    let url = format!("{base}/api/analysis/1");
    let post = |action: &str| {
        client
            .post(format!("{url}/{action}"))
            .bearer_auth("synthetic-token")
    };
    let results = || {
        client
            .get(format!("{url}/results"))
            .bearer_auth("synthetic-token")
    };
    let poll = || async {
        for _ in 0..300 {
            let result: Value = results().send().await.unwrap().json().await.unwrap();
            if result["status"]["overall_status"] != "running" {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("worker did not settle")
    };
    let first: Value = post("run").send().await.unwrap().json().await.unwrap();
    let old = poll().await;
    assert_eq!(old["status"]["runtime_state"], "completed");
    let conn = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let pointers = || {
        conn.prepare("SELECT resource_key,version_id FROM runtime_latest WHERE paper_id=1")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()
            .unwrap()
    };
    let before = pointers();
    for (stage, id) in [
        ("recipe", first["execution_id"].clone()),
        ("visual", serde_json::json!(Uuid::new_v4())),
    ] {
        assert_eq!(
            post("run")
                .json(&serde_json::json!({"stage":stage,"execution_id":id}))
                .send()
                .await
                .unwrap()
                .status(),
            409
        );
    }
    let response = post("synthesis").send().await.unwrap();
    let code = response.status();
    let data: Value = response.json().await.unwrap();
    assert_eq!(code, 200, "{data}");
    assert_eq!(
        data["problem_sentence"],
        old["synthesis"]["problem_sentence"]
    );
    let after = pointers();
    assert_ne!(before["analysis/synthesis"], after["analysis/synthesis"]);
    for (key, id) in &before {
        if key != "analysis/synthesis" {
            assert_eq!(id, &after[key]);
        }
    }
    let new = poll().await;
    assert_eq!(new["status"]["retry_stage"], "synthesis");
    assert_eq!(old["current_results"], new["current_results"]);
    let single = |execution: &Value, resource: &str| {
        let evidence:(i64,i64,String)=conn.query_row("SELECT (SELECT COUNT(*) FROM runtime_requests WHERE execution_id=?1),COUNT(*),MIN(resource_key) FROM runtime_artifact_versions WHERE execution_id=?1",[execution.as_str().unwrap()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(evidence, (1, 1, resource.to_owned()));
    };
    single(&new["status"]["execution_id"], "analysis/synthesis");
    // Model a missing stage in an earlier partial run. Preserve its published fallback.
    conn.execute("UPDATE runtime_operations SET expected_versions_json=json_remove(expected_versions_json,'$.versions.recipe') WHERE operation_id=?1",[new["status"]["execution_id"].as_str().unwrap()]).unwrap();
    let retry = post("run")
        .json(&serde_json::json!({"stage":"recipe","execution_id":new["status"]["execution_id"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(retry.status(), 202);
    let result = poll().await;
    assert_eq!(result["status"]["runtime_state"], "partial");
    assert_eq!(result["current_results"], old["current_results"]);
    single(&result["status"]["execution_id"], "analysis/recipe");
    let retried = pointers();
    for (key, id) in after {
        if key == "analysis/recipe" {
            assert_ne!(id, retried[&key]);
        } else {
            assert_eq!(id, retried[&key]);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn binary_retries_failed_synthesis_after_restart_without_losing_prior_methods() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    full_server_fixture(&root).await;
    let path = root.join("synthetic/papers/1/responses.json");
    let original = fs::read(&path).unwrap();
    let mut fixtures: Vec<Value> = serde_json::from_slice(&original).unwrap();
    let response = fixtures.last_mut().unwrap();
    response["status"] = 400.into();
    response["body"] = r#"{"error":{"message":"synthetic rejection"}}"#.into();
    fs::write(&path, serde_json::to_vec(&fixtures).unwrap()).unwrap();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let mut checkpoint = None;
    for attempt in 0..2 {
        let (mut server, base) = spawn_server(&root);
        ready(&mut server, &http, &base).await;
        let url = format!("{base}/api/analysis/1");
        let mut run = http
            .post(format!("{url}/run"))
            .bearer_auth("synthetic-token");
        if let Some((ref execution, _)) = checkpoint {
            run = run.json(&serde_json::json!({"execution_id":execution,"stage":"synthesis"}));
        }
        let accepted = run.send().await.unwrap();
        assert_eq!(accepted.status(), 202, "{}", accepted.text().await.unwrap());
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let data: Value = http
                    .get(format!("{url}/results"))
                    .bearer_auth("synthetic-token")
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if data["status"]["overall_status"] != "running" {
                    break data;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        let id = result["status"]["execution_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let current = &result["current_results"];
        if attempt == 0 {
            assert!(
                current["synthesis"]["error"].is_string(),
                "{:?}",
                result["status"]
            );
            assert_eq!(
                result["synthesis"]["problem_sentence"],
                "Previous synthesis"
            );
            assert!(current["recipe"]["title"].is_string());
            checkpoint = Some((id, current.clone()));
            fs::write(&path, &original).unwrap();
        } else {
            assert!(current["synthesis"]["problem_sentence"].is_string());
            let previous = &checkpoint.as_ref().unwrap().1;
            for stage in ["screening", "citation", "visual", "recipe", "deep_dive"] {
                assert_eq!(current[stage], previous[stage]);
            }
            let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM runtime_requests WHERE execution_id=?1",
                    [&id],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
        }
        http.post(format!("{base}/shutdown"))
            .bearer_auth("synthetic-token")
            .header("x-shutdown-token", "synthetic-shutdown")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while server.0.try_wait().unwrap().is_none() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
    }
}

#[cfg(unix)]
async fn expect_closed(server: &mut Server, base: &str) {
    let status = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Some(status) = server.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("server did not exit");
    assert!(status.success(), "cleanup failed with {status}");
    assert!(std::net::TcpStream::connect(base.strip_prefix("http://").unwrap()).is_err());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_shutdown_signal_and_owner_crash_leave_no_worker_before_dispatch() {
    for crash in [false, true] {
        let temp = TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fixture(&root).await;
        fs::write(
            root.join("synthetic/papers/1/options.json"),
            serde_json::json!({
                "single_attempt": false, "pdf_input": false, "pre_dispatch_delay_ms": 5000,
            })
            .to_string(),
        )
        .unwrap();
        let (mut server, base) = spawn_server(&root);
        let client = reqwest::Client::new();
        ready(&mut server, &client, &base).await;
        let response = client
            .post(format!("{base}/api/analysis/1/run"))
            .bearer_auth("synthetic-token")
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
        let pid = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(pid) = db.query_row("SELECT ar.pid FROM analysis_runs ar JOIN runtime_attempts a ON a.paper_id=ar.paper_id WHERE a.state='running'", [], |r| r.get::<_,i64>(0)) {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("worker did not register");
        if crash {
            server.0.kill().unwrap();
            assert!(!server.0.wait().unwrap().success());
        } else {
            assert!(
                Command::new("kill")
                    .args(["-TERM", &server.0.id().to_string()])
                    .status()
                    .unwrap()
                    .success()
            );
            expect_closed(&mut server, &base).await;
        }
        tokio::time::timeout(Duration::from_secs(4), async {
            while Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("registered worker survived owner loss");
        assert!(std::net::TcpStream::connect(base.strip_prefix("http://").unwrap()).is_err());
        let observed: (bool,i64) = db.query_row("SELECT quiescing,(SELECT COUNT(*) FROM runtime_requests) FROM runtime_server_state WHERE singleton=1", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(observed, (!crash, 0));
    }
}

#[cfg(all(feature = "pdf-xberg-native", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_shutdown_electron_pipe_eof_closes_development_server() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let mut server = Server(
        isolated_backend_command()
            .env("SASOO_RUST_ISOLATED_ROOT", &root)
            .env("SASOO_RUST_DEV_RUNTIME", "1")
            .env("SASOO_ELECTRON_PARENT", "1")
            .env("SASOO_API_TOKEN", "synthetic-token")
            .args(["--host", "127.0.0.1", "--port", &addr.port().to_string()])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://{addr}");
    ready(&mut server, &reqwest::Client::new(), &base).await;
    drop(server.0.stdin.take());
    expect_closed(&mut server, &base).await;
    let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    assert!(
        db.query_row(
            "SELECT quiescing FROM runtime_server_state WHERE singleton=1",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn binary_shutdown_lost_owner_never_reports_success() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fixture(&root).await;
    let (mut server, base) = spawn_server(&root);
    let client = reqwest::Client::new();
    ready(&mut server, &client, &base).await;
    let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    db.execute(
        "UPDATE runtime_server_state SET owner_id='other' WHERE singleton=1",
        [],
    )
    .unwrap();
    let response = client
        .post(format!("{base}/shutdown"))
        .bearer_auth("synthetic-token")
        .header("x-shutdown-token", "synthetic-shutdown")
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    let error = startup_failure(&mut server).await;
    assert!(error.contains("Runtime shutdown incomplete"));
    assert!(!error.contains("workers_observed_exited"));
    assert!(std::net::TcpStream::connect(base.strip_prefix("http://").unwrap()).is_err());
}
