//! F03 Gemini Interactions API, streaming SSE, Decisions API, image options,
//! and Files upload over plain HTTP. Wire bytes match `services/llm/gemini_client.py`
//! (google-genai SDK) as recorded in tests/fixtures/provider/wire-v1.json.
use crate::{
    analysis::{
        pricing::{KnownUsage, reported_decision_usage, reported_interactions_usage},
        prompts::system_instruction,
        visualization::{IMAGE_MODEL, MAX_IMAGE_BASE64},
    },
    error::{Result, SasooError},
    providers::{
        sse::{SseEvent, SseParser},
        transport::{HttpRequest, ResponseStream, Transport},
        types::{
            InputPart, NewRequestSpec, PdfPart, ProviderEvent, ProviderFileRef, ProviderInput,
            ProviderOutcome, RequestOutcome, RequestSpec, UsageState, check_chain,
            http_error_outcome, now_ms, outcome_from_result, single_text, transport_error_outcome,
        },
    },
    types::{Hash256, Json, ProviderId, UtcMillis},
};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Map, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const HELIUM: &str = "gemini-helium";
pub const HELIUM_CONTEXT: u64 = 1_048_576;
pub const HELIUM_SYNC_OUTPUT: u32 = 65_536;

fn check_sync_limit(model: &str, limit: Option<u32>) -> Result<()> {
    if model == HELIUM && limit.is_some_and(|n| !(1..=HELIUM_SYNC_OUTPUT).contains(&n)) {
        return Err(SasooError::InvalidInput(
            "Helium synchronous output must be 1..=65536 tokens".into(),
        ));
    }
    Ok(())
}

pub const HYDROGEN: &str = "gemini-4-hydrogen";
pub const INTERACTIONS_URL: &str = "https://generativelanguage.googleapis.com/v1/interactions";
pub const INTERACTIONS_BETA_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta/interactions";
pub const DECISIONS_URL: &str = "https://generativelanguage.googleapis.com/v1beta/decisions";
pub const DECISION_MODEL: &str = "gemini-decision-1";
pub const NANO_BANANA_3_MODEL: &str = "gemini-nano-banana-3";
pub const UPLOAD_URL: &str = "https://generativelanguage.googleapis.com/upload/v1beta/files";
pub const FILES_URL: &str = "https://generativelanguage.googleapis.com/v1beta/files";
/// Python caches an upload for 47 h; the server keeps files for 48 h.
pub const FILE_TTL_MS: i64 = 47 * 3600 * 1000;
const MAX_HTTP_ERROR_STREAM_BYTES: usize = 1024 * 1024;
const MAX_RAW_STREAM_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedImage {
    pub mime_type: String,
    pub data: Option<String>,
    pub uri: Option<String>,
}

/// Stateless multi-turn step representation for preserving `thought` blocks and
/// signatures verbatim when `store=false`.
#[derive(Clone, Debug)]
pub enum StatelessStep {
    UserInput(ProviderInput),
    Thought {
        signature: String,
        summary: Vec<String>,
    },
    ModelOutputText(String),
}

pub fn is_image_output_model(model: &str) -> bool {
    matches!(model, "gemini-nano-banana-3" | "gemini-nano-banana-2.1")
}

