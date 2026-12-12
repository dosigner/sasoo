mod stage_support;
use sasoo_backend::analysis::{
    completion::validate_stage,
    graph::{AnalysisPhase, PhaseExecutor},
    screening::ScreeningExecutor,
};
use sasoo_backend::{
    providers::gemini::HYDROGEN,
    types::{ProviderId, StageVerdict},
};
use serde_json::{Value, json};
use stage_support::*;

#[tokio::test]
async fn screening_matches_python_requests_and_rows() {
    let doc = fixture();
    let cases = doc["screening"].as_array().unwrap();
    assert!(cases.len() >= 16);
    for case in cases {
        assert!(case["error"].is_null(), "{}", case["name"]);
        let ctx = context(
            "screening",
            provider_of(case["provider"].as_str().unwrap()),
            &case["choice"],
        );
        let gateway = OracleGateway::new(case);
        let executor = ScreeningExecutor {
            screening_input: case["screening_input"].as_str().unwrap().into(),
            single_attempt: false,
        };
        let out = executor
            .run(&ctx, &gateway, &input(AnalysisPhase::Screening))
            .await
            .unwrap();
        gateway.finished();
        assert_eq!(out.payload, case["rows"][0], "{} row", case["name"]);
        assert_eq!(
            out.request_ids.len(),
            case["requests"].as_array().unwrap().len()
        );
    }
}

#[tokio::test]
async fn hydrogen_screening_uses_low_and_rejects_unfinished_or_invalid_output() {
    let doc = fixture();
    let template = doc["screening"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "screening_gemini_ok")
        .unwrap();
    for (status, truncate) in [
        ("completed", false),
        ("incomplete", false),
        ("completed", true),
    ] {
        let mut case = template.clone();
        let body = &mut case["requests"][0]["body_json"];
        body["model"] = json!(HYDROGEN);
        body["generation_config"] = json!({
            "thinking_level": "low",
            "max_output_tokens": 4000
        });
        let mut response: Value =
            serde_json::from_str(case["responses"][0].as_str().unwrap()).unwrap();
        response["model"] = json!(HYDROGEN);
        response["status"] = json!(status);
        if truncate {
            response["steps"][0]["content"][0]["text"] = json!("{\"domain\":");
        }
        case["responses"][0] = json!(response.to_string());
        let gateway = OracleGateway::new(&case);
        let ctx = context(
            "screening",
            ProviderId::Gemini,
            &json!({"model": HYDROGEN, "effort": "medium"}),
        );
        let executor = ScreeningExecutor {
            screening_input: case["screening_input"].as_str().unwrap().into(),
            single_attempt: true,
        };
        let out = executor
            .run(&ctx, &gateway, &input(AnalysisPhase::Screening))
            .await
            .unwrap();
        gateway.finished();
        let result: Value = serde_json::from_str(out.payload["result"].as_str().unwrap()).unwrap();
        let verdict = validate_stage(AnalysisPhase::Screening, &out);
        if status == "completed" && !truncate {
            assert_eq!(result["domain"], "optics");
            assert!(matches!(verdict, StageVerdict::Valid));
        } else {
            assert!(result["_parse_error"].is_string(), "{result}");
            assert!(matches!(verdict, StageVerdict::Invalid { .. }));
        }
    }
}
