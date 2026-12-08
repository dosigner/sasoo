#![allow(dead_code)]

#[path = "synthetic_replay.rs"]
pub(crate) mod synthetic;

use sasoo_backend::{
    analysis::{
        config::{ConfigSnapshot, resolve_config},
        graph::{ProviderGateway, RunContext},
        pipeline::run_pipeline,
        pipeline_driver::RealDriver,
        visual::VisualSnapshot,
    },
    error::Result,
    pdf::DocumentArtifact,
    providers::{
        openai,
        transport::BoxFuture,
        types::{NewRequestSpec, ProviderOutcome},
    },
    runtime::{
        publish::AnalysisPublisher,
        supervisor::{QueuePolicy, claim_next},
    },
    storage::{
        db::{DbAccess, open_db},
        migrations::{create_backup, migrate_owned_db},
        paths::RuntimePaths,
    },
    types::{CommitScope, LocalRequestId},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct Capture {
    scope: CommitScope,
    entries: Mutex<Vec<Value>>,
    responses: Vec<String>,
}
impl ProviderGateway for Capture {
    fn scope(&self) -> CommitScope {
        self.scope.clone()
    }
    fn call(
        &self,
        spec: NewRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
        Box::pin(async move {
            let request = openai::build_request(&spec, "synthetic")?;
            let mut entries = self.entries.lock().unwrap();
            let body = &self.responses[entries.len()];
            let hash = Sha256::digest(&request.body)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            entries.push(json!({"request_sha256":hash,"status":200,"body":body}));
            Ok((
                LocalRequestId(Uuid::new_v4()),
                openai::parse_response(&spec.model, 200, body.as_bytes(), 1),
            ))
        })
    }
}
fn response(doc: &Value, phase: &str, name: &str, id: &str) -> String {
    let case = doc[phase]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap();
    let mut body: Value = serde_json::from_str(case["responses"][0].as_str().unwrap()).unwrap();
    body["id"] = json!(id);
    body.to_string()
}

/// Make a real PDF fixture and capture deterministic synthetic provider responses.
/// The fixture's visual inventory is manually annotated, not an extraction result.
pub async fn full_fixture() -> (TempDir, ConfigSnapshot) {
    make_fixture(None).await
}

#[cfg(feature = "pdf-xberg-native")]
pub async fn native_fixture() -> (TempDir, ConfigSnapshot) {
    use sasoo_backend::pdf::{
        PdfInput,
        artifacts::{full_text, page_text},
        extract_document,
        native::native_options,
    };
    let root = TempDir::new().unwrap();
    let path = root.path().join("source.pdf");
    let bytes = include_bytes!("../fixtures/stage/synthetic-figure.pdf");
    std::fs::write(&path, bytes).unwrap();
    let artifact = extract_document(
        &PdfInput {
            path,
            source_sha256: Sha256::digest(bytes).into(),
        },
        &native_options(),
        &CancellationToken::new(),
    )
    .unwrap();
    let text = full_text(&page_text(&artifact));
    make_fixture(Some((artifact, text))).await
}

async fn make_fixture(native: Option<(DocumentArtifact, String)>) -> (TempDir, ConfigSnapshot) {
    let native_pdf = native.is_some();
    let source = include_bytes!("../fixtures/stage/synthetic-figure.pdf");
    let mut input = synthetic::config().snapshot().clone();
    input.pdf_identity.source_sha256 = Sha256::digest(source).into();
    input.limits.insert("synthetic_pdf_input".into(), 1);
    if let Some((artifact, _)) = &native {
        input.pdf_identity.engine = artifact.engine.name.clone();
        input.pdf_identity.engine_revision = artifact.engine.revision.clone().unwrap();
        input.pdf_identity.options_hash = artifact.extraction_options_sha256.unwrap();
    }
    let config = resolve_config(&input).unwrap();
    let prep = TempDir::new().unwrap();
    let root = prep.path().to_path_buf();
    std::fs::write(
        root.join(".sasoo-rust-isolated-fixture"),
        b"synthetic-only\n",
    )
    .unwrap();
    let paths = RuntimePaths {
        app_data_root: root.clone(),
        db_path: root.join("sasoo.db"),
        config_path: root.join("config.json"),
        default_library_root: root.clone(),
        library_root: root.clone(),
        library_search_roots: vec![root.clone()],
        owner_lock_path: root.join("owner.lock"),
    };
    let c = rusqlite::Connection::open(&paths.db_path).unwrap();
    c.execute_batch(include_str!("../fixtures/legacy/schema.sql"))
        .unwrap();
    drop(c);
    let db = open_db(&paths, DbAccess::ServerOwner).unwrap();
    let backup = create_backup(&db, &root.join("backup.sqlite")).unwrap();
    migrate_owned_db(&db, &backup).unwrap();
    let hash = config.snapshot().pdf_identity.source_sha256;
    let config_bytes = config.canonical_bytes().to_vec();
    let config_hash = config.sha256();
    let id = Uuid::new_v4().to_string();
    db.blocking_call(move |c| {
        c.execute("INSERT INTO papers(id,title,folder_name,status) VALUES(1,'synthetic','test','analyzing')", []).unwrap();
        c.execute("INSERT INTO analysis_runs(paper_id,status,generation,attempts) VALUES(1,'queued',0,0)", []).unwrap();
        c.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,current_execution_id) VALUES(1,1,?1,?2)",rusqlite::params![hash.as_slice(),id]).unwrap();
        c.execute("INSERT INTO runtime_executions(execution_id,paper_id,paper_epoch,source_sha256,extraction_version,config_bytes,config_hash,settings_revision,state,created_at_ms) VALUES(?1,1,1,?2,'fixture',?3,?4,0,'queued',1)",rusqlite::params![id,hash.as_slice(),config_bytes,config_hash.as_slice()]).unwrap();
        Ok(())
    }).unwrap();
    let policy = QueuePolicy {
        max_active: 1,
        max_attempts: 3,
        backoff_ms: 100,
        lease_ms: 30_000,
        boot_id: "synthetic".into(),
    };
    let lease = claim_next(&db, 1000, &policy).await.unwrap().unwrap();
    synthetic::prepare_with_source(&root, lease.scope.clone(), config.clone(), source).await;
    let dir = root
        .join("synthetic")
        .join(lease.scope.execution_id.0.to_string());
    let (document, text) = native.unwrap_or_else(|| {
        let mut document: DocumentArtifact =
            serde_json::from_slice(&std::fs::read(dir.join("document.json")).unwrap()).unwrap();
        document.pages[0].media_box = [0., 0., 400., 400.];
        document.pages[0].crop_box = [0., 0., 400., 400.];
        (document, synthetic::TEXT.into())
    });
    std::fs::write(dir.join("full_text.txt"), &text).unwrap();
    let document_bytes = serde_json::to_vec(&document).unwrap();
    std::fs::write(dir.join("document.json"), &document_bytes).unwrap();
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let visual_bytes = serde_json::to_vec(&json!({
        "origin":"synthetic_manual_fixture",
        "source_sha256":hex(&Sha256::digest(source)),
        "document_sha256":hex(&Sha256::digest(&document_bytes)),
        "contract":{"visual_state":"ready","origin":"synthetic_manual_fixture"},
        "figures":[{"figure_num":"Figure 1","quality":"synthetic","confidence":1.0,"resolver_version":"manual-synthetic-v1"}],
        "tables":[]
    })).unwrap();
    std::fs::write(dir.join("visual.json"), &visual_bytes).unwrap();
    std::fs::write(
        dir.join("options.json"),
        br#"{"single_attempt":false,"pdf_input":true}"#,
    )
    .unwrap();
    let visual_json: Value = serde_json::from_slice(&visual_bytes).unwrap();
    let visual = VisualSnapshot {
        contract: visual_json["contract"].clone(),
        figures: visual_json["figures"].as_array().unwrap().clone(),
        tables: vec![],
    };
    let owner: String = db
        .blocking_call(|c| {
            Ok(c.query_row(
                "SELECT owner_id FROM runtime_server_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .unwrap())
        })
        .unwrap();
    let instance = Uuid::new_v4();
    let identity =
        json!({"owner_id":owner,"pid":std::process::id(),"instance_id":instance}).to_string();
    db.blocking_call(move |c| {
        c.execute(
            "UPDATE runtime_attempts SET state='running',worker_identity_json=?1",
            [identity],
        )
        .unwrap();
        c.execute("UPDATE runtime_executions SET state='running'", [])
            .unwrap();
        c.execute("UPDATE analysis_runs SET pid=?1", [std::process::id()])
            .unwrap();
        Ok(())
    })
    .unwrap();
    let publisher = AnalysisPublisher::open(
        open_db(&paths, DbAccess::Worker).unwrap(),
        root.join("analysis-artifacts"),
        owner,
        instance,
    )
    .unwrap();
    let stage: Value =
        serde_json::from_slice(include_bytes!("../fixtures/stage/stages-v1.json")).unwrap();
    let synth: Value =
        serde_json::from_slice(include_bytes!("../fixtures/stage/synthesis-v1.json")).unwrap();
    let mut responses = vec![
        response(&stage, "screening", "screening_openai_ok", "screening-1"),
        response(
            &stage,
            "visual",
            "visual_openai_pdf_chain_start",
            "visual-1",
        ),
        response(&stage, "recipe", "recipe_openai_chain_continue", "recipe-1"),
        response(&stage, "deep_dive", "deep_openai_continue", "deep-1"),
        response(&synth, "synthesis", "synth_openai_continue", "synthesis-1"),
    ];
    for (index, fields) in [
        (
            2,
            if native_pdf {
                json!({"safety_notes":"합성 fixture","steps":["광학 경로 정렬","기준 파장 설정","출력 확인"]})
            } else {
                json!({"safety_notes":"합성 fixture"})
            },
        ),
        (
            3,
            json!({"solution":"합성 방법","strengths":["fixture"],"weaknesses":["fixture"],"comparison_scope":"in_paper_only","novelty_assessment":"fixture","comparison_to_prior_work":"fixture","suggested_improvements":["fixture"],"follow_up_questions":["fixture"],"practical_applications":["fixture"]}),
        ),
    ] {
        let mut wire: Value = serde_json::from_str(&responses[index]).unwrap();
        let content = &mut wire["output"][0]["content"][0]["text"];
        let mut payload: Value = serde_json::from_str(content.as_str().unwrap()).unwrap();
        payload
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        *content = json!(payload.to_string());
        responses[index] = wire.to_string();
    }
    let capture = Arc::new(Capture {
        scope: lease.scope.clone(),
        entries: Mutex::new(vec![]),
        responses,
    });
    let document: DocumentArtifact = serde_json::from_slice(&document_bytes).unwrap();
    let cancel = CancellationToken::new();
    let ctx = RunContext {
        scope: lease.scope.clone(),
        snapshot: config.clone(),
        document: Arc::new(document),
        cancel: cancel.clone(),
    };
    let driver = RealDriver::new(ctx, capture.clone(), publisher, text, visual, false)
        .unwrap()
        .with_synthetic_pdf(dir.join("source.pdf"), Sha256::digest(&visual_bytes).into())
        .unwrap();
    let result = run_pipeline(&driver, &cancel, true, true).await.unwrap();
    assert_eq!(result.stages.len(), 6);
    let verdicts: Vec<String> = db.blocking_call(|c| {
        let mut q = c.prepare("SELECT json_extract(metadata_json,'$.verdict') FROM runtime_artifact_versions ORDER BY rowid").unwrap();
        let rows = q.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        Ok(rows)
    }).unwrap();
    assert_eq!(verdicts.len(), 6);
    assert!(verdicts.iter().all(|v| v == "Valid"), "{verdicts:?}");
    let entries = capture.entries.lock().unwrap();
    assert_eq!(entries.len(), 5);
    std::fs::write(
        dir.join("responses.json"),
        serde_json::to_vec(&*entries).unwrap(),
    )
    .unwrap();
    let fixture = TempDir::new().unwrap();
    for name in [
        ".synthetic-replay",
        "source.pdf",
        "full_text.txt",
        "document.json",
        "responses.json",
        "options.json",
        "visual.json",
    ] {
        std::fs::copy(dir.join(name), fixture.path().join(name)).unwrap();
    }
    std::fs::write(fixture.path().join("config.json"), config.canonical_bytes()).unwrap();
    (fixture, config)
}
