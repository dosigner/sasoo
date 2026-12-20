//! Synthetic replay input bound to an already registered worker.
use crate::{
    analysis::{
        config::{ConfigInput, resolve_config},
        graph::RunContext,
        visual::VisualSnapshot,
    },
    error::{Result, SasooError},
    http::papers::validate_isolated_root,
    pdf::DocumentArtifact,
    providers::transport::{BoxFuture, HttpRequest, HttpResponse, ResponseStream, Transport},
    storage::db::{Db, DbAccess, db_sql_error},
    types::{CommitScope, Hash256},
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub struct ReplayInput {
    pub context: RunContext,
    pub full_text: String,
    pub text_sha256: Hash256,
    pub single_attempt: bool,
    pub pre_dispatch_delay_ms: u64,
    pub pre_publication_delay_ms: u64,
    pub pdf_path: Option<PathBuf>,
    pub visual: Option<(VisualSnapshot, Hash256)>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayOptions {
    single_attempt: bool,
    #[serde(default)]
    pdf_input: bool,
    #[serde(default)]
    pre_dispatch_delay_ms: u64,
    #[serde(default)]
    pre_publication_delay_ms: u64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SyntheticVisual {
    origin: String,
    source_sha256: String,
    document_sha256: String,
    contract: serde_json::Value,
    figures: Vec<serde_json::Value>,
    tables: Vec<serde_json::Value>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedResponse {
    request_sha256: String,
    status: u16,
    body: String,
    #[serde(default)]
    delay_ms: u64,
}

pub struct ReplayTransport(Mutex<HashMap<String, RecordedResponse>>);

impl ReplayTransport {
    pub fn open(root: &Path, scope: &CommitScope) -> Result<Self> {
        let root = validate_isolated_root(root)?;
        let base = root.join("synthetic");
        let dir = base.join(scope.execution_id.0.to_string());
        if fs::symlink_metadata(&base)?.file_type().is_symlink()
            || fs::symlink_metadata(&dir)?.file_type().is_symlink()
            || base.canonicalize()?.parent() != Some(root.as_path())
            || dir.canonicalize()?.parent() != Some(base.as_path())
            || bounded_file(&dir, ".synthetic-replay", 64)? != b"synthetic-only\n"
        {
            return Err(SasooError::Forbidden(
                "Explicit isolated synthetic replay is required".into(),
            ));
        }
        let entries: Vec<RecordedResponse> =
            serde_json::from_slice(&bounded_file(&dir, "responses.json", 32 * 1024 * 1024)?)
                .map_err(|_| SasooError::InvalidInput("Invalid synthetic responses".into()))?;
        let mut responses = HashMap::new();
        for entry in entries {
            if entry.request_sha256.len() != 64
                || !entry
                    .request_sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                || !(100..=599).contains(&entry.status)
                || entry.delay_ms > 5_000
                || responses
                    .insert(entry.request_sha256.clone(), entry)
                    .is_some()
            {
                return Err(SasooError::InvalidInput(
                    "Invalid or duplicate synthetic request key".into(),
                ));
            }
        }
        Ok(Self(Mutex::new(responses)))
    }

    pub(super) fn ignore_approved_response(&self, hash: &Hash256) -> Result<()> {
        let key: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        self.0
            .lock()
            .map_err(|_| SasooError::Internal("Replay lock failed".into()))?
            .remove(&key);
        Ok(())
    }

    pub fn assert_exhausted(&self) -> Result<()> {
        if !self
            .0
            .lock()
            .map_err(|_| SasooError::Internal("Replay lock failed".into()))?
            .is_empty()
        {
            return Err(SasooError::Incomplete(
                "Synthetic responses were not all used".into(),
            ));
        }
        Ok(())
    }
}

impl Transport for ReplayTransport {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            let key = Sha256::digest(&req.body)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            let entry = self
                .0
                .lock()
                .map_err(|_| SasooError::Internal("Replay lock failed".into()))?
                .remove(&key)
                .ok_or_else(|| {
                    SasooError::Incomplete(
                        "No unused synthetic response matches this request".into(),
                    )
                })?;
            if entry.delay_ms != 0 {
                tokio::time::sleep(std::time::Duration::from_millis(entry.delay_ms)).await;
            }
            Ok(HttpResponse {
                status: entry.status,
                headers: vec![],
                body: entry.body.into_bytes(),
            })
        })
    }
    fn send_stream(&self, _req: HttpRequest) -> BoxFuture<'_, Result<(u16, ResponseStream)>> {
        Box::pin(async {
            Err(SasooError::Unsupported(
                "Synthetic streaming is not connected".into(),
            ))
        })
    }
}

