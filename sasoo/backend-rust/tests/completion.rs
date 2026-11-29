use sasoo_backend::{
    analysis::{
        completion::validate_stage,
        graph::{AnalysisPhase, InputCoverage, StageOutput},
    },
    types::StageVerdict,
};
use serde_json::{Value, json};

fn row(result: Value) -> StageOutput {
    StageOutput {
        payload: json!({"result": result.to_string(), "model_used": "model"}),
        request_ids: vec![],
        coverage: InputCoverage::Full,
        artifact_refs: vec![],
        skip_reason: None,
    }
}

#[test]
fn completion_rejects_partial_invalid_schema_and_untrusted_skips() {
    let valid = json!({"domain":"optics", "summary":"summary", "key_topics":[], "relevance_score":0.8, "is_experimental":true, "methodology_type":"experimental", "recipe_applicable":true, "deep_dive_applicable":true});
    assert_eq!(
        validate_stage(AnalysisPhase::Screening, &row(valid.clone())),
        StageVerdict::Valid
    );
    let mut partial = row(valid.clone());
    partial.coverage = InputCoverage::Partial {
        missing: vec!["page".into()],
    };
    assert!(matches!(
        validate_stage(AnalysisPhase::Screening, &partial),
        StageVerdict::Partial { .. }
    ));
    let mut bad = valid;
    bad["relevance_score"] = json!(2.0);
    assert!(matches!(
        validate_stage(AnalysisPhase::Screening, &row(bad)),
        StageVerdict::Partial { .. }
    ));
    let mut skip = row(json!({"skipped":true,"reason":"review_paper"}));
    skip.skip_reason = Some("review_paper".into());
    assert!(matches!(
        validate_stage(AnalysisPhase::DeepDive, &skip),
        StageVerdict::Partial { .. }
    ));
    skip.payload["model_used"] = json!("system");
    assert_eq!(
        validate_stage(AnalysisPhase::DeepDive, &skip),
        StageVerdict::SkippedWithReason {
            reason: "review_paper".into()
        }
    );
    assert!(matches!(
        validate_stage(AnalysisPhase::Screening, &skip),
        StageVerdict::Partial { .. }
    ));
}

#[test]
fn completion_preserves_errors_and_never_claims_unchecked_visualization() {
    assert!(matches!(
        validate_stage(AnalysisPhase::Citation, &row(json!({"_parse_error":"bad"}))),
        StageVerdict::Invalid { .. }
    ));
    assert!(matches!(
        validate_stage(
            AnalysisPhase::Visual,
            &row(
                json!({"quality_summary":"ok","key_findings_from_visuals":[],"visual_state":"pending"})
            )
        ),
        StageVerdict::Partial { .. }
    ));
    assert!(matches!(
        validate_stage(AnalysisPhase::Visualization, &row(json!({"items":[]}))),
        StageVerdict::Partial { .. }
    ));
}
