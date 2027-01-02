//! Build visualizations from the method saved for this execution.
use crate::{
    analysis::{
        calculator,
        config::ConfigSnapshot,
        flow::{Flow, MAX_STEPS},
        stage::parse_summary_json,
    },
    error::{Result, SasooError},
    providers::types::{InputPart, NewRequestSpec, ProviderInput},
    types::{Hash256, Json, ProviderId},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{collections::BTreeMap, fmt::Write};

pub const MODE_LIMIT: &str = "development_method_diagram";
pub const HTML_LIMIT: &str = "development_method_html_v1";
pub const IMAGE_LIMIT: &str = "development_image_renderer";
pub const IMAGE_MODEL: &str = "gemini-nano-banana-3";
// The transport accepts 16 MiB responses, so a paid 2K image fits below that.
pub const MAX_IMAGE_BASE64: usize = 14 * 1024 * 1024;
const PNG_DATA: &str = "data:image/png;base64,";
// Nano Banana 3 returns 2496x1664 for a 3:2 image at 2K.
const IMAGE_SIZE: u32 = 2560;
const MAX_LABEL_CHARS: usize = 100;

/// Record the free diagrams in a new run. Older runs keep the plan they started with.
pub fn enable(limits: &mut BTreeMap<String, u64>) {
    for key in [MODE_LIMIT, HTML_LIMIT] {
        limits.insert(key.into(), 1);
    }
}

pub fn enabled(config: &ConfigSnapshot) -> bool {
    config.snapshot().limits.get(MODE_LIMIT) == Some(&1)
}

/// Extra provider calls inside this stage belong to recorded development runs only.
pub(super) fn replayed(config: &ConfigSnapshot) -> bool {
    config.snapshot().limits.get("synthetic_pdf_input") == Some(&1)
}

pub(super) fn label(text: &str) -> String {
    // Input text is data only. Only this module can emit Mermaid syntax.
    let normalized = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || ".,()+/-%°±−×÷≤≥≈≠∼∞·".contains(c) {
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

pub fn html_enabled(config: &ConfigSnapshot) -> bool {
    enabled(config) && config.snapshot().limits.get(HTML_LIMIT) == Some(&1)
}

pub fn plan(recipe_row: &Json, deep_dive_row: &Json, include_html: bool) -> Result<Json> {
    let parse = |row: &Json| {
        let text = row["result"]
            .as_str()
            .ok_or_else(|| SasooError::Incomplete("Visualization source row is missing".into()))?;
        parse_summary_json(text)
            .map_err(|_| SasooError::Incomplete("Visualization source is invalid".into()))
    };
    let recipe = parse(recipe_row)?;
    // Keep the saved position, because the relations refer to it.
    let (mut positions, mut steps): (Vec<_>, Vec<_>) = recipe["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, step)| Some((i + 1, label(step.as_str()?))))
        .filter(|(_, s)| !s.is_empty())
        .take(MAX_STEPS + 1)
        .unzip();
    let truncated = steps.len() > MAX_STEPS;
    steps.truncate(MAX_STEPS);
    positions.truncate(MAX_STEPS);
    let flow = Flow::read(&recipe).filter(|_| !steps.is_empty());
    let (title, description) = if steps.is_empty() {
        // A paper without a deep dive still has a recipe goal.
        let summary = [
            parse(deep_dive_row)?["method_summary"].as_str(),
            recipe["objective"].as_str(),
            recipe["title"].as_str(),
        ]
        .into_iter()
        .flatten()
        .map(label)
        .find(|s| !s.is_empty())
        .ok_or_else(|| {
            SasooError::Incomplete("No method text is available for visualization".into())
        })?;
        steps.push(summary);
        ("방법 개요", "저장된 심층 분석의 방법 요약을 도식화했어요.")
    } else if truncated {
        (
            "재현 절차",
            "저장된 레시피의 처음 16개 단계를 도식화했어요.",
        )
    } else if flow.is_some() {
        (
            "재현 절차",
            "저장된 레시피의 단계와 연결 관계로 구성한 흐름도예요.",
        )
    } else {
        ("재현 절차", "저장된 레시피의 순서대로 구성한 흐름도예요.")
    };
    let mermaid = match &flow {
        Some(flow) => connected(&positions, &steps, flow),
        None => sequence(&steps),
    };
    let mut items = vec![json!({
        "id":1,"title":title,"tool":"mermaid","diagram_type":"flowchart","category":"methodology",
        "block":"method","description":description,"mermaid_code":mermaid,"status":"completed"
    })];
    if include_html {
        items.push(json!({
            "id":3,"title":"방법 단계 탐색기","tool":"html","diagram_type":"steps",
            "category":"methodology","block":"method","description":description,
            "html_code":method_explorer(&steps),"status":"completed","model_used":"system"
        }));
    }
    Ok(json!({"total_count":items.len(),"items":items}))
}

fn sequence(steps: &[String]) -> String {
    let mut mermaid = String::from("flowchart TD\n");
    for (index, step) in steps.iter().enumerate() {
        writeln!(mermaid, "  s{index}[\"{step}\"]").expect("writing to a string");
        if index > 0 {
            writeln!(mermaid, "  s{} --> s{index}", index - 1).expect("writing to a string");
        }
    }
    mermaid
}

/// Draw the reported groups, branches and loops. Steps without a title keep their text.
fn connected(positions: &[usize], steps: &[String], flow: &Flow) -> String {
    let index = |step: usize| positions.iter().position(|p| *p == step);
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for (i, (position, step)) in positions.iter().zip(steps).enumerate() {
        let node = flow.nodes.iter().find(|n| n.step == *position);
        let title = node.map(|n| label(&n.title)).filter(|t| !t.is_empty());
        let group = node.map(|n| label(&n.group)).unwrap_or_default();
        let line = format!("s{i}[\"{}\"]", title.as_ref().unwrap_or(step));
        match groups.iter_mut().find(|(name, _)| *name == group) {
            Some((_, lines)) => lines.push(line),
            None => groups.push((group, vec![line])),
        }
    }
    let mut out = vec!["flowchart TD".to_owned()];
    for (g, (name, lines)) in groups.iter().enumerate() {
        if name.is_empty() {
            out.extend(lines.iter().map(|l| format!("  {l}")));
        } else {
            out.push(format!("  subgraph g{g}[\"{name}\"]"));
            out.extend(lines.iter().map(|l| format!("    {l}")));
            out.push("  end".into());
        }
    }
    for edge in &flow.edges {
        let (Some(from), Some(to)) = (index(edge.from), index(edge.to)) else {
            continue;
        };
        let arrow = if edge.kind == "feedback" {
            "-.->"
        } else {
            "-->"
        };
        let text = match label(&edge.label) {
            text if text.is_empty() => text,
            text => format!("|\"{text}\"|"),
        };
        out.push(format!("  s{from} {arrow}{text} s{to}"));
    }
    out.join("\n") + "\n"
}

// Rebuild from a bounded sequence of labels. Generated syntax and scripts never enter the renderer.
#[cfg(feature = "pdf-xberg-native")]
pub(crate) fn generated_mermaid(text: &str) -> Result<String> {
    let invalid = || SasooError::ProviderTransport("Invalid method diagram response".into());
    let text = text.trim();
    let text = text
        .strip_prefix("```json")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(text);
    let result = crate::analysis::stage::loads_unique(text).map_err(|_| invalid())?;
    let steps = result["steps"].as_array().ok_or_else(invalid)?;
    if !(1..=MAX_STEPS).contains(&steps.len())
        || steps.iter().any(|step| {
            step.as_str()
                .is_none_or(|s| s.chars().count() > MAX_LABEL_CHARS || label(s).is_empty())
        })
    {
        return Err(invalid());
    }
    let rendered = plan(&json!({"result":result.to_string()}), &Json::Null, false)?;
    Ok(rendered["items"][0]["mermaid_code"]
        .as_str()
        .ok_or_else(invalid)?
        .to_owned())
}

fn method_explorer(steps: &[String]) -> String {
    let count = steps.len();
    let controls = if count > 1 {
        format!(
            r#"<div class="step-control">
<label for="method-step">단계 선택</label>
<input id="method-step" type="range" min="1" max="{count}" step="1" value="1" aria-controls="method-steps">
<output id="method-progress" for="method-step">1 / {count}</output>
</div>"#
        )
    } else {
        String::new()
    };
    let mut items = String::new();
    for (index, step) in steps.iter().enumerate() {
        let current = if index == 0 {
            r#" aria-current="step""#
        } else {
            ""
        };
        let text = step
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        writeln!(items, "<li{current}>{text}</li>").expect("writing to a string");
    }
    include_str!("method_explorer.html")
        .replace("{{controls}}", &controls)
        .replace("{{steps}}", &items)
}

pub fn image_enabled(config: &ConfigSnapshot) -> bool {
    enabled(config) && replayed(config) && config.snapshot().limits.get(IMAGE_LIMIT) == Some(&1)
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
    let items = plan["items"].as_array_mut().expect("method plan");
    items.insert(
        1,
        json!({
            "id":2,"title":"방법 개념도","tool":"paperbanana","diagram_type":"structure",
            "category":"methodology","block":"method","status":"completed",
            "description":"저장된 분석 방법을 바탕으로 생성한 개념도예요.",
            "image_url":format!("{PNG_DATA}{encoded}"),"image_model":IMAGE_MODEL,
            "model_used":IMAGE_MODEL,"provider":"gemini","image_quality":"1K",
            "scientific_validation":"unverified"
        }),
    );
    plan["total_count"] = json!(items.len());
    Ok(())
}

pub(crate) fn validate_png(encoded: &str) -> Result<(u32, u32)> {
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
    let dimensions = (info.width, info.height);
    let mut frame = vec![0; reader.output_buffer_size().ok_or_else(invalid)?];
    reader.next_frame(&mut frame).map_err(|_| invalid())?;
    reader.finish().map_err(|_| invalid())?;
    Ok(dimensions)
}

fn has_flowchart(item: &Json) -> bool {
    item["id"] == 1
        && item["tool"] == "mermaid"
        && item["status"] == "completed"
        && item["mermaid_code"]
            .as_str()
            .is_some_and(|code| code.starts_with("flowchart TD\n"))
}

fn has_image(item: &Json) -> bool {
    item["id"] == 2
        && item["tool"] == "paperbanana"
        && item["status"] == "completed"
        && item["image_model"] == IMAGE_MODEL
        && item["image_url"]
            .as_str()
            .and_then(|url| url.strip_prefix(PNG_DATA))
            .is_some_and(|data| data.len() <= MAX_IMAGE_BASE64)
}

fn has_html(item: &Json) -> bool {
    item["id"] == 3
        && item["tool"] == "html"
        && item["status"] == "completed"
        && item["html_code"]
            .as_str()
            .is_some_and(|html| !html.is_empty())
}

pub fn append_calculator(plan: &mut Json, item: Json) {
    let items = plan["items"].as_array_mut().expect("method plan");
    items.push(item);
    plan["total_count"] = json!(items.len());
}

pub fn valid_plan(payload: &Json) -> bool {
    let Some(items) = payload["items"].as_array() else {
        return false;
    };
    if payload["total_count"] != items.len() || !items.first().is_some_and(has_flowchart) {
        return false;
    }
    let rest = &items[1..];
    let rest = match rest.split_last() {
        Some((item, prefix)) if item["id"] == 4 => {
            if item["tool"] != "html"
                || item["diagram_type"] != "calculator"
                || item["status"] != "completed"
                || !item["calculator_spec"].is_object()
                || item["html_code"].as_str().is_none_or(str::is_empty)
                || !prefix.last().is_some_and(has_html)
            {
                return false;
            }
            prefix
        }
        _ => rest,
    };
    match rest {
        [] => true,
        [item] => has_image(item) || has_html(item),
        [image, html] => has_image(image) && has_html(html),
        _ => false,
    }
}

pub fn matches_execution(
    config: &ConfigSnapshot,
    expected: &mut Json,
    actual: &Json,
    full_text: &str,
) -> Result<bool> {
    if image_enabled(config) {
        let encoded = actual["items"][1]["image_url"]
            .as_str()
            .and_then(|url| url.strip_prefix(PNG_DATA))
            .ok_or_else(|| SasooError::Incomplete("Expected a saved method image".into()))?;
        add_image(expected, encoded)?;
    }
    if calculator::enabled(config, full_text) {
        let item = actual["items"]
            .as_array()
            .and_then(|items| items.last())
            .ok_or_else(|| {
                SasooError::Incomplete("Expected a saved calculator specification".into())
            })?;
        append_calculator(
            expected,
            calculator::item(config, full_text, &item["calculator_spec"])?,
        );
    }
    Ok(expected == actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_or_forged_png_does_not_change_the_flowchart_plan() {
        let recipe = json!({"result":"{\"steps\":[\"Align\"]}"});
        let mut plan = plan(&recipe, &Json::Null, false).unwrap();
        let before = plan.clone();
        assert!(add_image(&mut plan, "iVBORw0KGgo=").is_err());
        assert!(add_image(&mut plan, "data:image/svg+xml,<svg/>").is_err());
        assert_eq!(plan, before);
    }

    #[test]
    fn explorer_escapes_source_text_and_omits_control_for_one_step() {
        let html = method_explorer(&["A < B & <script>source</script>".into()]);
        assert!(html.contains(
            r#"<li aria-current="step">A &lt; B &amp; &lt;script&gt;source&lt;/script&gt;</li>"#
        ));
        assert!(!html.contains(r#"type="range""#));
    }

    #[test]
    fn flowchart_draws_reported_branches_groups_and_loops() {
        let node = |step: i64, title: &str, group: &str| json!({"step":step,"title":title,"group":group,"inputs":[],"outputs":[]});
        let recipe = json!({"steps":["나눠","  ","학습해","평가해"],"flow":{
            "nodes":[node(1,"데이터 나누기","준비"),node(3,"학습\"] x","모델"),node(4,"","모델")],
            "edges":[{"from":1,"to":3,"label":"학습 (80%)","kind":"flow"},{"from":1,"to":4,"label":"","kind":"flow"},
                {"from":4,"to":3,"label":"손실","kind":"feedback"},{"from":2,"to":3,"label":"","kind":"flow"}]}});
        let row = json!({"result":recipe.to_string()});
        let output = plan(&row, &Json::Null, true).unwrap();
        assert!(valid_plan(&output));
        assert_eq!(
            output["items"][0]["mermaid_code"],
            "flowchart TD\n  subgraph g0[\"준비\"]\n    s0[\"데이터 나누기\"]\n  end\n  \
             subgraph g1[\"모델\"]\n    s1[\"학습 x\"]\n    s2[\"평가해\"]\n  end\n  \
             s0 -->|\"학습 (80%)\"| s1\n  s0 --> s2\n  s2 -.->|\"손실\"| s1\n"
        );
    }

    #[test]
    fn a_recipe_without_steps_or_deep_dive_still_gets_a_diagram() {
        let recipe = json!({"result":json!({"title":"t","objective":"정렬 오차 측정","steps":[]}).to_string()});
        let deep = json!({"result":json!({"skipped":true}).to_string()});
        let output = plan(&recipe, &deep, true).unwrap();
        assert!(valid_plan(&output));
        assert_eq!(
            output["items"][0]["mermaid_code"],
            "flowchart TD\n  s0[\"정렬 오차 측정\"]\n"
        );
    }

    #[test]
    fn mermaid_uses_saved_order_and_keeps_source_text_out_of_syntax() {
        let recipe = json!({"result":json!({"steps":["정렬 \"\nclick x","보정 ±1°"]}).to_string()});
        let output = plan(&recipe, &Json::Null, false).unwrap();
        assert!(valid_plan(&output));
        assert_eq!(
            output["items"][0]["mermaid_code"],
            "flowchart TD\n  s0[\"정렬 click x\"]\n  s1[\"보정 ±1°\"]\n  s0 --> s1\n"
        );
    }
}

#[path = "diagram_executor.rs"]
mod diagram_executor;
pub use diagram_executor::*;
