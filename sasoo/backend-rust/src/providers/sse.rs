//! Collect the provider's terminal usage even after the UI stops consuming text.
use super::{
    gemini, openai,
    transport::ResponseStream,
    types::{ProviderOutcome, now_ms},
};
use crate::{
    error::{Result, SasooError},
    types::{Json, ProviderId},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn invalid() -> SasooError {
    SasooError::OutcomeUnknown("Provider stream ended without a valid terminal event".into())
}

pub(crate) async fn collect(
    mut stream: ResponseStream,
    provider: ProviderId,
    model: &str,
    tokens: mpsc::Sender<String>,
    cancel: &CancellationToken,
) -> Result<ProviderOutcome> {
    let mut line = Vec::new();
    let mut data = Vec::new();
    let mut text = String::new();
    let mut forward = true;
    while let Some(chunk) = stream.recv().await {
        for byte in chunk? {
            if byte != b'\n' {
                line.push(byte);
                continue;
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(value) = line.strip_prefix(b"data:") {
                if !data.is_empty() {
                    data.push(b'\n');
                }
                data.extend_from_slice(value);
            } else if line.is_empty() && !data.is_empty() {
                let event: Json = serde_json::from_slice(&data).map_err(|_| invalid())?;
                data.clear();
                let kind = event["type"]
                    .as_str()
                    .or_else(|| event["event_type"].as_str())
                    .unwrap_or("");
                let delta = match (provider, kind) {
                    (ProviderId::OpenAi, "response.output_text.delta") => event["delta"].as_str(),
                    (ProviderId::Gemini, "step.delta") if event["delta"]["type"] == "text" => {
                        event["delta"]["text"].as_str()
                    }
                    _ => None,
                };
                if let Some(piece) = delta {
                    text.push_str(piece);
                    if forward {
                        forward = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => false,
                            result = tokens.send(piece.to_owned()) => result.is_ok(),
                            _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => false,
                        };
                    }
                }
                let (key, parse) = match (provider, kind) {
                    (
                        ProviderId::OpenAi,
                        "response.completed" | "response.incomplete" | "response.failed",
                    ) => (
                        "response",
                        openai::parse_response as fn(&str, u16, &[u8], i64) -> ProviderOutcome,
                    ),
                    (ProviderId::Gemini, "interaction.completed") => (
                        "interaction",
                        gemini::parse_response as fn(&str, u16, &[u8], i64) -> ProviderOutcome,
                    ),
                    (_, "error" | "interaction.failed") => return Err(invalid()),
                    _ => {
                        line.clear();
                        continue;
                    }
                };
                let terminal = event
                    .get(key)
                    .filter(|v| v.is_object())
                    .ok_or_else(invalid)?;
                let mut outcome = parse(
                    model,
                    200,
                    &serde_json::to_vec(terminal).map_err(|_| invalid())?,
                    now_ms(),
                );
                if !text.is_empty()
                    && let Some(content) = &mut outcome.content
                {
                    content["text"] = Json::String(text);
                }
                // The caller must never publish a truncated stream as complete.
                if !forward {
                    outcome.terminal = super::types::RequestOutcome::Incomplete;
                }
                return Ok(outcome);
            }
            line.clear();
        }
    }
    Err(invalid())
}
