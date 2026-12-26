use sasoo_backend::{
    cli::{Mode, parse_cli},
    error::{Result, SasooError},
    http::{ApiState, build_analysis_router, build_router},
};
use std::{env, ffi::OsString, future::IntoFuture, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::watch;

fn watch_shutdown(tx: watch::Sender<bool>, electron: bool) -> Result<()> {
    if electron {
        let parent = tx.clone();
        std::thread::Builder::new()
            .name("electron-parent".into())
            .spawn(move || {
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
                let _ = parent.send(true);
            })?;
    }
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::spawn(async move {
        #[cfg(unix)]
        tokio::select! {
            _ = terminate.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        let _ = tx.send(true);
    });
    Ok(())
}

async fn serve(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    mut shutdown: watch::Receiver<bool>,
    analysis: Option<Arc<sasoo_backend::http::analysis::AnalysisService>>,
    cleanup_timeout: Duration,
) -> Result<()> {
    let mut drain = shutdown.clone();
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown.wait_for(|stop| *stop).await;
        })
        .into_future();
    tokio::pin!(server);
    let drained = tokio::select! {
        result = &mut server => result.map_err(SasooError::Io),
        _ = drain.wait_for(|stop| *stop) => {
            // A client may leave a request body or event stream open forever.
            match tokio::time::timeout(Duration::from_secs(3), server).await {
                Ok(result) => result.map_err(SasooError::Io),
                Err(_) => Err(SasooError::Incomplete("HTTP shutdown timed out".into())),
            }
        }
    };
    if let Some(analysis) = analysis {
        tokio::time::timeout(cleanup_timeout, analysis.wait_shutdown())
            .await
            .map_err(|_| {
                SasooError::Incomplete("Worker shutdown timed out, recovery required".into())
            })??;
    }
    drained
}

fn main() {
    if env::args_os().skip(1).collect::<Vec<_>>() == [OsString::from("--analysis-worker")] {
        if let Err(error) = sasoo_backend::runtime::worker::child_main() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(feature = "pdf-xberg-native")]
    if env::args_os().skip(1).collect::<Vec<_>>() == [OsString::from("--pdf-operation")] {
        if let Err(error) = sasoo_backend::pdf::process::child_main() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async_main());
    // Native tasks may outlive an HTTP request. Do not hold the Electron exit indefinitely.
    runtime.shutdown_timeout(Duration::from_secs(1));
}

/// Electron offers to pick another library folder on this exit code (`internal-backend.ts`).
const LIBRARY_UNAVAILABLE_EXIT_CODE: i32 = 78;

async fn async_main() {
    if let Err(error) = run().await {
        eprintln!("{error}");
        std::process::exit(match error {
            SasooError::LibraryUnavailable(_) => LIBRARY_UNAVAILABLE_EXIT_CODE,
            _ => 1,
        });
    }
}

fn production_mode() -> bool {
    env::var("SASOO_ENV").as_deref() == Ok("production")
        && env::var("SASOO_RUST_PRODUCTION").as_deref() == Ok("1")
}

