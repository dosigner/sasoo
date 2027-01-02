use crate::{
    analysis::config::ConfigSnapshot,
    error::{Result, SasooError},
    storage::{
        db::{Db, DbAccess},
        executions::{NewExecution, enqueue_execution},
        reading_sessions::{ReadingSession, SessionId, SessionState, get_session},
    },
    types::{ExecutionId, Hash256, PaperEpoch, PaperId},
};

#[derive(Clone, Debug)]
pub struct PdfPreparationReceipt {
    pub paper_id: PaperId,
    pub paper_epoch: PaperEpoch,
    pub source_sha256: Hash256,
    pub extraction_version: String,
    pub ready: bool,
}

#[derive(Clone, Debug)]
pub struct AcceptInput {
    pub paper_id: PaperId,
    pub pdf_receipt: PdfPreparationReceipt,
    pub config: ConfigSnapshot,
    pub settings_revision: i64,
}

#[derive(Clone, Debug)]
pub struct AcceptedRun {
    pub paper_id: PaperId,
    pub execution_id: ExecutionId,
}

pub async fn accept_run(db: &Db, input: AcceptInput) -> Result<AcceptedRun> {
    accept(db, input, false, None).await
}

/// Preserve the legacy paper status only inside an explicit synthetic fixture.
pub async fn accept_synthetic_run(db: &Db, input: AcceptInput) -> Result<AcceptedRun> {
    let root = db
        .path()
        .parent()
        .ok_or_else(|| SasooError::InvalidInput("Database root is missing".into()))?;
    crate::http::papers::validate_isolated_root(root)?;
    accept(db, input, true, None).await
}

pub(crate) async fn accept(
    db: &Db,
    input: AcceptInput,
    preserve_paper_status: bool,
    rerun: Option<super::rerun::Request>,
) -> Result<AcceptedRun> {
    if db.access() != DbAccess::ServerOwner {
        return Err(SasooError::Forbidden(
            "Only the schema/queue owner may accept an analysis".into(),
        ));
    }
    if !input.pdf_receipt.ready {
        return Err(SasooError::Incomplete(
            "PDF preparation has not completed".into(),
        ));
    }
    if input.paper_id != input.pdf_receipt.paper_id
        || input.pdf_receipt.extraction_version.trim().is_empty()
        || input.pdf_receipt.paper_epoch.0 < 0
        || input.settings_revision < 0
        || input.config.snapshot().pdf_identity.source_sha256 != input.pdf_receipt.source_sha256
    {
        return Err(SasooError::InvalidInput(
            "PDF receipt and immutable configuration do not describe the same prepared input"
                .into(),
        ));
    }
    let execution_id = ExecutionId(uuid::Uuid::new_v4());
    enqueue_execution(
        db,
        NewExecution {
            execution_id,
            paper_id: input.paper_id,
            paper_epoch: input.pdf_receipt.paper_epoch,
            source_sha256: input.pdf_receipt.source_sha256,
            extraction_version: input.pdf_receipt.extraction_version,
            config_bytes: input.config.canonical_bytes().to_vec(),
            config_hash: input.config.sha256(),
            settings_revision: input.settings_revision,
            secret_refs: input.config.snapshot().secret_refs.clone(),
        },
        preserve_paper_status,
        rerun,
    )
    .await?;
    Ok(AcceptedRun {
        paper_id: input.paper_id,
        execution_id,
    })
}

/// Validate that a reading session belongs to `owner`, matches `paper_id` and `expected_revision`,
/// and is in `ReaderReady` state before accepting a session-linked Deep analysis execution.
pub fn validate_session_for_deep_run(
    db: &Db,
    session_id: SessionId,
    owner: &str,
    paper_id: PaperId,
    expected_revision: u64,
) -> Result<ReadingSession> {
    if db.access() != DbAccess::ServerOwner {
        return Err(SasooError::Forbidden(
            "Only the schema/queue owner may validate a session-linked analysis".into(),
        ));
    }
    let session = get_session(db, session_id, owner)?;
    if session.paper_id != paper_id.0 {
        return Err(SasooError::InvalidInput(
            "Reading session does not belong to the requested paper".into(),
        ));
    }
    if session.revision != expected_revision {
        return Err(SasooError::Conflict(format!(
            "Stale reading session revision: expected {expected_revision}, actual {}",
            session.revision
        )));
    }
    if session.state != SessionState::ReaderReady {
        return Err(SasooError::Conflict(format!(
            "Reading session must be in reader_ready state before deep analysis, found {}",
            session.state
        )));
    }
    Ok(session)
}
