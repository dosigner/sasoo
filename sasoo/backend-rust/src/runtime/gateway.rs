//! Scoped provider dispatch with a durable record for each HTTP attempt.
use crate::{
    analysis::graph::ProviderGateway,
    error::{Result, SasooError},
    providers::{
        gemini, openai,
        transport::{BoxFuture, Transport},
        types::{
            InputPart, NewRequestSpec, ProviderInput, ProviderOutcome, RETRY_DELAYS_SECS,
            RequestOutcome, UsageState, is_retryable, transport_error_outcome,
        },
    },
    runtime::ledger::{Ledger, LiveBudget},
    types::{CommitScope, LocalRequestId, ProviderId, PublicationScope},
};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU32, Ordering};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

pub struct LedgerGateway {
    pub ledger: Arc<Ledger>,
    pub scope: CommitScope,
    pub transport: Arc<dyn Transport>,
    pub keys: HashMap<ProviderId, SecretString>,
    pub cancel: CancellationToken,
    pub owner_id: String,
    pub worker_instance_id: uuid::Uuid,
    pub live_budget: Option<LiveBudget>,
}

impl LedgerGateway {
    fn budget_for(&self, provider: ProviderId) -> Result<Option<LiveBudget>> {
        let Some(mut budget) = self.live_budget.clone() else {
            return Ok(None);
        };
        if budget.provider != provider {
            // Only a mixed development run loads both explicitly approved credentials.
            if budget.one_shot_epoch.is_some()
                || !self.keys.contains_key(&provider)
                || !self.keys.contains_key(&budget.provider)
            {
                return Err(SasooError::BudgetBlocked(
                    "Provider is outside the approved run".into(),
                ));
            }
            let (model, context, output, input_rate, output_rate) =
                super::validation_input::development_model(provider);
            budget.provider = provider;
            budget.model = model.into();
            budget.max_input_tokens = context;
            budget.max_output_tokens = budget.max_output_tokens.min(output);
            budget.input_usd_per_million = input_rate.parse().expect("static input rate");
            budget.output_usd_per_million = output_rate.parse().expect("static output rate");
        }
        Ok(Some(budget))
    }
}

impl ProviderGateway for LedgerGateway {
    fn scope(&self) -> CommitScope {
        self.scope.clone()
    }

