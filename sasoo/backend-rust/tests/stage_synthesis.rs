//! Synthesis stage against tests/stage_oracle_synthesis.py recordings (synthesis-v1.json).
mod stage_support;
use sasoo_backend::analysis::{
    deep_dive::StageSource,
    graph::{AnalysisPhase, PhaseExecutor, StageInput},
    screening::stage::python_dumps,
    synthesis::{
        SynthesisExecutor,
        evidence_numeric::{normalize_text, numeric_tokens},
        norm_figure_num, recipe_param_names, strip_emoji, validate_synthesis,
    },
};
use serde_json::{Value, json};
use stage_support::*;

fn synthesis_fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/stage/synthesis-v1.json"
    );
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn numeric_tokens_match_python() {
    let doc = synthesis_fixture();
    let cases = doc["numeric"].as_array().unwrap();
    assert!(cases.len() >= 50);
    for case in cases {
        let text = case["text"].as_str().unwrap();
        let normalized = normalize_text(text);
        assert_eq!(
            normalized,
            case["normalized"].as_str().unwrap(),
            "normalize {text:?}"
        );
        let tokens: Vec<Value> = numeric_tokens(&normalized)
            .into_iter()
            .map(|(n, lit)| json!([n.negative, n.digits, n.exponent as i64, lit]))
            .collect();
        assert_eq!(Value::Array(tokens), case["tokens"], "tokens {text:?}");
    }
}

#[test]
fn validate_and_helpers_match_python() {
    let doc = synthesis_fixture();
    for case in doc["validate"].as_array().unwrap() {
        let got = validate_synthesis(
            &case["data"],
            case["doc"].as_str().unwrap(),
            &strings(&case["figures"]),
            &strings(&case["params"]),
        );
        match got {
            Ok((out, dropped)) => {
                assert_eq!(
                    python_dumps(&out, false),
                    case["out"].as_str().unwrap(),
                    "{} out",
                    case["name"]
                );
                assert_eq!(
                    python_dumps(&dropped, false),
                    python_dumps(&case["dropped"], false),
                    "{} dropped",
                    case["name"]
                );
            }
            Err(message) => assert_eq!(
                message,
                case["error"].as_str().unwrap(),
                "{} error",
                case["name"]
            ),
        }
    }
    let helpers = &doc["helpers"];
    for (input, want) in helpers["norm_figure_num"].as_object().unwrap() {
        assert_eq!(
            norm_figure_num(Some(&json!(input))),
            want.as_str().unwrap(),
            "figure {input:?}"
        );
    }
    for (input, want) in helpers["strip_emoji"].as_object().unwrap() {
        assert_eq!(strip_emoji(&json!(input)), *want, "emoji {input:?}");
    }
    for (input, want) in helpers["recipe_param_names"].as_object().unwrap() {
        assert_eq!(
            recipe_param_names(input).unwrap(),
            strings(want),
            "params {input:?}"
        );
    }
}

#[tokio::test]
async fn synthesis_matches_python_requests_and_rows() {
    let doc = synthesis_fixture();
    let cases = doc["synthesis"].as_array().unwrap();
    assert!(cases.len() >= 25);
    for case in cases {
        assert!(case["error"].is_null(), "{}", case["name"]);
        let ctx = context(
            "synthesis",
            provider_of(case["provider"].as_str().unwrap()),
            &case["choice"],
        );
        let gateway = OracleGateway::new(case);
        let (source, pdf_sha256) = source_of(&case["source"]);
        let stage = StageInput {
            prior: vec![
                prior(AnalysisPhase::Screening, &case["screening"], None),
                prior(AnalysisPhase::Citation, &case["citation_text"], None),
                prior(AnalysisPhase::Visual, &case["visual_text"], None),
                prior(AnalysisPhase::Recipe, &case["recipe_text"], None),
                prior(
                    AnalysisPhase::DeepDive,
                    &case["deep_text"],
                    case["previous_id"].as_str().map(str::to_owned),
                ),
            ],
            ..input(AnalysisPhase::Synthesis)
        };
        let executor = SynthesisExecutor {
            visualization_input: case["visualization_input"].as_str().unwrap().into(),
            figures: case["figures"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        f[0].as_str().unwrap().to_owned(),
                        f[1].as_str().map(str::to_owned),
                    )
                })
                .collect(),
            body_text: case["body_text"].as_str().unwrap().into(),
            source: StageSource {
                source,
                pdf_sha256,
                chained: true,
            },
            system_instruction: case["system_instruction"].as_str().unwrap().into(),
            single_attempt: false,
        };
        let out = executor.run(&ctx, &gateway, &stage).await.unwrap();
        assert_eq!(
            case["rows"].as_array().unwrap().len(),
            1,
            "{}",
            case["name"]
        );
        assert_eq!(out.payload, case["rows"][0], "{} row", case["name"]);
        gateway.finished();
    }
}

