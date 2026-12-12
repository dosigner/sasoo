#![cfg(feature = "pdf-xberg-native")]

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
        db::{Db, DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use serde_json::{Value, json};
use std::{fs, sync::Arc};
use tower::ServiceExt;

fn app(paths: &RuntimePaths, owner: Db) -> Router {
    let root = &paths.app_data_root;
    let reader =
        AnalysisReader::open(open_db(paths, DbAccess::ReadOnly).unwrap(), root.clone()).unwrap();
    let service = Arc::new(
        AnalysisService::new(owner, reader, Arc::new(|_| panic!("No provider requests"))).unwrap(),
    );
    let library = LibraryReader::with_runtime(root, service.clone())
        .unwrap()
        .with_upload();
    build_analysis_router(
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
    )
}

async fn request(app: &Router, method: &str, id: i64, status: StatusCode) -> Value {
    let req = Request::builder()
        .method(method)
        .uri(format!("/api/analysis/{id}/experiment-plan"))
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let actual = res.status();
    let value: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(actual, status, "{value}");
    value
}

fn setup() -> (tempfile::TempDir, RuntimePaths, rusqlite::Connection, Db) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    fs::create_dir(root.join("library")).unwrap();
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
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    conn.execute_batch(
        "INSERT INTO papers(id,title,folder_name) VALUES(1,'Test','one'),(2,'Other','two');",
    )
    .unwrap();
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    migrate_owned_db(
        &db,
        &create_backup(&db, &root.join("backup.sqlite")).unwrap(),
    )
    .unwrap();
    (dir, paths, conn, db)
}

#[tokio::test]
async fn generates_latest_recipe_reopens_and_keeps_failures_out_of_history() {
    let (_dir, paths, conn, db) = setup();
    let router = app(&paths, db.clone());
    let missing = request(&router, "GET", 1, StatusCode::NOT_FOUND).await;
    assert_eq!(
        missing["detail"],
        "No experiment plan found for paper 1. Generate one first."
    );
    request(&router, "POST", 7, StatusCode::NOT_FOUND).await;
    request(&router, "POST", 1, StatusCode::BAD_REQUEST).await;
    for recipe in [
        json!({"steps":["old"]}),
        json!({"title":"최신","steps":["확인","기록"],"equipment":["센서"],"materials":["시편"],
        "estimated_total_time":"20 min","estimated_difficulty":"moderate",
        "parameters":[{"name":"A","value":"10","unit":"mm","source_tag":"inferred"}],"missing_info":["기준값"],"safety_notes":"주의"}),
    ] {
        conn.execute("INSERT INTO analysis_results(paper_id,phase,result,created_at) VALUES(1,'recipe',?1,'2026-01-01')",[recipe.to_string()]).unwrap();
    }
    let plan = request(&router, "POST", 1, StatusCode::OK).await;
    assert_eq!(plan["model_used"], "local-recipe-v1");
    assert_eq!(plan["cost_usd"], 0.0);
    assert_eq!(plan["content"]["title"], "최신");
    assert_eq!(plan["content"]["procedure_steps"][1]["description"], "기록");
    assert_eq!(plan["content"]["procedure_steps"][1]["duration"], "");
    assert_eq!(plan["content"]["estimated_total_time"], "20 min");
    assert_eq!(plan["content"]["estimated_difficulty"], "moderate");
    assert_eq!(
        plan["content"]["equipment_checklist"][0],
        json!({"name":"센서","specification":""})
    );
    assert_eq!(
        plan["content"]["materials_checklist"][0],
        json!({"name":"시편","purity":"","supplier":"","quantity":""})
    );
    assert_eq!(plan["content"]["warnings"][1]["type"], "safety");
    assert_eq!(plan["content"]["mentor_comments"][1], "[추정] A = 10 mm");
    assert_eq!(
        plan["content"]["provenance"]["source"]["analysis_result_id"],
        2
    );
    let newer = request(&router, "POST", 1, StatusCode::OK).await;
    assert_ne!(newer["id"], plan["id"]);
    drop(router);
    conn.execute_batch("UPDATE experiment_plans SET created_at='2026-01-01';
        INSERT INTO analysis_results(paper_id,phase,result,created_at) VALUES(1,'recipe','{}','2026-01-02');
        INSERT INTO experiment_plans(paper_id,content) VALUES(2,'broken');").unwrap();
    let reopened = app(&paths, db.owner_peer().unwrap());
    request(&reopened, "POST", 1, StatusCode::BAD_REQUEST).await;
    let saved = request(&reopened, "GET", 1, StatusCode::OK).await;
    assert_eq!(saved["created_at"], "2026-01-01");
    assert_eq!(saved["id"], newer["id"]);
    assert_eq!(saved["content"], newer["content"]);
    assert_eq!(
        request(&reopened, "GET", 2, StatusCode::OK).await["content"],
        json!({"raw":"broken"})
    );
}

#[tokio::test]
async fn uses_only_the_current_verified_recipe() {
    let (_dir, paths, conn, db) = setup();
    let router = app(&paths, db);
    conn.execute_batch(r#"INSERT INTO analysis_results(paper_id,phase,result) VALUES(1,'recipe','{"steps":["stale"]}');
        INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id)
        VALUES(1,1,zeroblob(32),'run');
        INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,
          config_bytes,config_hash,settings_revision,state,current_attempt_id,generation,created_at_ms)
        VALUES('run',1,1,zeroblob(32),'test',zeroblob(1),zeroblob(32),0,'partial','attempt',1,1);"#).unwrap();
    request(&router, "POST", 1, StatusCode::BAD_REQUEST).await;

    let version = uuid::Uuid::new_v4().to_string();
    let path = format!("results/{version}.json");
    let row = json!({"result":json!({"steps":["current"]}).to_string()}).to_string();
    let hash = sasoo_backend::analysis::stage::sha256_hex(row.as_bytes());
    fs::write(paths.app_data_root.join(&path), row).unwrap();
    conn.execute(
        r#"INSERT INTO runtime_artifact_versions(version_id,paper_id,execution_id,attempt_id,
        resource_key,artifact_sha256,relative_path,state,metadata_json,created_at_ms)
        VALUES(?1,1,'run','attempt','analysis/recipe',?2,?3,'ready',
        '{"generation":1,"publication":"checkpoint","verdict":"Valid"}',1)"#,
        [&version, &hash, &path],
    )
    .unwrap();
    let plan = request(&router, "POST", 1, StatusCode::OK).await;
    assert_eq!(plan["content"]["estimated_total_time"], "");
    assert_eq!(plan["content"]["estimated_difficulty"], "");
    assert_eq!(
        plan["content"]["procedure_steps"][0]["description"],
        "current"
    );
    assert_eq!(
        plan["content"]["provenance"]["source"]["execution_id"],
        "run"
    );
    conn.execute("UPDATE runtime_executions SET state='running'", [])
        .unwrap();
    request(&router, "POST", 1, StatusCode::CONFLICT).await;
    conn.execute("UPDATE runtime_executions SET state='partial'", [])
        .unwrap();
    fs::write(paths.app_data_root.join(path), "changed").unwrap();
    request(&router, "POST", 1, StatusCode::SERVICE_UNAVAILABLE).await;
    assert_eq!(
        request(&router, "GET", 1, StatusCode::OK).await["id"],
        plan["id"]
    );
}
