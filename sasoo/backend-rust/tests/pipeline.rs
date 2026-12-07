use sasoo_backend::{
    analysis::{
        graph::{AnalysisPhase as P, PriorStage, StageInput},
        pipeline::{PipelineDriver, StageFailure, VisualLease, run_pipeline},
        stage::chain_previous_id,
        visual::VisualSnapshot,
    },
    error::{Result, SasooError},
    providers::transport::BoxFuture,
    types::VersionId,
};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::Barrier;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct Lease {
    snapshot: VisualSnapshot,
    refresh: bool,
    safe: bool,
}
impl VisualLease for Lease {
    fn snapshot(&self) -> &VisualSnapshot {
        &self.snapshot
    }
    fn refresh_running(&self) -> bool {
        self.refresh
    }
    fn parallel_safe(&self) -> bool {
        self.safe
    }
}
struct Driver {
    states: Mutex<Vec<(&'static str, bool, bool)>>,
    events: Mutex<Vec<String>>,
    barrier: Option<Arc<Barrier>>,
    review: bool,
    paper_type: &'static str,
    deep_id: Option<&'static str>,
    visualization: bool,
    synthesis_error: Option<&'static str>,
}
fn row(phase: P, result: &str, id: Option<&str>) -> PriorStage {
    PriorStage {
        phase,
        version_id: VersionId(Uuid::new_v4()),
        payload: json!({"result":result}),
        remote_id: id.map(str::to_owned),
        in_chain: false,
    }
}
impl PipelineDriver for Driver {
    fn visual_lease(&self) -> BoxFuture<'_, Result<Box<dyn VisualLease>>> {
        Box::pin(async move {
            let (state, refresh, safe) = self.states.lock().unwrap().remove(0);
            self.events
                .lock()
                .unwrap()
                .push(format!("snapshot:{state}:{refresh}"));
            Ok(Box::new(Lease {
                snapshot: VisualSnapshot {
                    contract: json!({"visual_state":state}),
                    figures: vec![],
                    tables: vec![],
                },
                refresh,
                safe,
            }) as Box<dyn VisualLease>)
        })
    }
    fn run<'a>(
        &'a self,
        phase: P,
        prior: &'a [PriorStage],
        visual: Option<&'a VisualSnapshot>,
    ) -> BoxFuture<'a, std::result::Result<PriorStage, StageFailure>> {
        Box::pin(async move {
            self.events.lock().unwrap().push(format!("start:{phase:?}"));
            if let Some(s) = visual {
                self.events.lock().unwrap().push(format!(
                    "visual:{}",
                    s.contract["visual_state"].as_str().unwrap()
                ));
                self.events.lock().unwrap().push(format!(
                    "visual-prior:{:?}",
                    prior.iter().map(|p| p.phase).collect::<Vec<_>>()
                ));
            }
            if matches!(phase, P::Citation | P::Visual) {
                if let Some(b) = &self.barrier {
                    b.wait().await;
                }
            }
            if phase == P::Synthesis {
                let input = StageInput {
                    phase,
                    source_sha256: [0; 32],
                    input_hash: [0; 32],
                    prior: prior
                        .iter()
                        .map(|r| PriorStage {
                            phase: r.phase,
                            version_id: r.version_id,
                            payload: r.payload.clone(),
                            remote_id: r.remote_id.clone(),
                            in_chain: r.in_chain,
                        })
                        .collect(),
                };
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("chain:{:?}", chain_previous_id(&input)));
                match self.synthesis_error {
                    Some("provider") => {
                        return Err(StageFailure::ProviderTransport(
                            SasooError::ProviderTransport("transport".into()),
                        ));
                    }
                    Some("storage") => {
                        return Err(StageFailure::Other(SasooError::StorageBusy("busy".into())));
                    }
                    Some("fence") => {
                        return Err(StageFailure::Other(SasooError::FenceLost("lost".into())));
                    }
                    Some("cancel") => {
                        return Err(StageFailure::Other(SasooError::Conflict(
                            "cancelled".into(),
                        )));
                    }
                    _ => {}
                }
            }
            self.events.lock().unwrap().push(format!("end:{phase:?}"));
            let skip = self.review && matches!(phase, P::Recipe | P::DeepDive);
            let reason = if phase == P::DeepDive {
                "review_paper"
            } else {
                "not_applicable_recipe"
            };
            let result = if skip {
                json!({"skipped":true, "reason":reason}).to_string()
            } else if phase == P::Screening {
                json!({"paper_type":self.paper_type}).to_string()
            } else {
                json!({"phase":format!("{phase:?}")}).to_string()
            };
            let id = if skip {
                None
            } else if phase == P::DeepDive {
                self.deep_id
            } else if phase == P::Recipe {
                Some("recipe-id")
            } else if phase == P::Visual {
                Some("visual-id")
            } else {
                None
            };
            Ok(row(phase, &result, id))
        })
    }
    fn save_synthesis_transport_error<'a>(
        &'a self,
        _: SasooError,
        _: &'a [PriorStage],
    ) -> BoxFuture<'a, Result<PriorStage>> {
        Box::pin(async move {
            self.events
                .lock()
                .unwrap()
                .push("synthesis-error-saved".into());
            Ok(row(P::Synthesis, "{\"error\":\"transport\"}", None))
        })
    }
    fn visualization_supported(&self) -> bool {
        self.visualization
    }
}
fn driver(states: Vec<(&'static str, bool, bool)>) -> Driver {
    Driver {
        states: Mutex::new(states),
        events: Mutex::new(vec![]),
        barrier: None,
        review: false,
        paper_type: "article",
        deep_id: Some("deep-id"),
        visualization: false,
        synthesis_error: None,
    }
}
#[tokio::test]
async fn ready_idle_executes_both_stages_at_barrier_and_preserves_result_order() {
    let mut d = driver(vec![("ready", false, true)]);
    d.barrier = Some(Arc::new(Barrier::new(2)));
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        run_pipeline(&d, &CancellationToken::new(), true, true),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        result.stages.iter().map(|x| x.phase).collect::<Vec<_>>(),
        vec![
            P::Screening,
            P::Citation,
            P::Visual,
            P::Recipe,
            P::DeepDive,
            P::Synthesis
        ]
    );
    assert!(
        d.events
            .lock()
            .unwrap()
            .contains(&"chain:Some(\"deep-id\")".to_string())
    );
}
#[tokio::test]
async fn nonready_or_refresh_or_unpinned_rereads_after_citation() {
    for first in [
        ("pending", false, true),
        ("ready", true, true),
        ("ready", false, false),
    ] {
        let d = driver(vec![first, ("refreshed", false, true)]);
        run_pipeline(&d, &CancellationToken::new(), true, true)
            .await
            .unwrap();
        let e = d.events.lock().unwrap();
        let index = |s: &str| e.iter().position(|x| x == s).unwrap();
        assert!(index("end:Citation") < index("snapshot:refreshed:false"));
        assert!(index("snapshot:refreshed:false") < index("visual:refreshed"));
        assert!(e.contains(&"visual-prior:[Screening, Citation]".to_owned()));
    }
}
#[tokio::test]
async fn review_skips_synthesis_and_runs_review_map_after_deep_dive() {
    let mut d = driver(vec![("pending", false, false), ("pending", false, false)]);
    d.review = true;
    let r = run_pipeline(&d, &CancellationToken::new(), true, true)
        .await
        .unwrap();
    assert!(r.synthesis_skipped);
    assert_eq!(
        r.stages.iter().map(|x| x.phase).collect::<Vec<_>>(),
        vec![
            P::Screening,
            P::Citation,
            P::Visual,
            P::Recipe,
            P::DeepDive,
            P::ReviewMap
        ]
    );
}
#[tokio::test]
async fn chain_resets_on_missing_id_and_ignores_other_provider() {
    for (same, id, expected) in [
        (true, None, "chain:None"),
        (
            false,
            Some("other-provider-id"),
            "chain:Some(\"recipe-id\")",
        ),
    ] {
        let mut d = driver(vec![("pending", false, false), ("pending", false, false)]);
        d.deep_id = id;
        let r = run_pipeline(&d, &CancellationToken::new(), true, same)
            .await
            .unwrap();
        assert_eq!(r.stages[4].in_chain, same);
        assert!(d.events.lock().unwrap().contains(&expected.to_string()));
    }
}
#[tokio::test]
async fn transport_error_does_not_cancel_visualization() {
    let mut d = driver(vec![("pending", false, false), ("pending", false, false)]);
    d.visualization = true;
    d.synthesis_error = Some("provider");
    let r = run_pipeline(&d, &CancellationToken::new(), true, true)
        .await
        .unwrap();
    assert_eq!(r.stages.last().unwrap().phase, P::Visualization);
    let e = d.events.lock().unwrap();
    assert!(e.contains(&"end:Visualization".to_owned()));
    assert!(e.contains(&"synthesis-error-saved".to_owned()));
}

