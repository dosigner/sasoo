use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use rusqlite::Connection;
use sasoo_backend::{
    http::{ApiState, analysis::AnalysisService, build_router, library::LibraryReader},
    runtime::publish::AnalysisReader,
    storage::{
        db::{DbAccess, open_db},
        migrations::{create_backup, ensure_reading_sessions_schema, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use serde_json::{Value, json};
use std::sync::Arc;
use tempfile::TempDir;
use tower::ServiceExt;

fn setup_router(
    research_areas_json: Option<&str>,
    legacy_screening_json: Option<&str>,
    read_only: bool,
) -> (TempDir, axum::Router) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    let paper_dir = root.join("library").join("paper-8");
    std::fs::create_dir_all(&paper_dir).unwrap();
    let pdf_path = paper_dir.join("paper.pdf");
    let pdf_bytes = b"%PDF-1.4\n%fixture\n%%EOF\n";
    std::fs::write(&pdf_path, pdf_bytes).unwrap();
    let meta = std::fs::metadata(&pdf_path).unwrap();
    let mtime_ns = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    use sha2::Digest;
    let pdf_sha = format!("{:x}", sha2::Sha256::digest(pdf_bytes));
    let full_text = "--- Page 1 ---\n\
         Wavefront Reconstruction with Diffractive Optical Neural Networks\n\
         Nature Photonics 2026\n\
         DOI: 10.1000/optics.2026\n\n\
         Abstract\n\
         We present an all-optical diffractive neural network for wavefront reconstruction at 532 nm wavelength.\n\n\
         1. Introduction\n\
         Phase retrieval from intensity measurements is critical in optical imaging and adaptive optics systems.\n\n\
         Figure 1. Experimental optical setup with spatial light modulator.\n\
         Table 1. Reconstruction RMSE across turbulence strengths.\n\n\
         --- Page 2 ---\n\
         2. Conclusion\n\
         Our method achieves real-time wavefront reconstruction with low alignment sensitivity across broad bandwidths.\n\n\
         References\n\
         [1] J. W. Goodman, Introduction to Fourier Optics, 3rd ed., Roberts and Company Publishers, 2005.\n\
         [2] X. Lin, Y. Rivenson, N. T. Yardimci, M. Veli, Y. Luo, M. Jarrahi, and A. Ozcan, All-optical machine learning using diffractive deep neural networks, Science 361, 1004-1008, 2018.\n";
    let manifest = json!({
        "parser_version": "legacy-v1",
        "pdf_sha256": pdf_sha,
        "pdf_size": meta.len(),
        "pdf_mtime_ns": mtime_ns,
        "full_text": full_text,
    });
    std::fs::write(
        paper_dir.join(".odl_manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.join("library"),
        library_root: root.join("library"),
        library_search_roots: vec![root.join("library")],
        owner_lock_path: root.join("sasoo-runtime-owner.lock"),
    };
    let conn = Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    conn.execute(
        "INSERT INTO papers(id,title,folder_name,authors,status) VALUES(8,'Wavefront Reconstruction','paper-8','Kim et al.','completed')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('ai_provider','gemini')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('gemini_model','gemini-helium')",
        [],
    )
    .unwrap();
    if let Some(areas) = research_areas_json {
        conn.execute(
            "INSERT INTO settings(key,value) VALUES('research_areas',?1)",
            [areas],
        )
        .unwrap();
    }
    if let Some(screening) = legacy_screening_json {
        conn.execute(
            "INSERT INTO analysis_results(id,paper_id,phase,result,cost_usd,created_at) VALUES(1,8,'screening',?1,0.01,'2026-12-30')",
            [screening],
        )
        .unwrap();
    }
    drop(conn);

    let reader = if read_only {
        LibraryReader::open(&root).unwrap()
    } else {
        let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
        let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
        migrate_owned_db(&db, &backup).unwrap();
        ensure_reading_sessions_schema(&db).unwrap();
        let artifacts = root.join("artifacts");
        std::fs::create_dir_all(artifacts.join("results")).unwrap();
        let ro_db = open_db(&paths, DbAccess::ReadOnly).unwrap();
        let analysis_reader = AnalysisReader::open(ro_db, artifacts).unwrap();
        let service = Arc::new(
            AnalysisService::new(
                db,
                analysis_reader,
                Arc::new(|_| Err(sasoo_backend::error::SasooError::Forbidden("test".into()))),
            )
            .unwrap(),
        );
        LibraryReader::with_runtime(&root, service).unwrap()
    };

    let state = ApiState {
        api_token: Some("tok".into()),
        shutdown_token: None,
        production: false,
        library_path: root.join("library"),
        shutdown_signal: None,
        library: Some(Arc::new(reader)),
        paper_service: None,
        #[cfg(feature = "pdf-xberg-native")]
        pdf_candidate: None,
    };
    (dir, build_router(state))
}

async fn send(
    router: &axum::Router,
    method: &str,
    path: &str,
    owner: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("Authorization", "Bearer tok");
    if let Some(o) = owner {
        req = req.header("x-sasoo-owner", o);
    }
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&v).unwrap())
        }
        None => Body::empty(),
    };
    let resp = router
        .clone()
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes)}));
    (status, json)
}

