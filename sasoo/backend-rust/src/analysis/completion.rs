//! Validation of saved analysis rows. This does not assess scientific correctness.
use crate::{
    analysis::{
        graph::{AnalysisPhase, InputCoverage, StageOutput},
        stage::{
            REVIEW_SKIP_REASON, paper_type, parse_summary_json, stage_schema, truthy,
            validate_summary_extensions, workflow_gate,
        },
    },
    error::{Result, SasooError},
    types::{Json, StageVerdict},
};
use std::collections::HashMap;

fn invalid(reason: impl Into<String>) -> StageVerdict {
    StageVerdict::Invalid {
        reason: reason.into(),
    }
}
fn partial(reason: impl Into<String>) -> StageVerdict {
    StageVerdict::Partial {
        reason: reason.into(),
    }
}

fn phase_name(phase: AnalysisPhase) -> &'static str {
    match phase {
        AnalysisPhase::Screening => "screening",
        AnalysisPhase::Citation => "citation",
        AnalysisPhase::Visual => "visual",
        AnalysisPhase::Recipe => "recipe",
        AnalysisPhase::DeepDive => "deep_dive",
        AnalysisPhase::Synthesis => "synthesis",
        AnalysisPhase::Visualization => "visualization",
        AnalysisPhase::ReviewMap => "review_map",
    }
}

/// Validate the analysis core and the optional visualization checkpoint.
pub fn validate_analysis_core(outputs: &HashMap<AnalysisPhase, StageOutput>) -> Result<()> {
    use AnalysisPhase::*;
    let missing =
        || SasooError::Incomplete("Required analysis core stage is missing or invalid".into());
    let required = |phase| -> Result<&StageOutput> {
        let output = outputs.get(&phase).ok_or_else(missing)?;
        if output.payload.get("phase").and_then(Json::as_str) != Some(phase_name(phase)) {
            return Err(missing());
        }
        Ok(output)
    };
    let valid = |phase| -> Result<()> {
        if validate_stage(phase, required(phase)?) != StageVerdict::Valid {
            return Err(missing());
        }
        Ok(())
    };
    for phase in [Screening, Citation, Visual] {
        valid(phase)?;
    }
    let screening = required(Screening)?.payload["result"]
        .as_str()
        .ok_or_else(missing)?;
    let screening_json = parse_summary_json(screening).map_err(|_| missing())?;
    for phase in [Recipe, DeepDive] {
        let output = required(phase)?;
        let (skip, reason) = workflow_gate(Some(screening), phase_name(phase));
        let expected = if skip {
            StageVerdict::SkippedWithReason { reason }
        } else {
            StageVerdict::Valid
        };
        if validate_stage(phase, output) != expected {
            return Err(missing());
        }
    }
    if paper_type(&screening_json) == "review" {
        if required(DeepDive)?.skip_reason.as_deref() != Some(REVIEW_SKIP_REASON)
            || outputs.contains_key(&Synthesis)
        {
            return Err(missing());
        }
        valid(ReviewMap)?;
    } else if required(Recipe)?.skip_reason.is_some() && required(DeepDive)?.skip_reason.is_some() {
        // The gate and both stored skip reasons were checked above.
        if [Synthesis, Visualization, ReviewMap]
            .iter()
            .any(|p| outputs.contains_key(p))
        {
            return Err(missing());
        }
    } else {
        valid(Synthesis)?;
        if outputs.contains_key(&ReviewMap) {
            return Err(missing());
        }
    }
    if outputs.contains_key(&Visualization) {
        if paper_type(&screening_json) == "review" {
            return Err(missing());
        }
        valid(Visualization)?;
    }
    Ok(())
}

