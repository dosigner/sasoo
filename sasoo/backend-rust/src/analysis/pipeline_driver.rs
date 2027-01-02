//! Isolated execution adapter for existing stage executors and publication.
use crate::analysis::{
    decisions::{decision_report_json, evaluate_screening_decisions},
    visualization::{VisualizationExecutor, VisualizationTarget},
};
use crate::{
    analysis::{
        agents::{DEVELOPMENT_POLICY, overrides, persona_prompt},
        calculator,
        citation::CitationExecutor,
        completion::validate_stage,
        deep_dive::{DeepDiveExecutor, StageSource},
        document_context::{Sections, build_document_context_from_text, use_extracted_references},
        graph::{
            AnalysisPhase, InputCoverage, PhaseExecutor, PipelineDeps, PriorStage, ProviderGateway,
            RunContext, StageInput, StageOutput, run_phase,
        },
        pipeline::{PipelineDriver, StageFailure, VisualLease},
        prompts::{chain_system_instruction, reader_profile_block, truncate_text},
        recipe::RecipeExecutor,
        review_map::ReviewMapExecutor,
        screening::ScreeningExecutor,
        selection::{agent_for_domain, screening_domain},
        stage::{ChainSource, OPENAI_DOC_TEXT_CHAR_LIMIT},
        synthesis::{SynthesisExecutor, synthesis_error_row},
        visual::{VisualExecutor, VisualSnapshot},
    },
    error::{Result, SasooError},
    providers::transport::BoxFuture,
    runtime::publish::{AnalysisPublisher, ArtifactProvenance, ArtifactValidator},
    types::{Hash256, Json, StageVerdict},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct RowValidator {
    phase: AnalysisPhase,
    coverage: InputCoverage,
    skip_reason: Option<String>,
}
impl ArtifactValidator for RowValidator {
    fn validate(&self, value: &Json) -> StageVerdict {
        validate_stage(
            self.phase,
            &StageOutput {
                payload: value.clone(),
                request_ids: vec![],
                coverage: self.coverage.clone(),
                artifact_refs: vec![],
                skip_reason: self.skip_reason.clone(),
            },
        )
    }
}
struct ErrorRowValidator(Json);
impl ArtifactValidator for ErrorRowValidator {
    fn validate(&self, value: &Json) -> StageVerdict {
        if value == &self.0 {
            StageVerdict::Valid
        } else {
            StageVerdict::Invalid {
                reason: "Error row changed".into(),
            }
        }
    }
}
struct SynthesisProbe {
    inner: Arc<dyn ProviderGateway>,
    failed_http: Arc<AtomicBool>,
    single_attempt: bool,
}
impl ProviderGateway for SynthesisProbe {
    fn scope(&self) -> crate::types::CommitScope {
        self.inner.scope()
    }
    fn call(
        &self,
        mut spec: crate::providers::types::NewRequestSpec,
    ) -> BoxFuture<
        '_,
        Result<(
            crate::types::LocalRequestId,
            crate::providers::types::ProviderOutcome,
        )>,
    > {
        Box::pin(async move {
            spec.single_attempt |= self.single_attempt;
            let result = self.inner.call(spec).await?;
            if result.1.terminal == crate::providers::types::RequestOutcome::Failed
                && crate::providers::types::http_status(&result.1).is_some()
            {
                self.failed_http.store(true, Ordering::SeqCst);
            }
            Ok(result)
        })
    }
    fn call_decision(
        &self,
        spec: crate::providers::gemini::DecisionRequestSpec,
    ) -> BoxFuture<
        '_,
        Result<(
            crate::types::LocalRequestId,
            crate::providers::gemini::DecisionOutcome,
        )>,
    > {
        self.inner.call_decision(spec)
    }
    fn call_image(
        &self,
        spec: crate::providers::gemini::ImageRequestSpec,
    ) -> BoxFuture<
        '_,
        Result<(
            crate::types::LocalRequestId,
            crate::providers::types::ProviderOutcome,
            Vec<crate::providers::gemini::GeneratedImage>,
        )>,
    > {
        self.inner.call_image(spec)
    }
}

#[derive(Clone)]
struct VisualizationConfig {
    targets: Vec<VisualizationTarget>,
    output_dir: Option<std::path::PathBuf>,
    url_prefix: Option<String>,
}
struct StaticVisual(VisualSnapshot);
impl VisualLease for StaticVisual {
    fn snapshot(&self) -> &VisualSnapshot {
        &self.0
    }
    fn refresh_running(&self) -> bool {
        false
    }
    fn parallel_safe(&self) -> bool {
        false
    }
}

pub struct RealDriver {
    pub ctx: RunContext,
    gateway: Arc<dyn ProviderGateway>,
    publisher: AnalysisPublisher,
    paper_authors: String,
    full_text: String,
    doc: Json,
    visual: VisualSnapshot,
    text_hash: Hash256,
    single_attempt: bool,
    synthetic_pdf: Option<(std::path::PathBuf, Hash256)>,
    validation_pdf: Option<ChainSource>,
    visualization: Option<VisualizationConfig>,
    screening_decisions: bool,
}
pub(crate) fn phase_name(phase: AnalysisPhase) -> &'static str {
    use AnalysisPhase::*;
    match phase {
        Screening => "screening",
        Citation => "citation",
        Visual => "visual",
        Recipe => "recipe",
        DeepDive => "deep_dive",
        ReviewMap => "review_map",
        Synthesis => "synthesis",
        Visualization => "visualization",
    }
}
impl RealDriver {
    pub fn new(
        ctx: RunContext,
        gateway: Arc<dyn ProviderGateway>,
        publisher: AnalysisPublisher,
        full_text: String,
        visual: VisualSnapshot,
        single_attempt: bool,
    ) -> Result<Self> {
        if full_text.is_empty() {
            return Err(SasooError::InvalidInput(
                "Verified document text is empty".into(),
            ));
        }
        if gateway.scope() != ctx.scope {
            return Err(SasooError::FenceLost(
                "Gateway belongs to another execution".into(),
            ));
        }
        let config = ctx.snapshot.snapshot();
        validate_chain_providers(&config.provider_roles, mixed_allowed(config))?;
        let mut doc = build_document_context_from_text(&full_text, None, "synthetic-text");
        use_extracted_references(&mut doc, &ctx.document.references);
        let text_hash = Sha256::digest(full_text.as_bytes()).into();
        let paper_authors = publisher.paper_authors(ctx.scope.paper_id)?;
        Ok(Self {
            paper_authors,
            ctx,
            gateway,
            publisher,
            full_text,
            doc,
            visual,
            text_hash,
            single_attempt,
            synthetic_pdf: None,
            validation_pdf: None,
            visualization: None,
            screening_decisions: false,
        })
    }
    /// Enable the `AnalysisPhase::Visualization` stage backed by Nano Banana 3
    /// and optional Decisions API render-mode selection.
    pub fn with_visualization(
        mut self,
        targets: Vec<VisualizationTarget>,
        output_dir: Option<std::path::PathBuf>,
        url_prefix: Option<String>,
    ) -> Self {
        self.visualization = Some(VisualizationConfig {
            targets,
            output_dir,
            url_prefix,
        });
        self
    }
    /// Enable calibrated `gemini-decision-1` screening evidence sidecar alongside
    /// the screening stage without altering frozen screening prompt schemas.
    pub fn with_screening_decisions(mut self, enabled: bool) -> Self {
        self.screening_decisions = enabled;
        self
    }
    pub fn with_synthetic_pdf(
        mut self,
        path: std::path::PathBuf,
        visual_hash: Hash256,
    ) -> Result<Self> {
        if !path.is_absolute()
            || self
                .ctx
                .snapshot
                .snapshot()
                .limits
                .get("synthetic_pdf_input")
                != Some(&1)
            || self
                .ctx
                .snapshot
                .snapshot()
                .provider_roles
                .values()
                .any(|provider| *provider != crate::types::ProviderId::OpenAi)
        {
            return Err(SasooError::InvalidInput(
                "Synthetic PDF replay requires frozen OpenAI fixture settings".into(),
            ));
        }
        self.synthetic_pdf = Some((path, visual_hash));
        Ok(self)
    }
    /// Defer any remote upload until a stage actually needs the main PDF.
    pub fn with_validation_source(
        mut self,
        target: Option<AnalysisPhase>,
        load_pdf: impl FnOnce() -> Result<ChainSource>,
    ) -> Result<Self> {
        use AnalysisPhase::*;
        let text_only = match target {
            Some(Screening | Citation) => true,
            Some(DeepDive | ReviewMap) => !self.source_same(),
            _ => false,
        };
        if !text_only {
            return self.with_validation_pdf(load_pdf()?);
        }
        self.validation_pdf = None;
        self.bind_verified_text()
    }

