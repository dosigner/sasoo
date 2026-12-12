use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_delete_revokes_worker_and_preserves_usage_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (fixture, _) =
        full_fixture::native_fixture(include_bytes!("../fixtures/stage/synthetic-calculator.pdf"))
            .await;
    let source = fs::read(fixture.path().join("source.pdf")).unwrap();
    let cassette = root
        .join("synthetic/uploads")
        .join(format!("{:x}", Sha256::digest(&source)));
    fs::create_dir_all(&cassette).unwrap();
    for entry in fs::read_dir(fixture.path()).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), cassette.join(entry.file_name())).unwrap();
    }
    let path = cassette.join("responses.json");
    let mut responses: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    responses[1]["delay_ms"] = json!(5000);
    fs::write(&path, responses.to_string()).unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let http = reqwest::Client::new();
    let (server, base) = start(&root, &http).await;
    let mut body = b"--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"Synthetic.pdf\"\r\nContent-Type: application/pdf\r\n\r\n".to_vec();
    body.extend_from_slice(&source);
    body.extend(b"\r\n--fixture--\r\n");
    let (status, paper) = request(
        http.post(format!("{base}/api/papers/upload"))
            .header("content-type", "multipart/form-data; boundary=fixture")
            .body(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{paper}");
    let id = paper["id"].as_i64().unwrap();
    let url = format!("{base}/api/papers/{id}");
    let run = format!("{base}/api/analysis/{id}/run");
    let (status, accepted) = request(http.post(&run)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
    let execution = accepted["execution_id"].as_str().unwrap();
    let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    let folder: String = db
        .query_row("SELECT folder_name FROM papers WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    let usage = || {
        db.query_row("SELECT COUNT(*) FROM runtime_usage_events u JOIN runtime_requests r USING(request_id) WHERE r.execution_id=?1",[execution],|r|r.get::<_,i64>(0)).unwrap()
    };
    tokio::time::timeout(Duration::from_secs(15),async {
        loop {
            if usage()>0 && db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE execution_id=?1 AND state='dispatched')",[execution],|r|r.get::<_,bool>(0)).unwrap() { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("second simulated request was not dispatched");
    let before = usage();
    let deleted = http
        .delete(&url)
        .bearer_auth("fixture-api")
        .send()
        .await
        .unwrap();
    assert_eq!(
        deleted.status(),
        StatusCode::NO_CONTENT,
        "{}",
        deleted.text().await.unwrap()
    );
    assert_eq!(request(http.delete(&url)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(request(http.post(&run)).await.0, StatusCode::NOT_FOUND);
    tokio::time::timeout(Duration::from_secs(10),async {
        loop {
            if db.query_row("SELECT state IN ('cancelled','needs_reconciliation') FROM runtime_attempts WHERE execution_id=?1",[execution],|r|r.get::<_,bool>(0)).unwrap(){break;}
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("deleted child was not reconciled");
    stop(&http, &base, server).await;
    let (server, base) = start(&root, &http).await;
    assert_eq!(
        request(http.get(format!("{base}/api/papers/{id}"))).await.0,
        StatusCode::NOT_FOUND
    );
    stop(&http, &base, server).await;
    assert!(usage() >= before);
    assert!(!root.join("library").join(folder).exists());
    assert!(!root.join("synthetic").join(execution).exists());
    assert!(cassette.join("source.pdf").exists());
    assert!(
        db.query_row(
            "SELECT e.state='deleted' AND e.cancel_requested=1
      AND (SELECT COUNT(*) FROM runtime_requests WHERE execution_id=e.execution_id)=2
      AND EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=e.paper_id)
      AND NOT EXISTS(SELECT 1 FROM runtime_latest WHERE paper_id=e.paper_id)
      AND NOT EXISTS(SELECT 1 FROM runtime_paper_epochs WHERE paper_id=e.paper_id)
      FROM runtime_executions e WHERE execution_id=?1",
            [execution],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}