// The pinned schemas use these JSON Schema keywords; unknown keywords fail closed.
fn schema_valid(value: &Json, schema: &Json) -> bool {
    let Some(schema) = schema.as_object() else {
        return false;
    };
    if schema.keys().any(|k| {
        !matches!(
            k.as_str(),
            "type"
                | "properties"
                | "required"
                | "items"
                | "enum"
                | "minimum"
                | "maximum"
                | "minItems"
                | "maxItems"
        )
    }) {
        return false;
    }
    let type_ok = match schema.get("type").and_then(Json::as_str) {
        None => true,
        Some("object") => value.is_object(),
        Some("array") => value.is_array(),
        Some("string") => value.is_string(),
        Some("number") => value.is_number(),
        Some("integer") => value
            .as_f64()
            .is_some_and(|n| n.is_finite() && n.fract() == 0.0),
        Some("boolean") => value.is_boolean(),
        _ => false,
    };
    if !type_ok
        || schema
            .get("enum")
            .and_then(Json::as_array)
            .is_some_and(|e| !e.contains(value))
    {
        return false;
    }
    if let Some(n) = value.as_f64()
        && (schema
            .get("minimum")
            .and_then(Json::as_f64)
            .is_some_and(|min| n < min)
            || schema
                .get("maximum")
                .and_then(Json::as_f64)
                .is_some_and(|max| n > max))
    {
        return false;
    }
    if let Some(object) = value.as_object() {
        if schema
            .get("required")
            .and_then(Json::as_array)
            .is_some_and(|keys| {
                keys.iter()
                    .any(|k| k.as_str().is_none_or(|k| !object.contains_key(k)))
            })
        {
            return false;
        }
        if let Some(props) = schema.get("properties").and_then(Json::as_object)
            && props
                .iter()
                .any(|(key, child)| object.get(key).is_some_and(|v| !schema_valid(v, child)))
        {
            return false;
        }
    }
    if let Some(items) = value.as_array()
        && (schema
            .get("minItems")
            .and_then(Json::as_u64)
            .is_some_and(|n| (items.len() as u64) < n)
            || schema
                .get("maxItems")
                .and_then(Json::as_u64)
                .is_some_and(|n| (items.len() as u64) > n)
            || schema
                .get("items")
                .is_some_and(|s| items.iter().any(|v| !schema_valid(v, s))))
    {
        return false;
    }
    true
}

/// Validate the newest result; callers must not fall back to an older valid row.
pub fn validate_stage(phase: AnalysisPhase, output: &StageOutput) -> StageVerdict {
    if matches!(output.coverage, InputCoverage::Partial { .. }) {
        return partial("Input coverage is partial");
    }
    let row = &output.payload;
    let Some(text) = row.get("result").and_then(Json::as_str) else {
        return invalid("Result text is missing");
    };
    let Ok(payload) = parse_summary_json(text) else {
        return invalid("Result is not a valid JSON object");
    };
    if payload.get("error").is_some() || payload.get("_parse_error").is_some() {
        return invalid("Result contains an error");
    }
    if payload.get("incomplete").is_some_and(truthy)
        || payload
            .get("response_status")
            .is_some_and(|s| !s.is_null() && s.as_str() != Some("completed"))
    {
        return partial("Response is incomplete");
    }
    if payload.get("skipped").and_then(Json::as_bool) == Some(true) {
        let reason = payload
            .get("reason")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty());
        if matches!(phase, AnalysisPhase::Recipe | AnalysisPhase::DeepDive)
            && row.get("model_used").and_then(Json::as_str) == Some("system")
            && let Some(reason) = reason
            && output.skip_reason.as_deref() == Some(reason)
        {
            return StageVerdict::SkippedWithReason {
                reason: reason.to_owned(),
            };
        }
        return partial("Skip reason is not verified");
    }
    if output.skip_reason.is_some() {
        return partial("Skip metadata differs from result");
    }
    if payload.get("_partial").is_some_and(truthy) {
        return partial("Result is partial");
    }
    // Reference contexts are verbatim PDF excerpts. Repeated text in them
    // says nothing about the quality of the generated interpretation.
    let mut repetition_input;
    let checked = if phase == AnalysisPhase::Citation {
        repetition_input = payload.clone();
        if let Some(entries) = repetition_input
            .get_mut("top_cited")
            .and_then(Json::as_array_mut)
        {
            for entry in entries {
                if let Some(contexts) = entry.get_mut("cite_contexts").and_then(Json::as_array_mut)
                {
                    for context in contexts {
                        if let Some(fields) = context.as_object_mut() {
                            fields.remove("sentence");
                        }
                    }
                }
            }
        }
        &repetition_input
    } else {
        &payload
    };
    if crate::analysis::stage::has_degenerate_repetition(checked) {
        return invalid("Result contains degenerate repetition");
    }
    let required: &[(&str, &str)] = match phase {
        AnalysisPhase::Screening => &[
            ("domain", "string"),
            ("summary", "string"),
            ("key_topics", "array"),
        ],
        AnalysisPhase::Citation => &[
            ("total_references", "integer"),
            ("top_cited", "array"),
            ("citation_distribution", "object"),
        ],
        AnalysisPhase::Visual => &[
            ("quality_summary", "string"),
            ("key_findings_from_visuals", "array"),
        ],
        AnalysisPhase::Recipe => &[
            ("title", "string"),
            ("objective", "string"),
            ("parameters", "array"),
            ("steps", "array"),
        ],
        AnalysisPhase::DeepDive => &[
            ("problem_definition", "string"),
            ("method_summary", "string"),
            ("key_results", "string"),
            ("section_answers", "array"),
            ("transfer_checks", "array"),
        ],
        AnalysisPhase::Synthesis => &[
            ("problem_sentence", "string"),
            ("method_sentence", "string"),
            ("key_metrics", "array"),
            ("equations", "array"),
            ("result_figures", "array"),
            ("key_parameters", "array"),
        ],
        AnalysisPhase::ReviewMap => &[
            ("field_overview", "string"),
            ("parts", "array"),
            ("future_directions", "array"),
            ("reading_paths", "array"),
        ],
        AnalysisPhase::Visualization => {
            return if row["model_used"] == "system"
                && crate::analysis::visualization::valid_plan(&payload)
            {
                StageVerdict::Valid
            } else {
                partial("Visualization plan is incomplete or unsupported")
            };
        }
    };
    for (key, kind) in required {
        let Some(value) = payload.get(*key) else {
            return partial(format!("Required field {key} is missing"));
        };
        if !schema_valid(value, &serde_json::json!({"type": kind}))
            || (*kind == "integer" && value.as_i64().is_none() && value.as_u64().is_none())
            || (*kind == "string" && value.as_str().is_none_or(|s| s.trim().is_empty()))
        {
            return partial(format!("Required field {key} is invalid"));
        }
    }
    if phase != AnalysisPhase::Citation {
        let Ok(schema) = stage_schema(phase_name(phase)) else {
            return invalid("Stage schema is unavailable");
        };
        if !schema_valid(&payload, &schema) {
            return partial("Result does not match the stage schema");
        }
    } else {
        match payload.get("interpretation_status").and_then(Json::as_str) {
            Some("failed") => return invalid("Citation interpretation failed"),
            Some("completed")
                if payload
                    .get("summary")
                    .and_then(Json::as_str)
                    .is_none_or(|s| s.trim().is_empty()) =>
            {
                return partial("Citation interpretation is missing");
            }
            None | Some("completed" | "local_only") => {}
            _ => return partial("Citation interpretation status is unknown"),
        }
    }
    if phase == AnalysisPhase::Visual
        && (payload.get("artifacts_partial").is_some_and(truthy)
            || payload.get("visual_ready").and_then(Json::as_bool) == Some(false)
            || payload
                .get("visual_state")
                .is_some_and(|s| s.as_str() != Some("ready")))
    {
        return partial("Visual artifacts are partial");
    }
    if payload
        .get("_input_coverage")
        .and_then(|v| v.get("status"))
        .and_then(Json::as_str)
        == Some("partial")
    {
        return partial("Input coverage is partial");
    }
    if phase == AnalysisPhase::DeepDive && validate_summary_extensions(&payload).is_err() {
        return partial("Deep dive extensions are invalid");
    }
    StageVerdict::Valid
}

