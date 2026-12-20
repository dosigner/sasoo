//! Export the current analysis without issuing any provider requests.
use super::{analysis::error_response, library::LibraryReader};
use crate::{
    analysis::stage::{python_str, thousands, truthy, validate_summary_extensions},
    error::{Result, SasooError},
    storage::{db::db_sql_error, legacy::latest_results},
    types::PaperId,
};
use axum::{
    Json,
    extract::Request,
    http::Method,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

const PHASES: [(&str, &str); 5] = [
    ("screening", "Phase 1: Screening"),
    ("citation", "Phase 2: Citation Analysis"),
    ("visual", "Phase 3: Visual Verification"),
    ("recipe", "Phase 4: Recipe Extraction"),
    ("deep_dive", "Phase 5: Deep Dive Analysis"),
];

fn field(data: &Value, key: &str, fallback: &str) -> String {
    data.get(key)
        .map(python_str)
        .unwrap_or_else(|| fallback.into())
}

fn items(data: &Value) -> &[Value] {
    data.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn join(data: &Value) -> String {
    items(data)
        .iter()
        .map(python_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn list(lines: &mut Vec<String>, label: &str, values: &Value) {
    if items(values).is_empty() {
        return;
    }
    lines.push(format!("\n**{label}:**"));
    for (index, value) in items(values).iter().enumerate() {
        lines.push(match label {
            "Steps" => format!("{}. {}", index + 1, python_str(value)),
            "Parameters" if value.is_object() => format!(
                "- **{}:** {} {}",
                field(value, "name", "?"),
                field(value, "value", "?"),
                field(value, "unit", "")
            ),
            _ => format!("- {}", python_str(value)),
        });
    }
}

fn coverage(lines: &mut Vec<String>, data: &Value) {
    let digest = &data["pdf_sha256"];
    let pdf = data["mode"] == "pdf"
        && digest
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let text = data["mode"] == "text" && data.get("pdf_sha256") == Some(&Value::Null);
    let valid = data["missing"].as_array().is_some_and(|values| {
        values
            .iter()
            .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
    });
    if valid && pdf && data["status"] == "provided_pdf" {
        lines.push(
            "**입력 범위:** 원본 PDF 제공. 모든 내용을 정확히 판독했다는 뜻은 아닙니다.".into(),
        );
    } else if valid && (pdf || text) && data["status"] == "partial" {
        lines.push("**부분 분석:** 제공된 입력 범위에 한정한 분석입니다.".into());
        if items(&data["missing"]).is_empty() {
            lines.push("누락 범위를 확인하지 못했습니다.".into());
        }
    } else {
        lines.push(
            "**입력 범위 미확인:** 이 결과에는 확인 가능한 원문 제공 기록이 없습니다.".into(),
        );
        return;
    }
    lines.extend(
        items(&data["missing"])
            .iter()
            .map(|s| format!("- {}", python_str(s))),
    );
}

fn deep_dive(lines: &mut Vec<String>, data: &Value) {
    for (key, label) in [
        ("problem_definition", "Problem"),
        ("as_is", "As-Is"),
        ("to_be", "To-Be"),
        ("solution", "Solution"),
        ("method_summary", "Method"),
        ("key_results", "Results"),
    ] {
        if truthy(&data[key]) {
            lines.push(format!("\n**{label}:** {}", python_str(&data[key])));
        }
    }
    if truthy(&data["detailed_analysis"]) {
        lines.push(format!("\n{}\n", python_str(&data["detailed_analysis"])));
    }
    lines.push(format!(
        "**Novelty:** {}",
        field(data, "novelty_assessment", "N/A")
    ));
    if truthy(&data["comparison_to_prior_work"]) {
        lines.push(format!(
            "\n**Comparison to Prior Work:** {}",
            python_str(&data["comparison_to_prior_work"])
        ));
    }
    if data["comparison_scope"] == "in_paper_only" {
        lines.push(
            "_(논문이 제시한 비교 범위 안의 평가로, 외부 문헌 검증은 하지 않았습니다)_".into(),
        );
    }
    for (key, label) in [
        ("strengths", "Strengths"),
        ("weaknesses", "Weaknesses"),
        ("suggested_improvements", "Suggested Improvements"),
        ("practical_applications", "Practical Applications"),
        ("follow_up_questions", "Follow-up Questions"),
    ] {
        list(lines, label, &data[key]);
    }
    if data.get("section_answers").is_none() && data.get("transfer_checks").is_none() {
        return;
    }
    if validate_summary_extensions(data).is_err() {
        lines.push(
            "\n새 요약 항목의 구조를 확인하지 못했습니다. 기존 분석 본문은 위에 보존했습니다."
                .into(),
        );
        return;
    }
    let answers = items(&data["section_answers"]);
    let checks = items(&data["transfer_checks"]);
    if !answers.is_empty() {
        lines.push("\n### 섹션별 핵심 답변\n".into());
    }
    for a in answers {
        lines.push(format!("\n#### {}\n", python_str(&a["section_title"])));
        lines.push(format!("**질문:** {}\n", python_str(&a["question"])));
        lines.push(format!("**짧은 답:**\n\n{}\n", python_str(&a["answer"])));
        if truthy(&a["explanation"]) {
            lines.push(format!("**설명:**\n\n{}\n", python_str(&a["explanation"])));
        }
        lines.push(format!("**근거:** {}\n", join(&a["source_refs"])));
    }
    if !checks.is_empty() {
        lines.push("\n### 옮겨 쓸 때 확인할 조건\n".into());
        lines.push(
            "아래 적용 전 확인 제안은 저자가 검증한 사실이나 적용 가능 판정이 아닙니다.\n".into(),
        );
    }
    for check in checks {
        let basis = match check["condition_basis"].as_str() {
            Some("reported") => "원문에 명시",
            Some("inferred") => "원문에서 추론",
            _ => "제공 자료에서 확인 못함",
        };
        lines.push(format!("\n#### {}\n", python_str(&check["item"])));
        lines.push(format!("**근거 성격:** {basis}\n"));
        lines.push(format!(
            "**원문 조건:**\n\n{}\n",
            python_str(&check["paper_condition"])
        ));
        lines.push(format!(
            "**적용 전 확인 제안:**\n\n{}\n",
            python_str(&check["check_before_transfer"])
        ));
        if truthy(&check["source_refs"]) {
            lines.push(format!("**근거:** {}\n", join(&check["source_refs"])));
        }
    }
    if answers.is_empty() && checks.is_empty() {
        lines.push("\n이번 분석에서 작성된 항목이 없어요.".into());
    }
}

fn phase_body(phase: &str, data: &Value) -> String {
    let mut lines = vec![];
    if data.get("_parse_error").is_some() || data.get("error").is_some() {
        let reason = [&data["_parse_error"], &data["error"]]
            .into_iter()
            .find(|v| truthy(v))
            .map(python_str)
            .unwrap_or_else(|| "원응답을 확인하지 못했습니다".into());
        lines.push(format!("**분석 실패:** {reason}"));
    }
    if matches!(phase, "recipe" | "visual" | "deep_dive") {
        coverage(&mut lines, &data["_input_coverage"]);
    }
    match phase {
        "screening" => {
            for (key, label) in [
                ("domain", "Domain"),
                ("relevance_score", "Relevance Score"),
                ("methodology_type", "Methodology"),
                ("estimated_complexity", "Complexity"),
            ] {
                lines.push(format!("**{label}:** {}", field(data, key, "N/A")));
            }
            lines.push(format!("\n**Summary:** {}", field(data, "summary", "N/A")));
            list(&mut lines, "Key Topics", &data["key_topics"]);
        }
        "visual" => {
            lines.push(format!(
                "**추출 그림 수:** {}",
                field(
                    data,
                    "extracted_figure_count",
                    &field(data, "figure_count", "0")
                )
            ));
            lines.push(format!(
                "**추출 표 수:** {}",
                field(
                    data,
                    "extracted_table_count",
                    &field(data, "tables_found", "0")
                )
            ));
            lines.push("원문 전체 그림/표 개수는 확인되지 않았습니다.".into());
            lines.push(format!(
                "**Equations:** {}",
                field(data, "equations_found", "0")
            ));
            lines.push(format!(
                "\n**Quality:** {}",
                field(data, "quality_summary", "N/A")
            ));
            if truthy(&data["diagram_types"]) {
                lines.push(format!(
                    "**Diagram Types:** {}",
                    join(&data["diagram_types"])
                ));
            }
            list(
                &mut lines,
                "Key Findings from Visuals",
                &data["key_findings_from_visuals"],
            );
        }
        "recipe" => {
            lines.push("재현 조건 완전성은 미검증입니다. 파라미터 인용 검사는 steps/missing_info 전체를 검증하지 않습니다.".into());
            for (key, label) in [
                ("title", "Title"),
                ("objective", "Objective"),
                ("confidence", "Confidence"),
                ("reproducibility_score", "Reproducibility"),
            ] {
                lines.push(format!("**{label}:** {}", field(data, key, "N/A")));
            }
            for (key, label) in [
                ("materials", "Materials"),
                ("steps", "Steps"),
                ("parameters", "Parameters"),
            ] {
                list(&mut lines, label, &data[key]);
            }
        }
        "deep_dive" => deep_dive(&mut lines, data),
        _ => lines.push(serde_json::to_string_pretty(data).expect("JSON value")),
    }
    lines.join("\n")
}

fn usage(value: &Value, key: &str) -> Option<String> {
    if key == "cost_usd" {
        value.as_f64().map(|n| format!("${n:.4}"))
    } else {
        value.as_u64().map(|n| thousands(n as usize))
    }
}

fn total(rows: &[Value], key: &str) -> String {
    let known: Vec<_> = rows
        .iter()
        .map(|row| &row[key])
        .filter(|v| !v.is_null())
        .collect();
    let count = rows.len() - known.len();
    let sum = if key == "cost_usd" {
        format!(
            "${:.4}",
            known.iter().filter_map(|v| v.as_f64()).sum::<f64>()
        )
    } else {
        thousands(
            known
                .iter()
                .filter_map(|v| v.as_u64())
                .fold(0, u64::saturating_add) as usize,
        )
    };
    match (count, known.is_empty()) {
        (0, _) => sum,
        (_, true) => format!("미확인 (미확인 {count}개 단계)"),
        _ => format!("미확인 (확인된 합계: {sum}; 미확인 {count}개 단계)"),
    }
}

// Use the same verified runtime view as the Results tab. Do not fill gaps
// in a new run with rows from an older execution.
fn sources(reader: &LibraryReader, id: PaperId) -> Result<(Value, Value, Value)> {
    let snapshot = reader.analysis(id, "results")?;
    if snapshot["status"]["execution_id"].is_string() {
        let mut rows = json!({});
        for phase in items(&snapshot["status"]["phases"]) {
            if let Some(key) = phase["phase"].as_str() {
                rows[key] = phase.clone();
            }
        }
        let plan = super::visuals::plan(reader, id)?;
        let token = snapshot["status"]["visualization_execution_id"]
            .as_str()
            .or_else(|| snapshot["status"]["execution_id"].as_str());
        if let Some(actual) = plan["run_token"].as_str()
            && Some(actual) != token
        {
            return Err(SasooError::Conflict(
                "Analysis changed while exporting".into(),
            ));
        }
        return Ok((snapshot["current_results"].clone(), rows, plan));
    }
    let mut phases = json!({});
    let mut rows = json!({});
    for (key, row) in latest_results(&reader.db, id)? {
        if key != "visualization" && !PHASES.iter().any(|(phase, _)| *phase == key) {
            continue;
        }
        phases[&key] = serde_json::from_str::<Value>(&row.result)
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({"raw_text":row.result}));
        rows[&key] = json!({"tokens_in":row.tokens_in,"tokens_out":row.tokens_out,"model_used":row.model_used,"cost_usd":row.cost_usd});
    }
    let plan = phases["visualization"].take();
    Ok((phases, rows, plan))
}

// Native extraction records a source-specific PNG digest. Never dereference
// arbitrary legacy URLs or paths from analysis text.
fn figure_png(root: &std::path::Path, folder: &str, path: &str, digest: &str) -> Option<String> {
    if std::path::Path::new(folder).file_name()?.to_str()? != folder || folder.starts_with('.') {
        return None;
    }
    let name = path.strip_prefix(&format!("{folder}/figures/"))?;
    let number = name.strip_prefix("embedded-")?.strip_suffix(".png")?;
    if !number.bytes().all(|b| b.is_ascii_digit()) || number.is_empty() {
        return None;
    }
    let dir = root.join("library").join(folder).join("figures");
    if dir.canonicalize().ok()? != dir || !dir.starts_with(root.join("library")) {
        return None;
    }
    let bytes = crate::pdf::artifacts::read_bounded(&dir.join(name), 4 * 1024 * 1024).ok()?;
    if crate::pdf::artifacts::hash(&bytes) != digest || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(STANDARD.encode(bytes))
}

fn appendix(
    lines: &mut Vec<String>,
    reader: &LibraryReader,
    id: PaperId,
    plan: &Value,
    folder: &str,
) -> Result<()> {
    // Export descriptions and table text. Never copy asset paths, credentials,
    // raw browser HTML or interactive scripts into a portable report.
    let records=reader.db.blocking_call(move |conn| {
        let mut stmt=conn.prepare(
            "SELECT 'Figure' AS kind,figure_num AS number,page_number,caption,detailed_explanation AS body,extraction_engine,file_path,resolver_version FROM figures WHERE paper_id=?1
             UNION ALL SELECT 'Table',table_num,page_number,caption,markdown_text,NULL,NULL,NULL FROM tables WHERE paper_id=?1
             ORDER BY kind,page_number,number").map_err(db_sql_error)?;
        stmt.query_map([id.0],crate::storage::legacy::row_json).map_err(db_sql_error)?
            .collect::<rusqlite::Result<Vec<_>>>().map_err(db_sql_error)
    })?;
    if !records.is_empty() {
        lines.push("## Figures and Tables\n".into());
    }
    let mut remaining = 32 * 1024 * 1024;
    for row in records {
        let page = row["page_number"]
            .as_i64()
            .map(|p| format!(" (p. {p})"))
            .unwrap_or_default();
        lines.push(format!(
            "### {} {}{page}\n",
            python_str(&row["kind"]),
            row["number"].as_str().unwrap_or("?")
        ));
        if row["extraction_engine"] == "xberg-embedded-image" {
            if let Some(encoded) = figure_png(
                &reader.root,
                folder,
                row["file_path"].as_str().unwrap_or(""),
                row["resolver_version"].as_str().unwrap_or(""),
            ) && encoded.len() <= remaining
            {
                remaining -= encoded.len();
                lines.push(format!("![Sasoo PNG](data:image/png;base64,{encoded})\n"));
            } else {
                lines.push(
                    "이미지를 검증할 수 없거나 내보내기 용량을 초과해 그림 설명만 포함했습니다.\n"
                        .into(),
                );
            }
        }
        for key in ["caption", "body"] {
            if let Some(text) = row[key].as_str().filter(|s| !s.trim().is_empty()) {
                lines.push(format!("{text}\n"));
            }
        }
    }
    if !items(&plan["items"]).is_empty() {
        lines.push("## Visualizations\n".into());
    }
    for item in items(&plan["items"]) {
        lines.push(format!(
            "### {} ({}, {})\n",
            field(item, "title", "N/A"),
            field(item, "tool", "N/A"),
            field(item, "status", "unknown")
        ));
        if let Some(text) = item["description"].as_str() {
            lines.push(format!("{text}\n"));
        }
        if item["tool"] == "paperbanana" && item["status"] == "completed" {
            if let Some(encoded) = item["image_url"]
                .as_str()
                .and_then(|s| s.strip_prefix("data:image/png;base64,"))
                && encoded.len() <= remaining
                && crate::analysis::visualization::validate_png(encoded).is_ok()
            {
                remaining -= encoded.len();
                lines.push(format!("![Sasoo PNG](data:image/png;base64,{encoded})\n"));
                lines.push("생성된 개념도의 과학적 정확성은 검증되지 않았습니다.\n".into());
            } else {
                lines.push("생성된 개념도의 이미지 데이터를 확인하지 못했습니다.\n".into());
            }
        }
        // Keep the diagram as inert source even if it contains a fence.
        if item["tool"] == "mermaid"
            && item["status"] == "completed"
            && let Some(code) = item["mermaid_code"].as_str()
        {
            let fence = "~".repeat(
                code.split(|c| c != '~')
                    .map(str::len)
                    .max()
                    .unwrap_or(0)
                    .max(2)
                    + 1,
            );
            lines.push(format!("{fence}mermaid\n{code}\n{fence}\n"));
        }
    }
    Ok(())
}

fn report(reader: &LibraryReader, id: PaperId) -> Result<Value> {
    let paper = Value::Object(reader.paper_row(id)?);
    let (phases, metadata, plan) = sources(reader, id)?;
    let mut lines = vec![format!(
        "# Analysis Report: {}\n",
        python_str(&paper["title"])
    )];
    for (key, label) in [
        ("authors", "Authors"),
        ("year", "Year"),
        ("journal", "Journal"),
        ("doi", "DOI"),
        ("domain", "Domain"),
        ("agent_used", "Agent"),
        ("analyzed_at", "Analyzed"),
    ] {
        lines.push(format!("**{label}:** {}", field(&paper, key, "N/A")));
    }
    lines.push(String::new());
    let mut rows = vec![];
    for (phase, title) in PHASES {
        if phases[phase].is_null() {
            continue;
        }
        let row = &metadata[phase];
        let label = |key: &str| usage(&row[key], key).unwrap_or_else(|| "미확인".into());
        lines.push(format!("## {title}\n"));
        lines.push(format!(
            "*Model: {} | Tokens: {} in / {} out | Cost: {}*\n",
            field(row, "model_used", "N/A"),
            label("tokens_in"),
            label("tokens_out"),
            label("cost_usd")
        ));
        lines.push(phase_body(phase, &phases[phase]));
        lines.push(String::new());
        rows.push(row.clone());
    }
    if rows.is_empty() {
        return Err(SasooError::NotFound(format!(
            "No analysis results found for paper {}. Run analysis first.",
            id.0
        )));
    }
    appendix(
        &mut lines,
        reader,
        id,
        &plan,
        paper["folder_name"].as_str().unwrap_or(""),
    )?;
    lines.push("## Cost Summary\n".into());
    for (key, label) in [
        ("cost_usd", "Total Cost"),
        ("tokens_in", "Total Tokens In"),
        ("tokens_out", "Total Tokens Out"),
    ] {
        lines.push(format!("- **{label}:** {}", total(&rows, key)));
    }
    let generated_at: String = reader.db.blocking_call(|conn| {
        conn.query_row(
            "SELECT strftime('%Y-%m-%dT%H:%M:%f000+00:00','now')",
            [],
            |row| row.get(0),
        )
        .map_err(db_sql_error)
    })?;
    Ok(
        json!({"paper_id":id.0,"title":paper["title"],"markdown":lines.join("\n"),"generated_at":generated_at}),
    )
}

pub(crate) async fn dispatch(
    reader: &LibraryReader,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    if req.method() != Method::GET {
        return None;
    }
    let id = path
        .strip_prefix("/api/analysis/")?
        .strip_suffix("/report")?;
    let Ok(id) = id.parse::<i64>() else {
        return Some(error_response(SasooError::InvalidInput(
            "Invalid paper ID".into(),
        )));
    };
    Some(
        report(reader, PaperId(id))
            .map(|data| Json(data).into_response())
            .unwrap_or_else(error_response),
    )
}