/// Validate `thinking_level` rules against official Gemini model specs:
/// - Helium adds `minimal` to the Gemini 4 text levels.
/// - Gemini 4 text (`gemini-4-hydrogen`, `gemini-4-neon`): `low`, `medium`, `high`, `xhigh`
/// - Nano Banana 3 / 2.1 (`gemini-nano-banana-3`, `gemini-nano-banana-2.1`): `minimal`, `medium`, `high`
/// - Gemini 3.1 Flash Image (`gemini-3.1-flash-image`, `gemini-3.1-flash-lite-image`): `minimal`, `high`
pub fn validate_thinking_level(model: &str, effort: Option<&str>) -> Result<()> {
    let Some(level) = effort else {
        return Ok(());
    };
    match model {
        HELIUM if !matches!(level, "minimal" | "low" | "medium" | "high" | "xhigh") => {
            return Err(SasooError::InvalidInput(
                "Unsupported Helium thinking level".into(),
            ));
        }
        HYDROGEN | "gemini-4-neon" => {
            if !matches!(level, "low" | "medium" | "high" | "xhigh") {
                return Err(SasooError::InvalidInput(
                    "Gemini 4 thinking level must be low, medium, high, or xhigh".into(),
                ));
            }
        }
        "gemini-nano-banana-3" | "gemini-nano-banana-2.1" => {
            if !matches!(level, "minimal" | "medium" | "high") {
                return Err(SasooError::InvalidInput(
                    "Gemini Nano Banana thinking level must be minimal, medium, or high".into(),
                ));
            }
        }
        "gemini-3.1-flash-image" | "gemini-3.1-flash-lite-image" => {
            if !matches!(level, "minimal" | "high") {
                return Err(SasooError::InvalidInput(
                    "Gemini 3.1 Flash Image thinking level must be minimal or high".into(),
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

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

/// Translate legacy analysis effort before the strict wire validation.
pub fn normalize_legacy_effort(spec: &mut NewRequestSpec) {
    if spec.model == HYDROGEN && spec.effort.as_deref() == Some("minimal") {
        spec.effort = Some("low".into());
    }
}

pub fn build_request(spec: &NewRequestSpec, api_key: &str) -> Result<HttpRequest> {
    build_interactions_request(spec, api_key, false)
}

pub fn build_stream_request(spec: &NewRequestSpec, api_key: &str) -> Result<HttpRequest> {
    build_interactions_request(spec, api_key, true)
}

fn build_interactions_request(
    spec: &NewRequestSpec,
    api_key: &str,
    stream: bool,
) -> Result<HttpRequest> {
    check_chain(spec)?;
    check_sync_limit(&spec.model, spec.max_output_tokens)?;
    if spec.model == IMAGE_MODEL {
        let text = single_text(&spec.input)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| {
                SasooError::InvalidInput("Gemini image generation requires a text prompt".into())
            })?;
        return Ok(HttpRequest {
            method: "POST".into(),
            url: INTERACTIONS_BETA_URL.into(),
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
    validate_thinking_level(&spec.model, spec.effort.as_deref())?;
    let mut body = Map::new();
    body.insert("model".into(), json!(spec.model));
    body.insert("input".into(), input(&spec.input, &spec.model)?);
    body.insert(
        "system_instruction".into(),
        json!(spec.instructions.as_deref().unwrap_or(system_instruction())),
    );
    body.insert("store".into(), json!(spec.store));
    if stream {
        body.insert("stream".into(), json!(true));
    }
    let mut generation = Map::new();
    let effort = spec.effort.as_deref().filter(|e| !e.is_empty());
    let effort = if spec.model == HYDROGEN {
        Some(effort.unwrap_or("medium"))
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
    if stream {
        headers.push(("accept".into(), "text/event-stream".into()));
    }
    Ok(HttpRequest {
        method: "POST".into(),
        url: INTERACTIONS_URL.into(),
        headers,
        body: serde_json::to_vec(&Json::Object(body))
            .map_err(|_| SasooError::InvalidInput("Gemini request cannot be encoded".into()))?,
    })
}

/// Build a stateless multi-turn Gemini Interactions request (`store: false`) that
/// resends prior `thought` steps (including encrypted `signature`) verbatim per
/// the official Gemini thought-signatures contract.
pub fn build_stateless_request(
    model: &str,
    steps: &[StatelessStep],
    instructions: Option<&str>,
    effort: Option<&str>,
    max_output_tokens: Option<u32>,
    stream: bool,
    api_key: &str,
) -> Result<HttpRequest> {
    if steps.is_empty() {
        return Err(SasooError::InvalidInput(
            "Stateless interaction requires at least one step".into(),
        ));
    }
    validate_thinking_level(model, effort)?;
    check_sync_limit(model, max_output_tokens)?;
    let mut encoded_steps = Vec::with_capacity(steps.len());
    for step in steps {
        match step {
            StatelessStep::UserInput(user_input) => {
                let content = input_content_blocks(user_input, model)?;
                encoded_steps.push(json!({"type": "user_input", "content": content}));
            }
            StatelessStep::Thought { signature, summary } => {
                if signature.trim().is_empty() {
                    return Err(SasooError::InvalidInput(
                        "Stateless thought step requires a non-empty signature".into(),
                    ));
                }
                let mut obj = Map::new();
                obj.insert("type".into(), json!("thought"));
                obj.insert("signature".into(), json!(signature));
                if !summary.is_empty() {
                    let blocks: Vec<Json> = summary
                        .iter()
                        .map(|text| json!({"type": "text", "text": text}))
                        .collect();
                    obj.insert("summary".into(), Json::Array(blocks));
                }
                encoded_steps.push(Json::Object(obj));
            }
            StatelessStep::ModelOutputText(text) => {
                encoded_steps.push(json!({
                    "type": "model_output",
                    "content": [{"type": "text", "text": text}],
                }));
            }
        }
    }
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("input".into(), Json::Array(encoded_steps));
    body.insert(
        "system_instruction".into(),
        json!(instructions.unwrap_or(system_instruction())),
    );
    body.insert("store".into(), json!(false));
    if stream {
        body.insert("stream".into(), json!(true));
    }
    let mut generation = Map::new();
    if let Some(effort) = effort.filter(|e| !e.is_empty()) {
        generation.insert("thinking_level".into(), json!(effort));
    }
    if let Some(max) = max_output_tokens {
        generation.insert("max_output_tokens".into(), json!(max));
    }
    if !generation.is_empty() {
        body.insert("generation_config".into(), Json::Object(generation));
    }
    let mut headers = vec![
        ("content-type".into(), "application/json".into()),
        ("x-goog-api-key".into(), api_key.into()),
    ];
    if stream {
        headers.push(("accept".into(), "text/event-stream".into()));
    }
    Ok(HttpRequest {
        method: "POST".into(),
        url: INTERACTIONS_URL.into(),
        headers,
        body: serde_json::to_vec(&Json::Object(body))
            .map_err(|_| SasooError::InvalidInput("Gemini request cannot be encoded".into()))?,
    })
}

fn input_content_blocks(provider_input: &ProviderInput, model: &str) -> Result<Vec<Json>> {
    let mut content = Vec::new();
    for part in &provider_input.parts {
        match part {
            InputPart::Text(text) => content.push(json!({"type": "text", "text": text})),
            InputPart::Pdf(PdfPart::File(file)) => {
                if file.provider != ProviderId::Gemini {
                    return Err(SasooError::InvalidInput(
                        "A provider file reference cannot cross providers".into(),
                    ));
                }
                let mut document =
                    json!({"type": "document", "uri": file.uri, "mime_type": "application/pdf"});
                if model == HELIUM {
                    // Retain embedded text for citations alongside page images for figures.
                    document["processing"] = json!({"type":"static","page_options":{"content_layers":["page_image","page_text"]}});
                }
                content.push(document);
            }
            InputPart::Pdf(PdfPart::Inline { .. }) => {
                return Err(SasooError::InvalidInput(
                    "Gemini PDFs go through the Files API".into(),
                ));
            }
        }
    }
    Ok(content)
}

fn input(provider_input: &ProviderInput, model: &str) -> Result<Json> {
    if let Some(text) = single_text(provider_input) {
        return Ok(json!(text));
    }
    let content = input_content_blocks(provider_input, model)?;
    if model == HELIUM {
        return Ok(Json::Array(content));
    }
    // The SDK wraps a part list in one user_input step.
    Ok(json!([{"type": "user_input", "content": content}]))
}

struct ParsedUsage {
    tokens_in: Json,
    tokens_out: Json,
    tokens_thought: Json,
    raw_output_tokens: Option<u64>,
    output_tokens_by_modality: Option<Json>,
    known: Option<KnownUsage>,
    failure_reason: Option<&'static str>,
}

fn parse_gemini_usage(model: &str, usage: Option<&Json>) -> ParsedUsage {
    let Some(usage) = usage.filter(|v| !v.is_null()) else {
        return ParsedUsage {
            tokens_in: Json::Null,
            tokens_out: Json::Null,
            tokens_thought: Json::Null,
            raw_output_tokens: None,
            output_tokens_by_modality: None,
            known: None,
            failure_reason: Some("missing_usage"),
        };
    };
    let field = |k: &str| usage.get(k).cloned().unwrap_or(Json::Null);
    let raw_in = field("total_input_tokens");
    let raw_out = field("total_output_tokens");
    let raw_thought = field("total_thought_tokens");
    let raw_modalities = usage
        .get("output_tokens_by_modality")
        .filter(|v| !v.is_null());
    match reported_interactions_usage(usage) {
        Ok(known) => {
            if model == HELIUM && known.tokens_in.saturating_add(known.tokens_out) > HELIUM_CONTEXT
            {
                return ParsedUsage {
                    tokens_in: raw_in,
                    tokens_out: Json::Null,
                    tokens_thought: raw_thought,
                    raw_output_tokens: None,
                    output_tokens_by_modality: None,
                    known: None,
                    failure_reason: Some("inconsistent_usage"),
                };
            }
            if is_image_output_model(model)
                && known.output_modalities.is_none()
                && raw_out.as_u64().unwrap_or(0) > 0
            {
                return ParsedUsage {
                    tokens_in: json!(known.tokens_in),
                    tokens_out: json!(known.tokens_out),
                    tokens_thought: raw_thought,
                    raw_output_tokens: raw_out.as_u64(),
                    output_tokens_by_modality: None,
                    known: None,
                    failure_reason: Some("missing_output_modality"),
                };
            }
            if !is_image_output_model(model)
                && known
                    .output_modalities
                    .as_ref()
                    .is_some_and(|m| m.image_tokens > 0)
            {
                return ParsedUsage {
                    tokens_in: json!(known.tokens_in),
                    tokens_out: json!(known.tokens_out),
                    tokens_thought: raw_thought,
                    raw_output_tokens: raw_out.as_u64(),
                    output_tokens_by_modality: raw_modalities.cloned(),
                    known: None,
                    failure_reason: Some("inconsistent_usage"),
                };
            }
            ParsedUsage {
                tokens_in: json!(known.tokens_in),
                tokens_out: json!(known.tokens_out),
                tokens_thought: raw_thought,
                raw_output_tokens: raw_out.as_u64(),
                output_tokens_by_modality: raw_modalities.cloned(),
                known: Some(known),
                failure_reason: None,
            }
        }
        Err(_) => {
            let missing = raw_in.is_null() || raw_out.is_null() || raw_thought.is_null();
            let reason = if missing {
                "missing_usage"
            } else {
                "inconsistent_usage"
            };
            ParsedUsage {
                tokens_in: raw_in,
                tokens_out: Json::Null,
                tokens_thought: raw_thought,
                raw_output_tokens: raw_out.as_u64(),
                output_tokens_by_modality: raw_modalities.cloned(),
                known: None,
                failure_reason: Some(reason),
            }
        }
    }
}

/// Extract encrypted thought signatures from `thought` and server-tool steps of
/// a non-streaming Interaction response.
pub fn extract_thought_signatures(interaction: &Json) -> Vec<String> {
    let mut signatures = Vec::new();
    for step in interaction
        .get("steps")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(sig) = step
            .get("signature")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            && !signatures.iter().any(|existing| existing == sig)
        {
            signatures.push(sig.to_owned());
        }
    }
    signatures
}

/// Extract generated image blocks (`image/png`, `image/jpeg`, `image/svg+xml`,
/// etc.) from `model_output` steps of a non-streaming Interaction response.
pub fn extract_output_images(interaction: &Json) -> Vec<GeneratedImage> {
    let mut images = Vec::new();
    for step in interaction
        .get("steps")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        if step.get("type").and_then(Json::as_str) != Some("model_output") {
            continue;
        }
        for item in step
            .get("content")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
        {
            if item.get("type").and_then(Json::as_str) != Some("image") {
                continue;
            }
            let mime_type = item
                .get("mime_type")
                .and_then(Json::as_str)
                .unwrap_or("image/png")
                .to_owned();
            let data = item.get("data").and_then(Json::as_str).map(str::to_owned);
            let uri = item.get("uri").and_then(Json::as_str).map(str::to_owned);
            if data.is_some() || uri.is_some() {
                images.push(GeneratedImage {
                    mime_type,
                    data,
                    uri,
                });
            }
        }
    }
    images
}

/// Port of `_response_metadata` (call path, completed=False) plus the SDK `output_text`,
/// raw modality usage validation, and strict status completeness checks.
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
    let parsed_usage = parse_gemini_usage(model, interaction.get("usage"));
    let status_value = match interaction.get("status").and_then(Json::as_str) {
        Some(s) if !s.is_empty() => json!(s),
        _ => Json::Null,
    };
    let status_str = status_value.as_str();
    let non_final_or_error_status = !matches!(status_str, Some("completed" | "incomplete"));
    let usage_complete = parsed_usage.known.is_some() && !non_final_or_error_status;
    let incomplete = !usage_complete || status_str != Some("completed");
    let incomplete_reason = if let Some(reason) = parsed_usage.failure_reason {
        json!(reason)
    } else if non_final_or_error_status {
        match status_str {
            Some(s) => json!(format!("status_{s}")),
            None => json!("missing_status"),
        }
    } else {
        Json::Null
    };
    let mut result = Map::new();
    result.insert("text".into(), json!(output_text(&interaction)));
    result.insert("model".into(), json!(model));
    result.insert("response_status".into(), status_value);
    result.insert("incomplete".into(), json!(incomplete));
    result.insert("incomplete_reason".into(), incomplete_reason);
    result.insert("tokens_in".into(), parsed_usage.tokens_in);
    result.insert("tokens_out".into(), parsed_usage.tokens_out);
    result.insert("tokens_thought".into(), parsed_usage.tokens_thought);
    result.insert("interaction_id".into(), field(&interaction, "id"));
    result.insert("usage_complete".into(), json!(usage_complete));
    if let Some(modalities) = parsed_usage.output_tokens_by_modality {
        if let Some(raw_output) = parsed_usage.raw_output_tokens {
            result.insert("total_output_tokens".into(), json!(raw_output));
        }
        result.insert("output_tokens_by_modality".into(), modalities);
    }
    let mut result = Json::Object(result);
    if matches!(model, HYDROGEN | HELIUM) {
        result["tokens_cached"] = field(&interaction["usage"], "total_cached_tokens");
    }
    if model == IMAGE_MODEL && result["response_status"] == "completed" {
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

#[derive(Debug, Clone)]
enum StreamContentPart {
    Text(String),
    NonText,
}

#[derive(Debug, Clone)]
struct StreamStep {
    step_type: String,
    content: Vec<StreamContentPart>,
    closed: bool,
}

#[derive(Debug, Clone)]
enum StreamTerminal {
    Completed(Json),
    Incomplete(Option<Json>),
    Failed(Option<Json>),
    Cancelled(Option<Json>),
    Error {
        code: Option<String>,
        message: String,
    },
}

/// Incremental state machine for Gemini Interactions API SSE streams.
///
/// Handles `interaction.created`, `interaction.status_update`, `step.start`,
/// `step.delta`, `step.stop`, `interaction.completed`, `interaction.incomplete`,
/// `interaction.failed`, `interaction.cancelled`, `error`, and thought signatures.
/// Intermediate usage on `step.stop` or `interaction.status_update` is never
/// confirmed unless a final `interaction.completed` with `status == "completed"`
/// and consistent usage arrives.
#[derive(Debug)]
pub struct GeminiStreamAccumulator {
    model: String,
    interaction_id: Option<String>,
    status: Option<String>,
    steps: BTreeMap<usize, StreamStep>,
    thought_signatures: Vec<String>,
    images: Vec<GeneratedImage>,
    terminal: Option<StreamTerminal>,
    raw_events: Vec<u8>,
}

impl GeminiStreamAccumulator {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            interaction_id: None,
            status: None,
            steps: BTreeMap::new(),
            thought_signatures: Vec::new(),
            images: Vec::new(),
            terminal: None,
            raw_events: Vec::new(),
        }
    }

    pub fn thought_signatures(&self) -> &[String] {
        &self.thought_signatures
    }

    pub fn images(&self) -> &[GeneratedImage] {
        &self.images
    }

    fn record_signature(&mut self, sig: &str, emitted: &mut Vec<ProviderEvent>) {
        if sig.is_empty() {
            return;
        }
        if !self.thought_signatures.iter().any(|s| s == sig) {
            self.thought_signatures.push(sig.to_owned());
            emitted.push(ProviderEvent::ThoughtSignature(sig.to_owned()));
        }
    }

    fn record_interaction_id(&mut self, candidate: Option<&str>) -> Result<()> {
        let Some(id) = candidate.filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        if let Some(existing) = &self.interaction_id {
            if existing != id {
                return Err(SasooError::Incomplete(
                    "Gemini SSE stream switched interaction IDs".into(),
                ));
            }
        } else {
            self.interaction_id = Some(id.to_owned());
        }
        Ok(())
    }

    pub fn push_sse_event(&mut self, sse: &SseEvent) -> Result<Vec<ProviderEvent>> {
        if self.raw_events.len() < MAX_RAW_STREAM_BYTES {
            let remaining = MAX_RAW_STREAM_BYTES - self.raw_events.len();
            let take = sse.data.len().min(remaining);
            self.raw_events
                .extend_from_slice(&sse.data.as_bytes()[..take]);
            if self.raw_events.len() < MAX_RAW_STREAM_BYTES {
                self.raw_events.push(b'\n');
            }
        }
        let payload: Json = serde_json::from_str(&sse.data).map_err(|_| {
            SasooError::Incomplete("Gemini SSE event data is not valid JSON".into())
        })?;
        let json_type = payload.get("event_type").and_then(Json::as_str);
        let header_type = sse.event.as_deref().filter(|s| !s.is_empty());
        if let (Some(h), Some(j)) = (header_type, json_type)
            && h != j
        {
            return Err(SasooError::Incomplete(
                "Gemini SSE event header disagrees with payload event_type".into(),
            ));
        }
        let event_type = json_type
            .or(header_type)
            .ok_or_else(|| SasooError::Incomplete("Gemini SSE event has no event_type".into()))?;
        let mut emitted = Vec::new();
        match event_type {
            "interaction.created" => {
                if let Some(interaction) = payload.get("interaction") {
                    self.record_interaction_id(interaction.get("id").and_then(Json::as_str))?;
                    if let Some(st) = interaction
                        .get("status")
                        .and_then(Json::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        self.status = Some(st.to_owned());
                    }
                }
            }
            "interaction.status_update" => {
                self.record_interaction_id(
                    payload
                        .get("interaction_id")
                        .or_else(|| payload.get("interaction").and_then(|i| i.get("id")))
                        .and_then(Json::as_str),
                )?;
                if let Some(st) = payload
                    .get("status")
                    .or_else(|| payload.get("interaction").and_then(|i| i.get("status")))
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.status = Some(st.to_owned());
                    emitted.push(ProviderEvent::StatusUpdate(st.to_owned()));
                }
            }
            "step.start" => {
                let index = payload
                    .get("index")
                    .and_then(Json::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| {
                        SasooError::Incomplete("Gemini SSE step.start missing index".into())
                    })?;
                let step = payload.get("step").ok_or_else(|| {
                    SasooError::Incomplete("Gemini SSE step.start missing step".into())
                })?;
                let step_type = step
                    .get("type")
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        SasooError::Incomplete("Gemini SSE step.start missing step.type".into())
                    })?
                    .to_owned();
                if let Some(sig) = step.get("signature").and_then(Json::as_str) {
                    self.record_signature(sig, &mut emitted);
                }
                self.steps.insert(
                    index,
                    StreamStep {
                        step_type,
                        content: Vec::new(),
                        closed: false,
                    },
                );
            }
            "step.delta" => {
                let index = payload
                    .get("index")
                    .and_then(Json::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| {
                        SasooError::Incomplete("Gemini SSE step.delta missing index".into())
                    })?;
                let delta = payload.get("delta").ok_or_else(|| {
                    SasooError::Incomplete("Gemini SSE step.delta missing delta".into())
                })?;
                let delta_type = delta
                    .get("type")
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        SasooError::Incomplete("Gemini SSE step.delta missing delta.type".into())
                    })?;
                self.steps.entry(index).or_insert_with(|| {
                    let inferred = match delta_type {
                        "text" | "image" | "audio" | "video" => "model_output",
                        "thought_signature" | "thought_summary" => "thought",
                        other => other,
                    };
                    StreamStep {
                        step_type: inferred.to_owned(),
                        content: Vec::new(),
                        closed: false,
                    }
                });
                if let Some(sig) = delta.get("signature").and_then(Json::as_str) {
                    self.record_signature(sig, &mut emitted);
                }
                match delta_type {
                    "text" => {
                        let text = delta.get("text").and_then(Json::as_str).unwrap_or("");
                        let is_model_output = self
                            .steps
                            .get(&index)
                            .is_some_and(|s| s.step_type == "model_output");
                        if is_model_output {
                            if let Some(step) = self.steps.get_mut(&index) {
                                match step.content.last_mut() {
                                    Some(StreamContentPart::Text(buf)) => buf.push_str(text),
                                    _ => {
                                        step.content.push(StreamContentPart::Text(text.to_owned()))
                                    }
                                }
                            }
                            if !text.is_empty() {
                                emitted.push(ProviderEvent::Token(text.to_owned()));
                            }
                        }
                    }
                    "image" => {
                        let mime_type = delta
                            .get("mime_type")
                            .and_then(Json::as_str)
                            .unwrap_or("image/png")
                            .to_owned();
                        let data = delta.get("data").and_then(Json::as_str).map(str::to_owned);
                        let uri = delta.get("uri").and_then(Json::as_str).map(str::to_owned);
                        if let Some(step) = self.steps.get_mut(&index) {
                            step.content.push(StreamContentPart::NonText);
                        }
                        if data.is_some() || uri.is_some() {
                            self.images.push(GeneratedImage {
                                mime_type: mime_type.clone(),
                                data: data.clone(),
                                uri: uri.clone(),
                            });
                            emitted.push(ProviderEvent::Image {
                                mime_type,
                                data,
                                uri,
                            });
                        }
                    }
                    "thought_signature" => {
                        // Already recorded via `delta.get("signature")` above.
                    }
                    "thought_summary" => {
                        let summary_text = delta
                            .get("content")
                            .and_then(|c| {
                                if c.get("type").and_then(Json::as_str) == Some("text") {
                                    c.get("text").and_then(Json::as_str)
                                } else {
                                    c.as_str()
                                }
                            })
                            .unwrap_or("");
                        if !summary_text.is_empty() {
                            emitted.push(ProviderEvent::ThoughtSummary(summary_text.to_owned()));
                        }
                    }
                    "audio" | "video" | "document" => {
                        if let Some(step) = self.steps.get_mut(&index) {
                            step.content.push(StreamContentPart::NonText);
                        }
                    }
                    _ => {}
                }
            }
            "step.stop" => {
                if let Some(index) = payload
                    .get("index")
                    .and_then(Json::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    && let Some(step) = self.steps.get_mut(&index)
                {
                    step.closed = true;
                }
            }
            "interaction.completed" => {
                let interaction = payload.get("interaction").cloned().ok_or_else(|| {
                    SasooError::Incomplete(
                        "Gemini SSE interaction.completed missing interaction".into(),
                    )
                })?;
                self.record_interaction_id(interaction.get("id").and_then(Json::as_str))?;
                if let Some(st) = interaction
                    .get("status")
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.status = Some(st.to_owned());
                }
                for sig in extract_thought_signatures(&interaction) {
                    self.record_signature(&sig, &mut emitted);
                }
                self.terminal = Some(StreamTerminal::Completed(interaction));
            }
            "interaction.incomplete" => {
                self.record_interaction_id(
                    payload
                        .get("interaction")
                        .and_then(|i| i.get("id"))
                        .or_else(|| payload.get("interaction_id"))
                        .and_then(Json::as_str),
                )?;
                self.status = Some("incomplete".into());
                self.terminal = Some(StreamTerminal::Incomplete(
                    payload.get("interaction").cloned(),
                ));
            }
            "interaction.failed" => {
                self.record_interaction_id(
                    payload
                        .get("interaction")
                        .and_then(|i| i.get("id"))
                        .or_else(|| payload.get("interaction_id"))
                        .and_then(Json::as_str),
                )?;
                self.status = Some("failed".into());
                self.terminal = Some(StreamTerminal::Failed(Some(payload)));
            }
            "interaction.cancelled" => {
                self.record_interaction_id(
                    payload
                        .get("interaction")
                        .and_then(|i| i.get("id"))
                        .or_else(|| payload.get("interaction_id"))
                        .and_then(Json::as_str),
                )?;
                self.status = Some("cancelled".into());
                self.terminal = Some(StreamTerminal::Cancelled(
                    payload.get("interaction").cloned(),
                ));
            }
            "error" => {
                let err_obj = payload.get("error");
                let code = err_obj
                    .and_then(|e| e.get("code"))
                    .and_then(Json::as_str)
                    .map(str::to_owned);
                let message = err_obj
                    .and_then(|e| e.get("message"))
                    .and_then(Json::as_str)
                    .unwrap_or("Gemini SSE stream error")
                    .to_owned();
                self.terminal = Some(StreamTerminal::Error { code, message });
            }
            _ => {}
        }
        Ok(emitted)
    }

    fn assembled_text(&self, fallback_interaction: Option<&Json>) -> String {
        let mut parts: Vec<&str> = Vec::new();
        let mut collecting = false;
        'steps: for step in self.steps.values().rev() {
            match step.step_type.as_str() {
                "user_input" => break,
                "model_output" => {}
                _ => {
                    if collecting {
                        break;
                    }
                    continue;
                }
            }
            if step.content.is_empty() {
                if collecting {
                    break;
                }
                continue;
            }
            for item in step.content.iter().rev() {
                match item {
                    StreamContentPart::Text(text) => {
                        collecting = true;
                        parts.push(text.as_str());
                    }
                    StreamContentPart::NonText if collecting => break 'steps,
                    StreamContentPart::NonText => {}
                }
            }
        }
        if !parts.is_empty() {
            parts.reverse();
            return parts.concat();
        }
        fallback_interaction.map(output_text).unwrap_or_default()
    }

    /// Finalize the SSE stream into a `ProviderOutcome`.
    /// Never marks an incomplete, failed, cancelled, errored, truncated, or
    /// missing-completion stream as `Completed` and never confirms its usage.
    pub fn finish(self, truncated_frame: bool, received_at: UtcMillis) -> ProviderOutcome {
        let base_result = |text: String,
                           status: Option<&str>,
                           incomplete: bool,
                           reason: Option<&str>,
                           usage_complete: bool,
                           parsed: Option<&ParsedUsage>,
                           error_json: Option<Json>| {
            let mut map = Map::new();
            map.insert("text".into(), json!(text));
            map.insert("model".into(), json!(self.model));
            map.insert(
                "response_status".into(),
                status.map(|s| json!(s)).unwrap_or(Json::Null),
            );
            map.insert("incomplete".into(), json!(incomplete));
            map.insert(
                "incomplete_reason".into(),
                reason.map(|r| json!(r)).unwrap_or(Json::Null),
            );
            if let Some(p) = parsed.filter(|_| usage_complete) {
                if self.model == HELIUM
                    && let Some(cached) = p.known.as_ref().and_then(|u| u.tokens_cached)
                {
                    map.insert("tokens_cached".into(), json!(cached));
                }
                map.insert("tokens_in".into(), p.tokens_in.clone());
                map.insert("tokens_out".into(), p.tokens_out.clone());
                map.insert("tokens_thought".into(), p.tokens_thought.clone());
                if let Some(modalities) = &p.output_tokens_by_modality {
                    if let Some(raw_out) = p.raw_output_tokens {
                        map.insert("total_output_tokens".into(), json!(raw_out));
                    }
                    map.insert("output_tokens_by_modality".into(), modalities.clone());
                }
            } else {
                map.insert("tokens_in".into(), Json::Null);
                map.insert("tokens_out".into(), Json::Null);
                map.insert("tokens_thought".into(), Json::Null);
            }
            map.insert(
                "interaction_id".into(),
                self.interaction_id
                    .as_deref()
                    .map(|id| json!(id))
                    .unwrap_or(Json::Null),
            );
            map.insert("usage_complete".into(), json!(usage_complete));
            if !self.thought_signatures.is_empty() {
                map.insert("thought_signatures".into(), json!(self.thought_signatures));
            }
            if let Some(err) = error_json {
                map.insert("error".into(), err);
            }
            Json::Object(map)
        };

        let remote_id = self.interaction_id.clone();
        match &self.terminal {
            None => {
                let text = self.assembled_text(None);
                let reason = if truncated_frame {
                    "truncated_stream"
                } else {
                    "missing_completion"
                };
                let content = base_result(
                    text,
                    self.status.as_deref(),
                    true,
                    Some(reason),
                    false,
                    None,
                    None,
                );
                ProviderOutcome {
                    remote_id,
                    terminal: RequestOutcome::Incomplete,
                    content: Some(content),
                    usage: UsageState::Unknown {
                        reason: reason.into(),
                    },
                    raw_response: self.raw_events,
                    received_at,
                }
            }
            Some(StreamTerminal::Error { code, message }) => {
                let text = self.assembled_text(None);
                let err_json = json!({ "code": code, "message": message });
                let content = base_result(
                    text,
                    self.status.as_deref().or(Some("failed")),
                    true,
                    Some("stream_error"),
                    false,
                    None,
                    Some(err_json),
                );
                ProviderOutcome {
                    remote_id,
                    terminal: RequestOutcome::Failed,
                    content: Some(content),
                    usage: UsageState::Unknown {
                        reason: "stream_error".into(),
                    },
                    raw_response: self.raw_events,
                    received_at,
                }
            }
            Some(StreamTerminal::Failed(payload)) => {
                let text = self.assembled_text(payload.as_ref().and_then(|p| p.get("interaction")));
                let err_json = payload
                    .as_ref()
                    .and_then(|p| {
                        p.get("error")
                            .or_else(|| p.get("interaction")?.get("error"))
                    })
                    .cloned();
                let content = base_result(
                    text,
                    Some("failed"),
                    true,
                    Some("interaction_failed"),
                    false,
                    None,
                    err_json,
                );
                ProviderOutcome {
                    remote_id,
                    terminal: RequestOutcome::Failed,
                    content: Some(content),
                    usage: UsageState::Unknown {
                        reason: "interaction_failed".into(),
                    },
                    raw_response: self.raw_events,
                    received_at,
                }
            }
            Some(StreamTerminal::Cancelled(interaction)) => {
                let text = self.assembled_text(interaction.as_ref());
                let content = base_result(
                    text,
                    Some("cancelled"),
                    true,
                    Some("interaction_cancelled"),
                    false,
                    None,
                    None,
                );
                ProviderOutcome {
                    remote_id,
                    terminal: RequestOutcome::Incomplete,
                    content: Some(content),
                    usage: UsageState::Unknown {
                        reason: "interaction_cancelled".into(),
                    },
                    raw_response: self.raw_events,
                    received_at,
                }
            }
            Some(StreamTerminal::Incomplete(interaction)) => {
                let text = self.assembled_text(interaction.as_ref());
                let content = base_result(
                    text,
                    Some("incomplete"),
                    true,
                    Some("interaction_incomplete"),
                    false,
                    None,
                    None,
                );
                ProviderOutcome {
                    remote_id,
                    terminal: RequestOutcome::Incomplete,
                    content: Some(content),
                    usage: UsageState::Unknown {
                        reason: "interaction_incomplete".into(),
                    },
                    raw_response: self.raw_events,
                    received_at,
                }
            }
            Some(StreamTerminal::Completed(interaction)) => {
                let text = self.assembled_text(Some(interaction));
                let status = interaction
                    .get("status")
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty());
                if truncated_frame {
                    let content = base_result(
                        text,
                        status,
                        true,
                        Some("truncated_stream"),
                        false,
                        None,
                        None,
                    );
                    return ProviderOutcome {
                        remote_id,
                        terminal: RequestOutcome::Incomplete,
                        content: Some(content),
                        usage: UsageState::Unknown {
                            reason: "truncated_stream".into(),
                        },
                        raw_response: self.raw_events,
                        received_at,
                    };
                }
                if status != Some("completed") {
                    let reason = match status {
                        Some("incomplete") => "interaction_incomplete",
                        Some("failed") => "interaction_failed",
                        Some("cancelled") => "interaction_cancelled",
                        Some(_) => "non_completed_status",
                        None => "missing_status",
                    };
                    let terminal = if status == Some("failed") {
                        RequestOutcome::Failed
                    } else {
                        RequestOutcome::Incomplete
                    };
                    let content = base_result(
                        text,
                        status,
                        true,
                        Some(reason),
                        false,
                        None,
                        interaction.get("error").cloned(),
                    );
                    return ProviderOutcome {
                        remote_id,
                        terminal,
                        content: Some(content),
                        usage: UsageState::Unknown {
                            reason: reason.into(),
                        },
                        raw_response: self.raw_events,
                        received_at,
                    };
                }
                let parsed = parse_gemini_usage(&self.model, interaction.get("usage"));
                match parsed.known.clone() {
                    Some(known) => {
                        let content = base_result(
                            text,
                            Some("completed"),
                            false,
                            None,
                            true,
                            Some(&parsed),
                            None,
                        );
                        ProviderOutcome {
                            remote_id,
                            terminal: RequestOutcome::Completed,
                            content: Some(content),
                            usage: UsageState::Known(known),
                            raw_response: self.raw_events,
                            received_at,
                        }
                    }
                    None => {
                        let reason = parsed.failure_reason.unwrap_or("missing_usage");
                        let content = base_result(
                            text,
                            Some("completed"),
                            true,
                            Some(reason),
                            false,
                            None,
                            None,
                        );
                        ProviderOutcome {
                            remote_id,
                            terminal: RequestOutcome::Incomplete,
                            content: Some(content),
                            usage: UsageState::Unknown {
                                reason: reason.into(),
                            },
                            raw_response: self.raw_events,
                            received_at,
                        }
                    }
                }
            }
        }
    }
}

