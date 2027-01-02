use super::*;
use crate::{
    http::analysis::AnalysisService,
    runtime::publish::AnalysisReader,
    storage::{
        credentials::{CredentialRepository, KeyStoreFailure},
        db::{DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
};
use std::{fs, sync::Mutex};
use tempfile::TempDir;

#[derive(Default)]
struct MemoryKeys(Mutex<Option<SecretString>>);

impl KeyStore for MemoryKeys {
    fn get_key(&self) -> std::result::Result<Option<SecretString>, KeyStoreFailure> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set_key(&self, key: &SecretString) -> std::result::Result<(), KeyStoreFailure> {
        *self.0.lock().unwrap() = Some(key.clone());
        Ok(())
    }
}

struct Locked;
impl KeyStore for Locked {
    fn get_key(&self) -> std::result::Result<Option<SecretString>, KeyStoreFailure> {
        Err(KeyStoreFailure::Locked)
    }
    fn set_key(&self, _: &SecretString) -> std::result::Result<(), KeyStoreFailure> {
        panic!("must never replace a locked key")
    }
}

fn fixture() -> (TempDir, LibraryReader) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        b"synthetic-only\n",
    )
    .unwrap();
    fs::create_dir(root.join("library")).unwrap();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    rusqlite::Connection::open(&paths.db_path)
        .unwrap()
        .execute_batch(include_str!("../fixtures/legacy/schema.sql"))
        .unwrap();
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    migrate_owned_db(&db, &create_backup(&db, &root.join("backup.db")).unwrap()).unwrap();
    fs::create_dir_all(root.join("analysis-artifacts/results")).unwrap();
    let reader = AnalysisReader::open(
        open_db(&paths, DbAccess::ReadOnly).unwrap(),
        root.join("analysis-artifacts"),
    )
    .unwrap();
    let runtime =
        AnalysisService::new(db, reader, Arc::new(|_| panic!("No analysis expected"))).unwrap();
    let reader = LibraryReader::with_runtime(&root, Arc::new(runtime))
        .unwrap()
        .with_upload();
    (dir, reader)
}

fn put(reader: &LibraryReader, keys: Arc<dyn KeyStore>, body: Value) -> Result<Value> {
    settings(
        &reader.db,
        &reader.root,
        Some(serde_json::from_value(body).unwrap()),
        keys,
    )
}

#[test]
fn encrypted_key_replacement_mask_clear_and_profile_share_one_revision() {
    let (_dir, reader) = fixture();
    let keys = Arc::new(MemoryKeys::default());
    let initial=put(&reader,keys.clone(),json!({"ai_provider":"gemini","openai_api_key":"synthetic-long-credential","settings_revision":0,"credential_epochs":{"openai":0},"research_areas":["광학","ML","EE","ignored"],"research_role":"student","agent_overrides":{"photon":{"visual":"caption"}}})).unwrap();
    assert_eq!(initial["settings_revision"], 1);
    assert_eq!(initial["credential_epochs"]["openai"], 1);
    assert_eq!(initial["research_areas"], json!(["광학", "ML", "EE"]));
    assert_eq!(initial["agent_overrides"]["photon"]["visual"], "caption");
    assert_eq!(initial["active_provider"], "openai");
    assert_eq!(initial["image_provider"], "gemini");
    assert_eq!(initial["switched_to"], "openai");
    assert!(!initial.to_string().contains("synthetic-long-credential"));
    let saved = Snapshot::load(&reader.db).unwrap();
    assert!(saved.rows["openai_api_key"].starts_with("enc:v1:"));
    let masked = put(
        &reader,
        keys.clone(),
        json!({"openai_api_key":initial["openai_api_key"]}),
    )
    .unwrap();
    assert_eq!(masked["settings_revision"], 1);
    let changed = put(
        &reader,
        keys.clone(),
        json!({"openai_api_key":"short","settings_revision":1}),
    )
    .unwrap();
    assert_eq!(changed["openai_api_key"], "***");
    assert_eq!(changed["credential_epochs"]["openai"], 2);
    let ignored = put(&reader, keys.clone(), json!({"openai_api_key":"***"})).unwrap();
    assert_eq!(ignored["credential_epochs"]["openai"], 2);
    let claude = put(
        &reader,
        keys.clone(),
        json!({"ai_provider":"anthropic","anthropic_api_key":"synthetic-claude-credential","credential_epochs":{"anthropic":0}}),
    )
    .unwrap();
    assert_eq!(claude["active_provider"], "anthropic");
    assert_eq!(claude["image_provider"], "gemini");
    assert_eq!(claude["credential_epochs"]["anthropic"], 1);
    assert!(!claude.to_string().contains("synthetic-claude-credential"));
    put(&reader, keys.clone(), json!({"anthropic_api_key":""})).unwrap();
    let cleared = put(
        &reader,
        keys,
        json!({"openai_api_key":"","credential_epochs":{"openai":2}}),
    )
    .unwrap();
    assert_eq!(cleared["openai_api_key"], "");
    assert_eq!(cleared["credential_epochs"]["openai"], 3);
    assert!(cleared["active_provider"].is_null());
    assert_eq!(
        Snapshot::load(&reader.db).unwrap().rows["openai_api_key"],
        ""
    );
}

