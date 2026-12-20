//! Read agent metadata from the same sources as a new development analysis.
use super::{detail, library::LibraryReader};
use crate::{
    analysis::agents::{catalog, overrides, reader_settings},
    error::Result,
};
use axum::{
    Json,
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;

fn read(reader: &LibraryReader, name: Option<String>) -> Result<Option<Value>> {
    let profile = reader_settings(&reader.db)?;
    let mut rows = Vec::new();
    for (key, mut entry) in catalog(&reader.root)? {
        if name.as_ref().is_some_and(|n| n != &key) {
            continue;
        }
        for (section, text) in overrides(&profile, &key) {
            entry.details["prompts"][section] = Value::String(text.into());
        }
        if name.is_some() {
            entry.details["raw_md"] = Value::String(entry.frozen.raw_md);
            return Ok(Some(entry.details));
        }
        rows.push(entry.details);
    }
    Ok(name.is_none().then_some(Value::Array(rows)))
}

pub(crate) async fn dispatch(
    reader: &LibraryReader,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    if req.method() != Method::GET {
        return None;
    }
    let name = if path == "/api/agents" {
        None
    } else {
        Some(path.strip_prefix("/api/agents/")?.to_owned())
    };
    let reader = reader.clone();
    Some(
        match tokio::task::spawn_blocking(move || read(&reader, name)).await {
            Ok(Ok(Some(data))) => Json(data).into_response(),
            Ok(Ok(None)) => detail(StatusCode::NOT_FOUND, "Agent not found"),
            _ => detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Cannot read agent catalog",
            ),
        },
    )
}
