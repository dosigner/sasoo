//! Contract tests for wiring persisted settings (`openai_model`, `gemini_model`,
//! `ai_provider`, `image_provider`) through the role registry into frozen
//! `ConfigSnapshot`s and real analysis stage wire requests.
use sasoo_backend::{
    analysis::{
        config::{ConfigInput, FrozenAgent, PdfIdentity, resolve_config},
        graph::{AnalysisPhase, PhaseExecutor, ProviderGateway, RunContext, StageInput},
        model_registry::{
            ALL_ROLES, CORE_ANALYSIS_ROLES, ModelSettings, apply_role_registry, resolve_role,
            resolve_role_for_provider,
        },
        screening::ScreeningExecutor,
    },
    error::Result,
    http::settings::{
        DEFAULT_GEMINI_IMAGE_MODEL, DEFAULT_GEMINI_MODEL, DEFAULT_OPENAI_MODEL, SecretDisplay,
        SettingsPatch, SettingsService, settings_from_rows,
    },
    pdf::{DocumentArtifact, EngineIdentity},
    providers::{
        gemini,
        transport::BoxFuture,
        types::{NewRequestSpec, ProviderOutcome},
    },
    storage::{
        credentials::{CredentialManager, KeyStore, KeyStoreFailure},
        db::{DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::{Platform, RuntimePaths},
    },
    types::{
        AttemptId, CommitScope, ExecutionId, Generation, KeyEpoch, LocalRequestId, PaperId,
        ProviderId, SecretRef,
    },
};
use secrecy::SecretString;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn base_config_input(provider: ProviderId) -> ConfigInput {
    let agent = "# photon\nfixture".to_owned();
    let hash = Sha256::digest(agent.as_bytes()).into();
    ConfigInput {
        schema_version: 1,
        provider_roles: BTreeMap::new(),
        models: BTreeMap::new(),
        efforts: BTreeMap::new(),
        prompt_schema_hashes: BTreeMap::from([("stage_schemas_rs".into(), [1; 32])]),
        raw_agent_hash: None,
        frozen_agent_catalog: vec![FrozenAgent {
            name: "photon".into(),
            enabled: true,
            keywords: vec!["optics".into()],
            raw_md: agent,
            sha256: hash,
        }],
        agent_selection_policy_version: "v1".into(),
        profile: json!({}),
        focus: json!({}),
        pdf_identity: PdfIdentity {
            source_sha256: [7; 32],
            engine: "fixture".into(),
            engine_revision: "v1".into(),
            options_hash: [8; 32],
        },
        limits: BTreeMap::from([("single_attempt".into(), 1)]),
        cache_version: "v1".into(),
        secret_refs: vec![SecretRef {
            provider,
            epoch: KeyEpoch(0),
        }],
    }
}

#[derive(Default)]
struct TestKeyStore(Mutex<Option<SecretString>>);

impl KeyStore for TestKeyStore {
    fn get_key(&self) -> std::result::Result<Option<SecretString>, KeyStoreFailure> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set_key(&self, key: &SecretString) -> std::result::Result<(), KeyStoreFailure> {
        *self.0.lock().unwrap() = Some(key.clone());
        Ok(())
    }
}

fn settings_service() -> (TempDir, SettingsService) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        "synthetic-only\n",
    )
    .unwrap();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.join("library"),
        library_root: root.join("library"),
        library_search_roots: vec![root.join("library")],
        owner_lock_path: root.join("owner.lock"),
    };
    let conn = rusqlite::Connection::open(&paths.db_path).unwrap();
    conn.execute_batch(include_str!("fixtures/legacy/schema.sql"))
        .unwrap();
    drop(conn);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("before.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let credentials = Arc::new(CredentialManager::for_db(
        Arc::new(TestKeyStore::default()),
        db.clone(),
        &root,
    ));
    let service = SettingsService {
        db,
        credentials,
        library_setting_key: "library_path_darwin".into(),
        default_library: root.join("library").to_string_lossy().into_owned(),
        home: root,
        platform: Platform::MacOs,
    };
    (dir, service)
}