    fn call(
        &self,
        mut spec: NewRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
        Box::pin(async move {
            let live_budget = self.budget_for(spec.provider)?;
            if live_budget.is_none() && self.transport.is_external() {
                return Err(SasooError::Forbidden(
                    "External provider transport requires a frozen live budget".into(),
                ));
            }
            if let Some(budget) = &live_budget {
                spec.max_output_tokens
                    .get_or_insert(budget.max_output_tokens);
            }
            let key = self.keys.get(&spec.provider).ok_or_else(|| {
                SasooError::CredentialUnavailable("Provider credential is unavailable".into())
            })?;
            let retry_delays = RETRY_DELAYS_SECS.map(Some).into_iter().chain([None]);
            for delay in retry_delays.skip(if spec.single_attempt {
                RETRY_DELAYS_SECS.len()
            } else {
                0
            }) {
                if self.cancel.is_cancelled() {
                    return Err(SasooError::Conflict(
                        "Analysis cancellation was requested".into(),
                    ));
                }
                // Validate and build before recording dispatch; the request is never logged.
                let request = match spec.provider {
                    ProviderId::OpenAi => openai::build_request(&spec, key.expose_secret())?,
                    ProviderId::Gemini => gemini::build_request(&spec, key.expose_secret())?,
                };
                let wire_sha256: [u8; 32] = Sha256::digest(&request.body).into();
                let prepared = match &live_budget {
                    Some(budget) => self.ledger.prepare_admit_live(
                        &self.scope,
                        &self.owner_id,
                        self.worker_instance_id,
                        spec.clone(),
                        budget,
                        wire_sha256,
                    )?,
                    None => self.ledger.prepare_request(
                        &PublicationScope::Analysis(self.scope.clone()),
                        spec.clone(),
                    )?,
                };
                let id = prepared.spec.id;
                if live_budget.is_none() {
                    self.ledger.admit_analysis(
                        id,
                        &self.scope,
                        &self.owner_id,
                        self.worker_instance_id,
                    )?;
                }
                // After admission the producer owns accounting even if the worker stops waiting.
                let transport = self.transport.clone();
                let ledger = self.ledger.clone();
                let policy = live_budget.clone();
                let model = spec.model.clone();
                let provider = spec.provider;
                let stop = self.cancel.clone();
                let producer = tokio::spawn(async move {
                    if stop.is_cancelled() {
                        ledger.interrupt_waiter(id)?;
                        return Err(SasooError::Conflict(
                            "Analysis cancellation was requested".into(),
                        ));
                    }
                    let received = transport.send(request).await;
                    let now = i64::try_from(
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?
                            .as_millis(),
                    )
                    .map_err(|_| SasooError::Internal("Clock is outside supported range".into()))?;
                    let outcome = match received {
                        // Keep adapter replay fidelity, but never spool an external error
                        // body. It can echo credentials, upload sessions or paper text.
                        Ok(response)
                            if policy.is_some() && !(200..300).contains(&response.status) =>
                        {
                            let category = match response.status {
                                401 | 403 => "authentication_failed",
                                429 => "rate_limited",
                                408 | 504 => "timeout",
                                _ => "http_error",
                            };
                            crate::providers::types::http_error_outcome(
                                response.status,
                                category.as_bytes(),
                                now,
                            )
                        }
                        Ok(response) => match provider {
                            ProviderId::OpenAi => {
                                openai::parse_response(&model, response.status, &response.body, now)
                            }
                            ProviderId::Gemini => {
                                gemini::parse_response(&model, response.status, &response.body, now)
                            }
                        },
                        Err(_) => transport_error_outcome(
                            "Provider transport failed; remote outcome unknown",
                            now,
                        ),
                    };
                    // The same outcome is retried in storage only; it never re-enters transport.
                    for save_attempt in 0..3 {
                        let saved = match &policy {
                            Some(budget) => ledger.settle_live_permit(id, &outcome, budget),
                            None => ledger.append_outcome(id, &outcome),
                        };
                        match saved {
                            Ok(()) => break,
                            Err(SasooError::StorageBusy(_)) if save_attempt < 2 => {
                                tokio::time::sleep(Duration::from_millis(50)).await
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    Ok(outcome)
                });
                let outcome = tokio::select! {
                    biased;
                    _ = self.cancel.cancelled() => {
                        self.ledger.interrupt_waiter(id)?;
                        return Err(SasooError::ProviderTransport("Provider waiter cancelled; usage may arrive later".into()));
                    }
                    result = producer => result.map_err(|_| SasooError::OutcomeUnknown("Provider producer interrupted".into()))??,
                };
                if outcome.terminal == RequestOutcome::OutcomeUnknown {
                    return Err(SasooError::ProviderTransport(
                        "Provider transport failed; remote outcome unknown".into(),
                    ));
                }
                if self.cancel.is_cancelled() {
                    return Err(SasooError::Conflict(
                        "Analysis cancellation was requested".into(),
                    ));
                }
                let retry = is_retryable(&outcome);
                let Some(delay) = delay.filter(|_| retry) else {
                    return Ok((id, outcome));
                };
                tokio::select! {
                    _ = self.cancel.cancelled() => return Err(SasooError::Conflict("Analysis cancellation was requested".into())),
                    _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                }
            }
            unreachable!()
        })
    }
}

/// Ledger each Files API HTTP operation before it leaves the worker. A failed
/// upload or poll never triggers an automatic retry.
pub struct GeminiFilesTransport {
    pub gateway: Arc<LedgerGateway>,
    pub max_upload_requests: u32,
    pub max_poll_requests: u32,
    uploads: AtomicU32,
    polls: AtomicU32,
}

impl GeminiFilesTransport {
    pub fn new(
        gateway: Arc<LedgerGateway>,
        max_upload_requests: u32,
        max_poll_requests: u32,
    ) -> Result<Self> {
        if gateway
            .live_budget
            .as_ref()
            .is_none_or(|b| b.provider != ProviderId::Gemini)
            || max_upload_requests == 0
            || max_upload_requests > 2
            || max_poll_requests == 0
        {
            return Err(SasooError::InvalidInput(
                "Gemini Files API requires a frozen live budget and bounded upload/poll count"
                    .into(),
            ));
        }
        Ok(Self {
            gateway,
            max_upload_requests,
            max_poll_requests,
            uploads: AtomicU32::new(0),
            polls: AtomicU32::new(0),
        })
    }
}

impl Transport for GeminiFilesTransport {
    fn send(
        &self,
        request: crate::providers::transport::HttpRequest,
    ) -> BoxFuture<'_, Result<crate::providers::transport::HttpResponse>> {
        Box::pin(async move {
            if self.gateway.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let kind = if request.method == "POST" && gemini::is_upload_url(&request.url) {
                "upload"
            } else if request.method == "GET" && gemini::is_poll_url(&request.url) {
                "poll"
            } else {
                return Err(SasooError::Forbidden(
                    "Files transport accepts only Gemini upload or status URLs".into(),
                ));
            };
            let (count, max) = if kind == "upload" {
                (&self.uploads, self.max_upload_requests)
            } else {
                (&self.polls, self.max_poll_requests)
            };
            if count
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                    (n < max).then(|| n + 1)
                })
                .is_err()
            {
                return Err(SasooError::BudgetBlocked(
                    "Gemini Files API request limit reached".into(),
                ));
            }
            let budget = self
                .gateway
                .live_budget
                .as_ref()
                .expect("checked at construction");
            let fingerprint = format!(
                "{}:{}:{}",
                request.method,
                Sha256::digest(request.url.as_bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
                Sha256::digest(&request.body)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            let spec = NewRequestSpec {
                provider: ProviderId::Gemini,
                single_attempt: true,
                model: budget.model.clone(),
                input: ProviderInput {
                    parts: vec![InputPart::Text(fingerprint)],
                },
                instructions: Some(format!("gemini_files_{kind}")),
                schema: None,
                strict_schema: false,
                effort: None,
                previous_id: None,
                store: false,
                max_output_tokens: Some(1),
                service_tier: None,
                source_identity: Some(budget.source_sha256),
            };
            let wire_sha256 = Sha256::digest(&request.body).into();
            let prepared = self.gateway.ledger.prepare_admit_live(
                &self.gateway.scope,
                &self.gateway.owner_id,
                self.gateway.worker_instance_id,
                spec,
                budget,
                wire_sha256,
            )?;
            let id = prepared.spec.id;
            let response = tokio::select! {
                biased;
                _ = self.gateway.cancel.cancelled() => Err(SasooError::OutcomeUnknown("Files request interrupted; remote outcome unknown".into())),
                response = self.gateway.transport.send(request) => response,
            };
            let now = i64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?
                    .as_millis(),
            )
            .map_err(|_| SasooError::Internal("Clock is outside supported range".into()))?;
            let outcome = match &response {
                Ok(result) => ProviderOutcome {
                    remote_id: None,
                    terminal: if (200..300).contains(&result.status) {
                        RequestOutcome::Completed
                    } else {
                        RequestOutcome::Failed
                    },
                    content: Some(
                        serde_json::json!({"files_operation":kind,"http_status":result.status}),
                    ),
                    usage: UsageState::Unknown {
                        reason: "files_api_usage_not_reported".into(),
                    },
                    raw_response: Vec::new(),
                    received_at: now,
                },
                Err(_) => transport_error_outcome(
                    "Files API transport failed; remote outcome unknown",
                    now,
                ),
            };
            self.gateway
                .ledger
                .settle_live_permit(id, &outcome, budget)?;
            response
        })
    }
    fn send_stream(
        &self,
        _req: crate::providers::transport::HttpRequest,
    ) -> BoxFuture<'_, Result<(u16, crate::providers::transport::ResponseStream)>> {
        Box::pin(async {
            Err(SasooError::Unsupported(
                "Files API streaming is unavailable".into(),
            ))
        })
    }
}
