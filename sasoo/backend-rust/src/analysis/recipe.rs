//! Phase 3 recipe extraction (port of `_run_recipe`, analysis_execution.py).
#[path = "recipe_text.rs"]
mod text;

use crate::{
    analysis::{
        cache::{CacheInput, phase_cache_key},
        flow,
        graph::{
            AnalysisPhase, PhaseExecutor, ProviderGateway, RunContext, StageInput, StageOutput,
        },
        screening::stage::{
            ChainCall, ChainSource, OPENAI_DOC_TEXT_CHAR_LIMIT, chain_previous_id,
            chain_restart_context, choice, clean_llm_json, input_coverage, is_error_result,
            paper_type, parse_error_text, previous_results, prior_result, python_dumps,
            python_loads, result_cost_or_mark, result_row, run_chain_stage, skipped_row,
            source_signature, stage_max_output_tokens, stage_output, workflow_gate,
        },
        visual::doc_reference_phrase,
    },
    error::Result,
    providers::transport::BoxFuture,
    types::{Json, ProviderId},
};
use serde_json::json;

pub struct RecipeExecutor {
    pub recipe_input: String,
    pub source: ChainSource,
    pub pdf_sha256: Option<String>,
    pub system_instruction: String,
    pub single_attempt: bool,
    pub max_output_tokens: Option<u32>,
}

pub fn domain_hint(screening_text: &str) -> &'static str {
    if screening_text.is_empty() {
        return "";
    }
    let Some(data) = python_loads(&clean_llm_json(screening_text)) else {
        return "";
    };
    match data.get("domain").and_then(Json::as_str).unwrap_or("") {
        "optics" | "photonics" => text::HINT_OPTICS,
        "bio" | "biology" => text::HINT_BIO,
        "ai_ml" | "neural" | "computer_science" => text::HINT_AI_ML,
        "ee" | "circuit" | "electrical" => text::HINT_EE,
        _ => text::HINT_GENERAL,
    }
}

pub fn instruction(screening_text: &str) -> String {
    format!(
        "{}{}{}{}",
        text::INSTRUCTION_HEAD,
        domain_hint(screening_text),
        text::INSTRUCTION_TAIL,
        flow::INSTRUCTION
    )
}

impl PhaseExecutor for RecipeExecutor {
    fn run<'a>(
        &'a self,
        ctx: &'a RunContext,
        gateway: &'a dyn ProviderGateway,
        input: &'a StageInput,
    ) -> BoxFuture<'a, Result<StageOutput>> {
        Box::pin(async move {
            let choice = choice(ctx, "recipe")?;
            let screening = prior_result(input, AnalysisPhase::Screening);
            let (skip, reason) = workflow_gate(Some(&screening), "recipe");
            if skip {
                let review = reason == "not_applicable_recipe"
                    && python_loads(&clean_llm_json(&screening))
                        .is_some_and(|s| paper_type(&s) == "review");
                let message = review.then_some("Review 논문이라 재현 레시피를 만들지 않았습니다.");
                return Ok(stage_output(
                    skipped_row("recipe", &reason, "Recipe", message),
                    Vec::new(),
                    Some(reason),
                ));
            }
            let openai_pdf = matches!(self.source, ChainSource::OpenAiPdf { .. });
            let source_hash = match self.source {
                ChainSource::OpenAiPdf { .. } | ChainSource::GeminiFile(_) => {
                    self.pdf_sha256.as_deref()
                }
                _ => None,
            };
            let doc_text = match &self.source {
                ChainSource::DocText(t) => t.as_str(),
                _ => "",
            };
            let source_text = if doc_text.is_empty() {
                self.recipe_input.as_str()
            } else {
                doc_text
            };
            let instruction = instruction(&screening);
            let prompt_chain = format!(
                "{instruction}\n\n{}와 이전 분석을 바탕으로 실험 레시피를 추출해줘.",
                doc_reference_phrase(choice.provider == ProviderId::OpenAi, openai_pdf)
            );
            let prompt_fallback = format!("논문 텍스트:\n{}\n\n{instruction}", self.recipe_input);
            let cache_key = String::from_utf8(phase_cache_key(&CacheInput {
                model: choice.model.clone(),
                thinking: choice.effort.clone().unwrap_or_default(),
                system_instruction: self.system_instruction.clone(),
                prompt: prompt_fallback.clone(),
                source_signature: source_signature(source_text, source_hash, "high"),
                max_output_tokens: self
                    .max_output_tokens
                    .or_else(|| stage_max_output_tokens("recipe"))
                    .map(u64::from),
            })?)
            .unwrap_or_default();
            let mut schema = crate::analysis::screening::stage::stage_schema("recipe")?;
            schema["properties"]["flow"] = flow::schema();
            let mut ids = Vec::new();
            let call = ChainCall {
                phase: "recipe",
                prompt_chain,
                prompt_fallback,
                system_instruction: self.system_instruction.clone(),
                previous_id: chain_previous_id(input),
                source: self.source.clone(),
                restart_context: chain_restart_context(&previous_results(input), 4000),
                choice: choice.clone(),
                schema,
                single_attempt: self.single_attempt,
                max_output_tokens: self.max_output_tokens,
            };
            let (mut result, at) = run_chain_stage(gateway, &mut ids, &call).await?;
            let cleaned = clean_llm_json(result["text"].as_str().unwrap_or(""));
            result["text"] = match python_loads(&cleaned) {
                Some(mut payload) => {
                    flow::drop_invalid(&mut payload);
                    if payload.is_object() && !is_error_result(&cleaned) {
                        payload["_input_coverage"] = input_coverage(
                            source_text,
                            source_hash,
                            Some(OPENAI_DOC_TEXT_CHAR_LIMIT),
                        );
                    }
                    json!(python_dumps(&payload, false))
                }
                None => json!(parse_error_text(
                    &cleaned,
                    &crate::analysis::screening::stage::json_error_message(&cleaned)
                )),
            };
            let cost = result_cost_or_mark(&mut result, at);
            Ok(stage_output(
                result_row("recipe", &result, cost, &cache_key, &choice),
                ids,
                None,
            ))
        })
    }
}

