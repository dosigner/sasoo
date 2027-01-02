//! Collect the provider's terminal usage even after the UI stops consuming text.
use super::{
    anthropic, gemini, openai,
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
    // Anthropic has no terminal event with the full message, so build it from the parts.
    let mut message = Json::Null;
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
                    (ProviderId::Anthropic, "content_block_delta")
                        if event["delta"]["type"] == "text_delta" =>
                    {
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
                match (provider, kind) {
                    (ProviderId::Anthropic, "message_start") => message = event["message"].clone(),
                    (ProviderId::Anthropic, "message_delta") if message.is_object() => {
                        message["stop_reason"] = event["delta"]["stop_reason"].clone();
                        for (key, value) in event["usage"].as_object().into_iter().flatten() {
                            if !value.is_null() {
                                message["usage"][key] = value.clone();
                            }
                        }
                    }
                    _ => {}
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
                    (ProviderId::Anthropic, "message_stop") => (
                        "message",
                        anthropic::parse_response as fn(&str, u16, &[u8], i64) -> ProviderOutcome,
                    ),
                    (_, "error" | "interaction.failed") => return Err(invalid()),
                    _ => {
                        line.clear();
                        continue;
                    }
                };
                let terminal = if provider == ProviderId::Anthropic {
                    Some(&message)
                } else {
                    event.get(key)
                };
                let terminal = terminal.filter(|v| v.is_object()).ok_or_else(invalid)?;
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
const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
}

#[derive(Debug, Default)]
pub struct SseParser {
    started: bool,
    bom_buf: Vec<u8>,
    line_buf: Vec<u8>,
    skip_next_lf: bool,
    event_name: Option<String>,
    data_lines: Vec<String>,
    last_event_id: Option<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed an arbitrary byte chunk and return every complete SSE event dispatched
    /// by blank lines inside this chunk.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>> {
        let mut events = Vec::new();
        for &byte in chunk {
            if !self.started {
                self.bom_buf.push(byte);
                if UTF8_BOM.starts_with(&self.bom_buf) {
                    if self.bom_buf.len() == UTF8_BOM.len() {
                        self.bom_buf.clear();
                        self.started = true;
                    }
                    continue;
                }
                self.started = true;
                let pending = std::mem::take(&mut self.bom_buf);
                for b in pending {
                    self.push_byte(b, &mut events)?;
                }
                continue;
            }
            self.push_byte(byte, &mut events)?;
        }
        Ok(events)
    }

    /// Finalize parsing at EOF. Returns `Ok(true)` if an unterminated line or
    /// frame remained without a closing blank line (indicating a truncated stream).
    /// Returns `Err` if leftover bytes contain invalid UTF-8.
    pub fn finish(mut self) -> Result<bool> {
        if !self.started && !self.bom_buf.is_empty() {
            let pending = std::mem::take(&mut self.bom_buf);
            let mut events = Vec::new();
            self.started = true;
            for b in pending {
                self.push_byte(b, &mut events)?;
            }
        }
        if !self.line_buf.is_empty() {
            std::str::from_utf8(&self.line_buf).map_err(|_| {
                SasooError::Incomplete("SSE stream ended with invalid UTF-8 bytes".into())
            })?;
        }
        Ok(!self.line_buf.is_empty() || !self.data_lines.is_empty() || self.event_name.is_some())
    }

    fn push_byte(&mut self, byte: u8, events: &mut Vec<SseEvent>) -> Result<()> {
        if self.skip_next_lf {
            self.skip_next_lf = false;
            if byte == b'\n' {
                return Ok(());
            }
        }
        match byte {
            b'\n' => self.finish_line(events),
            b'\r' => {
                self.skip_next_lf = true;
                self.finish_line(events)
            }
            _ => {
                self.line_buf.push(byte);
                Ok(())
            }
        }
    }

    fn finish_line(&mut self, events: &mut Vec<SseEvent>) -> Result<()> {
        let raw = std::mem::take(&mut self.line_buf);
        let line = String::from_utf8(raw).map_err(|_| {
            SasooError::Incomplete("SSE stream contains invalid UTF-8 bytes".into())
        })?;
        if line.is_empty() {
            if !self.data_lines.is_empty() {
                events.push(SseEvent {
                    event: self.event_name.take(),
                    data: self.data_lines.join("\n"),
                    id: self.last_event_id.clone(),
                });
                self.data_lines.clear();
            } else {
                self.event_name = None;
            }
            return Ok(());
        }
        if line.starts_with(':') {
            return Ok(());
        }
        let (field, value) = match line.split_once(':') {
            Some((name, rest)) => (name, rest.strip_prefix(' ').unwrap_or(rest)),
            None => (line.as_str(), ""),
        };
        match field {
            "event" => self.event_name = Some(value.to_owned()),
            "data" => self.data_lines.push(value.to_owned()),
            "id" if !value.contains('\0') => self.last_event_id = Some(value.to_owned()),
            _ => {}
        }
        Ok(())
    }
}