/// Consume an already-opened HTTP SSE stream with optional cancellation support.
pub async fn consume_sse_stream(
    model: &str,
    status: u16,
    mut stream: ResponseStream,
    cancel: Option<&CancellationToken>,
    mut on_event: impl FnMut(ProviderEvent),
) -> ProviderOutcome {
    if !(200..300).contains(&status) {
        let mut body = Vec::new();
        loop {
            let next = match cancel {
                Some(token) => tokio::select! {
                    biased;
                    _ = token.cancelled() => {
                        let outcome = transport_error_outcome(
                            "Provider stream interrupted by cancellation; remote outcome unknown",
                            now_ms(),
                        );
                        on_event(ProviderEvent::TransportError("cancelled".into()));
                        on_event(ProviderEvent::Terminal(outcome.clone()));
                        return outcome;
                    }
                    item = stream.recv() => item,
                },
                None => stream.recv().await,
            };
            match next {
                Some(Ok(chunk)) => {
                    let remaining = MAX_HTTP_ERROR_STREAM_BYTES.saturating_sub(body.len());
                    let take = chunk.len().min(remaining);
                    body.extend_from_slice(&chunk[..take]);
                    if body.len() >= MAX_HTTP_ERROR_STREAM_BYTES {
                        break;
                    }
                }
                Some(Err(_)) | None => break,
            }
        }
        let outcome = http_error_outcome(status, &body, now_ms());
        on_event(ProviderEvent::Terminal(outcome.clone()));
        return outcome;
    }

    let mut parser = SseParser::new();
    let mut acc = GeminiStreamAccumulator::new(model);
    loop {
        let next = match cancel {
            Some(token) => tokio::select! {
                biased;
                _ = token.cancelled() => {
                    let outcome = transport_error_outcome(
                        "Provider stream interrupted by cancellation; remote outcome unknown",
                        now_ms(),
                    );
                    on_event(ProviderEvent::TransportError("cancelled".into()));
                    on_event(ProviderEvent::Terminal(outcome.clone()));
                    return outcome;
                }
                item = stream.recv() => item,
            },
            None => stream.recv().await,
        };
        match next {
            Some(Ok(chunk)) => {
                let events = match parser.push(&chunk) {
                    Ok(events) => events,
                    Err(error) => {
                        let msg = error.to_string();
                        let outcome = transport_error_outcome(&msg, now_ms());
                        on_event(ProviderEvent::TransportError(msg));
                        on_event(ProviderEvent::Terminal(outcome.clone()));
                        return outcome;
                    }
                };
                for sse in events {
                    match acc.push_sse_event(&sse) {
                        Ok(emitted) => {
                            for event in emitted {
                                on_event(event);
                            }
                        }
                        Err(error) => {
                            let msg = error.to_string();
                            let outcome = transport_error_outcome(&msg, now_ms());
                            on_event(ProviderEvent::TransportError(msg));
                            on_event(ProviderEvent::Terminal(outcome.clone()));
                            return outcome;
                        }
                    }
                }
            }
            Some(Err(error)) => {
                let msg = error.to_string();
                let outcome = transport_error_outcome(&msg, now_ms());
                on_event(ProviderEvent::TransportError(msg));
                on_event(ProviderEvent::Terminal(outcome.clone()));
                return outcome;
            }
            None => break,
        }
    }

    let truncated = match parser.finish() {
        Ok(truncated) => truncated,
        Err(error) => {
            let msg = error.to_string();
            let outcome = transport_error_outcome(&msg, now_ms());
            on_event(ProviderEvent::TransportError(msg));
            on_event(ProviderEvent::Terminal(outcome.clone()));
            return outcome;
        }
    };
    let outcome = acc.finish(truncated, now_ms());
    on_event(ProviderEvent::Terminal(outcome.clone()));
    outcome
}