fn bounded_file(dir: &Path, name: &str, limit: u64) -> Result<Vec<u8>> {
    let path = dir.join(name);
    if fs::symlink_metadata(&path)?.file_type().is_symlink()
        || path.canonicalize()?.parent() != Some(dir)
    {
        return Err(SasooError::Forbidden(
            "Replay input must remain in its fixture directory".into(),
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(SasooError::InvalidInput(
            "Replay input exceeds its size limit".into(),
        ));
    }
    Ok(bytes)
}

/// The fixture text is independent input, not a claim that PDF extraction reproduced it.
pub fn load_replay_input(
    db: &Db,
    root: &Path,
    scope: &CommitScope,
    owner: &str,
    instance: Uuid,
) -> Result<ReplayInput> {
    if db.access() != DbAccess::Worker {
        return Err(SasooError::Forbidden(
            "Replay requires a registered worker database".into(),
        ));
    }
    let root = validate_isolated_root(root)?;
    let base = root.join("synthetic");
    let dir = base.join(scope.execution_id.0.to_string());
    if fs::symlink_metadata(&base)?.file_type().is_symlink()
        || fs::symlink_metadata(&dir)?.file_type().is_symlink()
        || base.canonicalize()?.parent() != Some(root.as_path())
        || dir.canonicalize()?.parent() != Some(base.as_path())
    {
        return Err(SasooError::Forbidden(
            "Replay directory leaves its isolated root".into(),
        ));
    }
    if bounded_file(&dir, ".synthetic-replay", 64)? != b"synthetic-only\n" {
        return Err(SasooError::Forbidden(
            "Explicit synthetic replay marker is required".into(),
        ));
    }
    let options = match fs::symlink_metadata(dir.join("options.json")) {
        Ok(_) => Some(
            serde_json::from_slice::<ReplayOptions>(&bounded_file(&dir, "options.json", 1024)?)
                .map_err(|_| SasooError::InvalidInput("Invalid synthetic replay options".into()))?,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let current = scope.clone();
    let owner = owner.to_owned();
    let pid = std::process::id();
    let row: Option<(Vec<u8>, Vec<u8>, Vec<u8>)> = db.blocking_call(move |conn| {
        conn.query_row("SELECT e.source_sha256,e.config_bytes,e.config_hash FROM runtime_executions e JOIN runtime_paper_epochs p ON p.paper_id=e.paper_id AND p.current_execution_id=e.execution_id AND p.paper_epoch=e.paper_epoch AND p.source_sha256=e.source_sha256 JOIN runtime_attempts a ON a.execution_id=e.execution_id AND a.attempt_id=e.current_attempt_id AND a.generation=e.generation JOIN analysis_runs ar ON ar.paper_id=e.paper_id JOIN runtime_server_state s ON s.singleton=1 WHERE e.paper_id=?1 AND e.execution_id=?2 AND e.current_attempt_id=?3 AND e.generation=?4 AND e.state='running' AND e.cancel_requested=0 AND a.state='running' AND ar.status='running' AND ar.generation=e.generation AND ar.cancel_requested=0 AND ar.pid=?5 AND s.owner_id=?6 AND s.quiescing=0 AND json_valid(a.worker_identity_json) AND json_extract(a.worker_identity_json,'$.owner_id')=?6 AND json_extract(a.worker_identity_json,'$.pid')=?5 AND json_extract(a.worker_identity_json,'$.instance_id')=?7 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones t WHERE t.paper_id=e.paper_id)",params![current.paper_id.0,current.execution_id.0.to_string(),current.attempt_id.0.to_string(),current.generation.0,pid,owner,instance.to_string()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(db_sql_error)
    })?;
    let (source_hash, config_bytes, config_hash) = row.ok_or_else(|| {
        SasooError::FenceLost("Replay worker no longer owns this execution".into())
    })?;
    if Sha256::digest(&config_bytes).as_slice() != config_hash {
        return Err(SasooError::Incomplete(
            "Frozen configuration hash differs".into(),
        ));
    }
    let config: ConfigInput = serde_json::from_slice(&config_bytes)
        .map_err(|_| SasooError::Incomplete("Frozen configuration is invalid".into()))?;
    let snapshot = resolve_config(&config)?;
    if snapshot.canonical_bytes() != config_bytes || snapshot.sha256().as_slice() != config_hash {
        return Err(SasooError::Incomplete(
            "Frozen configuration is not canonical".into(),
        ));
    }
    let single_attempt = match snapshot
        .snapshot()
        .limits
        .get("single_attempt")
        .copied()
        .unwrap_or(0)
    {
        0 => false,
        1 => true,
        _ => {
            return Err(SasooError::InvalidInput(
                "Frozen single_attempt must be 0 or 1".into(),
            ));
        }
    };
    if options
        .as_ref()
        .is_some_and(|option| option.single_attempt != single_attempt)
        || (single_attempt && options.is_none())
    {
        return Err(SasooError::Incomplete(
            "Replay options differ from the frozen configuration".into(),
        ));
    }
    let pdf_input = match snapshot
        .snapshot()
        .limits
        .get("synthetic_pdf_input")
        .copied()
        .unwrap_or(0)
    {
        0 => false,
        1 => true,
        _ => {
            return Err(SasooError::InvalidInput(
                "Frozen synthetic_pdf_input must be 0 or 1".into(),
            ));
        }
    };
    if options
        .as_ref()
        .is_some_and(|option| option.pdf_input != pdf_input)
        || (pdf_input && options.is_none())
    {
        return Err(SasooError::Incomplete(
            "Replay PDF option differs from the frozen configuration".into(),
        ));
    }
    if options.as_ref().is_some_and(|option| {
        option.pre_dispatch_delay_ms > 5_000 || option.pre_publication_delay_ms > 5_000
    }) {
        return Err(SasooError::InvalidInput(
            "Synthetic replay delay is too long".into(),
        ));
    }
    let source = bounded_file(&dir, "source.pdf", 128 * 1024 * 1024)?;
    let text_bytes = bounded_file(&dir, "full_text.txt", 32 * 1024 * 1024)?;
    let full_text = String::from_utf8(text_bytes)
        .map_err(|_| SasooError::InvalidInput("Synthetic text must be UTF-8".into()))?;
    if full_text.trim().is_empty() {
        return Err(SasooError::InvalidInput("Synthetic text is empty".into()));
    }
    let document_bytes = bounded_file(&dir, "document.json", 32 * 1024 * 1024)?;
    let document: DocumentArtifact = serde_json::from_slice(&document_bytes)
        .map_err(|_| SasooError::InvalidInput("Synthetic extraction artifact is invalid".into()))?;
    document.validate()?;
    let actual_source: Hash256 = Sha256::digest(&source).into();
    let pdf = &snapshot.snapshot().pdf_identity;
    if actual_source.as_slice() != source_hash
        || actual_source != pdf.source_sha256
        || document.source_sha256 != actual_source
        || document.engine.name != pdf.engine
        || document.engine.revision.as_deref() != Some(pdf.engine_revision.as_str())
        || document.extraction_options_sha256 != Some(pdf.options_hash)
    {
        return Err(SasooError::Incomplete(
            "Synthetic source or extraction provenance differs from the frozen configuration"
                .into(),
        ));
    }
    let visual = if pdf_input {
        if !source.starts_with(b"%PDF-") {
            return Err(SasooError::InvalidInput(
                "Synthetic PDF input is invalid".into(),
            ));
        }
        let visual_bytes = bounded_file(&dir, "visual.json", 4 * 1024 * 1024)?;
        let visual: SyntheticVisual = serde_json::from_slice(&visual_bytes)
            .map_err(|_| SasooError::InvalidInput("Invalid synthetic visual fixture".into()))?;
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        if visual.origin != "synthetic_manual_fixture"
            || visual.source_sha256 != hex(&actual_source)
            || visual.document_sha256 != hex(&Sha256::digest(&document_bytes))
            || visual.contract.get("visual_state").and_then(|v| v.as_str()) != Some("ready")
            || (visual.figures.is_empty() && visual.tables.is_empty())
        {
            return Err(SasooError::Incomplete(
                "Synthetic visual fixture provenance or readiness differs".into(),
            ));
        }
        Some((
            VisualSnapshot {
                contract: visual.contract,
                figures: visual.figures,
                tables: visual.tables,
            },
            Sha256::digest(&visual_bytes).into(),
        ))
    } else {
        None
    };
    let text_sha256 = Sha256::digest(full_text.as_bytes()).into();
    Ok(ReplayInput {
        context: RunContext {
            scope: scope.clone(),
            snapshot,
            document: Arc::new(document),
            cancel: CancellationToken::new(),
        },
        full_text,
        text_sha256,
        single_attempt,
        pre_dispatch_delay_ms: options
            .as_ref()
            .map_or(0, |option| option.pre_dispatch_delay_ms),
        pre_publication_delay_ms: options
            .as_ref()
            .map_or(0, |option| option.pre_publication_delay_ms),
        pdf_path: pdf_input.then(|| dir.join("source.pdf")),
        visual,
    })
}
