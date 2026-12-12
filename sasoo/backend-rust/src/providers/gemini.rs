//! F03 Gemini Interactions API and Files upload over plain HTTP. Wire bytes match
//! `services/llm/gemini_client.py` (google-genai SDK) as recorded in
//! tests/fixtures/provider/wire-v1.json.
use crate::{
    analysis::{
        prompts::system_instruction,
        visualization::{IMAGE_MODEL, MAX_IMAGE_BASE64},
    },
    error::{Result, SasooError},
    providers::{
        transport::{HttpRequest, Transport},
        types::{
            InputPart, NewRequestSpec, PdfPart, ProviderFileRef, ProviderOutcome, RequestSpec,
            check_chain, http_error_outcome, now_ms, outcome_from_result, single_text,
            transport_error_outcome,
        },
    },
    types::{Hash256, Json, ProviderId, UtcMillis},
};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Map, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

pub const HYDROGEN: &str = "gemini-4-hydrogen";
pub const INTERACTIONS_URL: &str = "https://generativelanguage.googleapis.com/v1beta/interactions";
pub const UPLOAD_URL: &str = "https://generativelanguage.googleapis.com/upload/v1beta/files";
pub const FILES_URL: &str = "https://generativelanguage.googleapis.com/v1beta/files";
/// Python caches an upload for 47 h; the server keeps files for 48 h.
pub const FILE_TTL_MS: i64 = 47 * 3600 * 1000;

pub(crate) fn is_upload_url(url: &str) -> bool {
    url == UPLOAD_URL
        || url
            .strip_prefix(UPLOAD_URL)
            .and_then(|rest| rest.strip_prefix('?'))
            .is_some_and(|query| {
                !query.is_empty() && !query.contains('#') && !query.contains(char::is_whitespace)
            })
}

fn valid_file_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(crate) fn is_poll_url(url: &str) -> bool {
    url.strip_prefix(FILES_URL)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(valid_file_id)
}

pub fn build_request(spec: &NewRequestSpec, api_key: &str) -> Result<HttpRequest> {
    check_chain(spec)?;
    if spec.model == IMAGE_MODEL {
        let text = single_text(&spec.input)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| {
                SasooError::InvalidInput("Gemini image generation requires a text prompt".into())
            })?;
        return Ok(HttpRequest {
            method: "POST".into(),
            url: INTERACTIONS_URL.into(),
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-goog-api-key".into(), api_key.into()),
                ("api-revision".into(), "2026-05-20".into()),
            ],
            body: serde_json::to_vec(&json!({
                "model":spec.model,"input":[{"type":"text","text":text}],"store":false,
                "response_format":{"type":"image","mime_type":"image/png","image_size":"1K"}
            }))
            .expect("image request is serializable"),
        });
    }
    let mut body = Map::new();
    body.insert("model".into(), json!(spec.model));
    body.insert("input".into(), input(spec)?);
    body.insert(
        "system_instruction".into(),
        json!(spec.instructions.as_deref().unwrap_or(system_instruction())),
    );
    body.insert("store".into(), json!(spec.store));
    let mut generation = Map::new();
    let effort = spec.effort.as_deref().filter(|e| !e.is_empty());
    let effort = if spec.model == HYDROGEN {
        Some(match effort {
            Some("minimal") => "low",
            Some(level) => level,
            None => "medium",
        })
    } else {
        effort
    };
    if let Some(effort) = effort {
        generation.insert("thinking_level".into(), json!(effort));
    }
    if let Some(max) = spec.max_output_tokens {
        generation.insert("max_output_tokens".into(), json!(max));
    }
    if !generation.is_empty() {
        body.insert("generation_config".into(), Json::Object(generation));
    }
    if let Some(previous) = spec.previous_id.as_deref().filter(|p| !p.is_empty()) {
        body.insert("previous_interaction_id".into(), json!(previous));
    }
    if let Some(schema) = spec
        .schema
        .as_ref()
        .filter(|s| !(s.is_null() || s.as_object().is_some_and(Map::is_empty)))
    {
        body.insert(
            "response_format".into(),
            json!({"type": "text", "mime_type": "application/json", "schema": schema}),
        );
    }
    let mut headers = vec![
        ("content-type".into(), "application/json".into()),
        ("x-goog-api-key".into(), api_key.into()),
    ];
    if spec.model == HYDROGEN {
        headers.push(("api-revision".into(), "2026-05-20".into()));
    }
    Ok(HttpRequest {
        method: "POST".into(),
        url: INTERACTIONS_URL.into(),
        headers,
        body: serde_json::to_vec(&Json::Object(body))
            .map_err(|_| SasooError::InvalidInput("Gemini request cannot be encoded".into()))?,
    })
}

