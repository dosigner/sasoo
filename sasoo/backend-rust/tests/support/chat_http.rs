use super::*;

async fn events(http: &reqwest::Client, url: &str, body: Value) -> Vec<Value> {
    let response = http
        .post(format!("{url}/chat"))
        .bearer_auth("fixture-api")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        response.text().await.unwrap()
    );
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    response
        .text()
        .await
        .unwrap()
        .split("\n\n")
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_chat_streams_verified_selection_and_persists_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    let (server, base) = start(&root, &http).await;
    let mut body=b"--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"study.pdf\"\r\nContent-Type: application/pdf\r\n\r\n".to_vec();
    body.extend_from_slice(include_bytes!("../fixtures/stage/synthetic-calculator.pdf"));
    body.extend(b"\r\n--fixture--\r\n");
    let (status, upload) = request(
        http.post(format!("{base}/api/papers/upload"))
            .header("content-type", "multipart/form-data; boundary=fixture")
            .header("x-sasoo-pdf-operation-id", uuid::Uuid::new_v4().to_string())
            .body(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{upload}");
    let api = format!("/api/analysis/{}", upload["id"]);
    let url = format!("{base}{api}");
    assert_eq!(
        request(
            http.post(format!("{url}/chat"))
                .json(&json!({"message":"  "}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let answer=events(&http,&url,json!({"message":"선택 문장 설명", "selection":{"page":1,"end_page":1,"text":"x and y are dimensionless."}})).await;
    assert_eq!(answer[0]["type"], "meta");
    assert_eq!(answer[0]["mode"], "local-source");
    assert_eq!(answer[0]["sources"][0]["page"], 1, "{:?}", answer);
    assert_eq!(answer.last().unwrap()["type"], "done");
    assert_eq!(answer.last().unwrap()["cost_usd"], 0.0);
    let tokens: Vec<_> = answer
        .iter()
        .filter_map(|v| v["content"].as_str())
        .collect();
    assert!(tokens.len() > 1);
    let text = tokens.join("");
    assert!(
        text.contains("모델 호출 없음")
            && text.contains("PDF p.1")
            && text.contains("dimensionless")
    );
    let guide=events(&http,&url,json!({"message":"calculator","persist":false,"history":[{"role":"model","content":"private"}]})).await;
    assert_eq!(guide[0]["type"], "token");
    assert!(guide.last().unwrap()["message_id"].is_null());
    let (_, saved) = request(http.get(format!("{url}/discussion"))).await;
    assert_eq!(saved["messages"].as_array().unwrap().len(), 2);
    assert_eq!(saved["messages"][1]["content"], text);
    assert_eq!(
        saved["messages"][1]["id"],
        answer.last().unwrap()["message_id"]
    );
    assert!(
        saved["messages"][1]["context"]["sources"][0]
            .get("excerpt")
            .is_none()
    );
    stop(&http, &base, server).await;
    let (server, base) = start(&root, &http).await;
    let url = format!("{base}{api}");
    let (_, reopened) = request(http.get(format!("{url}/discussion"))).await;
    assert_eq!(reopened, saved);
    let (_, reset) = request(http.post(format!("{url}/discussion/reset"))).await;
    assert_eq!(reset["reset_reason"], "manual");
    let (_, cleared) = request(http.get(format!("{url}/discussion"))).await;
    assert_eq!(cleared["messages"].as_array().unwrap().len(), 3);
    assert!(cleared["context"]["context_tokens"].is_null());
    let delete = http
        .delete(format!("{url}/discussion"))
        .bearer_auth("fixture-api")
        .send()
        .await
        .unwrap();
    assert_eq!(delete.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        request(http.get(format!("{url}/discussion"))).await.1["messages"],
        json!([])
    );
    let db = rusqlite::Connection::open(root.join("sasoo.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM runtime_requests", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    stop(&http, &base, server).await;
}

#[tokio::test]
async fn dropping_sse_body_interrupts_answer_and_never_adds_it_to_followup() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use sasoo_backend::{
        http::{ApiState, build_analysis_router, library::LibraryReader},
        runtime::development,
        storage::discussion,
        types::PaperId,
    };
    use tokio_util::sync::CancellationToken;
    use tower::ServiceExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::write(root.join(".sasoo-rust-development"), "isolated-replay-v1\n").unwrap();
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let (service, pdf) =
        development::open(root.clone(), env!("CARGO_BIN_EXE_sasoo-backend").into(), rx).unwrap();
    let uploaded = pdf
        .import_pdf(
            "study.pdf",
            include_bytes!("../fixtures/stage/synthetic-calculator.pdf"),
            &CancellationToken::new(),
        )
        .unwrap();
    let paper = PaperId(uploaded["id"].as_i64().unwrap());
    let library = LibraryReader::with_runtime(&root, service.clone())
        .unwrap()
        .with_native_upload(pdf.clone());
    let app = build_analysis_router(
        ApiState {
            api_token: Some("fixture-api".into()),
            shutdown_token: None,
            production: false,
            library_path: root.join("library"),
            shutdown_signal: None,
            library: Some(std::sync::Arc::new(library)),
            paper_service: None,
            pdf_candidate: Some(pdf),
        },
        service.clone(),
    );
    let request=Request::post(format!("/api/analysis/{}/chat",paper.0)).header("authorization","Bearer fixture-api").body(Body::from(json!({"message":"calculator","selection":{"text":"x and y are dimensionless.","page":1,"end_page":1}}).to_string())).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    if response.status() != StatusCode::OK {
        panic!(
            "Unexpected response: {:?}",
            response.into_body().collect().await.unwrap().to_bytes()
        );
    }
    let mut body = response.into_body();
    let bytes = body.frame().await.unwrap().unwrap().into_data().unwrap();
    let first = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(first.contains("\"type\":\"meta\""));
    assert!(first.contains("\"type\":\"token\""));
    assert!(!first.contains("\"type\":\"done\""));
    drop(body);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let saved = discussion::list_messages(service.db(), paper).unwrap();
            if !saved[1].content.is_empty() {
                assert_eq!(saved[1].status, "interrupted");
                assert_eq!(
                    discussion::active_context(service.db(), paper)
                        .unwrap()
                        .len(),
                    1
                );
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    shutdown.send(true).unwrap();
    service.wait_shutdown().await.unwrap();
}
