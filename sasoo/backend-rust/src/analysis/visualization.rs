//! Build a Mermaid flowchart from the analysis steps saved for this execution.
use crate::{
    analysis::{config::ConfigSnapshot, stage::parse_summary_json},
    error::{Result, SasooError},
    types::Json,
};
use serde_json::json;
use std::fmt::Write;

pub const MODE_LIMIT: &str = "development_method_diagram";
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

pub fn valid_plan(payload: &Json) -> bool {
    payload["total_count"] == 1
        && payload["items"].as_array().is_some_and(|items| {
            items.len() == 1
                && items[0]["id"] == 1
                && items[0]["tool"] == "mermaid"
                && items[0]["status"] == "completed"
                && items[0]["mermaid_code"]
                    .as_str()
                    .is_some_and(|code| code.starts_with("flowchart TD\n"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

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