/// One streaming HTTP attempt over SSE. Retries belong to the gateway so each
/// attempt gets its own ledger ID.
pub async fn stream_generate(
    spec: &RequestSpec,
    transport: &dyn Transport,
    api_key: &SecretString,
    mut on_event: impl FnMut(ProviderEvent),
) -> Result<ProviderOutcome> {
    let request = build_stream_request(&spec.new, api_key.expose_secret())?;
    Ok(match transport.send_stream(request).await {
        Ok((status, stream)) => {
            consume_sse_stream(&spec.new.model, status, stream, None, on_event).await
        }
        Err(error) => {
            let msg = error.to_string();
            let outcome = transport_error_outcome(&msg, now_ms());
            on_event(ProviderEvent::TransportError(msg));
            on_event(ProviderEvent::Terminal(outcome.clone()));
            outcome
        }
    })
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

pub const DEFAULT_FILE_MAX_POLLS: u32 = 12;
pub const MAX_FILE_POLLS: u32 = 60;
pub const DEFAULT_FILE_POLL_INTERVAL: Duration = Duration::from_secs(2);
pub const MAX_FILE_POLL_INTERVAL: Duration = Duration::from_secs(10);
pub const DEFAULT_FILE_POLL_TIMEOUT: Duration = Duration::from_secs(60);
pub const MAX_FILE_POLL_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilePollPolicy {
    pub max_polls: u32,
    pub interval: Duration,
    pub timeout: Duration,
}

impl Default for FilePollPolicy {
    fn default() -> Self {
        Self {
            max_polls: DEFAULT_FILE_MAX_POLLS,
            interval: DEFAULT_FILE_POLL_INTERVAL,
            timeout: DEFAULT_FILE_POLL_TIMEOUT,
        }
    }
}

impl FilePollPolicy {
    pub fn bounded(max_polls: u32, interval: Duration, timeout: Duration) -> Result<Self> {
        let policy = Self {
            max_polls,
            interval,
            timeout,
        };
        policy.validate()?;
        Ok(policy)
    }

    pub fn validate(&self) -> Result<()> {
        if self.max_polls == 0 || self.max_polls > MAX_FILE_POLLS {
            return Err(SasooError::InvalidInput(format!(
                "Gemini file poll limit must be between 1 and {MAX_FILE_POLLS}"
            )));
        }
        if self.interval > MAX_FILE_POLL_INTERVAL {
            return Err(SasooError::InvalidInput(format!(
                "Gemini file poll interval cannot exceed {}s",
                MAX_FILE_POLL_INTERVAL.as_secs()
            )));
        }
        if self.timeout.is_zero() || self.timeout > MAX_FILE_POLL_TIMEOUT {
            return Err(SasooError::InvalidInput(format!(
                "Gemini file poll timeout must be between 1ms and {}s",
                MAX_FILE_POLL_TIMEOUT.as_secs()
            )));
        }
        Ok(())
    }
}

/// Extract and validate a canonical `files/{id}` resource name from either a
/// resource name or a full Gemini Files API URI.
pub fn file_resource_name(uri_or_name: &str) -> Result<String> {
    let id = uri_or_name
        .rsplit("/files/")
        .next()
        .filter(|_| uri_or_name.contains("/files/"))
        .or_else(|| uri_or_name.strip_prefix("files/"))
        .ok_or_else(|| SasooError::InvalidInput("Gemini file name is invalid".into()))?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(SasooError::InvalidInput(
            "Gemini file name is invalid".into(),
        ));
    }
    Ok(format!("files/{id}"))
}

