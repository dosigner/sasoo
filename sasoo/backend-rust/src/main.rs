use sasoo_backend::{
    cli::{Mode, parse_cli},
    error::{Result, SasooError},
    http::{ApiState, build_analysis_router, build_router},
};
use std::{env, ffi::OsString, path::PathBuf, sync::Arc};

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
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async_main());
}

async fn async_main() {
    if let Err(error) = run().await {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
async fn run() -> Result<()> {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    match parse_cli(&args)? {
        Mode::Worker { .. } => Err(SasooError::Unsupported(
            "Worker execution is not connected before the runtime acceptance gate".into(),
        )),
        Mode::Server { host, port } => {
            if !host.is_loopback() {
                return Err(SasooError::Forbidden(
                    "Isolated library preview must bind to loopback".into(),
                ));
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
            let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
            let development = env::var("SASOO_RUST_DEV_RUNTIME").as_deref() == Ok("1");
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
                    axum::serve(listener, build_analysis_router(state, analysis.clone()))
                        .with_graceful_shutdown(async move {
                            let _ = shutdown_rx.changed().await;
                        })
                        .await?;
                    return analysis.wait_shutdown().await;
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
            let listener = tokio::net::TcpListener::bind((host, port)).await?;
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.changed().await;
                })
                .await
                .map_err(SasooError::Io)?;
            if let Some(analysis) = analysis_shutdown {
                analysis.wait_shutdown().await?;
            }
            Ok(())
        }
    }
}
