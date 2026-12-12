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

async fn get(app: &Router, id: i64, status: StatusCode) -> Value {
    let req = Request::builder()
        .uri(format!("/api/analysis/{id}/report"))
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let actual = res.status();
    assert_eq!(res.headers()["content-type"], "application/json");
    let value: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(actual, status, "{value}");
    value
}

#[tokio::test]
async fn exports_latest_rows_and_static_evidence_without_executable_assets() {
    let (_dir, router, conn) = setup();
    for (phase, body) in [
        ("screening", json!({"summary":"latest screening"})),
        ("citation", json!({"top_cited":["Example 2026"]})),
        (
            "visual",
            json!({"extracted_figure_count":2,"_input_coverage":{"mode":"text","status":"partial","missing":["pages 3-7"],"pdf_sha256":null}}),
        ),
        (
            "deep_dive",
            json!({"problem_definition":"question","section_answers":[{"section_title":"Result","question":"Q","answer":"A","explanation":"","source_refs":["Fig. 1"]}],"transfer_checks":[]}),
        ),
        (
            "visualization",
            json!({"items":[{"title":"Workflow","tool":"mermaid","mermaid_code":"flowchart TD\nA --> B","status":"completed"},{"title":"Viewer","status":"completed","tool":"html","html_code":"<script>private()</script>","image_path":"/secret/path.png"}]}),
        ),
    ] {
        conn.execute("INSERT INTO analysis_results(paper_id,phase,result,created_at) VALUES(1,?1,?2,'2026-01-02')",rusqlite::params![phase,body.to_string()]).unwrap();
    }
    let report = get(&router, 1, StatusCode::OK).await;
    assert_eq!(report.as_object().unwrap().len(), 4);
    assert_eq!(report["title"], "합성 광학 논문");
    assert_eq!(report["paper_id"], 1);
    assert!(report["generated_at"].as_str().unwrap().ends_with("+00:00"));
    let text = report["markdown"].as_str().unwrap();
    for phrase in [
        "latest screening",
        "Example 2026",
        "**부분 분석:**",
        "pages 3-7",
        "합성 레시피",
        "**근거:** Fig. 1",
        "합성 그림",
        "저장된 설명",
        "합성 표",
        "| 10 mW | 0.8 |",
        "flowchart TD",
        "Viewer",
        "확인된 합계: $0.0100",
        "미확인 4개 단계",
    ] {
        assert!(text.contains(phrase), "{phrase} missing in {text}");
    }
    for phrase in [
        "저장된 요약",
        "보존할 메모",
        "<script>",
        "/secret/",
        "/static/library/",
        "효율은?",
    ] {
        assert!(!text.contains(phrase));
    }
    assert!(text.find("Phase 1:").unwrap() < text.find("Phase 5:").unwrap());
}

#[tokio::test]
async fn missing_results_and_unknown_usage_are_not_success_or_zero_cost() {
    let (_dir, router, conn) = setup();
    assert_eq!(
        get(&router, 7, StatusCode::NOT_FOUND).await["detail"],
        "Paper 7 not found."
    );
    assert_eq!(
        get(&router, 2, StatusCode::NOT_FOUND).await["detail"],
        "No analysis results found for paper 2. Run analysis first."
    );
    conn.execute(
        "INSERT INTO analysis_results(paper_id,phase,result,tokens_in) VALUES(2,'recipe',?1,1200)",
        [json!({"error":"usage unavailable"}).to_string()],
    )
    .unwrap();
    let report = get(&router, 2, StatusCode::OK).await;
    let text = report["markdown"].as_str().unwrap();
    assert!(text.contains("**분석 실패:** usage unavailable"));
    assert!(text.contains("**Total Tokens In:** 1,200"));
    assert!(text.contains("**Total Cost:** 미확인 (미확인 1개 단계)"));
    assert!(!text.contains("$0.0000"));
}

#[tokio::test]
async fn reads_only_verified_current_results_even_with_legacy_history() {
    let (dir, router, conn) = setup();
    conn.execute_batch("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id)
        VALUES(1,1,zeroblob(32),'run');
        INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,
          config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms)
        VALUES('run',1,1,zeroblob(32),'test',zeroblob(1),zeroblob(32),0,'partial','attempt',1,1);").unwrap();
    get(&router, 1, StatusCode::NOT_FOUND).await;
    let version = uuid::Uuid::new_v4().to_string();
    let path = format!("results/{version}.json");
    let row=json!({"result":json!({"steps":["current step"]}).to_string(),"model_used":"fixture","tokens_in":1200,"tokens_out":1,"cost_usd":0.002}).to_string();
    let hash = sasoo_backend::analysis::stage::sha256_hex(row.as_bytes());
    fs::write(dir.path().join(&path), row).unwrap();
    conn.execute(
        r#"INSERT INTO runtime_artifact_versions(version_id,paper_id,execution_id,attempt_id,
        resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms)
        VALUES(?1,1,'run','attempt','analysis/recipe',?2,?3,'ready',
        '{"generation":1,"publication":"checkpoint","verdict":"Valid"}',1)"#,
        [&version, &hash, &path],
    )
    .unwrap();
    let report = get(&router, 1, StatusCode::OK).await;
    let text = report["markdown"].as_str().unwrap();
    assert!(text.contains("1. current step"));
    assert!(text.contains("**Total Cost:** $0.0020"));
    assert!(!text.contains("합성 레시피"));
    assert!(!text.contains("저장된 요약"));
    fs::write(dir.path().join(path), "modified").unwrap();
    get(&router, 1, StatusCode::SERVICE_UNAVAILABLE).await;
}

#[tokio::test]
async fn includes_verified_png_images_and_skips_damaged_or_external_assets() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (dir, router, conn) = setup();
    let bytes = include_bytes!("fixtures/stage/synthetic-method-image.png");
    let path = dir.path().join("library/one/figures/embedded-1.png");
    fs::write(&path, bytes).unwrap();
    let hash = sasoo_backend::pdf::artifacts::hash(bytes);
    conn.execute("UPDATE figures SET extraction_engine='xberg-embedded-image',file_path='one/figures/embedded-1.png',resolver_version=?1",[hash]).unwrap();
    let png = format!("data:image/png;base64,{}", STANDARD.encode(bytes));
    let viz = json!({"items":[{"tool":"paperbanana","status":"completed","image_url":png},{"tool":"paperbanana","status":"completed","image_url":"https://invalid.example/sentinel.png"}]});
    conn.execute(
        "INSERT INTO analysis_results(paper_id,phase,result) VALUES(1,'visualization',?1)",
        [viz.to_string()],
    )
    .unwrap();
    let report = get(&router, 1, StatusCode::OK).await;
    let md = report["markdown"].as_str().unwrap();
    assert_eq!(md.matches(&png).count(), 2);
    assert!(!md.contains("invalid.example"));
    fs::write(path, "changed").unwrap();
    let report = get(&router, 1, StatusCode::OK).await;
    let md = report["markdown"].as_str().unwrap();
    assert_eq!(md.matches(&png).count(), 1);
    assert!(md.contains("그림 설명만 포함"));
}
