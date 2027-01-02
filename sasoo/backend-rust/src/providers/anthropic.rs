//! Anthropic Messages API over plain HTTP. The API is stateless: every call carries its own source.
use crate::{
    analysis::prompts::system_instruction,
    error::{Result, SasooError},
    providers::{
        transport::HttpRequest,
        types::{
            InputPart, NewRequestSpec, PdfPart, ProviderOutcome, http_error_outcome,
            outcome_from_result, transport_error_outcome,
        },
    },
    types::{Json, UtcMillis},
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde_json::{Map, json};
use sha2::{Digest, Sha256};

pub const MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";
pub const MODEL: &str = "claude-sonnet-5-6";
const API_VERSION: &str = "2026-10-21";
/// A request is limited to 32 MB, and base64 adds one third to the PDF.
pub const MAX_PDF_BYTES: usize = 23_000_000;
pub const MAX_PDF_PAGES: usize = 600;
/// `max_tokens` is mandatory and includes thinking tokens.
const DEFAULT_MAX_TOKENS: u32 = 32_000;

pub fn build_request(spec: &NewRequestSpec, api_key: &str) -> Result<HttpRequest> {
    if spec.previous_id.is_some() {
        return Err(SasooError::InvalidInput(
            "Anthropic Messages has no server-side conversation chain".into(),
        ));
    }
    let mut body = json!({
        "model": spec.model,
        "max_tokens": spec.max_output_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        "system": spec.instructions.as_deref().unwrap_or(system_instruction()),
        "messages": [{"role": "user", "content": content(spec)?}],
    });
    let mut output = Map::new();
    if let Some(effort) = spec.effort.as_deref().filter(|e| !e.is_empty()) {
        output.insert("effort".into(), json!(effort));
    }
    if let Some(schema) = spec
        .schema
        .as_ref()
        .filter(|s| s.as_object().is_some_and(|o| !o.is_empty()))
    {
        let mut schema = schema.clone();
        restrict_schema(&mut schema);
        output.insert(
            "format".into(),
            json!({"type": "json_schema", "schema": schema}),
        );
    }
    if !output.is_empty() {
        body["output_config"] = Json::Object(output);
    }
    Ok(HttpRequest {
        method: "POST".into(),
        url: MESSAGES_URL.into(),
        headers: vec![
            ("x-api-key".into(), api_key.into()),
            ("anthropic-version".into(), API_VERSION.into()),
            ("content-type".into(), "application/json".into()),
        ],
        body: serde_json::to_vec(&body)
            .map_err(|_| SasooError::InvalidInput("Anthropic request cannot be encoded".into()))?,
    })
}

/// The API answers 400 for numeric and array-size keywords and requires closed objects.
/// Dropped limits move to the description so the model still sees them.
fn restrict_schema(schema: &mut Json) {
    let Some(node) = schema.as_object_mut() else {
        return;
    };
    let mut limits = Vec::new();
    for key in ["minimum", "maximum", "minItems", "maxItems"] {
        let supported = key == "minItems" && node.get(key).and_then(Json::as_u64) <= Some(1);
        if !supported && let Some(value) = node.shift_remove(key) {
            limits.push(format!("{key}: {value}"));
        }
    }
    if !limits.is_empty() {
        let old = node.get("description").and_then(Json::as_str).unwrap_or("");
        let text = format!("{old} ({})", limits.join(", "));
        node.insert("description".into(), json!(text.trim_start()));
    }
    if node.get("type").and_then(Json::as_str) == Some("object") {
        node.insert("additionalProperties".into(), json!(false));
    }
    if let Some(properties) = node.get_mut("properties").and_then(Json::as_object_mut) {
        properties.values_mut().for_each(restrict_schema);
    }
    if let Some(items) = node.get_mut("items") {
        restrict_schema(items);
    }
}

fn content(spec: &NewRequestSpec) -> Result<Vec<Json>> {
    spec.input
        .parts
        .iter()
        .map(|part| match part {
            InputPart::Text(text) => Ok(json!({"type": "text", "text": text})),
            InputPart::Pdf(PdfPart::Inline {
                source_sha256,
                path,
            }) => {
                let size = std::fs::metadata(path)?.len();
                if size == 0 || size > MAX_PDF_BYTES as u64 {
                    return Err(SasooError::InvalidInput(format!(
                        "PDF size must be between 1 and {MAX_PDF_BYTES} bytes: {size}"
                    )));
                }
                let data = std::fs::read(path)?;
                if !data.starts_with(b"%PDF-") {
                    return Err(SasooError::InvalidInput("Invalid PDF input".into()));
                }
                if Sha256::digest(&data).as_slice() != source_sha256.as_slice() {
                    return Err(SasooError::Conflict(
                        "PDF bytes differ from the source identity".into(),
                    ));
                }
                Ok(json!({
                    "type": "document",
                    "source": {
                        "type": "base64",
                        "media_type": "application/pdf",
                        "data": B64.encode(&data),
                    },
                }))
            }
            InputPart::Pdf(PdfPart::File(_)) => Err(SasooError::InvalidInput(
                "Anthropic requires an inline PDF document".into(),
            )),
        })
        .collect()
}

pub fn parse_response(
    model: &str,
    status: u16,
    body: &[u8],
    received_at: UtcMillis,
) -> ProviderOutcome {
    if !(200..300).contains(&status) {
        return http_error_outcome(status, body, received_at);
    }
    let Ok(response) = serde_json::from_slice::<Json>(body) else {
        return transport_error_outcome("Anthropic response is not JSON", received_at);
    };
    // Structured output arrives in the last text block.
    let text = response["content"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|block| block["type"] == "text")
        .and_then(|block| block["text"].as_str())
        .unwrap_or("");
    // `max_tokens`, `refusal` and `schema_enforcement_failed` are billed but unusable.
    let stop = &response["stop_reason"];
    let incomplete = !matches!(stop.as_str(), Some("end_turn" | "stop_sequence"));
    let usage = &response["usage"];
    let count = |key: &str| usage[key].as_u64();
    let (cached, written) = (
        count("cache_read_input_tokens"),
        count("cache_creation_input_tokens"),
    );
    // `input_tokens` excludes cached tokens, but the ledger expects the total.
    let tokens_in = count("input_tokens").map(|n| {
        n.saturating_add(cached.unwrap_or(0))
            .saturating_add(written.unwrap_or(0))
    });
    let tokens_out = count("output_tokens");
    let result = json!({
        "text": text,
        "model": model,
        "response_model": response["model"],
        "response_status": stop,
        "incomplete": incomplete,
        "incomplete_reason": if incomplete { stop.clone() } else { Json::Null },
        "tokens_in": tokens_in,
        "tokens_out": tokens_out,
        "tokens_thought": null,
        "tokens_cached": cached,
        "tokens_cache_write": written,
        "interaction_id": response["id"],
        "usage_complete": tokens_in.is_some() && tokens_out.is_some(),
    });
    outcome_from_result(result, body, received_at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        providers::types::{ProviderInput, RequestOutcome, UsageState},
        types::ProviderId,
    };

    fn spec(parts: Vec<InputPart>) -> NewRequestSpec {
        NewRequestSpec {
            provider: ProviderId::Anthropic,
            single_attempt: true,
            model: MODEL.into(),
            input: ProviderInput { parts },
            instructions: Some("system".into()),
            schema: None,
            strict_schema: false,
            effort: Some("low".into()),
            previous_id: None,
            store: false,
            max_output_tokens: None,
            service_tier: None,
            source_identity: None,
        }
    }

    #[test]
    fn request_uses_messages_wire_and_inline_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.pdf");
        std::fs::write(&path, b"%PDF-1.7").unwrap();
        let pdf = |hash| {
            InputPart::Pdf(PdfPart::Inline {
                source_sha256: hash,
                path: path.clone(),
            })
        };
        let request = build_request(
            &spec(vec![
                pdf(Sha256::digest(b"%PDF-1.7").into()),
                InputPart::Text("q".into()),
            ]),
            "key",
        )
        .unwrap();
        assert!(crate::providers::transport::is_allowed_provider_url(
            &request.url
        ));
        assert!(
            request
                .headers
                .contains(&("x-api-key".into(), "key".into()))
        );
        assert_eq!(
            serde_json::from_slice::<Json>(&request.body).unwrap(),
            json!({
                "model": MODEL, "max_tokens": 32_000, "system": "system",
                "messages": [{"role": "user", "content": [
                    {"type": "document", "source": {"type": "base64",
                     "media_type": "application/pdf", "data": B64.encode(b"%PDF-1.7")}},
                    {"type": "text", "text": "q"}]}],
                "output_config": {"effort": "low"},
            })
        );
        assert!(build_request(&spec(vec![pdf([0; 32])]), "key").is_err());
        let mut chained = spec(vec![InputPart::Text("q".into())]);
        chained.previous_id = Some("msg".into());
        assert!(build_request(&chained, "key").is_err());
    }

    #[test]
    fn stage_schemas_keep_only_supported_keywords() {
        fn check(node: &Json) {
            let node = node.as_object().unwrap();
            for key in node.keys() {
                assert!(
                    [
                        "type",
                        "properties",
                        "required",
                        "items",
                        "enum",
                        "description",
                        "additionalProperties",
                        "minItems"
                    ]
                    .contains(&key.as_str()),
                    "{key}"
                );
            }
            assert!(node.get("minItems").is_none_or(|n| n.as_u64() <= Some(1)));
            if node["type"] == "object" {
                assert_eq!(node["additionalProperties"], false);
                // A map without listed keys would always come back empty.
                let properties = node["properties"].as_object().unwrap();
                assert!(!properties.is_empty());
                properties.values().for_each(check);
            }
            if let Some(items) = node.get("items") {
                check(items);
            }
        }
        for phase in [
            "screening",
            "visual",
            "recipe",
            "deep_dive",
            "synthesis",
            "review_map",
        ] {
            let mut schema = crate::analysis::screening::stage::stage_schema(phase).unwrap();
            restrict_schema(&mut schema);
            check(&schema);
        }
        let mut list = json!({"type": "array", "description": "d", "maxItems": 4, "minItems": 1});
        restrict_schema(&mut list);
        assert_eq!(
            list,
            json!({"type": "array", "description": "d (maxItems: 4)", "minItems": 1})
        );
    }

    #[test]
    fn response_counts_all_input_and_flags_unusable_stops() {
        let body = |stop: &str| {
            serde_json::to_vec(&json!({
                "id": "msg_1", "model": MODEL, "stop_reason": stop,
                "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "{}"}],
                "usage": {"input_tokens": 10, "cache_read_input_tokens": 3,
                          "cache_creation_input_tokens": 2, "output_tokens": 7},
            }))
            .unwrap()
        };
        let done = parse_response(MODEL, 200, &body("end_turn"), 1);
        assert_eq!(done.terminal, RequestOutcome::Completed);
        assert_eq!(done.content.unwrap()["text"], "{}");
        let UsageState::Known(usage) = done.usage else {
            panic!("usage must be known")
        };
        assert_eq!((usage.tokens_in, usage.tokens_out), (15, 7));
        for stop in ["max_tokens", "refusal", "schema_enforcement_failed"] {
            let outcome = parse_response(MODEL, 200, &body(stop), 1);
            assert_eq!(outcome.terminal, RequestOutcome::Incomplete);
            assert_eq!(outcome.content.unwrap()["incomplete_reason"], stop);
        }
        assert_eq!(
            parse_response(MODEL, 529, b"{}", 1).terminal,
            RequestOutcome::Failed
        );
    }
}
