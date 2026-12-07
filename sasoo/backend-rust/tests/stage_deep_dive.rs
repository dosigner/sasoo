mod stage_support;
use sasoo_backend::analysis::{
    deep_dive::{DeepDiveExecutor, StageSource},
    graph::{AnalysisPhase, PhaseExecutor, StageInput},
    review_map::ReviewMapExecutor,
};
use stage_support::*;

#[tokio::test]
async fn deep_dive_and_review_map_match_python_requests_and_rows() {
    let doc = fixture();
    let cases = doc["deep_dive"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        assert!(case["error"].is_null(), "{}", case["name"]);
        let ctx = context(
            "deep_dive",
            provider_of(case["provider"].as_str().unwrap()),
            &case["choice"],
        );
        let gateway = OracleGateway::new(case);
        let (source, pdf_sha256) = source_of(&case["source"]);
        let source = StageSource {
            source,
            pdf_sha256,
            chained: true,
        };
        let mut stage = StageInput {
            prior: vec![
                prior(AnalysisPhase::Screening, &case["screening"], None),
                prior(AnalysisPhase::Citation, &case["citation_text"], None),
                prior(AnalysisPhase::Visual, &case["visual_text"], None),
                prior(
                    AnalysisPhase::Recipe,
                    &case["recipe_text"],
                    case["previous_id"].as_str().map(str::to_owned),
                ),
            ],
            ..input(AnalysisPhase::DeepDive)
        };
        let executor = DeepDiveExecutor {
            deep_dive_input: case["deep_dive_input"].as_str().unwrap().into(),
            source: source.clone(),
            system_instruction: String::new(),
            single_attempt: false,
            max_output_tokens: None,
        };
        let out = executor.run(&ctx, &gateway, &stage).await.unwrap();
        assert_eq!(
            out.payload, case["rows"][0],
            "{} deep_dive row",
            case["name"]
        );
        if out.skip_reason.as_deref() == Some("review_paper") {
            stage
                .prior
                .push(prior(AnalysisPhase::DeepDive, &out.payload["result"], None));
            stage.phase = AnalysisPhase::ReviewMap;
            let review = ReviewMapExecutor {
                deep_dive_input: case["deep_dive_input"].as_str().unwrap().into(),
                source,
                system_instruction: String::new(),
                single_attempt: false,
            };
            let map = review.run(&ctx, &gateway, &stage).await.unwrap();
            let mut expected = case["rows"][1].clone();
            // Provider failure does not prove zero usage.
            if case["name"].as_str().unwrap().contains("review_map_http_") {
                expected["tokens_in"] = serde_json::Value::Null;
                expected["tokens_out"] = serde_json::Value::Null;
                expected["cost_usd"] = serde_json::Value::Null;
            }
            assert_eq!(map.payload, expected, "{} review_map row", case["name"]);
        } else {
            assert_eq!(
                case["rows"].as_array().unwrap().len(),
                1,
                "{}",
                case["name"]
            );
        }
        gateway.finished();
    }
}

#[tokio::test]
async fn review_map_propagates_fence_storage_and_cancel_failures() {
    use sasoo_backend::{
        analysis::graph::ProviderGateway,
        error::{Result, SasooError},
        providers::{
            transport::BoxFuture,
            types::{NewRequestSpec, ProviderOutcome},
        },
        types::{CommitScope, LocalRequestId},
    };
    struct Failing<'a> {
        scope: CommitScope,
        kind: &'a str,
    }
    impl ProviderGateway for Failing<'_> {
        fn scope(&self) -> CommitScope {
            self.scope.clone()
        }
        fn call(
            &self,
            _: NewRequestSpec,
        ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
            Box::pin(async move {
                Err(match self.kind {
                    "fence" => SasooError::FenceLost("lost".into()),
                    "storage" => SasooError::StorageBusy("busy".into()),
                    "cancel" => SasooError::Conflict("cancelled".into()),
                    _ => SasooError::ProviderTransport("failed".into()),
                })
            })
        }
    }
    let fixture = fixture();
    let case = fixture["deep_dive"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "deep_openai_review_map_ok")
        .unwrap();
    let ctx = context("deep_dive", provider_of("openai"), &case["choice"]);
    let (source, pdf_sha256) = source_of(&case["source"]);
    let executor = ReviewMapExecutor {
        deep_dive_input: case["deep_dive_input"].as_str().unwrap().into(),
        source: StageSource {
            source,
            pdf_sha256,
            chained: true,
        },
        system_instruction: String::new(),
        single_attempt: false,
    };
    let input = input(AnalysisPhase::ReviewMap);
    for kind in ["fence", "storage", "cancel"] {
        let error = executor
            .run(
                &ctx,
                &Failing {
                    scope: ctx.scope.clone(),
                    kind,
                },
                &input,
            )
            .await
            .err()
            .expect("error must propagate");
        assert!(matches!(
            (kind, error),
            ("fence", SasooError::FenceLost(_))
                | ("storage", SasooError::StorageBusy(_))
                | ("cancel", SasooError::Conflict(_))
        ));
    }
    let result = executor
        .run(
            &ctx,
            &Failing {
                scope: ctx.scope.clone(),
                kind: "provider",
            },
            &input,
        )
        .await
        .unwrap();
    assert!(
        result.payload["result"]
            .as_str()
            .unwrap()
            .contains("리뷰 지도를 만들지 못했어요")
    );
    assert!(result.payload["tokens_in"].is_null());
    assert!(result.payload["tokens_out"].is_null());
    assert!(result.payload["cost_usd"].is_null());
}
