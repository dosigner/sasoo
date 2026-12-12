//! Ordered execution of the existing analysis stages.
use crate::{
    analysis::{
        graph::{AnalysisPhase, PriorStage},
        stage::{REVIEW_SKIP_REASON, skip_reason},
        visual::VisualSnapshot,
    },
    error::{Result, SasooError},
    providers::transport::BoxFuture,
};
use tokio_util::sync::CancellationToken;

/// Keeps refresh state stable until the visual stage has started. A backend that cannot
/// reserve this state must return `false` from `parallel_safe`.
pub trait VisualLease: Send + Sync {
    fn snapshot(&self) -> &VisualSnapshot;
    fn refresh_running(&self) -> bool;
    fn parallel_safe(&self) -> bool;
}

pub enum StageFailure {
    ProviderTransport(SasooError),
    Other(SasooError),
}

impl From<SasooError> for StageFailure {
    fn from(error: SasooError) -> Self {
        Self::Other(error)
    }
}

/// `run` returns a validated, durably published row, including cache and skip rows.
/// It must not call the provider again when recovering a failed publication.
pub trait PipelineDriver: Send + Sync {
    fn visual_lease(&self) -> BoxFuture<'_, Result<Box<dyn VisualLease>>>;
    fn run<'a>(
        &'a self,
        phase: AnalysisPhase,
        prior: &'a [PriorStage],
        visual: Option<&'a VisualSnapshot>,
    ) -> BoxFuture<'a, std::result::Result<PriorStage, StageFailure>>;
    fn save_synthesis_transport_error<'a>(
        &'a self,
        error: SasooError,
        prior: &'a [PriorStage],
    ) -> BoxFuture<'a, Result<PriorStage>>;
    fn visualization_supported(&self) -> bool {
        false
    }
}

pub struct PipelineResult {
    pub stages: Vec<PriorStage>,
    pub synthesis_skipped: bool,
    pub visualization_supported: bool,
}

fn cancelled(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(SasooError::Conflict(
            "Analysis cancellation was requested".into(),
        ))
    } else {
        Ok(())
    }
}
fn failed(error: StageFailure) -> SasooError {
    match error {
        StageFailure::ProviderTransport(e) | StageFailure::Other(e) => e,
    }
}
fn checked(mut row: PriorStage, phase: AnalysisPhase, in_chain: bool) -> Result<PriorStage> {
    if row.phase != phase {
        return Err(SasooError::InvalidInput(
            "Published stage differs from requested stage".into(),
        ));
    }
    row.in_chain = in_chain;
    Ok(row)
}
fn row_skip(row: &PriorStage) -> String {
    skip_reason(
        row.payload
            .get("result")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )
}

/// `has_chain_source` means the primary provider has a PDF, URI, or document text.
/// `deep_dive_same_provider` is determined from the frozen run configuration.
pub async fn run_pipeline(
    driver: &dyn PipelineDriver,
    cancel: &CancellationToken,
    has_chain_source: bool,
    deep_dive_same_provider: bool,
) -> Result<PipelineResult> {
    use AnalysisPhase::*;
    cancelled(cancel)?;
    let mut prior = vec![checked(
        driver.run(Screening, &[], None).await.map_err(failed)?,
        Screening,
        false,
    )?];
    cancelled(cancel)?;
    let lease = driver.visual_lease().await?;
    cancelled(cancel)?;
    let parallel = lease.parallel_safe()
        && !lease.refresh_running()
        && lease
            .snapshot()
            .contract
            .get("visual_state")
            .and_then(|v| v.as_str())
            == Some("ready");
    if parallel {
        let (citation, visual) = tokio::join!(
            driver.run(Citation, &prior, None),
            driver.run(Visual, &prior, Some(lease.snapshot()))
        );
        prior.push(checked(citation.map_err(failed)?, Citation, false)?);
        prior.push(checked(visual.map_err(failed)?, Visual, has_chain_source)?);
    } else {
        drop(lease);
        let citation = driver.run(Citation, &prior, None).await.map_err(failed)?;
        prior.push(checked(citation, Citation, false)?);
        cancelled(cancel)?;
        let fresh = driver.visual_lease().await?;
        let visual = driver
            .run(Visual, &prior, Some(fresh.snapshot()))
            .await
            .map_err(failed)?;
        prior.push(checked(visual, Visual, has_chain_source)?);
    }
    cancelled(cancel)?;
    prior.push(checked(
        driver.run(Recipe, &prior, None).await.map_err(failed)?,
        Recipe,
        has_chain_source,
    )?);
    cancelled(cancel)?;
    prior.push(checked(
        driver.run(DeepDive, &prior, None).await.map_err(failed)?,
        DeepDive,
        has_chain_source && deep_dive_same_provider,
    )?);
    cancelled(cancel)?;
    let deep_skip = row_skip(prior.last().expect("deep dive is present"));
    let recipe_skip = row_skip(&prior[prior.len() - 2]);
    if deep_skip == REVIEW_SKIP_REASON {
        prior.push(checked(
            driver.run(ReviewMap, &prior, None).await.map_err(failed)?,
            ReviewMap,
            false,
        )?);
        cancelled(cancel)?;
    }
    let synthesis_skipped =
        (!recipe_skip.is_empty() && !deep_skip.is_empty()) || deep_skip == REVIEW_SKIP_REASON;
    let visualization_supported = driver.visualization_supported();
    if !synthesis_skipped {
        if visualization_supported {
            let (synthesis, visualization) = tokio::join!(
                driver.run(Synthesis, &prior, None),
                driver.run(Visualization, &prior, None)
            );
            cancelled(cancel)?;
            let synthesis = match synthesis {
                Ok(row) => row,
                Err(StageFailure::ProviderTransport(error)) => {
                    driver.save_synthesis_transport_error(error, &prior).await?
                }
                Err(StageFailure::Other(error)) => return Err(error),
            };
            prior.push(checked(synthesis, Synthesis, false)?);
            prior.push(checked(
                visualization.map_err(failed)?,
                Visualization,
                false,
            )?);
        } else {
            let synthesis = match driver.run(Synthesis, &prior, None).await {
                Ok(row) => row,
                Err(StageFailure::ProviderTransport(error)) => {
                    cancelled(cancel)?;
                    driver.save_synthesis_transport_error(error, &prior).await?
                }
                Err(StageFailure::Other(error)) => return Err(error),
            };
            prior.push(checked(synthesis, Synthesis, false)?);
        }
    }
    cancelled(cancel)?;
    Ok(PipelineResult {
        stages: prior,
        synthesis_skipped,
        visualization_supported,
    })
}

/// Run one stage against verified inputs without scheduling any siblings.
pub async fn run_stage_only(
    driver: &dyn PipelineDriver,
    cancel: &CancellationToken,
    phase: AnalysisPhase,
    prior: &[PriorStage],
) -> Result<PipelineResult> {
    cancelled(cancel)?;
    let lease = if phase == AnalysisPhase::Visual {
        Some(driver.visual_lease().await?)
    } else {
        None
    };
    cancelled(cancel)?;
    let row = driver
        .run(phase, prior, lease.as_ref().map(|l| l.snapshot()))
        .await
        .map_err(failed)?;
    cancelled(cancel)?;
    Ok(PipelineResult {
        stages: vec![checked(row, phase, false)?],
        synthesis_skipped: phase != AnalysisPhase::Synthesis,
        visualization_supported: driver.visualization_supported(),
    })
}
