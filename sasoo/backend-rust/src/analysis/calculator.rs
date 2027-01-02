//! Render a model-selected equation with a fixed calculator, without executing model code.
use crate::{
    analysis::{config::ConfigSnapshot, stage::loads_unique, visualization},
    error::{Result, SasooError},
    providers::types::{InputPart, NewRequestSpec, ProviderInput},
    types::{Json, ProviderId},
};
use regex::{Captures, Regex};
use serde::Deserialize;
use serde_json::json;
use std::sync::LazyLock;

pub const MODE_LIMIT: &str = "development_calculator_v1";
const MODEL_ROLE: &str = "synthesis";
const MAX_VALUE: f64 = 1_000_000.0;
const EQUATION: &str = r"^([A-Za-z][A-Za-z0-9_]{0,15})\s*=\s*([+-]?[0-9]{1,7}(?:\.[0-9]{1,9})?)\s*[*×]\s*([A-Za-z][A-Za-z0-9_]{0,15})(?:\s*([+-])\s*([0-9]{1,7}(?:\.[0-9]{1,9})?))?$";
static AFFINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(EQUATION).expect("affine equation pattern"));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    equation: String,
    min: f64,
    max: f64,
    initial: f64,
}

fn invalid() -> SasooError {
    SasooError::Incomplete(
        "The calculator specification does not match a supported source equation".into(),
    )
}

fn bounded(n: f64) -> bool {
    n.is_finite() && n.abs() <= MAX_VALUE
}

fn affine(line: &str) -> Option<(Captures<'_>, f64, f64)> {
    let expression = (line.len() <= 120)
        .then(|| AFFINE.captures(line))
        .flatten()?;
    let coefficient: f64 = expression[2].parse().ok()?;
    let offset: f64 = expression
        .get(5)
        .map_or(Ok(0.0), |value| value.as_str().parse())
        .ok()?;
    let offset = if expression.get(4).is_some_and(|sign| sign.as_str() == "-") {
        -offset
    } else {
        offset
    };
    (expression[1] != expression[3]
        && coefficient != 0.0
        && bounded(coefficient)
        && bounded(offset))
    .then_some((expression, coefficient, offset))
}

fn candidates(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| affine(line).is_some())
        .take(8)
        .collect()
}

pub fn enabled(config: &ConfigSnapshot, text: &str) -> bool {
    visualization::html_enabled(config)
        && visualization::replayed(config)
        && config.snapshot().limits.get(MODE_LIMIT) == Some(&1)
        && !candidates(text).is_empty()
}

fn model(config: &ConfigSnapshot) -> Result<&str> {
    let snapshot = config.snapshot();
    snapshot
        .models
        .get(MODEL_ROLE)
        .filter(|_| snapshot.provider_roles.get(MODEL_ROLE) == Some(&ProviderId::OpenAi))
        .map(String::as_str)
        .ok_or_else(invalid)
}

pub fn request(config: &ConfigSnapshot, text: &str) -> Result<NewRequestSpec> {
    let candidates = candidates(text);
    if candidates.is_empty() {
        return Err(invalid());
    }
    Ok(NewRequestSpec {
        provider: ProviderId::OpenAi,
        model: model(config)?.into(),
        single_attempt: true,
        input: ProviderInput { parts: vec![InputPart::Text(candidates.join("\n"))] },
        instructions: Some("Select exactly one source equation line verbatim. Suggest a finite numeric demonstration interval min < max and an initial value within it. These are demonstration controls, not the paper's physical validity range. Return only the structured specification and never code.".into()),
        schema: Some(json!({"type":"object","properties":{
            "equation":{"type":"string"},"min":{"type":"number"},
            "max":{"type":"number"},"initial":{"type":"number"}
        }})),
        strict_schema: true,
        effort: None,
        previous_id: None,
        store: false,
        max_output_tokens: Some(1500),
        service_tier: None,
        source_identity: Some(config.snapshot().pdf_identity.source_sha256),
    })
}

pub fn decode(response: &Json) -> Result<Json> {
    if response["response_status"] != "completed" {
        return Err(invalid());
    }
    let text = response["text"]
        .as_str()
        .filter(|text| text.len() <= 1024)
        .ok_or_else(invalid)?;
    loads_unique(text).map_err(|_| invalid())
}

pub fn item(config: &ConfigSnapshot, text: &str, value: &Json) -> Result<Json> {
    let spec: Spec = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    let (expression, coefficient, offset) = affine(&spec.equation)
        .filter(|_| candidates(text).contains(&spec.equation.as_str()))
        .ok_or_else(invalid)?;
    if ![spec.min, spec.max, spec.initial].into_iter().all(bounded)
        || spec.min >= spec.max
        || !(spec.min..=spec.max).contains(&spec.initial)
        || coefficient * spec.min + offset == coefficient * spec.max + offset
    {
        return Err(invalid());
    }
    // Only grammar-checked symbols, operators and finite numbers enter the template.
    let html = include_str!("calculator.html")
        .replace("{{equation}}", &spec.equation)
        .replace("{{input}}", &expression[3])
        .replace("{{output}}", &expression[1])
        .replace("{{min}}", &spec.min.to_string())
        .replace("{{max}}", &spec.max.to_string())
        .replace("{{initial}}", &spec.initial.to_string())
        .replace("{{coefficient}}", &coefficient.to_string())
        .replace("{{offset}}", &offset.to_string());
    Ok(json!({
        "id":4,"title":"원문 식 계산기","tool":"html","diagram_type":"calculator",
        "category":"methodology","block":"method","status":"completed",
        "description":"추출한 식에 입력을 대입해 결과를 확인해요.",
        "html_code":html,"model_used":model(config)?,"provider":"openai",
        "scientific_validation":"unverified","calculator_spec":value
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_candidates_require_an_explicit_equation_line() {
        let text = "leading y = 2 * x\ny = 2 * x + 1\nx = 3 * x\ny = 1 / x\ny = 0 * x\ny = 9999999 * x\nb = -1.5 × a - 2";
        assert_eq!(candidates(text), ["y = 2 * x + 1", "b = -1.5 × a - 2"]);
    }

    #[test]
    fn model_output_rejects_duplicate_keys_and_incomplete_responses() {
        assert!(
            decode(&json!({"response_status":"completed","text":"{\"min\":1,\"min\":2}"})).is_err()
        );
        assert!(decode(&json!({"response_status":"incomplete","text":"{}"})).is_err());
    }
}
