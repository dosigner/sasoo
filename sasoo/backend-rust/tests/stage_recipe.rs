mod stage_support;
use sasoo_backend::analysis::{
    flow,
    graph::{AnalysisPhase, PhaseExecutor, StageInput},
    recipe::RecipeExecutor,
};
use serde_json::Value;
use stage_support::*;

// Rust also asks how the steps connect. Add only that to the Python recording.
fn with_flow(mut case: Value) -> Value {
    fn extend(value: &mut Value) {
        const TAIL: &str = "reproducibility_score(0.0~1.0).";
        match value {
            Value::String(s) => *s = s.replace(TAIL, &format!("{TAIL}{}", flow::INSTRUCTION)),
            Value::Array(items) => items.iter_mut().for_each(extend),
            Value::Object(fields) => {
                if let Some(properties) = fields.get_mut("properties")
                    && properties.get("reproducibility_score").is_some()
                {
                    properties["flow"] = flow::schema();
                }
                fields.values_mut().for_each(extend);
            }
            _ => {}
        }
    }
    extend(&mut case["requests"]);
    case
}

#[tokio::test]
async fn recipe_matches_python_requests_and_rows() {
    let doc = fixture();
    let cases = doc["recipe"].as_array().unwrap();
    assert!(cases.len() >= 18);
    for case in cases {
        let case = &with_flow(case.clone());
        assert!(case["error"].is_null(), "{}", case["name"]);
        let ctx = context(
            "recipe",
            provider_of(case["provider"].as_str().unwrap()),
            &case["choice"],
        );
        let gateway = OracleGateway::new(case);
        let (source, pdf_sha256) = source_of(&case["source"]);
        let executor = RecipeExecutor {
            recipe_input: case["recipe_input"].as_str().unwrap().into(),
            source,
            pdf_sha256,
            system_instruction: String::new(),
            single_attempt: false,
            max_output_tokens: None,
        };
        let stage = StageInput {
            prior: vec![
                prior(AnalysisPhase::Screening, &case["screening"], None),
                prior(AnalysisPhase::Citation, &case["citation_text"], None),
                prior(
                    AnalysisPhase::Visual,
                    &case["visual_text"],
                    case["previous_id"].as_str().map(str::to_owned),
                ),
            ],
            ..input(AnalysisPhase::Recipe)
        };
        let out = executor.run(&ctx, &gateway, &stage).await.unwrap();
        gateway.finished();
        let mut expected = case["rows"][0].clone();
        // The longer prompt must not reuse the key of an older result.
        if expected["model_used"] != "system" {
            let key = out.payload["input_hash"].clone();
            assert_ne!(key, expected["input_hash"], "{} input hash", case["name"]);
            expected["input_hash"] = key;
        }
        assert_eq!(out.payload, expected, "{} row", case["name"]);
        assert_eq!(
            out.skip_reason.is_some(),
            case["rows"][0]["model_used"] == "system",
            "{}",
            case["name"]
        );
    }
}