#[test]
fn defaults_stored_settings_and_role_selection_cover_text_and_image_roles() {
    let default_settings = ModelSettings::from_stored_rows(&BTreeMap::new()).unwrap();
    assert_eq!(default_settings.ai_provider, ProviderId::OpenAi);
    assert_eq!(default_settings.openai_model, DEFAULT_OPENAI_MODEL);
    assert_eq!(default_settings.gemini_model, DEFAULT_GEMINI_MODEL);

    let helium =
        ModelSettings::from_stored_rows(&BTreeMap::from([("ai_provider".into(), "gemini".into())]))
            .unwrap();
    for (role, level) in [
        ("naming", "minimal"),
        ("screening", "low"),
        ("citation", "low"),
        ("recipe", "medium"),
        ("chat", "medium"),
        ("visual", "high"),
        ("deep_dive", "high"),
        ("synthesis", "high"),
    ] {
        let choice = resolve_role(role, &helium).unwrap();
        assert_eq!(choice.model, "gemini-helium");
        assert_eq!(choice.effort.as_deref(), Some(level));
    }
    assert_eq!(
        resolve_role("image", &helium).unwrap().model,
        DEFAULT_GEMINI_IMAGE_MODEL
    );

    // Explicit Gemini hydrogen settings: text roles use hydrogen with low/medium/high (never minimal), image uses nano-banana-3.
    let gemini_hydrogen = ModelSettings::from_stored_rows(&BTreeMap::from([
        ("gemini_model".into(), "gemini-4-hydrogen".into()),
        ("ai_provider".into(), "gemini".into()),
        ("image_provider".into(), "gemini".into()),
    ]))
    .unwrap();
    assert_eq!(
        resolve_role("screening", &gemini_hydrogen).unwrap().model,
        "gemini-4-hydrogen"
    );
    assert_eq!(
        resolve_role("screening", &gemini_hydrogen)
            .unwrap()
            .effort
            .as_deref(),
        Some("low")
    );
    assert_eq!(
        resolve_role("naming", &gemini_hydrogen)
            .unwrap()
            .effort
            .as_deref(),
        Some("low")
    );
    assert_eq!(
        resolve_role("recipe", &gemini_hydrogen)
            .unwrap()
            .effort
            .as_deref(),
        Some("medium")
    );
    assert_eq!(
        resolve_role("deep_dive", &gemini_hydrogen)
            .unwrap()
            .effort
            .as_deref(),
        Some("high")
    );
    assert_eq!(resolve_role("chat", &gemini_hydrogen).unwrap().effort, None);
    let image_choice = resolve_role("image", &gemini_hydrogen).unwrap();
    assert_eq!(image_choice.provider, ProviderId::Gemini);
    assert_eq!(image_choice.model, DEFAULT_GEMINI_IMAGE_MODEL);
    assert_eq!(image_choice.effort, None);

    // Every Gemini role resolves cleanly without using `minimal` on Gemini 4 text models.
    for role in ALL_ROLES {
        let choice = resolve_role(role, &gemini_hydrogen).unwrap();
        if role != "image" {
            assert_eq!(choice.model, "gemini-4-hydrogen", "{role}");
            assert_ne!(choice.effort.as_deref(), Some("minimal"), "{role}");
        }
    }

    // Switching stored settings to gemini-4-neon and gpt-6.1-terra propagates to every role.
    let upgraded = ModelSettings::from_stored_rows(&BTreeMap::from([
        ("ai_provider".into(), "gemini".into()),
        ("image_provider".into(), "gemini".into()),
        ("gemini_model".into(), "gemini-4-neon".into()),
        ("openai_model".into(), "gpt-6.1-terra".into()),
    ]))
    .unwrap();
    assert_eq!(
        resolve_role("screening", &upgraded).unwrap().model,
        "gemini-4-neon"
    );
    assert_eq!(
        resolve_role("deep_dive", &upgraded).unwrap().model,
        "gemini-4-neon"
    );
    assert_eq!(
        resolve_role("image", &upgraded).unwrap().model,
        "gemini-nano-banana-3"
    );
    let terra_dd = resolve_role_for_provider("deep_dive", ProviderId::OpenAi, &upgraded).unwrap();
    assert_eq!(terra_dd.model, "gpt-6.1-terra");
    assert_eq!(terra_dd.effort.as_deref(), Some("xhigh"));
}

