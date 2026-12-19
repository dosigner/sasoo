use crate::{
    analysis::config::ConfigSnapshot,
    error::{Result, SasooError},
    pdf::DocumentArtifact,
    providers::{
        transport::BoxFuture,
        types::{NewRequestSpec, ProviderOutcome},
    },
    types::{CommitScope, Hash256, Json, LocalRequestId, ResourceVersion, VersionId},
};
use std::{collections::HashMap, sync::Arc};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalysisPhase {
    Screening,
    Citation,
    Visual,
    Recipe,
    DeepDive,
    Synthesis,
    Visualization,
    ReviewMap,
}

pub struct RunContext {
    pub scope: CommitScope,
    pub snapshot: ConfigSnapshot,
    pub document: Arc<DocumentArtifact>,
    pub cancel: CancellationToken,
}

pub struct StageInput {
    pub phase: AnalysisPhase,
    pub source_sha256: Hash256,
    pub input_hash: Hash256,
    pub prior: Vec<PriorStage>,
}

pub struct PriorStage {
    pub phase: AnalysisPhase,
    pub version_id: VersionId,
    pub payload: Json,
    pub remote_id: Option<String>,
    /// Whether this stage advances the shared provider chain, even when its ID is absent.
    pub in_chain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputCoverage {
    Full,
    Partial { missing: Vec<String> },
}

pub struct StageOutput {
    pub payload: Json,
    pub request_ids: Vec<LocalRequestId>,
    pub coverage: InputCoverage,
    pub artifact_refs: Vec<ResourceVersion>,
    pub skip_reason: Option<String>,
}

// A gateway instance must be bound to the execution scope before use.
pub trait ProviderGateway: Send + Sync {
    fn scope(&self) -> CommitScope;
    fn call(
        &self,
        spec: NewRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>>;
    fn call_decision(
        &self,
        _spec: crate::providers::gemini::DecisionRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, crate::providers::gemini::DecisionOutcome)>> {
        Box::pin(async {
            Err(SasooError::Unsupported(
                "Gateway does not support Gemini Decisions API".into(),
            ))
        })
    }
    fn call_image(
        &self,
        _spec: crate::providers::gemini::ImageRequestSpec,
    ) -> BoxFuture<
        '_,
        Result<(
            LocalRequestId,
            ProviderOutcome,
            Vec<crate::providers::gemini::GeneratedImage>,
        )>,
    > {
        Box::pin(async {
            Err(SasooError::Unsupported(
                "Gateway does not support Gemini image generation".into(),
            ))
        })
    }
}

pub trait PhaseExecutor: Send + Sync {
    fn run<'a>(
        &'a self,
        ctx: &'a RunContext,
        gateway: &'a dyn ProviderGateway,
        input: &'a StageInput,
    ) -> BoxFuture<'a, Result<StageOutput>>;
}

pub struct PipelineDeps {
    pub gateway: Arc<dyn ProviderGateway>,
    pub executors: HashMap<AnalysisPhase, Arc<dyn PhaseExecutor>>,
}

pub fn run_phase<'a>(
    deps: &'a PipelineDeps,
    phase: AnalysisPhase,
    ctx: &'a RunContext,
    input: &'a StageInput,
) -> BoxFuture<'a, Result<StageOutput>> {
    Box::pin(async move {
        if phase != input.phase {
            return Err(SasooError::InvalidInput(
                "Stage phase differs from the requested phase".into(),
            ));
        }
        if ctx.cancel.is_cancelled() {
            return Err(SasooError::Conflict(
                "Analysis cancellation was requested".into(),
            ));
        }
        if deps.gateway.scope() != ctx.scope {
            return Err(SasooError::FenceLost(
                "Gateway belongs to a different execution attempt".into(),
            ));
        }
        if input.source_sha256 != ctx.document.source_sha256
            || input.source_sha256 != ctx.snapshot.snapshot().pdf_identity.source_sha256
        {
            return Err(SasooError::InvalidInput(
                "Stage, document and configuration source hashes differ".into(),
            ));
        }
        let executor = deps
            .executors
            .get(&phase)
            .ok_or_else(|| SasooError::Unsupported("Phase executor is not connected".into()))?;
        executor.run(ctx, deps.gateway.as_ref(), input).await
    })
}