// Reject excerpts that cut off a sign, a digit, or part of a unit.
fn contains_span(source: &str, excerpt: &str) -> bool {
    source.match_indices(excerpt).any(|(i, _)| {
        let left = source[..i].chars().next_back();
        let right = &source[i + excerpt.len()..];
        let cut_left = excerpt.starts_with(char::is_alphanumeric)
            && left.is_some_and(|c| c.is_alphanumeric() || matches!(c, '−' | '-' | '.' | ','));
        let cut_right = excerpt.ends_with(char::is_alphanumeric)
            && (right.starts_with(char::is_alphanumeric)
                || right.starts_with(['/', '^', '−', '-'])
                || right
                    .strip_prefix(['.', ','])
                    .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())));
        !cut_left && !cut_right
    })
}

/// Check only that the quote is on the claimed page. A step has no single value to compare.
pub(super) fn step_status(item: &Json, pages: &[(u64, String)]) -> &'static str {
    if item["source_tag"] == "inferred" {
        return "inferred";
    }
    let quote = super::completion::evidence_text(item["evidence_quote"].as_str().unwrap_or(""));
    let found = |p: &&(u64, String)| !quote.is_empty() && contains_span(&p.1, &quote);
    let page = item["evidence_page"].as_u64();
    if pages.iter().filter(found).any(|p| Some(p.0) == page) {
        "verified"
    } else if pages.iter().any(|p| found(&p)) {
        "page_mismatch"
    } else {
        "unverified"
    }
}