async fn run() -> Result<()> {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    match parse_cli(&args)? {
        Mode::PreparePythonRollback => sasoo_backend::storage::rollback::prepare_python_from_env(),
        Mode::SetLibrary(folder) => {
            if !production_mode() {
                return Err(SasooError::Forbidden(
                    "The library folder can change in production mode only".into(),
                ));
            }
            sasoo_backend::storage::paths::save_production_library_from_env(&folder)
        }
        Mode::Worker { .. } => Err(SasooError::Unsupported(
            "Worker execution is not connected before the runtime acceptance gate".into(),
        )),
        Mode::Server { host, port } => {
            if !host.is_loopback() {
                return Err(SasooError::Forbidden(
                    "Isolated library preview must bind to loopback".into(),
                ));
            }
            let cleanup_timeout = match env::var("SASOO_RUST_SHUTDOWN_TIMEOUT_MS") {
                Err(env::VarError::NotPresent) => Duration::from_secs(6),
                value => Duration::from_millis(
                    value
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .filter(|ms| (1..=60_000).contains(ms))
                        .ok_or_else(|| {
                            SasooError::InvalidInput(
                                "Expected a shutdown timeout of 1 to 60000 ms".into(),
                            )
                        })?,
                ),
            };
            if production_mode() {
                if env::var("SASOO_API_TOKEN").unwrap_or_default().is_empty()
                    || env::var_os("SASOO_RUST_ISOLATED_ROOT").is_some()
                    || [
                        "SASOO_RUST_DEV_RUNTIME",
                        "SASOO_RUST_SYNTHETIC_REPLAY",
                        "SASOO_RUST_VALIDATION_RESULTS",
                        "SASOO_RUST_PDF_CANDIDATE",
                    ]
                    .iter()
                    .any(|key| env::var_os(key).is_some())
                {
                    return Err(SasooError::Forbidden(
                        "Production mode requires an API token and forbids isolated/dev flags"
                            .into(),
                    ));
                }
                #[cfg(not(feature = "pdf-xberg-native"))]
                return Err(SasooError::Unsupported(
                    "Production mode requires --features pdf-xberg-native".into(),
                ));
                #[cfg(feature = "pdf-xberg-native")]
                {
                    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
                    watch_shutdown(
                        shutdown_tx.clone(),
                        env::var("SASOO_ELECTRON_PARENT").as_deref() == Ok("1"),
                    )?;
                    let paths = sasoo_backend::storage::paths::resolve_production_paths_from_env()?;
                    let listener = tokio::net::TcpListener::bind((host, port)).await?;
                    let (analysis, pdf) = sasoo_backend::runtime::development::open_production(
                        paths.clone(),
                        env::current_exe()?,
                        shutdown_rx.clone(),
                    )?;
                    let library =
                        sasoo_backend::http::library::LibraryReader::with_production_runtime(
                            &paths,
                            analysis.clone(),
                        )?
                        .with_native_upload(pdf.clone());
                    let state = ApiState {
                        api_token: env::var("SASOO_API_TOKEN").ok(),
                        shutdown_token: env::var("SASOO_SHUTDOWN_TOKEN").ok(),
                        production: true,
                        library_path: paths.library_root,
                        shutdown_signal: Some(shutdown_tx),
                        library: Some(Arc::new(library)),
                        paper_service: None,
                        pdf_candidate: Some(pdf),
                    };
                    return serve(
                        listener,
                        build_analysis_router(state, analysis.clone()),
                        shutdown_rx,
                        Some(analysis),
                        cleanup_timeout,
                    )
                    .await;
                }
            }
            let root=env::var_os("SASOO_RUST_ISOLATED_ROOT").map(PathBuf::from).ok_or_else(||SasooError::Unsupported("This milestone requires SASOO_RUST_ISOLATED_ROOT; production selection is disabled".into()))?;
            let saved_results = env::var("SASOO_RUST_VALIDATION_RESULTS").as_deref() == Ok("1");
            let root = if saved_results {
                if env::var("SASOO_API_TOKEN").unwrap_or_default().is_empty()
                    || ["SASOO_RUST_PDF_CANDIDATE", "SASOO_RUST_SYNTHETIC_REPLAY"]
                        .iter()
                        .any(|k| env::var(k).as_deref() == Ok("1"))
                    || env::var("SASOO_ENV").as_deref() == Ok("production")
                {
                    return Err(SasooError::Forbidden(
                        "Saved results require a separate authenticated development server".into(),
                    ));
                }
                sasoo_backend::runtime::validation_input::validate_validation_root(&root)?
            } else {
                sasoo_backend::http::papers::validate_isolated_root(&root)?
            };
            let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
            let development = env::var("SASOO_RUST_DEV_RUNTIME").as_deref() == Ok("1");
            watch_shutdown(
                shutdown_tx.clone(),
                development && env::var("SASOO_ELECTRON_PARENT").as_deref() == Ok("1"),
            )?;
            if development {
                if saved_results
                    || env::var("SASOO_ENV").as_deref() == Ok("production")
                    || env::var("SASOO_API_TOKEN").unwrap_or_default().is_empty()
                    || ["SASOO_RUST_PDF_CANDIDATE", "SASOO_RUST_SYNTHETIC_REPLAY"]
                        .iter()
                        .any(|key| env::var(key).as_deref() == Ok("1"))
                {
                    return Err(SasooError::Forbidden(
                        "Rust development requires its own authenticated loopback mode".into(),
                    ));
                }
                #[cfg(not(feature = "pdf-xberg-native"))]
                return Err(SasooError::Unsupported(
                    "Rust development requires --features pdf-xberg-native".into(),
                ));
                #[cfg(feature = "pdf-xberg-native")]
                {
                    let listener = tokio::net::TcpListener::bind((host, port)).await?;
                    let (analysis, pdf) = sasoo_backend::runtime::development::open(
                        root.clone(),
                        env::current_exe()?,
                        shutdown_rx.clone(),
                    )?;
                    let library = sasoo_backend::http::library::LibraryReader::with_runtime(
                        &root,
                        analysis.clone(),
                    )?
                    .with_native_upload(pdf.clone());
                    let state = ApiState {
                        api_token: env::var("SASOO_API_TOKEN").ok(),
                        shutdown_token: env::var("SASOO_SHUTDOWN_TOKEN").ok(),
                        production: false,
                        library_path: root.join("library"),
                        shutdown_signal: Some(shutdown_tx),
                        library: Some(Arc::new(library)),
                        paper_service: None,
                        pdf_candidate: Some(pdf),
                    };
                    return serve(
                        listener,
                        build_analysis_router(state, analysis.clone()),
                        shutdown_rx,
                        Some(analysis),
                        cleanup_timeout,
                    )
                    .await;
                }
            }
            #[cfg(feature = "pdf-xberg-native")]
            let pdf_candidate = match env::var("SASOO_RUST_PDF_CANDIDATE").ok().as_deref() {
                Some("1") => {
                    if env::var("SASOO_API_TOKEN")
                        .ok()
                        .is_none_or(|t| t.is_empty())
                    {
                        return Err(SasooError::Forbidden(
                            "PDF candidate requires SASOO_API_TOKEN".into(),
                        ));
                    }
                    Some(Arc::new(sasoo_backend::pdf::import::PdfCandidate::open(
                        &root,
                    )?.with_execution(sasoo_backend::pdf::process::Policy::new(
                        env::current_exe()?,
                        std::time::Duration::from_millis(env::var("SASOO_RUST_PDF_TIMEOUT_MS").ok().and_then(|v|v.parse::<u64>().ok()).filter(|v| *v > 0).ok_or_else(||SasooError::InvalidInput("Candidate requires explicit positive SASOO_RUST_PDF_TIMEOUT_MS (milliseconds, not an operating budget)".into()))?)
                    ))))
                }
                None | Some("0") => None,
                _ => {
                    return Err(SasooError::InvalidInput(
                        "SASOO_RUST_PDF_CANDIDATE must be 0 or 1".into(),
                    ));
                }
            };
            #[cfg(not(feature = "pdf-xberg-native"))]
            if env::var("SASOO_RUST_PDF_CANDIDATE").is_ok_and(|s| s != "0") {
                return Err(SasooError::Unsupported(
                    "PDF candidate requires --features pdf-xberg-native".into(),
                ));
            }
            #[cfg(feature = "pdf-xberg-native")]
            let candidate_enabled = pdf_candidate.is_some();
            #[cfg(not(feature = "pdf-xberg-native"))]
            let candidate_enabled = false;
            let synthetic = match env::var("SASOO_RUST_SYNTHETIC_REPLAY").ok().as_deref() {
                None | Some("0") => false,
                Some("1") => true,
                _ => {
                    return Err(SasooError::InvalidInput(
                        "SASOO_RUST_SYNTHETIC_REPLAY must be 0 or 1".into(),
                    ));
                }
            };
            if synthetic
                && (candidate_enabled
                    || env::var("SASOO_ENV").is_ok_and(|value| value == "production")
                    || env::var("SASOO_API_TOKEN")
                        .ok()
                        .is_none_or(|token| token.is_empty()))
            {
                return Err(SasooError::Forbidden("Synthetic replay requires a local API token and excludes production and PDF candidate mode".into()));
            }
            let paper_service = if !saved_results
                && !synthetic
                && !candidate_enabled
                && root.join("sasoo.db").is_file()
            {
                Some(Arc::new(
                    sasoo_backend::http::papers::PaperService::open_isolated(&root)?,
                ))
            } else {
                None
            };
            let listener = tokio::net::TcpListener::bind((host, port)).await?;
            let analysis = if synthetic {
                Some(sasoo_backend::runtime::synthetic_server::open(
                    &root,
                    env::current_exe()?,
                    shutdown_rx.clone(),
                )?)
            } else {
                None
            };
            let library = if saved_results {
                Some(Arc::new(
                    sasoo_backend::http::library::LibraryReader::open_validation(&root)?,
                ))
            } else {
                analysis
                    .as_ref()
                    .map(|service| {
                        sasoo_backend::http::library::LibraryReader::with_runtime(
                            &root,
                            service.clone(),
                        )
                        .map(Arc::new)
                    })
                    .transpose()?
            };
            let state = ApiState {
                api_token: env::var("SASOO_API_TOKEN").ok(),
                shutdown_token: env::var("SASOO_SHUTDOWN_TOKEN").ok(),
                production: env::var("SASOO_ENV").is_ok_and(|s| s == "production"),
                library_path: root.join("library"),
                shutdown_signal: Some(shutdown_tx),
                library,
                paper_service,
                #[cfg(feature = "pdf-xberg-native")]
                pdf_candidate,
            };
            let analysis_shutdown = analysis.clone();
            let app = match analysis {
                Some(analysis) => build_analysis_router(state, analysis),
                None => build_router(state),
            };
            serve(
                listener,
                app,
                shutdown_rx,
                analysis_shutdown,
                cleanup_timeout,
            )
            .await
        }
    }
}