#[tokio::test]
async fn synthesis_uses_the_last_participating_stage_id() {
    use sasoo_backend::{
        analysis::{
            graph::ProviderGateway,
            screening::stage::{ChainSource, previous_results},
        },
        error::{Result, SasooError},
        providers::{
            transport::BoxFuture,
            types::{InputPart, NewRequestSpec, ProviderOutcome},
        },
        types::{CommitScope, LocalRequestId, ProviderId},
    };
    use std::sync::Mutex;

    struct Capture(Mutex<Vec<NewRequestSpec>>, CommitScope);
    impl ProviderGateway for Capture {
        fn scope(&self) -> CommitScope {
            self.1.clone()
        }
        fn call(
            &self,
            spec: NewRequestSpec,
        ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
            Box::pin(async move {
                self.0.lock().unwrap().push(spec);
                Err(SasooError::Incomplete("captured request".into()))
            })
        }
    }

    let ctx = context(
        "synthesis",
        ProviderId::OpenAi,
        &json!({"model": "gpt-4o", "effort": null}),
    );
    let executor = SynthesisExecutor {
        visualization_input: "paper excerpt".into(),
        figures: vec![],
        body_text: "paper text".into(),
        source: StageSource {
            source: ChainSource::DocText("paper text".into()),
            pdf_sha256: None,
            chained: true,
        },
        system_instruction: String::new(),
        single_attempt: false,
    };
    let deep_text = json!("{\"summary\":\"independent deep dive\"}");
    for (in_chain, deep_id, recipe_id, expected_id) in [
        (
            false,
            Some("other-provider-id"),
            Some("recipe-id"),
            Some("recipe-id"),
        ),
        (false, None, Some("recipe-id"), Some("recipe-id")),
        (true, Some("deep-id"), Some("recipe-id"), Some("deep-id")),
        (true, None, Some("recipe-id"), None),
        (false, None, None, None),
    ] {
        let mut deep = prior(
            AnalysisPhase::DeepDive,
            &deep_text,
            deep_id.map(str::to_owned),
        );
        deep.in_chain = in_chain;
        let stage = StageInput {
            prior: vec![
                prior(
                    AnalysisPhase::Recipe,
                    &json!("{\"parameters\":[]}"),
                    recipe_id.map(str::to_owned),
                ),
                deep,
            ],
            ..input(AnalysisPhase::Synthesis)
        };
        assert!(previous_results(&stage).contains(&deep_text.as_str().unwrap().to_owned()));
        let gateway = Capture(Mutex::new(Vec::new()), ctx.scope.clone());
        assert!(executor.run(&ctx, &gateway, &stage).await.is_err());
        let requests = gateway.0.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].previous_id.as_deref(), expected_id);
        if expected_id.is_none() {
            assert!(requests[0].input.parts.iter().any(|part| matches!(part, InputPart::Text(text) if text.contains("independent deep dive"))));
        }
    }
}

#[tokio::test]
async fn synthesis_single_attempt_does_not_retry_malformed_output() {
    let doc = synthesis_fixture();
    let case = doc["synthesis"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "synth_openai_invalid_twice")
        .unwrap();
    let ctx = context("synthesis", provider_of("openai"), &case["choice"]);
    let gateway = OracleGateway::new(case);
    let (source, pdf_sha256) = source_of(&case["source"]);
    let stage = StageInput {
        prior: vec![
            prior(AnalysisPhase::Screening, &case["screening"], None),
            prior(AnalysisPhase::Citation, &case["citation_text"], None),
            prior(AnalysisPhase::Visual, &case["visual_text"], None),
            prior(AnalysisPhase::Recipe, &case["recipe_text"], None),
            prior(
                AnalysisPhase::DeepDive,
                &case["deep_text"],
                case["previous_id"].as_str().map(str::to_owned),
            ),
        ],
        ..input(AnalysisPhase::Synthesis)
    };
    let executor = SynthesisExecutor {
        visualization_input: case["visualization_input"].as_str().unwrap().into(),
        figures: case["figures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f[0].as_str().unwrap().to_owned(),
                    f[1].as_str().map(str::to_owned),
                )
            })
            .collect(),
        body_text: case["body_text"].as_str().unwrap().into(),
        source: StageSource {
            source,
            pdf_sha256,
            chained: true,
        },
        system_instruction: case["system_instruction"].as_str().unwrap().into(),
        single_attempt: true,
    };
    let output = executor.run(&ctx, &gateway, &stage).await.unwrap();
    assert_eq!(*gateway.calls.lock().unwrap(), 1);
    assert!(
        output.payload["result"]
            .as_str()
            .unwrap()
            .contains("_parse_error")
    );
}