fn input(spec: &NewRequestSpec) -> Result<Json> {
    if let Some(text) = single_text(&spec.input) {
        return Ok(json!(text));
    }
    let mut content = Vec::new();
    for part in &spec.input.parts {
        match part {
            InputPart::Text(text) => content.push(json!({"type": "text", "text": text})),
            InputPart::Pdf(PdfPart::File(file)) => {
                if file.provider != ProviderId::Gemini {
                    return Err(SasooError::InvalidInput(
                        "A provider file reference cannot cross providers".into(),
                    ));
                }
                content.push(
                    json!({"type": "document", "uri": file.uri, "mime_type": "application/pdf"}),
                );
            }
            InputPart::Pdf(PdfPart::Inline { .. }) => {
                return Err(SasooError::InvalidInput(
                    "Gemini PDFs go through the Files API".into(),
                ));
            }
        }
    }
    // The SDK wraps a part list in one user_input step.
    Ok(json!([{"type": "user_input", "content": content}]))
}

/// Port of `_response_metadata` (call path, completed=False) plus the SDK `output_text`.
pub fn parse_response(
    model: &str,
    status: u16,
    body: &[u8],
    received_at: UtcMillis,
) -> ProviderOutcome {
    if !(200..300).contains(&status) {
        return http_error_outcome(status, body, received_at);
    }
    let Ok(interaction) = serde_json::from_slice::<Json>(body) else {
        return transport_error_outcome("Gemini response is not JSON", received_at);
    };
    let field = |v: &Json, k: &str| v.get(k).cloned().unwrap_or(Json::Null);
    let usage = field(&interaction, "usage");
    let tokens_in = field(&usage, "total_input_tokens");
    let output = usage.get("total_output_tokens").and_then(Json::as_u64);
    let thought = field(&usage, "total_thought_tokens");
    let tokens_out = match (output, thought.as_u64()) {
        (Some(o), Some(t)) => json!(o.checked_add(t)),
        _ => Json::Null,
    };
    let usage_complete = !tokens_in.is_null() && !tokens_out.is_null();
    let status_value = match interaction.get("status").and_then(Json::as_str) {
        Some(s) if !s.is_empty() => json!(s),
        _ => Json::Null,
    };
    let incomplete = !usage_complete
        || matches!(
            status_value.as_str(),
            Some("incomplete" | "failed" | "cancelled")
        );
    let mut result = json!({
        "text": output_text(&interaction),
        "model": model,
        "response_status": status_value,
        "incomplete": incomplete,
        "incomplete_reason": if usage_complete { Json::Null } else { json!("missing_usage") },
        "tokens_in": tokens_in,
        "tokens_out": tokens_out,
        "tokens_thought": thought,
        "interaction_id": field(&interaction, "id"),
        "usage_complete": usage_complete,
    });
    if model == HYDROGEN {
        result["tokens_cached"] = field(&usage, "total_cached_tokens");
    }
    if model == IMAGE_MODEL && status_value == "completed" {
        let image = interaction["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .take_while(|step| step["type"] != "user_input")
            .filter(|step| step["type"] == "model_output")
            .flat_map(|step| step["content"].as_array().into_iter().flatten())
            .find_map(|item| {
                (item["type"] == "image" && item["mime_type"] == "image/png")
                    .then(|| item["data"].as_str())
                    .flatten()
                    .filter(|encoded| !encoded.is_empty() && encoded.len() <= MAX_IMAGE_BASE64)
            });
        // The ledger retains the original response and nullable usage.
        if let Some(image) = image {
            result["image_base64"] = json!(image);
        }
    }
    outcome_from_result(result, body, received_at)
}

/// SDK `_populate_output_helpers`: the last consecutive run of text in the trailing
/// model_output steps; stops at user_input or any other step once collecting.
fn output_text(interaction: &Json) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut collecting = false;
    let steps = interaction.get("steps").and_then(Json::as_array);
    'steps: for step in steps.into_iter().flatten().rev() {
        match step.get("type").and_then(Json::as_str) {
            Some("user_input") => break,
            Some("model_output") => {}
            _ => {
                if collecting {
                    break;
                }
                continue;
            }
        }
        let Some(content) = step.get("content").and_then(Json::as_array) else {
            if collecting {
                break;
            }
            continue;
        };
        for item in content.iter().rev() {
            if item.get("type").and_then(Json::as_str) == Some("text") {
                collecting = true;
                parts.push(item.get("text").and_then(Json::as_str).unwrap_or(""));
            } else if collecting {
                break 'steps;
            }
        }
    }
    parts.reverse();
    parts.concat()
}

