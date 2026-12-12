#![cfg(feature = "pdf-xberg-native")]
#[path = "support/library_fixture.rs"]
mod fixture;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use sasoo_backend::{
    http::{ApiState, build_router},
    pdf::import::{CANDIDATE_MARKER, PdfCandidate},
};
use serde_json::{Value, json};
use std::{fs, sync::Arc};
use tower::ServiceExt;

fn app(root: &std::path::Path) -> axum::Router {
    fixture::seed(root, true);
    rusqlite::Connection::open(root.join("sasoo.db"))
        .unwrap()
        .execute("UPDATE papers SET status='pending'", [])
        .unwrap();
    fs::write(root.join(".sasoo-rust-pdf-candidate"), CANDIDATE_MARKER).unwrap();
    build_router(ApiState {
        api_token: Some("fixture-token".into()),
        shutdown_token: None,
        production: true,
        library_path: root.join("library"),
        shutdown_signal: None,
        library: None,
        paper_service: None,
        pdf_candidate: Some(Arc::new(PdfCandidate::open(root).unwrap().with_execution(
            sasoo_backend::pdf::process::Policy::new(
                env!("CARGO_BIN_EXE_sasoo-backend"),
                std::time::Duration::from_secs(5),
            ),
        ))),
    })
}
async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    content_type: &str,
    bytes: Vec<u8>,
    auth: bool,
) -> (StatusCode, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", content_type);
    if auth {
        builder = builder.header("authorization", "Bearer fixture-token");
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::from(bytes)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    (
        status,
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
}
fn multipart(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body=format!("--test-boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/pdf\r\n\r\n").into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--test-boundary--\r\n");
    body
}
async fn get(app: &axum::Router, path: &str) -> Value {
    let (code, bytes) = call(app, "GET", path, "application/json", vec![], true).await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn actual_router_connects_multipart_publication_search_and_selection_with_unverified_pages() {
    let root = tempfile::tempdir().unwrap();
    let app = app(root.path());
    let body = multipart("source.PDF", &fixture::minimal_pdf());
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/papers/upload",
            "multipart/form-data; boundary=test-boundary",
            body.clone(),
            false
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (code, bytes) = call(
        &app,
        "POST",
        "/api/papers/upload",
        "multipart/form-data; boundary=test-boundary",
        body,
        true,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let paper: Value = serde_json::from_slice(&bytes).unwrap();
    let id = paper["id"].as_i64().unwrap();
    assert_eq!(paper["pdf_candidate"], true);
    assert_eq!(paper["visual_ready"], false);
    assert_eq!(paper["status"], "pending");
    let list = get(&app, "/api/papers").await;
    assert!(
        list["papers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == id && p["text_ready"] == true)
    );
    let found = get(&app, &format!("/api/papers/{id}/search?q=efficiency")).await;
    assert_eq!(found["independent_page_verification"], false);
    assert_eq!(found["results"][0]["page"], 1);
    assert_eq!(found["results"][0]["extraction_status"], "page_unverified");
    let selection = json!({"text":"Efficiency is 0.8","page":1,"end_page":1});
    let (code, bytes) = call(
        &app,
        "POST",
        &format!("/api/papers/{id}/selection-context"),
        "application/json",
        serde_json::to_vec(&selection).unwrap(),
        true,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let context: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(context["context"]["status"], "matched");
    assert_eq!(context["page_evidence"], "page_unverified");
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("/api/papers/{id}/selection-context"),
            "application/json",
            br#"{"text":"efficiency","page":0,"end_page":1}"#.to_vec(),
            true
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let version = paper["extraction"]["version"].as_str().unwrap();
    let folder = paper["folder_name"].as_str().unwrap();
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/static/library/{folder}/.sasoo-runtime/pdf/{version}/document.json"),
            "application/json",
            vec![],
            true
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/api/papers/{id}/pdf"),
            "application/json",
            vec![],
            true
        )
        .await
        .1,
        fixture::minimal_pdf()
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("/api/analysis/{id}/run"),
            "application/json",
            b"{}".to_vec(),
            true
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn malformed_uploads_and_oversize_bodies_have_no_published_paper() {
    let root = tempfile::tempdir().unwrap();
    let app = app(root.path());
    let before = get(&app, "/api/papers").await["total"].clone();
    for (name, bytes, expected) in [
        ("file.txt", b"%PDF-".as_slice(), StatusCode::BAD_REQUEST),
        ("file.pdf", b"bad".as_slice(), StatusCode::BAD_REQUEST),
        (
            "file.pdf",
            b"%PDF-1.7\nbroken".as_slice(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        assert_eq!(
            call(
                &app,
                "POST",
                "/api/papers/upload",
                "multipart/form-data; boundary=test-boundary",
                multipart(name, bytes),
                true
            )
            .await
            .0,
            expected
        );
    }
    let oversize = vec![b'x'; 100 * 1024 * 1024 + 1];
    assert_eq!(
        call(
            &app,
            "POST",
            "/api/papers/upload",
            "multipart/form-data; boundary=test-boundary",
            multipart("file.pdf", &oversize),
            true
        )
        .await
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(get(&app, "/api/papers").await["total"], before);
}

#[tokio::test]
async fn operation_recovery_route_returns_committed_version_and_never_reuploads() {
    let root = tempfile::tempdir().unwrap();
    let app = app(root.path());
    let op = uuid::Uuid::new_v4();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/papers/upload")
                .header("authorization", "Bearer fixture-token")
                .header(
                    "content-type",
                    "multipart/form-data; boundary=test-boundary",
                )
                .header("x-sasoo-pdf-operation-id", op.to_string())
                .body(Body::from(multipart("source.pdf", &fixture::minimal_pdf())))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let paper: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let result = get(&app, &format!("/api/pdf-operations/{op}")).await;
    assert_eq!(result["publication_state"], "committed");
    assert_eq!(result["version"], paper["extraction"]["version"]);
    assert_eq!(result["automatic_retry"], false);
}

async fn post_pdf(app: &axum::Router, bytes: &[u8]) -> (StatusCode, Value) {
    let (code, body) = call(
        app,
        "POST",
        "/api/papers/upload",
        "multipart/form-data; boundary=test-boundary",
        multipart("unrelated.pdf", bytes),
        true,
    )
    .await;
    (code, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn image_only_is_readable_but_has_no_text_and_failed_imports_do_not_publish() {
    let root = tempfile::tempdir().unwrap();
    let app = app(root.path());
    // Synthetic PDFs contain a rasterized page and an AES-256 password-protected page.
    let (status, scan) = post_pdf(&app, include_bytes!("fixtures/native-image-only.pdf")).await;
    assert_eq!(status, StatusCode::OK, "{scan}");
    assert_eq!(scan["text_ready"], false);
    assert_eq!(
        scan["extraction"]["metadata_state"],
        "filename_stub_unverified"
    );
    assert_eq!(scan["title"], "unrelated");
    assert_eq!(scan["extraction"]["text_state"], "no_native_text");
    let pdf = call(
        &app,
        "GET",
        &format!("/api/papers/{}/pdf", scan["id"]),
        "",
        vec![],
        true,
    )
    .await;
    assert_eq!(pdf.0, StatusCode::OK);
    assert_eq!(pdf.1, include_bytes!("fixtures/native-image-only.pdf"));
    let before = get(&app, "/api/papers").await;
    for (bytes, reason) in [
        (
            include_bytes!("fixtures/native-locked.pdf").as_slice(),
            "Encrypted PDF",
        ),
        (b"%PDF-1.4\nbroken".as_slice(), "Damaged or unsupported PDF"),
    ] {
        let (code, error) = post_pdf(&app, bytes).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{error}");
        assert!(
            error["detail"].as_str().unwrap().contains(reason),
            "{error}"
        );
        assert_eq!(get(&app, "/api/papers").await, before);
    }
}

#[tokio::test]
async fn metadata_and_coordinates_follow_the_published_extraction() {
    let root = tempfile::tempdir().unwrap();
    let app = app(root.path());
    let pdf=String::from_utf8(fixture::minimal_pdf()).unwrap().replace("/Root 1 0 R >>","/Root 1 0 R /Info << /Title (Optical waveguides) /Author (Author One; Author Two) /DOI (10.1234/test.2021) /Year (2022) >> >>");
    let (status, paper) = post_pdf(&app, pdf.as_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{paper}");
    let base = format!("/api/papers/{}", paper["id"]);
    let (code, body) = call(
        &app,
        "POST",
        &format!("{base}/extraction"),
        "application/json",
        vec![],
        true,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let refreshed = get(&app, &base).await;
    let version = &refreshed["extraction"]["version"];
    assert_ne!(version, &paper["extraction"]["version"]);
    let stale = json!({"text":"Efficiency","page":1,"end_page":1,"extraction_version":paper["extraction"]["version"]});
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("{base}/selection-context"),
            "application/json",
            serde_json::to_vec(&stale).unwrap(),
            true
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(refreshed["title"], "Optical waveguides");
    assert_eq!(refreshed["authors"], "Author One; Author Two");
    assert_eq!(refreshed["doi"], "10.1234/test.2021");
    assert_eq!(refreshed["year"], 2022);
    assert_eq!(refreshed["domain"], "optics");
    let found = get(&app, &format!("{base}/search?q=efficiency")).await;
    assert_eq!(&found["extraction_version"], version);
    assert_eq!(found["results"][0]["page"], 1);
    let (code, body) = call(
        &app,
        "POST",
        &format!("{base}/selection-context"),
        "application/json",
        br#"{"text":"Efficiency","page":1,"end_page":1}"#.to_vec(),
        true,
    )
    .await;
    let result: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(code, StatusCode::OK, "{result}");
    assert_eq!(&result["extraction_version"], version);
    assert_eq!(result["context"]["status"], "matched");
    let rect = &result["highlight"]["boxes"][0];
    // The PDF stream explicitly moves from (60,720) to baseline (60,688).
    assert_eq!(rect[0], 60.0, "{result}");
    assert!(
        rect[1].as_f64().unwrap() <= 688. && rect[3].as_f64().unwrap() >= 688.,
        "{result}"
    );
}