#[test]
fn retired_stored_models_fall_back_to_defaults_so_an_upgrade_keeps_working() {
    for (key, value) in [
        ("gemini_model", "gemini-3-flash-preview"), // Saved by v0.6.7 at every start.
        ("gemini_model", "gemini-2.5-flash"),
        ("gemini_model", "gemini-3.8-flash"),
        ("openai_model", "gpt-5.6-luna"),
    ] {
        let rows = BTreeMap::from([(key.into(), value.into())]);
        assert_eq!(
            ModelSettings::from_stored_rows(&rows).unwrap(),
            ModelSettings::default(),
            "{key}={value}"
        );
        let dto = settings_from_rows(&rows, "/library", SecretDisplay::default()).unwrap();
        assert_eq!(dto.openai_model, DEFAULT_OPENAI_MODEL, "{key}={value}");
        assert_eq!(dto.gemini_model, DEFAULT_GEMINI_MODEL, "{key}={value}");
    }
}

#[test]
fn invalid_stored_provider_and_invalid_thinking_levels_are_rejected_at_settings_and_snapshot() {
    let rows = BTreeMap::from([("ai_provider".into(), "anthropic".into())]);
    assert!(ModelSettings::from_stored_rows(&rows).is_err());

    // ConfigSnapshot rejects Gemini 4 text with `minimal`, and Nano Banana 3 with `low` or `xhigh`.
    let mut cfg = base_config_input(ProviderId::Gemini);
    let gemini_settings = ModelSettings::new(
        ProviderId::Gemini,
        ProviderId::Gemini,
        "gpt-6-luna",
        "gemini-4-hydrogen",
    )
    .unwrap();
    apply_role_registry(&mut cfg, &["screening", "image"], &gemini_settings).unwrap();
    assert!(resolve_config(&cfg).is_ok());

    let mut bad_g4 = cfg.clone();
    bad_g4
        .efforts
        .insert("screening".into(), Some("minimal".into()));
    assert!(resolve_config(&bad_g4).is_err());

    let mut bad_img_low = cfg.clone();
    bad_img_low
        .efforts
        .insert("image".into(), Some("low".into()));
    assert!(resolve_config(&bad_img_low).is_err());

    let mut bad_img_xhigh = cfg.clone();
    bad_img_xhigh
        .efforts
        .insert("image".into(), Some("xhigh".into()));
    assert!(resolve_config(&bad_img_xhigh).is_err());

    for valid_img in ["minimal", "medium", "high"] {
        let mut ok_img = cfg.clone();
        ok_img
            .efforts
            .insert("image".into(), Some(valid_img.into()));
        assert!(resolve_config(&ok_img).is_ok(), "{valid_img}");
    }

    // Cross-provider model mismatch rejected.
    let mut cross = cfg.clone();
    cross.models.insert("screening".into(), "gpt-6-luna".into());
    assert!(resolve_config(&cross).is_err());
}

