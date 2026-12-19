#![cfg(feature = "pdf-xberg-native")]
#[path = "support/library_fixture.rs"]
mod fixture;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use sasoo_backend::{
    http::{ApiState, analysis::AnalysisService, build_analysis_router, library::LibraryReader},
    runtime::publish::AnalysisReader,
    storage::{
        db::{DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use serde_json::{Value, json};
use std::{fs, sync::Arc};
use tower::ServiceExt;

fn setup() -> (tempfile::TempDir, Router, rusqlite::Connection) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    fixture::seed(&root, true);
    fs::create_dir(root.join("results")).unwrap();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    migrate_owned_db(
        &db,
        &create_backup(&db, &root.join("backup.sqlite")).unwrap(),
    )
    .unwrap();
    let reader =
        AnalysisReader::open(open_db(&paths, DbAccess::ReadOnly).unwrap(), root.clone()).unwrap();
    let service = Arc::new(
        AnalysisService::new(db, reader, Arc::new(|_| panic!("No provider requests"))).unwrap(),
    );
    let library = LibraryReader::with_runtime(&root, service.clone())
        .unwrap()
        .with_upload();
    let router = build_analysis_router(
        ApiState {
            api_token: None,
            shutdown_token: None,
            production: false,
            library_path: root.join("library"),
            shutdown_signal: None,
            library: Some(Arc::new(library)),
            paper_service: None,
            pdf_candidate: None,
        },
        service,
    );
    (dir, router, conn)
}

async fn post(router: &Router, id: i64, body: Value, status: StatusCode) -> Value {
    let req = Request::post(format!("/api/analysis/{id}/paperbanana"))
        .header("Content-Type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let code = res.status();
    let value: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(code, status, "{value}");
    value
}

#[tokio::test]
async fn legacy_cover_is_local_and_served_without_an_execution() {
    let (dir, router, conn) = setup();
    post(&router, 99, json!({}), StatusCode::NOT_FOUND).await;
    post(
        &router,
        1,
        json!({"run_token":"invalid"}),
        StatusCode::NOT_FOUND,
    )
    .await;
    assert!(!dir.path().join("library/one/paperbanana").exists());
    let response = post(&router, 1, json!({}), StatusCode::OK).await;
    let path = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("library/one/paperbanana/summary_1.png");
    assert_eq!(
        response,
        json!({"paper_id":1,"image_path":path,"image_url":"/static/library/one/paperbanana/summary_1.png","width":1200,"height":1600})
    );
    let png = fs::read(&path).unwrap();
    let req = Request::get(response["image_url"].as_str().unwrap())
        .body(Body::empty())
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.into_body().collect().await.unwrap().to_bytes(), png);
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&png))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; decoder.output_buffer_size().unwrap()];
    let info = decoder.next_frame(&mut pixels).unwrap();
    assert_eq!((info.width, info.height), (1200, 1600));
    assert!(
        pixels[1200 * 100 * 4..1200 * 135 * 4]
            .chunks_exact(4)
            .any(|p| p[0] < 100)
    );
    post(&router, 1, json!({"include_recipe":false}), StatusCode::OK).await;
    assert_ne!(png, fs::read(path).unwrap());
    conn.execute("DELETE FROM analysis_results", []).unwrap();
    post(&router, 1, json!({}), StatusCode::OK).await;
}

#[cfg(unix)]
#[tokio::test]
async fn cover_cannot_follow_an_output_directory_link() {
    let (dir, router, _) = setup();
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(other.path(), dir.path().join("library/one/paperbanana")).unwrap();
    post(&router, 1, json!({}), StatusCode::FORBIDDEN).await;
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
}
