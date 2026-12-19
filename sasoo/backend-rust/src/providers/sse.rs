//! Byte-level incremental Server-Sent Events (SSE) parser.
//!
//! Buffers raw bytes until complete line boundaries (`\n`, `\r\n`, or `\r`)
//! before decoding UTF-8 so multi-byte characters and CRLF pairs split across
//! arbitrary transport chunks decode without corruption.
use crate::error::{Result, SasooError};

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
