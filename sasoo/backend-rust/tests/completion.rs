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

#[test]
fn review_uses_map_even_if_applicability_conflicts() {
    use sasoo_backend::analysis::stage::workflow_gate;
    let screening = json!({"paper_type":"review","relevance_score":0.1,"recipe_applicable":true,"confidence":0.2}).to_string();
    for (phase, reason) in [
        ("recipe", "not_applicable_recipe"),
        ("deep_dive", "review_paper"),
    ] {
        assert_eq!(
            workflow_gate(Some(&screening), phase),
            (true, reason.to_owned())
        );
    }
}

fn verified(phase: AnalysisPhase, data: Value, source: &str) -> Value {
    let mut output = row(data);
    sasoo_backend::analysis::completion::verify_source_evidence(phase, &mut output, source)
        .unwrap();
    serde_json::from_str(output.payload["result"].as_str().unwrap()).unwrap()
}

#[test]
fn citation_requires_a_unique_page_and_the_right_reference_context() {
    let source = "--- Page 1 ---\nRepeated [3].\nAnother method [2].\n--- Page 2 ---\nRepeated [3].\nMeasured optics [1].";
    let data = json!({"top_cited":[
        {"cite_contexts":[{"sentence":"Measured optics [1]."}],"evidence_context":"Measured optics"},
        {"cite_contexts":[{"sentence":"Another method [2]."}],"evidence_context":"Measured optics","evidence_status":"verified","evidence_page":2},
        {"cite_contexts":[{"sentence":"Repeated [3]."}],"evidence_context":"Repeated"}
    ]});
    let result = verified(AnalysisPhase::Citation, data, source);
    let refs = &result["top_cited"];
    assert_eq!(refs[0]["evidence_page"], 2);
    assert_eq!(refs[0]["evidence_status"], "verified");
    assert_eq!(refs[1]["cite_contexts"][0]["evidence_page"], 1);
    for i in [1, 2] {
        assert_eq!(refs[i]["evidence_status"], "unverified");
        assert!(refs[i]["evidence_page"].is_null());
    }
}

#[test]
fn recipe_pairs_each_value_with_its_unit_on_the_claimed_page() {
    let quote = "Power was 10 mW, 20 MW and 110 W at 1.55E3 nm.";
    let source = format!("--- Page 1 ---\nMethods\n--- Page 2 ---\n{quote}");
    for (value, unit, page, tag, status) in [
        ("1550", "nm", 2, "explicit", "verified"),
        ("10", "mW", 2, "explicit", "verified"),
        ("10", "MW", 2, "explicit", "unit_mismatch"),
        ("10", "m", 2, "explicit", "unit_mismatch"),
        ("10", "W", 2, "explicit", "unit_mismatch"),
        ("11", "W", 2, "explicit", "value_mismatch"),
        ("10", "mW", 1, "explicit", "page_mismatch"),
        ("10", "mW", 2, "inferred", "inferred"),
        ("10", "mW", 0, "explicit", "unverified"),
    ] {
        let data = json!({"parameters":[{"value":value,"unit":unit,"source_tag":tag,"evidence_quote":quote,"evidence_page":page,"evidence_status":"verified"}]});
        let result = verified(AnalysisPhase::Recipe, data, &source);
        assert_eq!(
            result["parameters"][0]["evidence_status"], status,
            "{value} {unit}"
        );
    }
}

#[test]
fn recipe_card_gets_checked_rows_only() {
    use sasoo_backend::analysis::recipe::evidence_anchors;
    let raw = json!({"parameters":[
        {"name":"wavelength","value":"1550","unit":"nm","source_tag":"explicit","evidence_quote":"1550 nm","evidence_page":1},
        {"name":"wrong unit","value":"1550","unit":"mm","source_tag":"explicit","evidence_quote":"1550 nm","evidence_page":1}
    ]});
    assert!(evidence_anchors(&raw).is_none());
    let checked = verified(
        AnalysisPhase::Recipe,
        raw,
        "--- Page 1 ---\nWavelength 1550 nm.",
    );
    let anchors = evidence_anchors(&checked).unwrap();
    assert_eq!(anchors["summary"]["verified"], 1);
    assert_eq!(anchors["anchors"][0]["matched_page"], 1);
    assert_eq!(
        anchors["anchors"][1]["display_status"],
        "UNVERIFIED_VALUE_MISMATCH"
    );
    assert_eq!(anchors["anchors"][1]["failure_detail"], "unit_mismatch");
}

#[test]
fn recipe_does_not_verify_excerpts_that_cut_a_quantity() {
    for (source, value, unit, quote) in [
        ("110 mW", "10", "mW", "10 mW"),
        ("10 mm", "10", "m", "10 m"),
        ("−10 mW", "10", "mW", "10 mW"),
        ("10 mW", "10 MW", "", "10 mW"),
        ("10.5 mW", "10", "", "10"),
    ] {
        let raw = json!({"parameters":[{"value":value,"unit":unit,"source_tag":"explicit","evidence_quote":quote,"evidence_page":1}]});
        let checked = verified(
            AnalysisPhase::Recipe,
            raw,
            &format!("--- Page 1 ---\n{source}"),
        );
        assert_ne!(
            checked["parameters"][0]["evidence_status"], "verified",
            "{source}"
        );
    }
}

#[test]
fn citation_source_repetition_is_distinct_from_generated_repetition() {
    let repeated = "Repeated ".repeat(180);
    let mut result = json!({
        "total_references":1,"top_cited":[{"cite_contexts":[{"sentence":repeated}]}],
        "citation_distribution":{},"summary":"Local paper","interpretation_status":"completed"
    });
    assert_eq!(
        validate_stage(AnalysisPhase::Citation, &row(result.clone())),
        StageVerdict::Valid
    );
    result["top_cited"][0]["why_cited"] = json!(repeated);
    assert!(matches!(
        validate_stage(AnalysisPhase::Citation, &row(result)),
        StageVerdict::Invalid { .. }
    ));
}