#[tokio::test]
async fn persisted_settings_flow_into_frozen_snapshot_rerun_consistency_and_stage_wire_request() {
    let (_dir, service) = settings_service();
    service
        .update_settings(
            SettingsPatch {
                ai_provider: Some("gemini".into()),
                gemini_model: Some("gemini-4-neon".into()),
                ..Default::default()
            },
            &[],
            |_| unreachable!(),
        )
        .unwrap();

    let model_settings = service.resolve_model_settings().unwrap();
    assert_eq!(model_settings.ai_provider, ProviderId::Gemini);
    assert_eq!(model_settings.gemini_model, "gemini-4-neon");

    let mut input1 = base_config_input(ProviderId::Gemini);
    apply_role_registry(&mut input1, &CORE_ANALYSIS_ROLES, &model_settings).unwrap();
    let frozen1 = resolve_config(&input1).unwrap();

    // Rerun with identical persisted settings yields byte-identical canonical snapshot & SHA-256.
    let rerun_settings = service.resolve_model_settings().unwrap();
    let mut input_rerun = base_config_input(ProviderId::Gemini);
    apply_role_registry(&mut input_rerun, &CORE_ANALYSIS_ROLES, &rerun_settings).unwrap();
    let frozen_rerun = resolve_config(&input_rerun).unwrap();
    assert_eq!(frozen1.canonical_bytes(), frozen_rerun.canonical_bytes());
    assert_eq!(frozen1.sha256(), frozen_rerun.sha256());

    // Mutating settings in SQLite afterwards does NOT mutate the already-frozen snapshot,
    // while a fresh run resolves the updated model and produces a distinct config hash.
    service
        .update_settings(
            SettingsPatch {
                gemini_model: Some("gemini-4-hydrogen".into()),
                ..Default::default()
            },
            &[],
            |_| unreachable!(),
        )
        .unwrap();
    assert_eq!(frozen1.snapshot().models["screening"], "gemini-4-neon");
    let updated_settings = service.resolve_model_settings().unwrap();
    let mut input2 = base_config_input(ProviderId::Gemini);
    apply_role_registry(&mut input2, &CORE_ANALYSIS_ROLES, &updated_settings).unwrap();
    let frozen2 = resolve_config(&input2).unwrap();
    assert_eq!(frozen2.snapshot().models["screening"], "gemini-4-hydrogen");
    assert_ne!(frozen1.sha256(), frozen2.sha256());

    // Execute real ScreeningExecutor against `frozen1` and inspect the actual Gemini wire request!
    struct CaptureGateway {
        scope: CommitScope,
        captured: Mutex<Vec<Value>>,
    }
    impl ProviderGateway for CaptureGateway {
        fn scope(&self) -> CommitScope {
            self.scope.clone()
        }
        fn call(
            &self,
            spec: NewRequestSpec,
        ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
            Box::pin(async move {
                let req = gemini::build_request(&spec, "fixture-key")?;
                assert_eq!(req.url, gemini::INTERACTIONS_URL);
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                self.captured.lock().unwrap().push(body);
                let screening_payload = json!({
                    "domain": "optics",
                    "agent_recommended": "photon",
                    "relevance_score": 0.9,
                    "recipe_applicable": true,
                    "deep_dive_applicable": true,
                    "applicability_reason": "experimental optics",
                    "key_topics": ["FSO", "AO"],
                    "methodology_type": "experimental",
                    "paper_type": "article",
                    "summary": "요약입니다.",
                    "is_experimental": true,
                    "has_figures": true,
                    "estimated_complexity": "medium",
                    "confidence": 0.9
                });
                let response = json!({
                    "id": "v1_screen_1",
                    "status": "completed",
                    "steps": [{"type": "model_output", "content": [{"type": "text", "text": screening_payload.to_string()}]}],
                    "usage": {
                        "total_input_tokens": 2000,
                        "total_output_tokens": 300,
                        "total_thought_tokens": 100,
                        "output_tokens_by_modality": [{"modality": "text", "tokens": 300}]
                    }
                })
                .to_string();
                let outcome =
                    gemini::parse_response(&spec.model, 200, response.as_bytes(), 1797206400000);
                Ok((LocalRequestId(Uuid::new_v4()), outcome))
            })
        }
    }

    let scope = CommitScope {
        paper_id: PaperId(1),
        execution_id: ExecutionId(Uuid::new_v4()),
        attempt_id: AttemptId(Uuid::new_v4()),
        generation: Generation(1),
    };
    let gateway = CaptureGateway {
        scope: scope.clone(),
        captured: Mutex::new(Vec::new()),
    };
    let ctx = RunContext {
        scope,
        snapshot: frozen1,
        document: Arc::new(DocumentArtifact {
            source_sha256: [7; 32],
            engine: EngineIdentity {
                name: "fixture".into(),
                version: "1".into(),
                revision: Some("v1".into()),
                resource_manifest_sha256: None,
            },
            extraction_options_sha256: Some([8; 32]),
            pages: vec![],
            blocks: vec![],
            assets: vec![],
            warnings: vec![],
            references: vec![],
        }),
        cancel: CancellationToken::new(),
    };
    let output = ScreeningExecutor {
        screening_input: "Title: Adaptive Optics Test".into(),
        single_attempt: true,
    }
    .run(
        &ctx,
        &gateway,
        &StageInput {
            phase: AnalysisPhase::Screening,
            source_sha256: [7; 32],
            input_hash: [9; 32],
            prior: vec![],
        },
    )
    .await
    .unwrap();

    let captured = gateway.captured.lock().unwrap();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0]["model"], "gemini-4-neon");
    assert_eq!(captured[0]["generation_config"]["thinking_level"], "low");
    assert_eq!(output.payload["model_used"], "gemini-4-neon");
    // Neon cost: (2000 * 3.00 + (300 + 100) * 15.00) / 1e6 = (6000 + 6000) / 1e6 = 0.012
    assert!((output.payload["cost_usd"].as_f64().unwrap() - 0.012).abs() < 1e-12);
}