/// Resumable upload as the SDK sends it for an open file object, followed by
/// guaranteed `ACTIVE` verification using the default bounded polling policy.
/// The display name travels in the JSON body, never in a header, so non-ASCII
/// file names are safe.
pub async fn upload_pdf(
    path: &Path,
    source_sha256: &Hash256,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<ProviderFileRef> {
    upload_pdf_with_policy(
        path,
        source_sha256,
        FilePollPolicy::default(),
        transport,
        api_key,
    )
    .await
}

/// Resumable PDF upload that guarantees the uploaded Gemini file reaches `ACTIVE`
/// before returning a usable `ProviderFileRef`. If the finalize response already
/// reports `ACTIVE`, no extra GET poll is issued; otherwise bounded polling runs
/// over the same `transport` so existing budgets and ledger records apply.
pub async fn upload_pdf_with_policy(
    path: &Path,
    source_sha256: &Hash256,
    policy: FilePollPolicy,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<ProviderFileRef> {
    policy.validate()?;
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
    if !(200..300).contains(&finish.status) {
        return Err(SasooError::Incomplete(format!(
            "Gemini upload failed: HTTP {}",
            finish.status
        )));
    }
    let parsed: Json = serde_json::from_slice(&finish.body)
        .map_err(|_| SasooError::Incomplete("Gemini upload response is invalid".into()))?;
    let file_obj = parsed
        .get("file")
        .ok_or_else(|| SasooError::Incomplete("Gemini upload response missing file".into()))?;
    let uri = file_obj
        .get("uri")
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| SasooError::Incomplete("Gemini upload response missing file URI".into()))?;
    match file_obj.get("state").and_then(Json::as_str) {
        Some("ACTIVE") => {}
        Some("FAILED") => {
            return Err(SasooError::Incomplete(file_failed_message(file_obj)));
        }
        Some("PROCESSING") | None => {
            let resource_name = file_obj
                .get("name")
                .and_then(Json::as_str)
                .map(file_resource_name)
                .unwrap_or_else(|| file_resource_name(&uri))
                .map_err(|_| {
                    SasooError::Incomplete(
                        "Gemini uploaded file URI has no valid file identity".into(),
                    )
                })?;
            poll_pdf_ready_with_policy(&resource_name, policy, transport, api_key).await?;
        }
        Some(_) => {
            return Err(SasooError::Incomplete(
                "Gemini file state is unknown".into(),
            ));
        }
    }
    Ok(ProviderFileRef {
        provider: ProviderId::Gemini,
        uri,
        expires_at: Some(now_ms() + FILE_TTL_MS),
        source_sha256: *source_sha256,
    })
}

/// Verify that an existing `ProviderFileRef` is `ACTIVE` before using it in an
/// Interactions request.
pub async fn ensure_file_active(
    file: &ProviderFileRef,
    policy: FilePollPolicy,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<()> {
    if file.provider != ProviderId::Gemini {
        return Err(SasooError::InvalidInput(
            "A provider file reference cannot cross providers".into(),
        ));
    }
    let name = file_resource_name(&file.uri)?;
    poll_pdf_ready_with_policy(&name, policy, transport, api_key).await
}

/// Check file readiness with a caller-frozen poll limit and bounded timeout.
/// Each GET is an external request and must be counted in the approved budget.
pub async fn poll_pdf_ready(
    name: &str,
    max_polls: u32,
    interval: Duration,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<()> {
    let timeout_ms = u64::from(max_polls)
        .saturating_mul(interval.as_millis() as u64)
        .saturating_add(30_000)
        .clamp(1, MAX_FILE_POLL_TIMEOUT.as_millis() as u64);
    let policy = FilePollPolicy::bounded(max_polls, interval, Duration::from_millis(timeout_ms))?;
    poll_pdf_ready_with_policy(name, policy, transport, api_key).await
}

pub async fn poll_pdf_ready_with_policy(
    name: &str,
    policy: FilePollPolicy,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<()> {
    policy.validate()?;
    let canonical = file_resource_name(name)?;
    let id = canonical
        .strip_prefix("files/")
        .expect("canonical name starts with files/");
    let poll_future = async {
        for poll in 0..policy.max_polls {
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
                Some("PROCESSING") if poll + 1 < policy.max_polls => {
                    if !policy.interval.is_zero() {
                        tokio::time::sleep(policy.interval).await;
                    }
                }
                Some("PROCESSING") => {
                    return Err(SasooError::Incomplete(
                        "Gemini file poll limit reached".into(),
                    ));
                }
                Some("FAILED") => {
                    return Err(SasooError::Incomplete(file_failed_message(&body)));
                }
                _ => {
                    return Err(SasooError::Incomplete(
                        "Gemini file state is unknown".into(),
                    ));
                }
            }
        }
        unreachable!()
    };
    match tokio::time::timeout(policy.timeout, poll_future).await {
        Ok(result) => result,
        Err(_) => Err(SasooError::Incomplete(
            "Gemini file readiness timed out".into(),
        )),
    }
}

fn file_failed_message(file_obj: &Json) -> String {
    if let Some(msg) = file_obj
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(Json::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        format!("Gemini file processing failed: {msg}")
    } else {
        "Gemini file processing failed".into()
    }
}

fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

// ---------------------------------------------------------------------------
// v1beta Decisions API (`gemini-decision-1`: noul / choice / score)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoulCriteria {
    pub true_description: Option<String>,
    pub false_description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecisionQuestion {
    Noul {
        instructions: String,
        criteria: Option<NoulCriteria>,
    },
    Choice {
        instructions: String,
        criteria: BTreeMap<String, String>,
    },
    Score {
        instructions: String,
        criteria: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub struct DecisionRequestSpec {
    pub model: String,
    pub input: ProviderInput,
    pub questions: BTreeMap<String, DecisionQuestion>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub enum DecisionAnswer {
    Noul {
        noul: f64,
        confidence: f64,
    },
    Choice {
        choice: String,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Score {
        score: f64,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
        legend: BTreeMap<String, String>,
    },
}

impl DecisionAnswer {
    pub fn confidence(&self) -> f64 {
        match self {
            Self::Noul { confidence, .. }
            | Self::Choice { confidence, .. }
            | Self::Score { confidence, .. } => *confidence,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PromptFeedback {
    pub block_reason: Option<String>,
    pub block_reason_message: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DecisionOutcome {
    pub terminal: RequestOutcome,
    pub model: String,
    pub answers: BTreeMap<String, DecisionAnswer>,
    pub prompt_feedback: Option<PromptFeedback>,
    pub usage: UsageState,
    pub error: Option<Json>,
    pub http_status: Option<u16>,
    pub raw_response: Vec<u8>,
    pub received_at: UtcMillis,
}

fn decision_input(provider_input: &ProviderInput) -> Result<Json> {
    if provider_input.parts.is_empty() {
        return Err(SasooError::InvalidInput(
            "Decision input requires at least one content part".into(),
        ));
    }
    if let Some(text) = single_text(provider_input) {
        if text.trim().is_empty() {
            return Err(SasooError::InvalidInput(
                "Decision text input cannot be empty".into(),
            ));
        }
        return Ok(json!(text));
    }
    Ok(Json::Array(input_content_blocks(
        provider_input,
        DECISION_MODEL,
    )?))
}

/// Build a `POST /v1beta/decisions` request for `gemini-decision-1`.
pub fn build_decision_request(spec: &DecisionRequestSpec, api_key: &str) -> Result<HttpRequest> {
    if spec.model != DECISION_MODEL {
        return Err(SasooError::InvalidInput(format!(
            "Decisions API requires model '{DECISION_MODEL}'"
        )));
    }
    if spec.questions.is_empty() || spec.questions.len() > 1000 {
        return Err(SasooError::InvalidInput(
            "Decisions API requires between 1 and 1000 questions".into(),
        ));
    }
    let mut questions = Map::new();
    for (question_id, question) in &spec.questions {
        if question_id.trim().is_empty() {
            return Err(SasooError::InvalidInput(
                "Decision question identifier cannot be empty".into(),
            ));
        }
        let encoded = match question {
            DecisionQuestion::Noul {
                instructions,
                criteria,
            } => {
                if instructions.trim().is_empty() {
                    return Err(SasooError::InvalidInput(
                        "Decision question instructions cannot be empty".into(),
                    ));
                }
                let mut obj = Map::new();
                obj.insert("type".into(), json!("noul"));
                obj.insert("instructions".into(), json!(instructions));
                if let Some(c) = criteria {
                    let mut c_map = Map::new();
                    if let Some(t) = c
                        .true_description
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                    {
                        c_map.insert("true_description".into(), json!(t));
                    }
                    if let Some(f) = c
                        .false_description
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                    {
                        c_map.insert("false_description".into(), json!(f));
                    }
                    if !c_map.is_empty() {
                        obj.insert("criteria".into(), Json::Object(c_map));
                    }
                }
                Json::Object(obj)
            }
            DecisionQuestion::Choice {
                instructions,
                criteria,
            } => {
                if instructions.trim().is_empty() {
                    return Err(SasooError::InvalidInput(
                        "Decision question instructions cannot be empty".into(),
                    ));
                }
                if !(2..=255).contains(&criteria.len()) {
                    return Err(SasooError::InvalidInput(
                        "Choice question requires between 2 and 255 options".into(),
                    ));
                }
                let mut c_map = Map::new();
                for (option_id, description) in criteria {
                    if option_id.is_empty()
                        || option_id != option_id.trim()
                        || option_id.chars().any(char::is_control)
                    {
                        return Err(SasooError::InvalidInput(
                            "Choice option ID must be non-empty without control chars or outer whitespace"
                                .into(),
                        ));
                    }
                    c_map.insert(option_id.clone(), json!(description));
                }
                json!({
                    "type": "choice",
                    "instructions": instructions,
                    "criteria": Json::Object(c_map),
                })
            }
            DecisionQuestion::Score {
                instructions,
                criteria,
            } => {
                if instructions.trim().is_empty() {
                    return Err(SasooError::InvalidInput(
                        "Decision question instructions cannot be empty".into(),
                    ));
                }
                if !(2..=255).contains(&criteria.len())
                    || criteria.iter().any(|level| level.trim().is_empty())
                {
                    return Err(SasooError::InvalidInput(
                        "Score question requires between 2 and 255 non-empty levels".into(),
                    ));
                }
                json!({
                    "type": "score",
                    "instructions": instructions,
                    "criteria": criteria,
                })
            }
        };
        questions.insert(question_id.clone(), encoded);
    }
    let body = json!({
        "model": spec.model,
        "input": decision_input(&spec.input)?,
        "questions": Json::Object(questions),
    });
    Ok(HttpRequest {
        method: "POST".into(),
        url: DECISIONS_URL.into(),
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("x-goog-api-key".into(), api_key.into()),
        ],
        body: serde_json::to_vec(&body).map_err(|_| {
            SasooError::InvalidInput("Gemini decision request cannot be encoded".into())
        })?,
    })
}

fn probability(value: Option<&Json>, field: &str) -> Result<f64> {
    let n = value
        .and_then(Json::as_f64)
        .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
        .ok_or_else(|| {
            SasooError::Incomplete(format!("Decision {field} must be a probability in [0, 1]"))
        })?;
    Ok(n)
}

fn parse_probability_map(value: Option<&Json>) -> Result<BTreeMap<String, f64>> {
    let obj = value
        .and_then(Json::as_object)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| {
            SasooError::Incomplete(
                "Decision answer probabilities must be a non-empty object".into(),
            )
        })?;
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        out.insert(k.clone(), probability(Some(v), "probability")?);
    }
    Ok(out)
}

fn parse_decision_answer(value: &Json) -> Result<DecisionAnswer> {
    let obj = value
        .as_object()
        .ok_or_else(|| SasooError::Incomplete("Decision answer must be an object".into()))?;
    let kind = obj
        .get("type")
        .and_then(Json::as_str)
        .ok_or_else(|| SasooError::Incomplete("Decision answer missing type".into()))?;
    let confidence = probability(obj.get("confidence"), "confidence")?;
    match kind {
        "noul" => {
            let noul = probability(obj.get("noul"), "noul")?;
            Ok(DecisionAnswer::Noul { noul, confidence })
        }
        "choice" => {
            let choice = obj
                .get("choice")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| SasooError::Incomplete("Choice answer missing choice".into()))?
                .to_owned();
            let probabilities = parse_probability_map(obj.get("probabilities"))?;
            if !probabilities.contains_key(&choice) {
                return Err(SasooError::Incomplete(
                    "Choice answer references an option absent from probabilities".into(),
                ));
            }
            Ok(DecisionAnswer::Choice {
                choice,
                confidence,
                probabilities,
            })
        }
        "score" => {
            let score = obj
                .get("score")
                .and_then(Json::as_f64)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .ok_or_else(|| {
                    SasooError::Incomplete("Score answer missing finite score".into())
                })?;
            let probabilities = parse_probability_map(obj.get("probabilities"))?;
            let legend_obj = obj
                .get("legend")
                .and_then(Json::as_object)
                .filter(|m| !m.is_empty())
                .ok_or_else(|| SasooError::Incomplete("Score answer missing legend".into()))?;
            let mut legend = BTreeMap::new();
            for (k, v) in legend_obj {
                let text = v.as_str().ok_or_else(|| {
                    SasooError::Incomplete("Score answer legend values must be strings".into())
                })?;
                legend.insert(k.clone(), text.to_owned());
            }
            Ok(DecisionAnswer::Score {
                score,
                confidence,
                probabilities,
                legend,
            })
        }
        _ => Err(SasooError::Incomplete(
            "Decision answer type is unknown".into(),
        )),
    }
}

/// Parse a `POST /v1beta/decisions` response, validating probabilities,
/// confidence scores, prompt-blocking feedback, and 0-output token usage.
pub fn parse_decision_response(
    model: &str,
    status: u16,
    body: &[u8],
    received_at: UtcMillis,
) -> DecisionOutcome {
    if !(200..300).contains(&status) {
        let error = serde_json::from_slice::<Json>(body)
            .unwrap_or_else(|_| Json::String(String::from_utf8_lossy(body).into_owned()));
        return DecisionOutcome {
            terminal: RequestOutcome::Failed,
            model: model.into(),
            answers: BTreeMap::new(),
            prompt_feedback: None,
            usage: UsageState::Unknown {
                reason: "http_error".into(),
            },
            error: Some(error),
            http_status: Some(status),
            raw_response: body.to_vec(),
            received_at,
        };
    }
    let Ok(response) = serde_json::from_slice::<Json>(body) else {
        return DecisionOutcome {
            terminal: RequestOutcome::OutcomeUnknown,
            model: model.into(),
            answers: BTreeMap::new(),
            prompt_feedback: None,
            usage: UsageState::Unknown {
                reason: "transport_error".into(),
            },
            error: Some(json!({"transport_error": "Gemini decision response is not JSON"})),
            http_status: Some(status),
            raw_response: body.to_vec(),
            received_at,
        };
    };
    let prompt_feedback = response.get("prompt_feedback").and_then(|pf| {
        let obj = pf.as_object()?;
        Some(PromptFeedback {
            block_reason: obj
                .get("block_reason")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            block_reason_message: obj
                .get("block_reason_message")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        })
    });
    if prompt_feedback
        .as_ref()
        .is_some_and(|pf| pf.block_reason.is_some())
    {
        return DecisionOutcome {
            terminal: RequestOutcome::Incomplete,
            model: model.into(),
            answers: BTreeMap::new(),
            prompt_feedback,
            usage: UsageState::Unknown {
                reason: "prompt_blocked".into(),
            },
            error: None,
            http_status: Some(status),
            raw_response: body.to_vec(),
            received_at,
        };
    }
    let mut answers = BTreeMap::new();
    let answers_result = match response.get("answers").and_then(Json::as_object) {
        Some(map) if !map.is_empty() => {
            let mut err = None;
            for (qid, answer_json) in map {
                match parse_decision_answer(answer_json) {
                    Ok(answer) => {
                        answers.insert(qid.clone(), answer);
                    }
                    Err(e) => {
                        err = Some(e.to_string());
                        break;
                    }
                }
            }
            err
        }
        _ => Some("Decision response missing answers".into()),
    };
    if let Some(reason) = answers_result {
        return DecisionOutcome {
            terminal: RequestOutcome::Incomplete,
            model: model.into(),
            answers: BTreeMap::new(),
            prompt_feedback,
            usage: UsageState::Unknown {
                reason: "invalid_decision_answers".into(),
            },
            error: Some(json!({"message": reason})),
            http_status: Some(status),
            raw_response: body.to_vec(),
            received_at,
        };
    }
    let usage = match response.get("usage") {
        Some(u) if !u.is_null() => match reported_decision_usage(u) {
            Ok(known) => UsageState::Known(known),
            Err(e) => {
                return DecisionOutcome {
                    terminal: RequestOutcome::Incomplete,
                    model: model.into(),
                    answers,
                    prompt_feedback,
                    usage: UsageState::Unknown {
                        reason: "inconsistent_usage".into(),
                    },
                    error: Some(json!({"message": e.to_string()})),
                    http_status: Some(status),
                    raw_response: body.to_vec(),
                    received_at,
                };
            }
        },
        _ => {
            return DecisionOutcome {
                terminal: RequestOutcome::Incomplete,
                model: model.into(),
                answers,
                prompt_feedback,
                usage: UsageState::Unknown {
                    reason: "missing_usage".into(),
                },
                error: None,
                http_status: Some(status),
                raw_response: body.to_vec(),
                received_at,
            };
        }
    };
    DecisionOutcome {
        terminal: RequestOutcome::Completed,
        model: model.into(),
        answers,
        prompt_feedback,
        usage,
        error: None,
        http_status: Some(status),
        raw_response: body.to_vec(),
        received_at,
    }
}

pub async fn create_decision(
    spec: &DecisionRequestSpec,
    transport: &dyn Transport,
    api_key: &SecretString,
) -> Result<DecisionOutcome> {
    let request = build_decision_request(spec, api_key.expose_secret())?;
    Ok(match transport.send(request).await {
        Ok(response) => {
            parse_decision_response(&spec.model, response.status, &response.body, now_ms())
        }
        Err(error) => DecisionOutcome {
            terminal: RequestOutcome::OutcomeUnknown,
            model: spec.model.clone(),
            answers: BTreeMap::new(),
            prompt_feedback: None,
            usage: UsageState::Unknown {
                reason: "transport_error".into(),
            },
            error: Some(json!({"transport_error": error.to_string()})),
            http_status: None,
            raw_response: Vec::new(),
            received_at: now_ms(),
        },
    })
}

// ---------------------------------------------------------------------------
// Nano Banana 3 image request options (`background: transparent`, `svg_layering`)
// ---------------------------------------------------------------------------

const ALLOWED_IMAGE_ASPECT_RATIOS: [&str; 14] = [
    "1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9", "1:8", "8:1", "1:4",
    "4:1",
];

/// Background mode for `gemini-nano-banana-3` (`v1beta` Interactions
/// `response_format.background`, lowercase wire values).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageBackground {
    Auto,
    Opaque,
    Transparent,
}

impl ImageBackground {
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Opaque => "opaque",
            Self::Transparent => "transparent",
        }
    }
}

/// Specialized image task for `gemini-nano-banana-3` (`v1beta` Interactions
/// `generation_config.image_config.task`; lowercase `"svg_layering"` / `"upscale"`,
/// corresponding to `generateContent`'s `imageConfig.task = "SVG_LAYERING"` / `"UPSCALE"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageTask {
    SvgLayering,
    Upscale,
}

impl ImageTask {
    pub fn as_interactions_str(self) -> &'static str {
        match self {
            Self::SvgLayering => "svg_layering",
            Self::Upscale => "upscale",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageResponseFormatOptions {
    pub aspect_ratio: Option<String>,
    pub image_size: Option<String>,
    pub mime_type: Option<String>,
    pub delivery: Option<String>,
    pub background: Option<ImageBackground>,
}

#[derive(Clone, Debug)]
pub struct ImageRequestSpec {
    pub model: String,
    pub input: ProviderInput,
    pub instructions: Option<String>,
    pub thinking_level: Option<String>,
    pub previous_id: Option<String>,
    pub store: bool,
    pub max_output_tokens: Option<u32>,
    pub response_modalities: Option<Vec<String>>,
    pub response_format: Option<ImageResponseFormatOptions>,
    pub task: Option<ImageTask>,
}

impl ImageRequestSpec {
    /// Convenience builder for `gemini-nano-banana-3` 4-channel RGBA transparent PNG.
    pub fn transparent_png(prompt: impl Into<String>) -> Self {
        Self {
            model: NANO_BANANA_3_MODEL.into(),
            input: ProviderInput {
                parts: vec![InputPart::Text(prompt.into())],
            },
            instructions: None,
            thinking_level: Some("medium".into()),
            previous_id: None,
            store: false,
            max_output_tokens: None,
            response_modalities: None,
            response_format: Some(ImageResponseFormatOptions {
                aspect_ratio: None,
                image_size: Some("2K".into()),
                mime_type: Some("image/png".into()),
                delivery: None,
                background: Some(ImageBackground::Transparent),
            }),
            task: None,
        }
    }

    /// Convenience builder for `gemini-nano-banana-3` layered editable SVG
    /// (`generation_config.image_config.task = "svg_layering"` + companion PNG preview).
    pub fn svg_layering(prompt: impl Into<String>) -> Self {
        Self {
            model: NANO_BANANA_3_MODEL.into(),
            input: ProviderInput {
                parts: vec![InputPart::Text(prompt.into())],
            },
            instructions: None,
            thinking_level: Some("medium".into()),
            previous_id: None,
            store: false,
            max_output_tokens: None,
            response_modalities: Some(vec!["text".into(), "image".into()]),
            response_format: Some(ImageResponseFormatOptions {
                aspect_ratio: None,
                image_size: Some("2K".into()),
                mime_type: None,
                delivery: None,
                background: None,
            }),
            task: Some(ImageTask::SvgLayering),
        }
    }
}

/// Build an Interactions API image generation request.
///
/// Uses GA `v1` (`INTERACTIONS_URL`) when only standard `ImageResponseFormat`
/// fields are set, and routes explicitly to `v1beta` (`INTERACTIONS_BETA_URL`)
/// when `gemini-nano-banana-3` beta extensions (`response_format.background`,
/// `generation_config.image_config.task`, or `8K` output size) are requested.
pub fn build_image_request(spec: &ImageRequestSpec, api_key: &str) -> Result<HttpRequest> {
    if !matches!(
        spec.model.as_str(),
        "gemini-nano-banana-3"
            | "gemini-nano-banana-2.1"
            | "gemini-3-pro-image"
            | "gemini-3.1-flash-image"
            | "gemini-3.1-flash-lite-image"
    ) {
        return Err(SasooError::InvalidInput(
            "Image request requires a supported Gemini image model".into(),
        ));
    }
    if !spec.store && spec.previous_id.is_some() {
        return Err(SasooError::InvalidInput(
            "previous_interaction_id requires store=True".into(),
        ));
    }
    if spec.input.parts.is_empty() {
        return Err(SasooError::InvalidInput(
            "Image request requires non-empty input".into(),
        ));
    }
    validate_thinking_level(&spec.model, spec.thinking_level.as_deref())?;

    let is_nb3 = spec.model == NANO_BANANA_3_MODEL;
    let mut needs_beta = false;

    if let Some(task) = spec.task {
        if !is_nb3 {
            return Err(SasooError::InvalidInput(
                "image_config.task is only supported by gemini-nano-banana-3".into(),
            ));
        }
        needs_beta = true;
        if task == ImageTask::SvgLayering && spec.previous_id.is_some() {
            return Err(SasooError::InvalidInput(
                "svg_layering supports single-turn requests only and cannot set previous_interaction_id"
                    .into(),
            ));
        }
    }

    let mut response_format_obj: Option<Map<String, Json>> = None;
    if let Some(rf) = &spec.response_format {
        let mut obj = Map::new();
        obj.insert("type".into(), json!("image"));
        if let Some(ratio) = rf.aspect_ratio.as_deref() {
            if !ALLOWED_IMAGE_ASPECT_RATIOS.contains(&ratio) {
                return Err(SasooError::InvalidInput(
                    "Unsupported image aspect_ratio".into(),
                ));
            }
            obj.insert("aspect_ratio".into(), json!(ratio));
        }
        if let Some(size) = rf.image_size.as_deref() {
            let valid_size = match size {
                "512" | "1K" | "2K" | "4K" => true,
                "8K" if is_nb3 => {
                    needs_beta = true;
                    true
                }
                _ => false,
            };
            if !valid_size {
                return Err(SasooError::InvalidInput(
                    "Unsupported image_size for model".into(),
                ));
            }
            if spec.task == Some(ImageTask::SvgLayering) && matches!(size, "4K" | "8K") {
                return Err(SasooError::InvalidInput(
                    "svg_layering supports raster plates up to 2K only".into(),
                ));
            }
            if spec.task == Some(ImageTask::Upscale) && !matches!(size, "2K" | "4K" | "8K") {
                return Err(SasooError::InvalidInput(
                    "upscale requires target image_size of 2K, 4K, or 8K".into(),
                ));
            }
            obj.insert("image_size".into(), json!(size));
        }
        if let Some(mime) = rf.mime_type.as_deref() {
            if !matches!(mime, "image/png" | "image/jpeg") {
                return Err(SasooError::InvalidInput(
                    "Image response_format.mime_type must be image/png or image/jpeg".into(),
                ));
            }
            if spec.task == Some(ImageTask::SvgLayering) && mime == "image/jpeg" {
                return Err(SasooError::InvalidInput(
                    "svg_layering cannot be combined with mime_type image/jpeg".into(),
                ));
            }
            obj.insert("mime_type".into(), json!(mime));
        }
        if let Some(delivery) = rf.delivery.as_deref() {
            if !matches!(delivery, "inline" | "uri") {
                return Err(SasooError::InvalidInput(
                    "Image response_format.delivery must be inline or uri".into(),
                ));
            }
            obj.insert("delivery".into(), json!(delivery));
        }
        if let Some(bg) = rf.background {
            if !is_nb3 {
                return Err(SasooError::InvalidInput(
                    "response_format.background is only supported by gemini-nano-banana-3".into(),
                ));
            }
            if bg == ImageBackground::Transparent && rf.mime_type.as_deref() == Some("image/jpeg") {
                return Err(SasooError::InvalidInput(
                    "Transparent background requires image/png and cannot use image/jpeg".into(),
                ));
            }
            needs_beta = true;
            obj.insert("background".into(), json!(bg.as_wire_str()));
        }
        response_format_obj = Some(obj);
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(spec.model));
    body.insert("input".into(), input(&spec.input, &spec.model)?);
    if let Some(inst) = spec.instructions.as_deref().filter(|s| !s.is_empty()) {
        body.insert("system_instruction".into(), json!(inst));
    }
    body.insert("store".into(), json!(spec.store));

    if let Some(modalities) = &spec.response_modalities {
        if modalities.is_empty()
            || modalities
                .iter()
                .any(|m| !matches!(m.as_str(), "text" | "image"))
        {
            return Err(SasooError::InvalidInput(
                "response_modalities for image requests may only contain text and/or image".into(),
            ));
        }
        body.insert("response_modalities".into(), json!(modalities));
    }

    let mut generation = Map::new();
    if let Some(level) = spec.thinking_level.as_deref().filter(|e| !e.is_empty()) {
        generation.insert("thinking_level".into(), json!(level));
    }
    if let Some(max) = spec.max_output_tokens {
        generation.insert("max_output_tokens".into(), json!(max));
    }
    if let Some(task) = spec.task {
        generation.insert(
            "image_config".into(),
            json!({ "task": task.as_interactions_str() }),
        );
    }
    if !generation.is_empty() {
        body.insert("generation_config".into(), Json::Object(generation));
    }
    if let Some(previous) = spec.previous_id.as_deref().filter(|p| !p.is_empty()) {
        body.insert("previous_interaction_id".into(), json!(previous));
    }
    if let Some(rf) = response_format_obj {
        body.insert("response_format".into(), Json::Object(rf));
    }

    let url = if needs_beta {
        INTERACTIONS_BETA_URL
    } else {
        INTERACTIONS_URL
    };
    Ok(HttpRequest {
        method: "POST".into(),
        url: url.into(),
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("x-goog-api-key".into(), api_key.into()),
        ],
        body: serde_json::to_vec(&Json::Object(body)).map_err(|_| {
            SasooError::InvalidInput("Gemini image request cannot be encoded".into())
        })?,
    })
}