    pub fn with_validation_pdf(mut self, source: ChainSource) -> Result<Self> {
        let expected = self.ctx.document.source_sha256;
        let provider = self.ctx.snapshot.snapshot().provider_roles.get("visual");
        match &source {
            ChainSource::OpenAiPdf { path, sha256 }
                if matches!(
                    provider,
                    Some(crate::types::ProviderId::OpenAi | crate::types::ProviderId::Anthropic)
                ) && path.is_absolute()
                    && *sha256 == expected => {}
            ChainSource::GeminiFile(file)
                if provider == Some(&crate::types::ProviderId::Gemini)
                    && file.source_sha256 == expected =>
            {
                self.visual.contract["validation_pdf_input"] = json!(true);
            }
            _ => {
                return Err(SasooError::InvalidInput(
                    "Validation PDF does not match the frozen source/provider".into(),
                ));
            }
        }
        self.validation_pdf = Some(source);
        self.bind_verified_text()
    }
    fn bind_verified_text(mut self) -> Result<Self> {
        let expected = self.ctx.document.source_sha256;
        if expected != self.ctx.snapshot.snapshot().pdf_identity.source_sha256 {
            return Err(SasooError::InvalidInput(
                "Document differs from frozen PDF".into(),
            ));
        }
        let pdf = &self.ctx.snapshot.snapshot().pdf_identity;
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        self.doc = build_document_context_from_text(
            &self.full_text,
            Some(
                json!({"pdf_sha256":hex(&expected),"text_sha256":hex(&self.text_hash),"options_sha256":hex(&pdf.options_hash)}),
            ),
            &format!("{}@{}", pdf.engine, pdf.engine_revision),
        );
        use_extracted_references(&mut self.doc, &self.ctx.document.references);
        Ok(self)
    }
    pub fn finish_partial(&self, versions: &[crate::types::VersionId]) -> Result<()> {
        self.publisher.finish_partial(&self.ctx.scope, versions)
    }
    pub fn finish_completed(&self, versions: &[crate::types::VersionId]) -> Result<()> {
        self.publisher.finish_completed(&self.ctx.scope, versions)
    }
    pub fn finish_validated_pdf(
        &self,
        versions: &[crate::types::VersionId],
        manifest: Hash256,
    ) -> Result<()> {
        self.publisher
            .complete_core(&self.ctx.scope, versions, Some(manifest))
    }
    fn input(&self, key: &str) -> String {
        self.doc["phase_inputs"][key]
            .as_str()
            .unwrap_or("")
            .to_owned()
    }
    pub(crate) fn instruction(
        snapshot: &crate::analysis::config::ConfigInput,
        phase: AnalysisPhase,
        prior: &[PriorStage],
    ) -> String {
        let screening = prior
            .iter()
            .find(|p| p.phase == AnalysisPhase::Screening)
            .and_then(|p| p.payload.get("result"))
            .and_then(Json::as_str)
            .unwrap_or("");
        let domain = screening_domain(screening, None);
        let mut agent = agent_for_domain(&snapshot.frozen_agent_catalog, &domain);
        for (key, text) in overrides(&snapshot.profile, &agent.agent_name) {
            agent.prompts.insert(key.into(), text.into());
        }
        let persona = match phase {
            AnalysisPhase::Visual => persona_prompt(&agent, Some("visual")),
            AnalysisPhase::Recipe => persona_prompt(&agent, Some("recipe")),
            AnalysisPhase::DeepDive | AnalysisPhase::ReviewMap
                if snapshot.agent_selection_policy_version == DEVELOPMENT_POLICY =>
            {
                persona_prompt(&agent, Some("deep_dive"))
            }
            AnalysisPhase::DeepDive | AnalysisPhase::ReviewMap => String::new(),
            _ => persona_prompt(&agent, None),
        };
        let profile = &snapshot.profile;
        let get = |name: &str, fallback: &str| {
            profile
                .get(name)
                .and_then(Json::as_str)
                .unwrap_or(fallback)
                .to_owned()
        };
        let level = get("explanation_level", "masters");
        let areas: Vec<String> = profile
            .get("research_areas")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .map(str::to_owned)
            .collect();
        let reader = reader_profile_block(
            &areas,
            &get("field_expertise", "major"),
            &get("reading_experience", "regular"),
            &get("research_role", "grad_student"),
            &level,
        );
        chain_system_instruction(
            &persona,
            &get("research_context", ""),
            Some(&snapshot.focus),
            &level,
            &reader,
        )
    }
    fn source(&self, chained: bool) -> StageSource {
        if !chained {
            return StageSource::independent_text(&self.full_text);
        }
        let source = if let Some(source) = &self.validation_pdf {
            source.clone()
        } else if let Some((path, _)) = &self.synthetic_pdf {
            ChainSource::OpenAiPdf {
                path: path.clone(),
                sha256: self.ctx.document.source_sha256,
            }
        } else {
            ChainSource::DocText(truncate_text(&self.full_text, OPENAI_DOC_TEXT_CHAR_LIMIT))
        };
        StageSource {
            source,
            pdf_sha256: (self.synthetic_pdf.is_some() || self.validation_pdf.is_some()).then(
                || {
                    self.ctx
                        .document
                        .source_sha256
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect()
                },
            ),
            chained,
        }
    }
    fn source_same(&self) -> bool {
        let roles = &self.ctx.snapshot.snapshot().provider_roles;
        roles.get("visual").is_some() && roles.get("visual") == roles.get("deep_dive")
    }
    fn executor(
        &self,
        phase: AnalysisPhase,
        prior: &[PriorStage],
        visual: Option<&VisualSnapshot>,
    ) -> Result<Arc<dyn PhaseExecutor>> {
        use AnalysisPhase::*;
        let instruction = Self::instruction(self.ctx.snapshot.snapshot(), phase, prior);
        let source = self.source(true);
        // Restart synthesis with the independent result in its saved text context.
        let deep_in_chain = self.source_same();
        let exec: Arc<dyn PhaseExecutor> = match phase {
            Screening => Arc::new(ScreeningExecutor {
                screening_input: self.input("screening"),
                single_attempt: self.single_attempt,
            }),
            Citation => Arc::new(CitationExecutor {
                sections: Sections::from_json(&self.doc["sections"]).0,
                citation_body: self.input("citation_body"),
                citation_references: self.input("citation_references"),
                references_extracted: self.doc["phase_inputs"]["citation_references_extracted"]
                    == true,
                paper_authors: self.paper_authors.clone(),
            }),
            Visual => Arc::new(VisualExecutor {
                visual_input: self.input("visual"),
                snapshot: visual
                    .ok_or_else(|| SasooError::InvalidInput("Visual snapshot missing".into()))?
                    .clone(),
                source: source.source,
                pdf_sha256: source.pdf_sha256,
                system_instruction: instruction,
                single_attempt: self.single_attempt,
                max_output_tokens: None,
            }),
            Recipe => Arc::new(RecipeExecutor {
                recipe_input: self.input("recipe"),
                source: source.source,
                pdf_sha256: source.pdf_sha256,
                system_instruction: instruction,
                single_attempt: self.single_attempt,
                max_output_tokens: None,
            }),
            DeepDive => Arc::new(DeepDiveExecutor {
                deep_dive_input: self.input("deep_dive"),
                source: self.source(deep_in_chain),
                system_instruction: instruction,
                single_attempt: self.single_attempt,
                max_output_tokens: None,
            }),
            ReviewMap => Arc::new(ReviewMapExecutor {
                deep_dive_input: self.input("deep_dive"),
                source: self.source(deep_in_chain),
                system_instruction: instruction,
                single_attempt: self.single_attempt,
            }),
            Synthesis => Arc::new(SynthesisExecutor {
                visualization_input: self.input("visualization"),
                figures: self
                    .visual
                    .figures
                    .iter()
                    .filter_map(|v| {
                        Some((
                            v.get("figure_num")?.as_str()?.to_owned(),
                            v.get("caption").and_then(Json::as_str).map(str::to_owned),
                        ))
                    })
                    .collect(),
                body_text: self.full_text.clone(),
                source: StageSource {
                    chained: deep_in_chain,
                    ..source
                },
                system_instruction: instruction,
                single_attempt: self.single_attempt,
            }),
            Visualization => {
                let cfg = self.visualization.as_ref().ok_or_else(|| {
                    SasooError::Unsupported("Visualization executor is not connected".into())
                })?;
                Arc::new(VisualizationExecutor {
                    targets: cfg.targets.clone(),
                    output_dir: cfg.output_dir.clone(),
                    url_prefix: cfg.url_prefix.clone(),
                })
            }
        };
        Ok(exec)
    }
    fn provenance(
        &self,
        phase: AnalysisPhase,
        prior: &[PriorStage],
        visual: Option<&VisualSnapshot>,
    ) -> ArtifactProvenance {
        let prior: Vec<_> = prior.iter().map(|p| json!({"phase":phase_name(p.phase),"version_id":p.version_id,"payload":p.payload,"remote_id":p.remote_id,"in_chain":p.in_chain})).collect();
        let visual =
            visual.map(|v| json!({"contract":v.contract,"figures":v.figures,"tables":v.tables}));
        let mut input = json!({"phase":phase_name(phase),"doc":self.doc,"config_sha256":self.ctx.snapshot.sha256(),"prior":prior,"visual":visual,"visual_fixture_sha256":self.synthetic_pdf.as_ref().map(|(_, h)| h),"single_attempt":self.single_attempt});
        super::core_inputs::bind_authors(&mut input, phase, &self.paper_authors);
        let bytes = serde_json::to_vec(&input).expect("JSON is serializable");
        ArtifactProvenance {
            source_sha256: self.ctx.document.source_sha256,
            config_sha256: self.ctx.snapshot.sha256(),
            text_sha256: self.text_hash,
            input_sha256: Sha256::digest(bytes).into(),
        }
    }
    fn publish(
        &self,
        phase: AnalysisPhase,
        output: StageOutput,
        provenance: ArtifactProvenance,
    ) -> Result<PriorStage> {
        let validator = RowValidator {
            phase,
            coverage: output.coverage.clone(),
            skip_reason: output.skip_reason.clone(),
        };
        let bytes = serde_json::to_vec(&output.payload)
            .map_err(|_| SasooError::Internal("Cannot encode stage row".into()))?;
        let staged = self.publisher.stage_artifact(
            &self.ctx.scope,
            &format!("analysis/{}", phase_name(phase)),
            &bytes,
            provenance,
            &validator,
        )?;
        let mut result = None;
        for _ in 0..3 {
            match self.publisher.publish_checkpoint(&staged, &validator) {
                Err(SasooError::StorageBusy(_)) => continue,
                other => {
                    result = Some(other);
                    break;
                }
            }
        }
        let version_id = result
            .unwrap_or_else(|| Err(SasooError::StorageBusy("Publication remained busy".into())))?;
        Ok(PriorStage {
            phase,
            version_id,
            remote_id: output
                .payload
                .get("interaction_id")
                .and_then(Json::as_str)
                .map(str::to_owned),
            payload: output.payload,
            in_chain: false,
        })
    }
    fn publish_synthesis_error(
        &self,
        row: Json,
        provenance: ArtifactProvenance,
    ) -> Result<PriorStage> {
        let validator = ErrorRowValidator(row.clone());
        let bytes = serde_json::to_vec(&row)
            .map_err(|_| SasooError::Internal("Cannot encode synthesis error".into()))?;
        let staged = self.publisher.stage_artifact(
            &self.ctx.scope,
            "analysis/synthesis",
            &bytes,
            provenance,
            &validator,
        )?;
        let mut result = None;
        for _ in 0..3 {
            match self
                .publisher
                .publish_synthesis_transport_error(&staged, &validator)
            {
                Err(SasooError::StorageBusy(_)) => continue,
                other => {
                    result = Some(other);
                    break;
                }
            }
        }
        let version_id = result
            .unwrap_or_else(|| Err(SasooError::StorageBusy("Publication remained busy".into())))?;
        Ok(PriorStage {
            phase: AnalysisPhase::Synthesis,
            version_id,
            payload: row,
            remote_id: None,
            in_chain: false,
        })
    }
}
pub(super) fn mixed_allowed(config: &super::config::ConfigInput) -> bool {
    config
        .prompt_schema_hashes
        .contains_key("development_analysis_approval")
        && config.limits.get("synthetic_pdf_input") != Some(&1)
}