// Preserve case because SI prefixes such as m and M differ.
pub(super) fn evidence_text(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfkc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Resolve evidence only against the page-marked document, never against model output.
pub fn verify_source_evidence(
    phase: AnalysisPhase,
    output: &mut StageOutput,
    full_text: &str,
) -> Result<()> {
    use AnalysisPhase::{Citation, Recipe};
    if !matches!(phase, Citation | Recipe) || output.skip_reason.is_some() {
        return Ok(());
    }
    let Some(raw) = output.payload["result"].as_str() else {
        return Ok(());
    };
    let Ok(mut data) = serde_json::from_str::<Json>(raw) else {
        return Ok(());
    };
    let field = if phase == Citation {
        "top_cited"
    } else {
        "parameters"
    };
    let filled = |list: &Json| list.as_array().is_some_and(|a| !a.is_empty());
    if !filled(&data[field]) && !filled(&data["flow"]["nodes"]) {
        return Ok(());
    }
    let mut pages = Vec::new();
    let mut current = None;
    let mut text = String::new();
    for line in full_text.lines() {
        if let Some(label) = line
            .trim()
            .strip_prefix("--- Page ")
            .and_then(|s| s.strip_suffix(" ---"))
        {
            if let Some(page) = current.take() {
                pages.push((page, evidence_text(&text)));
            }
            text.clear();
            current = label.parse::<u64>().ok().filter(|n| *n > 0);
        } else if current.is_some() {
            text.push_str(line);
            text.push('\n');
        }
    }
    if let Some(page) = current {
        pages.push((page, evidence_text(&text)));
    }
    for node in data
        .pointer_mut("/flow/nodes")
        .and_then(Json::as_array_mut)
        .into_iter()
        .flatten()
    {
        node["evidence_status"] = Json::from(super::recipe::step_status(node, &pages));
    }
    for item in data
        .get_mut(field)
        .and_then(Json::as_array_mut)
        .into_iter()
        .flatten()
        .filter(|v| v.is_object())
    {
        if phase == Citation {
            super::citation::verify_contexts(item, &pages);
        } else {
            item["evidence_status"] = Json::from(super::recipe::parameter_status(item, &pages));
        }
    }
    output.payload["result"] = Json::from(data.to_string());
    Ok(())
}