#[tokio::test]
async fn local_skim_returns_zero_cost_structure_familiarity_and_active_model() {
    // 1. Unfamiliar profile (bio_medical) on an optics paper => recommends Quick Check (Q1: B).
    let (_dir_u, router_u) = setup_router(Some(r#"["bio_medical"]"#), None, false);
    let (status, skim) = send(&router_u, "GET", "/api/papers/8/skim", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(skim["paper_id"], 8);
    assert_eq!(skim["active_model"]["model"], "gemini-helium");
    assert_eq!(skim["active_model"]["display_name"], "Gemini Helium");
    assert_eq!(skim["active_model"]["profile_key"], "gemini:gemini-helium");
    assert_eq!(skim["familiarity"]["familiarity"], "unfamiliar");
    assert_eq!(skim["familiarity"]["recommended_quick_check"], true);
    assert_eq!(skim["source_index"]["coverage"]["text_deficient"], false);
    assert_eq!(skim["source_index"]["coverage"]["reference_count"], 2);
    assert!(
        !skim["source_index"]["figure_captions"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 2. Familiar profile (optics_photonics) => direct analysis default (Q1: B).
    let (_dir_f, router_f) = setup_router(Some(r#"["optics_photonics"]"#), None, true);
    let (status_f, skim_f) = send(&router_f, "GET", "/api/papers/8/skim", None, None).await;
    assert_eq!(status_f, StatusCode::OK);
    assert_eq!(skim_f["familiarity"]["familiarity"], "familiar");
    assert_eq!(skim_f["familiarity"]["recommended_quick_check"], false);

    // Read-only library allows GET skim but blocks POST session creation with 403.
    let (ro_status, _) = send(
        &router_f,
        "POST",
        "/api/papers/8/reading-sessions",
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(ro_status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn session_lifecycle_bootstrap_screen_override_idempotency_conflict_and_owner_isolation() {
    let legacy_screening = json!({
        "domain": "optics",
        "paper_type": "article",
        "is_experimental": true,
        "methodology": "experimental optical wavefront reconstruction",
        "key_topics": ["Wavefront Reconstruction", "Diffractive Neural Network"],
        "summary": "All-optical diffractive neural network for real-time wavefront reconstruction."
    })
    .to_string();
    let (_dir, router) = setup_router(Some(r#"["bio_medical"]"#), Some(&legacy_screening), false);

    // Create session with idempotency + bootstrap from existing v1.4.0 screening result (0 extra calls).
    let (status, created) = send(
        &router,
        "POST",
        "/api/papers/8/reading-sessions",
        Some("owner-a"),
        Some(json!({
            "request_id": "req-create-1",
            "bootstrap_from_legacy_screening": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sid = created["session"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(created["session"]["state"], "screened");
    assert_eq!(created["session"]["revision"], 2);
    assert_eq!(
        created["session"]["provider_profile"],
        "gemini:gemini-helium"
    );
    assert_eq!(
        created["effective_classification"]["research_type"],
        "original"
    );
    assert_eq!(created["effective_classification"]["overridden"], false);

    // Duplicate create request_id replays same session cleanly.
    let (replay_status, replayed) = send(
        &router,
        "POST",
        "/api/papers/8/reading-sessions",
        Some("owner-a"),
        Some(json!({
            "request_id": "req-create-1",
            "bootstrap_from_legacy_screening": true
        })),
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK);
    assert_eq!(replayed["session"]["session_id"], sid);

    // Cross-owner GET is forbidden (403).
    let (x_status, _) = send(
        &router,
        "GET",
        &format!("/api/reading-sessions/{sid}"),
        Some("owner-b"),
        None,
    )
    .await;
    assert_eq!(x_status, StatusCode::FORBIDDEN);

    // Invalid empty override returns 422.
    let (bad_status, _) = send(
        &router,
        "POST",
        &format!("/api/reading-sessions/{sid}/override"),
        Some("owner-a"),
        Some(json!({
            "request_id": "req-ov-empty",
            "expected_revision": 2
        })),
    )
    .await;
    assert_eq!(bad_status, StatusCode::UNPROCESSABLE_ENTITY);

    // Valid override preserves original classification and marks overridden + plan_invalidated.
    let (ov_status, overridden) = send(
        &router,
        "POST",
        &format!("/api/reading-sessions/{sid}/override"),
        Some("owner-a"),
        Some(json!({
            "request_id": "req-ov-1",
            "expected_revision": 2,
            "research_type": "review",
            "publication_format": "conference_short",
            "reason": "Actually a short conference survey"
        })),
    )
    .await;
    assert_eq!(ov_status, StatusCode::OK);
    assert_eq!(overridden["session"]["revision"], 3);
    assert_eq!(
        overridden["effective_classification"]["research_type"],
        "review"
    );
    assert_eq!(
        overridden["effective_classification"]["publication_format"],
        "conference_short"
    );
    assert_eq!(
        overridden["effective_classification"]["legacy_paper_type"],
        "review"
    );
    assert_eq!(overridden["effective_classification"]["overridden"], true);
    assert_eq!(
        overridden["effective_classification"]["plan_invalidated"],
        true
    );
    // Original profile_json stays preserved inside paper_profile.research_type.value.
    assert_eq!(
        overridden["paper_profile"]["research_type"]["value"],
        "original"
    );

    // Stale expected_revision (2 instead of 3) returns 409 Conflict.
    let (stale_status, _) = send(
        &router,
        "POST",
        &format!("/api/reading-sessions/{sid}/override"),
        Some("owner-a"),
        Some(json!({
            "request_id": "req-ov-stale",
            "expected_revision": 2,
            "research_type": "tutorial"
        })),
    )
    .await;
    assert_eq!(stale_status, StatusCode::CONFLICT);

    // Cancel succeeds idempotently.
    let (cancel_status, cancelled) = send(
        &router,
        "POST",
        &format!("/api/reading-sessions/{sid}/cancel"),
        Some("owner-a"),
        Some(json!({
            "request_id": "req-cancel-1",
            "expected_revision": 3
        })),
    )
    .await;
    assert_eq!(cancel_status, StatusCode::OK);
    assert_eq!(cancelled["session"]["state"], "cancelled");
}