#[tokio::test]
async fn storage_fence_and_cancel_failures_do_not_become_synthesis_transport_rows() {
    for kind in ["storage", "fence", "cancel"] {
        let mut d = driver(vec![("pending", false, false), ("pending", false, false)]);
        d.synthesis_error = Some(kind);
        let error = run_pipeline(&d, &CancellationToken::new(), true, true)
            .await
            .err()
            .unwrap();
        assert!(matches!(
            (kind, error),
            ("storage", SasooError::StorageBusy(_))
                | ("fence", SasooError::FenceLost(_))
                | ("cancel", SasooError::Conflict(_))
        ));
        assert!(
            !d.events
                .lock()
                .unwrap()
                .contains(&"synthesis-error-saved".to_string())
        );
    }
    let d = driver(vec![]);
    let token = CancellationToken::new();
    token.cancel();
    assert!(matches!(
        run_pipeline(&d, &token, true, true).await,
        Err(SasooError::Conflict(_))
    ));
    assert!(d.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn article_and_letter_follow_python_stage_order() {
    for kind in ["article", "letter"] {
        let mut d = driver(vec![("pending", false, false), ("pending", false, false)]);
        d.paper_type = kind;
        let r = run_pipeline(&d, &CancellationToken::new(), true, true)
            .await
            .unwrap();
        assert_eq!(
            r.stages.iter().map(|p| p.phase).collect::<Vec<_>>(),
            vec![
                P::Screening,
                P::Citation,
                P::Visual,
                P::Recipe,
                P::DeepDive,
                P::Synthesis
            ]
        );
        assert!(
            r.stages[0].payload["result"]
                .as_str()
                .unwrap()
                .contains(kind)
        );
    }
}