/// One HTTP attempt. Retries belong to the gateway so each attempt gets its own ledger ID.
pub async fn generate(
    spec: &RequestSpec,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<ProviderOutcome> {
    let request = build_request(&spec.new, api_key.expose_secret())?;
    Ok(match transport.send(request).await {
        Ok(response) => parse_response(&spec.new.model, response.status, &response.body, now_ms()),
        Err(error) => transport_error_outcome(&error.to_string(), now_ms()),
    })
}

/// Resumable upload as the SDK sends it for an open file object. The display name
/// travels in the JSON body, never in a header, so non-ASCII file names are safe.
pub async fn upload_pdf(
    path: &Path,
    source_sha256: &Hash256,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<ProviderFileRef> {
    let data = std::fs::read(path)?;
    if Sha256::digest(&data).as_slice() != source_sha256.as_slice() {
        return Err(SasooError::Conflict(
            "PDF bytes differ from the source identity".into(),
        ));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| SasooError::InvalidInput("PDF filename is missing".into()))?;
    let size = data.len().to_string();
    let common = |command: &str| {
        vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-goog-upload-protocol".to_owned(), "resumable".to_owned()),
            ("x-goog-upload-command".to_owned(), command.to_owned()),
            (
                "x-goog-upload-header-content-length".to_owned(),
                size.clone(),
            ),
            (
                "x-goog-upload-header-content-type".to_owned(),
                "application/pdf".to_owned(),
            ),
        ]
    };
    let mut start_headers = common("start");
    start_headers.push(("x-goog-api-key".into(), api_key.expose_secret().to_owned()));
    let start = transport
        .send(HttpRequest {
            method: "POST".into(),
            url: UPLOAD_URL.into(),
            headers: start_headers,
            body: serde_json::to_vec(&json!({"file": {
                "display_name": name, "mime_type": "application/pdf", "size_bytes": data.len(),
            }}))
            .map_err(|_| SasooError::InvalidInput("Upload metadata cannot be encoded".into()))?,
        })
        .await?;
    let upload_url = header(&start.headers, "x-goog-upload-url")
        .filter(|_| (200..300).contains(&start.status))
        .ok_or_else(|| {
            SasooError::Incomplete(format!("Gemini upload start failed: HTTP {}", start.status))
        })?;
    if !is_upload_url(&upload_url) || upload_url == UPLOAD_URL {
        return Err(SasooError::Forbidden(
            "Gemini upload URL leaves the upload endpoint".into(),
        ));
    }
    let mut finish_headers = common("upload, finalize");
    finish_headers.push(("x-goog-upload-offset".into(), "0".into()));
    let finish = transport
        .send(HttpRequest {
            method: "POST".into(),
            url: upload_url,
            headers: finish_headers,
            body: data,
        })
        .await?;
    let uri = serde_json::from_slice::<Json>(&finish.body)
        .ok()
        .filter(|_| (200..300).contains(&finish.status))
        .and_then(|v| v.get("file")?.get("uri")?.as_str().map(str::to_owned))
        .ok_or_else(|| {
            SasooError::Incomplete(format!("Gemini upload failed: HTTP {}", finish.status))
        })?;
    if !is_poll_url(&uri) && !uri.strip_prefix("files/").is_some_and(valid_file_id) {
        return Err(SasooError::Incomplete(
            "Gemini returned an invalid file URI".into(),
        ));
    }
    Ok(ProviderFileRef {
        provider: ProviderId::Gemini,
        uri,
        expires_at: Some(now_ms() + FILE_TTL_MS),
        source_sha256: *source_sha256,
    })
}

/// Check file readiness with a caller-frozen poll limit. Each GET is an
/// external request and must be counted in the approved validation manifest.
pub async fn poll_pdf_ready(
    name: &str,
    max_polls: u32,
    interval: Duration,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<()> {
    let id = name
        .strip_prefix("files/")
        .ok_or_else(|| SasooError::InvalidInput("Gemini file name is invalid".into()))?;
    if !valid_file_id(id) || max_polls == 0 {
        return Err(SasooError::InvalidInput(
            "Gemini file poll name or limit is invalid".into(),
        ));
    }
    for poll in 0..max_polls {
        let response = transport
            .send(HttpRequest {
                method: "GET".into(),
                url: format!("{FILES_URL}/{id}"),
                headers: vec![("x-goog-api-key".into(), api_key.expose_secret().to_owned())],
                body: vec![],
            })
            .await?;
        if !(200..300).contains(&response.status) {
            return Err(SasooError::Incomplete(format!(
                "Gemini file status failed: HTTP {}",
                response.status
            )));
        }
        let body: Json = serde_json::from_slice(&response.body)
            .map_err(|_| SasooError::Incomplete("Gemini file status is invalid".into()))?;
        match body.get("state").and_then(Json::as_str) {
            Some("ACTIVE") => return Ok(()),
            Some("PROCESSING") if poll + 1 < max_polls => tokio::time::sleep(interval).await,
            Some("PROCESSING") => {
                return Err(SasooError::Incomplete(
                    "Gemini file poll limit reached".into(),
                ));
            }
            Some("FAILED") => {
                return Err(SasooError::Incomplete(
                    "Gemini file processing failed".into(),
                ));
            }
            _ => {
                return Err(SasooError::Incomplete(
                    "Gemini file state is unknown".into(),
                ));
            }
        }
    }
    unreachable!()
}

fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}