pub(super) fn parameter_status(item: &Json, pages: &[(u64, String)]) -> &'static str {
    use super::{
        completion::evidence_text,
        synthesis::evidence_numeric::{normalize_text, numeric_spans, numeric_tokens},
    };
    match item["source_tag"].as_str() {
        Some("inferred") => return "inferred",
        Some("explicit") => {}
        _ => return "unverified",
    }
    let field = |key: &str| evidence_text(item[key].as_str().unwrap_or_default());
    let quote = field("evidence_quote");
    let value = field("value");
    let unit = field("unit");
    let Some(page) = item["evidence_page"].as_u64().filter(|n| *n > 0) else {
        return "unverified";
    };
    if quote.is_empty() || value.is_empty() {
        return "unverified";
    }
    let mut claimed = pages.iter().filter(|p| p.0 == page);
    let Some((_, source)) = claimed.next() else {
        return "unverified";
    };
    if claimed.next().is_some() {
        return "unverified";
    }
    if !contains_span(source, &quote) {
        return if pages.iter().any(|p| contains_span(&p.1, &quote)) {
            "page_mismatch"
        } else {
            "unverified"
        };
    }
    let values = numeric_tokens(&normalize_text(&value));
    if values.is_empty() {
        return if contains_span(&quote, &value) && unit.is_empty() {
            "verified"
        } else {
            "unverified"
        };
    }
    // A unit written inside the value must agree with the separate unit field.
    if let [(_, token)] = values.as_slice() {
        let suffix: String = value.chars().skip(token.chars().count()).collect();
        if !suffix.trim().is_empty() && suffix.trim() != unit {
            return "unverified";
        }
    }
    // Keep the original offsets and unit case when normalizing numeric tokens.
    let chars: Vec<_> = quote.chars().collect();
    let normalized: Vec<_> = quote
        .chars()
        .map(|c| match c {
            '−' | '–' => '-',
            'E' => 'e',
            _ => c,
        })
        .collect();
    let numbers = numeric_spans(&normalized);
    for (number, _) in values {
        let mut matches = numbers.iter().filter(|(n, _)| n == &number).peekable();
        if matches.peek().is_none() {
            return "value_mismatch";
        }
        if !unit.is_empty()
            && !matches.any(|(_, span)| {
                let suffix: String = chars[span.end..].iter().collect();
                suffix.trim_start().strip_prefix(&unit).is_some_and(|rest| {
                    !rest.starts_with(|c: char| {
                        c.is_alphanumeric() || matches!(c, '/' | '^' | '−' | '-')
                    })
                })
            })
        {
            return "unit_mismatch";
        }
    }
    "verified"
}

/// Convert only checked runtime rows to the existing RecipeCard anchor format.
pub fn evidence_anchors(recipe: &Json) -> Option<Json> {
    let parameters = recipe["parameters"].as_array()?;
    if parameters.is_empty() {
        return None;
    }
    let mut anchors = Vec::new();
    let mut counts = std::collections::BTreeMap::new();
    let version = "rust-page-v1";
    let normalizer = "nfkc-whitespace-v1";
    for (index, p) in parameters.iter().enumerate() {
        let status = p["evidence_status"].as_str()?;
        let display = match status {
            "verified" => "VERIFIED",
            "inferred" => "UNVERIFIED_INFERRED",
            "page_mismatch" => "UNVERIFIED_PAGE_MISMATCH",
            "unit_mismatch" | "value_mismatch" => "UNVERIFIED_VALUE_MISMATCH",
            "unverified"
                if p["evidence_quote"]
                    .as_str()
                    .is_none_or(|s| s.trim().is_empty()) =>
            {
                "UNVERIFIED_NO_QUOTE"
            }
            "unverified" => "UNVERIFIED_NOT_FOUND",
            _ => return None,
        };
        *counts.entry(display).or_insert(0usize) += 1;
        let matched = matches!(status, "verified" | "value_mismatch" | "unit_mismatch");
        anchors.push(json!({
            "target_index":index,"target_key":format!("parameters[{index}]"),"target_label":p["name"],
            "source_tag":p["source_tag"],"claimed_quote":p["evidence_quote"],"claimed_page":p["evidence_page"],
            "quote_status":if matched {"verified_normalized"} else {"unverified"},
            "page_status":if matched {"matched"} else {status},
            "value_status":if status=="verified" {"value_in_quote"} else {status},
            "display_status":display,"match_method":matched.then_some("normalized"),"match_ratio":matched.then_some(1.0),
            "matched_quote":matched.then_some(&p["evidence_quote"]),"matched_page":matched.then_some(&p["evidence_page"]),
            "bbox":null,"corpus":"full_text","failure_detail":(status!="verified").then_some(status),
            "verifier_version":version,"normalizer_version":normalizer
        }));
    }
    Some(
        json!({"anchors":anchors,"verifier_version":version,"normalizer_version":normalizer,
        "summary":{"total":parameters.len(),"verified":counts.get("VERIFIED").copied().unwrap_or(0),"by_display_status":counts}}),
    )
}