#[test]
fn stale_and_locked_edits_do_not_partially_commit() {
    let (_dir, reader) = fixture();
    let keys = Arc::new(MemoryKeys::default());
    let stale = Snapshot::load(&reader.db).unwrap();
    put(
        &reader,
        keys.clone(),
        json!({"theme":"dark","openai_api_key":"fake"}),
    )
    .unwrap();
    assert!(matches!(
        stale.commit_batch(vec![], BTreeMap::from([("theme".into(), "light".into())])),
        Err(SasooError::Conflict(_))
    ));
    for patch in [
        json!({"settings_revision":0,"theme":"light"}),
        json!({"credential_epochs":{"openai":0},"openai_api_key":"","theme":"light"}),
    ] {
        assert!(matches!(
            put(&reader, keys.clone(), patch),
            Err(SasooError::Conflict(_))
        ));
    }
    assert!(matches!(
        put(
            &reader,
            Arc::new(Locked),
            json!({"theme":"light","openai_api_key":"fake2"})
        ),
        Err(SasooError::CredentialUnavailable(_))
    ));
    assert!(
        put(
            &reader,
            keys,
            json!({"theme":"light","agent_overrides":{"photon":{"screening":"invalid"}}})
        )
        .is_err()
    );
    let saved = Snapshot::load(&reader.db).unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.rows["theme"], "dark");
    assert_eq!(saved.epochs[0].1.0, 1);
}

#[tokio::test]
async fn settings_http_ignores_replay_credentials_and_rejects_library_redirect() {
    let (_dir, reader) = fixture();
    reader
        .db
        .blocking_call(|conn| {
            conn.execute_batch(
                "INSERT INTO settings(key,value) VALUES('openai_api_key','enc:v1:synthetic');",
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    use tower::ServiceExt;
    let mut cost = Request::builder()
        .uri("/api/settings/cost")
        .body(Body::empty())
        .unwrap();
    assert!(
        dispatch(&reader, "/api/settings/cost", &mut cost)
            .await
            .is_none()
    );
    let router = crate::http::build_router(crate::http::ApiState {
        api_token: None,
        shutdown_token: None,
        production: false,
        library_path: reader.root.join("library"),
        shutdown_signal: None,
        library: Some(Arc::new(reader)),
        paper_service: None,
        pdf_candidate: None,
    });
    for (method, body, status) in [
        ("GET", json!({}), 200),
        (
            "PUT",
            json!({"research_context":"optics","auto_analyze":true}),
            200,
        ),
        (
            "PUT",
            json!({"library_path":"/outside","theme":"dark"}),
            400,
        ),
        ("PUT", json!({"ai_provider":"invalid"}), 422),
        (
            "PUT",
            json!({"settings_revision":0,"research_context":"stale"}),
            409,
        ),
        ("PUT", json!({}), 400),
        ("GET", json!({}), 200),
    ] {
        let req = Request::builder()
            .method(method)
            .uri("/api/settings")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status().as_u16(), status);
        let bytes = to_bytes(response.into_body(), 100_000).await.unwrap();
        let dto: Value = serde_json::from_slice(&bytes).unwrap();
        if status == 200 {
            assert_eq!(dto["backend_mode"], "rust-development");
            assert_eq!(dto["generation_supported"], true);
            assert_eq!(dto["interactive_supported"], true);
            assert!(dto["active_provider"].is_null());
            assert_eq!(dto["openai_api_key"], "");
            assert_eq!(dto["openai_key_unreadable"], false);
            assert_eq!(dto["theme"], "light");
            if dto["settings_revision"] == 1 {
                assert_eq!(dto["research_context"], "optics");
                assert_eq!(dto["auto_analyze"], true);
            }
        }
    }
}

#[test]
fn auto_analysis_uses_the_legacy_default_and_respects_opt_out() {
    let (_dir, reader) = fixture();
    let keys = Arc::new(MemoryKeys::default());
    let read = || settings(&reader.db, &reader.root, None, keys.clone()).unwrap();
    assert_eq!(read()["auto_analyze"], true);
    assert!(
        !Snapshot::load(&reader.db)
            .unwrap()
            .rows
            .contains_key("auto_analyze")
    );
    let changed = put(&reader, keys.clone(), json!({"auto_analyze":false})).unwrap();
    assert_eq!(changed["auto_analyze"], false);
    put(&reader, keys.clone(), json!({"theme":"dark"})).unwrap();
    assert_eq!(read()["auto_analyze"], false);
}
