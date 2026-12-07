//! One local upload and analysis with the existing product HTTP routes.
use super::*;
use axum::Extension;
use sasoo_backend::{
    http::{ApiState, UploadedPaperRun, build_router, library::LibraryReader},
    pdf::{
        artifacts::{full_text, page_text},
        import::{CANDIDATE_MARKER, PdfCandidate},
        process::Policy,
    },
};
use serde_json::Value;

pub(super) async fn serve(args: &[String]) -> Result<()> {
    if args.len() != 5 {
        return Err(SasooError::InvalidInput(
            "Expected a new root, native worker binary and loopback port".into(),
        ));
    }
    let live = args[1] == "--approved-openai-upload-once";
    let root = PathBuf::from(&args[2]);
    let binary = PathBuf::from(&args[3]).canonicalize()?;
    let port: u16 = args[4]
        .parse()
        .map_err(|_| SasooError::InvalidInput("Invalid port".into()))?;
    let token = std::env::var("SASOO_API_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SasooError::Forbidden("A local authentication token is required".into()))?;
    if !root.is_absolute() || !binary.is_file() {
        return Err(SasooError::InvalidInput(
            "Invalid validation root or native worker".into(),
        ));
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    create_private_root(&root)?;
    let root = root.canonicalize()?;
    fs::create_dir(root.join("library"))?;
    fs::create_dir_all(root.join("analysis-artifacts/results"))?;
    write_new(
        &root,
        ".sasoo-rust-pdf-candidate",
        CANDIDATE_MARKER.as_bytes(),
    )?;
    let db = rusqlite::Connection::open(root.join("sasoo.db")).map_err(db_sql_error)?;
    db.execute_batch(LEGACY_SCHEMA).map_err(db_sql_error)?;
    drop(db);
    let pdf = Arc::new(
        PdfCandidate::open_validation(&root)?
            .with_execution(Policy::new(binary.clone(), Duration::from_secs(90))),
    );
    let backup = create_backup(&pdf.db, &root.join("before-runtime.sqlite"))?;
    migrate_owned_db(&pdf.db, &backup)?;
    let reader = Arc::new(LibraryReader::open_validation(&root)?.with_upload());
    let (stop, mut stopping) = tokio::sync::watch::channel(false);
    let state = ApiState {
        api_token: Some(token),
        shutdown_token: std::env::var("SASOO_SHUTDOWN_TOKEN").ok(),
        production: false,
        library_path: root.join("library"),
        shutdown_signal: Some(stop),
        library: Some(reader),
        paper_service: None,
        pdf_candidate: Some(pdf.clone()),
    };
    let run: UploadedPaperRun = Arc::new(move |id| {
        let pdf = pdf.clone();
        let binary = binary.clone();
        let root = root.clone();
        Box::pin(async move { start(pdf, root, binary, id, live).await })
    });
    let router = build_router(state).layer(Extension(run));
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = stopping.changed().await;
        })
        .await?;
    Ok(())
}

async fn start(
    service: Arc<PdfCandidate>,
    root: PathBuf,
    binary: PathBuf,
    id: PaperId,
    live: bool,
) -> Result<Value> {
    let (source, receipt, artifact) = service.analysis_source(id)?;
    let pdf = verify_bytes(&source, PDF_SHA, 50_000_000)?;
    let document = serde_json::to_vec_pretty(&artifact)
        .map_err(|_| SasooError::Incomplete("Invalid document".into()))?;
    if hex(&hash(&document)) != DOCUMENT_SHA
        || receipt.source_sha256 != PDF_SHA
        || receipt.pages_with_text != receipt.physical_pages
    {
        return Err(SasooError::Incomplete(
            "Uploaded extraction does not match the approved PDF".into(),
        ));
    }
    let text = full_text(&page_text(&artifact));
    let config = config()?;
    if !live {
        return Err(SasooError::BudgetBlocked(
            "Upload verified. A new provider run has not been approved.".into(),
        ));
    }
    // Claim this one-run approval before accessing credentials or admitting any worker.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join("upload-run.claim"))
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                SasooError::Conflict("This upload run has already been claimed".into())
            } else {
                e.into()
            }
        })?;
    let db = service.db.clone();
    provision_openai(&db, &root)?;
    let source_hash = hash(&pdf);
    db.blocking_call(move |conn| {
        conn.execute("INSERT INTO runtime_paper_epochs(paper_id,paper_epoch,source_sha256,updated_at_ms) VALUES(?1,0,?2,?3)",
            rusqlite::params![id.0,source_hash.as_slice(),now_ms()?]).map_err(db_sql_error)?;
        Ok(())
    })?;
    let meta = source.metadata()?;
    let context = json!({"full_text":text,"parser_version":config.snapshot().pdf_identity.engine_revision,"context_builder_version":"document-context-v4",
        "pdf_sha256":PDF_SHA,"pdf_size":meta.len(),"pdf_mtime_ns":meta.modified()?.duration_since(UNIX_EPOCH).map_err(|_| SasooError::Incomplete("Invalid source timestamp".into()))?.as_nanos() as u64});
    write_new(
        source
            .parent()
            .ok_or_else(|| SasooError::Incomplete("Missing upload folder".into()))?,
        ".document_context.json",
        &serde_json::to_vec(&context)
            .map_err(|_| SasooError::Incomplete("Invalid extraction context".into()))?,
    )?;
    let (accepted, mut child) = start_prepared(
        &db,
        &root,
        &binary,
        id,
        config,
        "approved-openai-upload-once".into(),
        &pdf,
        text.as_bytes(),
        &document,
    )
    .await?;
    let execution_id = accepted.execution_id.0;
    tokio::task::spawn_blocking(move || {
        if !matches!(wait_child(&mut child, &root), Ok(status) if status.success()) {
            eprintln!("Uploaded paper worker did not exit successfully; no automatic retry");
        }
    });
    Ok(
        json!({"paper_id":id.0,"execution_id":execution_id,"status":"started","extraction_version":receipt.version,"source_sha256":PDF_SHA}),
    )
}