pub(super) fn validate_chain_providers(
    roles: &std::collections::BTreeMap<String, crate::types::ProviderId>,
    allow_mixed: bool,
) -> Result<()> {
    let visual = roles
        .get("visual")
        .ok_or_else(|| SasooError::InvalidInput("Missing visual provider".into()))?;
    if roles.iter().any(|(role, provider)| {
        provider != visual
            && !(allow_mixed && matches!(role.as_str(), "screening" | "citation" | "deep_dive"))
    }) {
        return Err(SasooError::InvalidInput(
            "Unapproved provider change".into(),
        ));
    }
    if ["recipe", "synthesis"]
        .iter()
        .any(|role| roles.get(*role) != Some(visual))
    {
        return Err(SasooError::InvalidInput(
            "Visual, recipe and synthesis must share a provider".into(),
        ));
    }
    Ok(())
}
impl PipelineDriver for RealDriver {
    fn visualization_supported(&self) -> bool {
        self.visualization.is_some() || crate::analysis::visualization::enabled(&self.ctx.snapshot)
    }

    fn visual_lease(&self) -> BoxFuture<'_, Result<Box<dyn VisualLease>>> {
        Box::pin(async { Ok(Box::new(StaticVisual(self.visual.clone())) as Box<dyn VisualLease>) })
    }
    fn run<'a>(
        &'a self,
        phase: AnalysisPhase,
        prior: &'a [PriorStage],
        visual: Option<&'a VisualSnapshot>,
    ) -> BoxFuture<'a, std::result::Result<PriorStage, StageFailure>> {
        Box::pin(async move {
            let provenance = self.provenance(phase, prior, visual);
            if phase == AnalysisPhase::Visualization
                && self.visualization.is_none()
                && self.visualization_supported()
            {
                let prior_row = |phase| {
                    prior
                        .iter()
                        .find(|row| row.phase == phase)
                        .map(|row| &row.payload)
                        .ok_or_else(|| {
                            SasooError::Incomplete(
                                "Visualization requires a saved method stage".into(),
                            )
                        })
                };
                let mut plan = crate::analysis::visualization::plan(
                    prior_row(AnalysisPhase::Recipe)?,
                    prior_row(AnalysisPhase::DeepDive)?,
                    crate::analysis::visualization::html_enabled(&self.ctx.snapshot),
                )?;
                let mut request_ids = vec![];
                let mut usage =
                    json!({"tokens_in":0,"tokens_out":0,"cost_usd":0,"usage_complete":true});
                if crate::analysis::visualization::image_enabled(&self.ctx.snapshot) {
                    let spec = crate::analysis::visualization::image_request(
                        &plan,
                        self.ctx.document.source_sha256,
                    )?;
                    let (request_id, outcome) = self.gateway.call(spec).await?;
                    let response = outcome.content.as_ref().ok_or_else(|| {
                        SasooError::Incomplete("Gemini image response is missing".into())
                    })?;
                    let encoded = response["image_base64"].as_str().ok_or_else(|| {
                        SasooError::Incomplete("Gemini image response has no final PNG".into())
                    })?;
                    crate::analysis::visualization::add_image(&mut plan, encoded)?;
                    request_ids.push(request_id);
                    usage = json!({"tokens_in":response["tokens_in"],"tokens_out":response["tokens_out"],
                        "cost_usd":null,"usage_complete":response["usage_complete"],"incomplete_reason":response["incomplete_reason"]});
                }
                if calculator::enabled(&self.ctx.snapshot, &self.full_text) {
                    let (id, outcome) = self
                        .gateway
                        .call(calculator::request(&self.ctx.snapshot, &self.full_text)?)
                        .await?;
                    let response = outcome.content.as_ref().ok_or_else(|| {
                        SasooError::Incomplete("Calculator provider response is missing".into())
                    })?;
                    let selected = calculator::decode(response)?;
                    crate::analysis::visualization::append_calculator(
                        &mut plan,
                        calculator::item(&self.ctx.snapshot, &self.full_text, &selected)?,
                    );
                    request_ids.push(id);
                    for key in ["tokens_in", "tokens_out"] {
                        usage[key] = json!(
                            usage[key]
                                .as_u64()
                                .zip(response[key].as_u64())
                                .and_then(|(left, right)| left.checked_add(right))
                        );
                    }
                    usage["cost_usd"] = Json::Null;
                    usage["usage_complete"] =
                        json!(!usage["tokens_in"].is_null() && !usage["tokens_out"].is_null());
                    if usage["usage_complete"] == false {
                        usage["incomplete_reason"] = json!("missing_usage");
                    }
                }
                let mut payload = usage;
                payload["phase"] = json!("visualization");
                payload["model_used"] = json!("system");
                payload["result"] = json!(plan.to_string());
                return self
                    .publish(
                        phase,
                        StageOutput {
                            payload,
                            request_ids,
                            coverage: InputCoverage::Full,
                            artifact_refs: vec![],
                            skip_reason: None,
                        },
                        provenance,
                    )
                    .map_err(StageFailure::Other);
            }
            let input = StageInput {
                phase,
                source_sha256: self.ctx.document.source_sha256,
                input_hash: provenance.input_sha256,
                prior: prior
                    .iter()
                    .map(|p| PriorStage {
                        phase: p.phase,
                        version_id: p.version_id,
                        payload: p.payload.clone(),
                        remote_id: p.remote_id.clone(),
                        in_chain: p.in_chain,
                    })
                    .collect(),
            };
            let executor = self
                .executor(phase, prior, visual)
                .map_err(StageFailure::Other)?;
            let failed_http = Arc::new(AtomicBool::new(false));
            let gateway: Arc<dyn ProviderGateway> =
                if phase == AnalysisPhase::Synthesis || self.single_attempt {
                    Arc::new(SynthesisProbe {
                        inner: self.gateway.clone(),
                        failed_http: failed_http.clone(),
                        single_attempt: self.single_attempt,
                    })
                } else {
                    self.gateway.clone()
                };
            let deps = PipelineDeps {
                gateway,
                executors: HashMap::from([(phase, executor)]),
            };
            let mut output =
                run_phase(&deps, phase, &self.ctx, &input)
                    .await
                    .map_err(|e| match e {
                        SasooError::ProviderTransport(_) | SasooError::OutcomeUnknown(_)
                            if phase == AnalysisPhase::Synthesis =>
                        {
                            StageFailure::ProviderTransport(e)
                        }
                        _ => StageFailure::Other(e),
                    })?;
            crate::analysis::completion::verify_source_evidence(
                phase,
                &mut output,
                &self.full_text,
            )?;
            if failed_http.load(Ordering::SeqCst)
                && output.payload.get("model_used").and_then(Json::as_str) == Some("system")
            {
                return self
                    .publish_synthesis_error(output.payload, provenance)
                    .map_err(StageFailure::Other);
            }
            if phase == AnalysisPhase::Screening && self.screening_decisions {
                let (dec_id, report) =
                    evaluate_screening_decisions(self.gateway.as_ref(), &self.input("screening"))
                        .await
                        .map_err(StageFailure::Other)?;
                output.request_ids.push(dec_id);
                output.payload["decisions"] =
                    decision_report_json(&report).map_err(StageFailure::Other)?;
            }
            if phase == AnalysisPhase::Visual
                && let Some((_, hash)) = &self.synthetic_pdf
            {
                let result = output
                    .payload
                    .get("result")
                    .and_then(Json::as_str)
                    .ok_or_else(|| {
                        StageFailure::Other(SasooError::Incomplete(
                            "Visual result is missing".into(),
                        ))
                    })?;
                let mut value: Json = serde_json::from_str(result).map_err(|_| {
                    StageFailure::Other(SasooError::Incomplete("Visual result is invalid".into()))
                })?;
                let object = value.as_object_mut().ok_or_else(|| {
                    StageFailure::Other(SasooError::Incomplete("Visual result is invalid".into()))
                })?;
                let hex =
                    |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
                object.insert("visual_state".into(), json!("ready"));
                object.insert("visual_snapshot_sha256".into(), json!(hex(hash)));
                object.insert(
                    "visual_source_sha256".into(),
                    json!(hex(&self.ctx.document.source_sha256)),
                );
                object.insert("visual_snapshot_origin".into(), json!("synthetic_fixture"));
                output.payload["result"] = json!(value.to_string());
            }
            self.publish(phase, output, provenance)
                .map_err(StageFailure::Other)
        })
    }
    fn save_synthesis_transport_error<'a>(
        &'a self,
        _error: SasooError,
        prior: &'a [PriorStage],
    ) -> BoxFuture<'a, Result<PriorStage>> {
        Box::pin(async move {
            let row = synthesis_error_row(&self.input("visualization"), "provider transport");
            self.publish_synthesis_error(
                row,
                self.provenance(AnalysisPhase::Synthesis, prior, None),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ProviderId::{Gemini, OpenAi};
    #[test]
    fn rejects_provider_changes_inside_main_chain() {
        let mut roles = [
            ("visual".to_owned(), OpenAi),
            ("recipe".to_owned(), OpenAi),
            ("synthesis".to_owned(), OpenAi),
            ("deep_dive".to_owned(), Gemini),
        ]
        .into_iter()
        .collect();
        assert!(validate_chain_providers(&roles, false).is_err());
        assert!(validate_chain_providers(&roles, true).is_ok());
        roles.insert("screening".into(), Gemini);
        roles.insert("citation".into(), Gemini);
        assert!(validate_chain_providers(&roles, true).is_ok());
        roles.insert("recipe".into(), Gemini);
        assert!(validate_chain_providers(&roles, true).is_err());
    }
}
