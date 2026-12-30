#![allow(dead_code)]
use sasoo_backend::{
    analysis::{
        config::{ConfigInput, ConfigSnapshot, FrozenAgent, PdfIdentity, resolve_config},
        document_context::build_document_context_from_text,
        graph::{AnalysisPhase, PhaseExecutor, ProviderGateway, RunContext, StageInput},
        screening::ScreeningExecutor,
    },
    error::Result,
    pdf::{CoordinateSpace, DocumentArtifact, EngineIdentity, Page},
    providers::{
        openai,
        transport::BoxFuture,
        types::{NewRequestSpec, ProviderOutcome},
    },
    types::{CommitScope, KeyEpoch, LocalRequestId, ProviderId, SecretRef},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const SOURCE: &[u8] = b"synthetic paper source";
pub const TEXT: &str = "Title: Synthetic Study\n\nAbstract\nA small synthetic example.\n";

pub fn config() -> ConfigSnapshot {
    let roles = [
        "screening",
        "citation",
        "visual",
        "recipe",
        "deep_dive",
        "synthesis",
    ];
    resolve_config(&ConfigInput {
        schema_version: 1,
        provider_roles: roles
            .iter()
            .map(|r| ((*r).into(), ProviderId::OpenAi))
            .collect(),
        models: roles
            .iter()
            .map(|r| ((*r).into(), "gpt-6-luna".into()))
            .collect(),
        efforts: roles.iter().map(|r| ((*r).into(), None)).collect(),
        prompt_schema_hashes: BTreeMap::from([("fixture".into(), [2; 32])]),
        raw_agent_hash: None,
        frozen_agent_catalog: vec![FrozenAgent {
            name: "fixture".into(),
            enabled: true,
            keywords: vec![],
            raw_md: "fixture".into(),
            sha256: Sha256::digest(b"fixture").into(),
        }],
        agent_selection_policy_version: "fixture".into(),
        profile: json!({}),
        focus: json!({}),
        pdf_identity: PdfIdentity {
            source_sha256: Sha256::digest(SOURCE).into(),
            engine: "fixture".into(),
            engine_revision: "fixture-v1".into(),
            options_hash: [8; 32],
        },
        limits: BTreeMap::from([("limit".into(), 1)]),
        cache_version: "fixture".into(),
        secret_refs: vec![SecretRef {
            provider: ProviderId::OpenAi,
            epoch: KeyEpoch(0),
        }],
    })
    .unwrap()
}

struct Capture {
    scope: CommitScope,
    response: Vec<u8>,
    body: Mutex<Option<Vec<u8>>>,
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
            *self.body.lock().unwrap() = Some(request.body);
            Ok((
                LocalRequestId(Uuid::new_v4()),
                openai::parse_response(&spec.model, 200, &self.response, 1),
            ))
        })
    }
}

pub async fn prepare(root: &Path, scope: CommitScope, snapshot: ConfigSnapshot) {
    prepare_with_source(root, scope, snapshot, SOURCE).await;
}

pub async fn prepare_with_source(
    root: &Path,
    scope: CommitScope,
    snapshot: ConfigSnapshot,
    source: &[u8],
) {
    let source_sha256: [u8; 32] = Sha256::digest(source).into();
    assert_eq!(
        snapshot.snapshot().pdf_identity.source_sha256,
        source_sha256
    );
    let pdf = &snapshot.snapshot().pdf_identity;
    let document = DocumentArtifact {
        source_sha256,
        engine: EngineIdentity {
            name: pdf.engine.clone(),
            version: "1".into(),
            revision: Some(pdf.engine_revision.clone()),
            resource_manifest_sha256: None,
        },
        extraction_options_sha256: Some(pdf.options_hash),
        pages: vec![Page {
            page_index0: 0,
            page_number1: 1,
            media_box: [0., 0., 100., 100.],
            crop_box: [0., 0., 100., 100.],
            rotation_deg: 0,
            user_unit: 1.,
            source_space: CoordinateSpace::PdfUserSpace,
            engine_to_pdf_user_space: None,
        }],
        blocks: vec![],
        assets: vec![],
        warnings: vec![],
        references: vec![],
    };
    let payload = json!({"domain":"general","agent_recommended":"neural","relevance_score":0.1,"recipe_applicable":false,"deep_dive_applicable":false,"applicability_reason":"synthetic skip","key_topics":["fixture"],"methodology_type":"other","paper_type":"article","summary":"Synthetic test.","is_experimental":false,"has_figures":false,"estimated_complexity":"low","confidence":0.8});
    let response = json!({"id":"synthetic-screening","object":"response","status":"completed","model":snapshot.snapshot().models["screening"],"output":[{"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":payload.to_string(),"annotations":[]}]}],"usage":{"input_tokens":10,"output_tokens":10,"total_tokens":20}}).to_string().into_bytes();
    let ctx = RunContext {
        scope: scope.clone(),
        snapshot,
        document: Arc::new(document.clone()),
        cancel: CancellationToken::new(),
    };
    let gateway = Capture {
        scope: scope.clone(),
        response: response.clone(),
        body: Mutex::new(None),
    };
    let doc = build_document_context_from_text(TEXT, None, "synthetic-text");
    let executor = ScreeningExecutor {
        screening_input: doc["phase_inputs"]["screening"].as_str().unwrap().into(),
        single_attempt: false,
    };
    let input = StageInput {
        phase: AnalysisPhase::Screening,
        source_sha256,
        input_hash: [0; 32],
        prior: vec![],
    };
    executor.run(&ctx, &gateway, &input).await.unwrap();
    let request = gateway.body.lock().unwrap().take().unwrap();
    let request_sha256 = Sha256::digest(request)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let dir = root
        .join("synthetic")
        .join(scope.execution_id.0.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".synthetic-replay"), b"synthetic-only\n").unwrap();
    std::fs::write(dir.join("source.pdf"), source).unwrap();
    std::fs::write(dir.join("full_text.txt"), TEXT).unwrap();
    std::fs::write(
        dir.join("document.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.join("responses.json"), serde_json::to_vec(&json!([{"request_sha256":request_sha256,"status":200,"body":String::from_utf8(response).unwrap()}])).unwrap()).unwrap();
}
