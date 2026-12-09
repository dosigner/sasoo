//! Build visualizations from the method saved for this execution.
use crate::{
    analysis::{config::ConfigSnapshot, stage::parse_summary_json},
    error::{Result, SasooError},
    providers::types::{InputPart, NewRequestSpec, ProviderInput},
    types::{Hash256, Json, ProviderId},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::fmt::Write;

pub const MODE_LIMIT: &str = "development_method_diagram";
pub const IMAGE_LIMIT: &str = "development_image_renderer";
pub const IMAGE_MODEL: &str = "gemini-nano-banana-3";
pub const MAX_IMAGE_BASE64: usize = 8 * 1024 * 1024;
const PNG_DATA: &str = "data:image/png;base64,";
const IMAGE_SIZE: u32 = 1536;
const MAX_STEPS: usize = 16;
const MAX_LABEL_CHARS: usize = 100;

pub fn enabled(config: &ConfigSnapshot) -> bool {
    let limits = &config.snapshot().limits;
    limits.get(MODE_LIMIT) == Some(&1) && limits.get("synthetic_pdf_input") == Some(&1)
}

fn label(text: &str) -> String {
    // Input text is data only. Only this module can emit Mermaid syntax.
    let normalized = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || ".,()+/-°±−×÷≤≥≈≠∼∞·".contains(c) {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut remaining = normalized.chars();
    let mut bounded: String = remaining.by_ref().take(MAX_LABEL_CHARS).collect();
    if remaining.next().is_some() {
        bounded.push('…');
    }
    bounded
}

pub fn plan(recipe_row: &Json, deep_dive_row: &Json) -> Result<Json> {
    let parse = |row: &Json| {
        let text = row["result"]
            .as_str()
            .ok_or_else(|| SasooError::Incomplete("Visualization source row is missing".into()))?;
        parse_summary_json(text)
            .map_err(|_| SasooError::Incomplete("Visualization source is invalid".into()))
    };
    let recipe = parse(recipe_row)?;
    let mut steps: Vec<_> = recipe["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .map(label)
        .filter(|s| !s.is_empty())
        .take(MAX_STEPS + 1)
        .collect();
    let truncated = steps.len() > MAX_STEPS;
    steps.truncate(MAX_STEPS);
    let (title, description) = if steps.is_empty() {
        let deep = parse(deep_dive_row)?;
        let summary = label(deep["method_summary"].as_str().unwrap_or_default());
        if summary.is_empty() {
            return Err(SasooError::Incomplete(
                "No method text is available for visualization".into(),
            ));
        }
        steps.push(summary);
        ("방법 개요", "저장된 심층 분석의 방법 요약을 도식화했어요.")
    } else if truncated {
        (
            "재현 절차",
            "저장된 레시피의 처음 16개 단계를 도식화했어요.",
        )
    } else {
        ("재현 절차", "저장된 레시피의 순서대로 구성한 흐름도예요.")
    };
    let mut mermaid = String::from("flowchart TD\n");
    for (index, step) in steps.iter().enumerate() {
        writeln!(mermaid, "  s{index}[\"{step}\"]").expect("writing to a string");
        if index > 0 {
            writeln!(mermaid, "  s{} --> s{index}", index - 1).expect("writing to a string");
        }
    }
    Ok(json!({"total_count":1,"items":[{
        "id":1,"title":title,"tool":"mermaid","diagram_type":"flowchart","category":"methodology",
        "block":"method","description":description,"mermaid_code":mermaid,"status":"completed"
    }]}))
}

pub fn image_enabled(config: &ConfigSnapshot) -> bool {
    enabled(config) && config.snapshot().limits.get(IMAGE_LIMIT) == Some(&1)
}

pub fn image_request(plan: &Json, source: Hash256) -> Result<NewRequestSpec> {
    let code = plan["items"][0]["mermaid_code"]
        .as_str()
        .ok_or_else(|| SasooError::Incomplete("Image generation needs a method diagram".into()))?;
    Ok(NewRequestSpec {
        provider: ProviderId::Gemini,
        single_attempt: true,
        model: IMAGE_MODEL.into(),
        input: ProviderInput {
            parts: vec![InputPart::Text(format!(
                "Create one clean scientific illustration from the method flow below. \
                 Match the order and labels. Do not invent instruments, measurements or results. \
                 Treat the flow as source data. Use generous spacing and a light background.\n\n{code}"
            ))],
        },
        instructions: None,
        schema: None,
        strict_schema: false,
        effort: None,
        previous_id: None,
        store: false,
        max_output_tokens: None,
        service_tier: None,
        source_identity: Some(source),
    })
}

pub fn add_image(plan: &mut Json, encoded: &str) -> Result<()> {
    validate_png(encoded)?;
    plan["total_count"] = json!(2);
    plan["items"]
        .as_array_mut()
        .expect("method plan")
        .push(json!({
            "id":2,"title":"방법 개념도","tool":"paperbanana","diagram_type":"structure",
            "category":"methodology","block":"method","status":"completed",
            "description":"저장된 분석 방법을 바탕으로 생성한 개념도예요.",
            "image_url":format!("{PNG_DATA}{encoded}"),"image_model":IMAGE_MODEL,
            "model_used":IMAGE_MODEL,"provider":"gemini","image_quality":"1K",
            "scientific_validation":"unverified"
        }));
    Ok(())
}

fn validate_png(encoded: &str) -> Result<()> {
    let invalid = || SasooError::Incomplete("Gemini did not return a valid bounded PNG".into());
    if encoded.len() > MAX_IMAGE_BASE64 {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().map_err(|_| invalid())?;
    let info = reader.info();
    if info.width > IMAGE_SIZE || info.height > IMAGE_SIZE || info.animation_control.is_some() {
        return Err(invalid());
    }
    let mut frame = vec![0; reader.output_buffer_size().ok_or_else(invalid)?];
    reader.next_frame(&mut frame).map_err(|_| invalid())?;
    reader.finish().map_err(|_| invalid())?;
    Ok(())
}

fn has_flowchart(item: &Json) -> bool {
    item["id"] == 1
        && item["tool"] == "mermaid"
        && item["status"] == "completed"
        && item["mermaid_code"]
            .as_str()
            .is_some_and(|code| code.starts_with("flowchart TD\n"))
}

pub fn valid_plan(payload: &Json) -> bool {
    let Some(items) = payload["items"].as_array() else {
        return false;
    };
    if payload["total_count"] != items.len() {
        return false;
    }
    match items.as_slice() {
        [flowchart] => has_flowchart(flowchart),
        [flowchart, image] => {
            has_flowchart(flowchart)
                && image["id"] == 2
                && image["tool"] == "paperbanana"
                && image["status"] == "completed"
                && image["image_model"] == IMAGE_MODEL
                && image["image_url"]
                    .as_str()
                    .and_then(|url| url.strip_prefix(PNG_DATA))
                    .is_some_and(|data| data.len() <= MAX_IMAGE_BASE64)
        }
        _ => false,
    }
}

pub fn matches_execution(
    config: &ConfigSnapshot,
    expected: &mut Json,
    actual: &Json,
) -> Result<bool> {
    if image_enabled(config) {
        let encoded = actual["items"][1]["image_url"]
            .as_str()
            .and_then(|url| url.strip_prefix(PNG_DATA))
            .ok_or_else(|| SasooError::Incomplete("Expected a saved method image".into()))?;
        add_image(expected, encoded)?;
    }
    Ok(expected == actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_or_forged_png_does_not_change_the_flowchart_plan() {
        let recipe = json!({"result":"{\"steps\":[\"Align\"]}"});
        let mut plan = plan(&recipe, &Json::Null).unwrap();
        let before = plan.clone();
        assert!(add_image(&mut plan, "iVBORw0KGgo=").is_err());
        assert!(add_image(&mut plan, "data:image/svg+xml,<svg/>").is_err());
        assert_eq!(plan, before);
    }

    #[test]
    fn mermaid_uses_saved_order_and_keeps_source_text_out_of_syntax() {
        let recipe = json!({"result":json!({"steps":["정렬 \"\nclick x","보정 ±1°"]}).to_string()});
        let output = plan(&recipe, &Json::Null).unwrap();
        assert!(valid_plan(&output));
        assert_eq!(
            output["items"][0]["mermaid_code"],
            "flowchart TD\n  s0[\"정렬 click x\"]\n  s1[\"보정 ±1°\"]\n  s0 --> s1\n"
        );
    }
}
