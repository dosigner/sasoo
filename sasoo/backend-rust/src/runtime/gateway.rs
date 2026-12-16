//! Scoped provider dispatch with a durable record for each HTTP attempt.
use crate::{
    analysis::graph::ProviderGateway,
    error::{Result, SasooError},
    providers::{
        gemini, openai,
        transport::{BoxFuture, Transport},
        types::{InputPart, NewRequestSpec, ProviderEvent, ProviderInput, ProviderOutcome, RequestOutcome, UsageState, RETRY_DELAYS_SECS, is_retryable, transport_error_outcome},
    },
    runtime::ledger::{Ledger, LiveBudget},
    types::{CommitScope, LocalRequestId, ProviderId, PublicationScope},
};
use secrecy::{ExposeSecret, SecretString};
use std::{collections::HashMap, sync::Arc, time::{Duration, SystemTime, UNIX_EPOCH}};
use std::sync::atomic::{AtomicU32, Ordering};
use sha2::{Digest, Sha256};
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
    /// Scoped streaming Gemini Interactions dispatch preserving the exact ledger,
    /// live-budget, cancellation, retry, and unknown-outcome contracts.
    pub async fn call_stream(
        &self,
        mut spec: NewRequestSpec,
        mut on_event: impl FnMut(ProviderEvent),
    ) -> Result<(LocalRequestId, ProviderOutcome)> {
        if spec.provider != ProviderId::Gemini {
            return Err(SasooError::Unsupported(
                "SSE streaming is currently implemented for Gemini Interactions only".into(),
            ));
        }
        if self.live_budget.is_none() && self.transport.is_external() {
            return Err(SasooError::Forbidden(
                "External provider transport requires a frozen live budget".into(),
            ));
        }
        if let Some(budget) = &self.live_budget {
            spec.max_output_tokens.get_or_insert(budget.max_output_tokens);
        }
        let key = self.keys.get(&spec.provider).ok_or_else(|| {
            SasooError::CredentialUnavailable("Provider credential is unavailable".into())
        })?;
        for attempt in 0..if spec.single_attempt { 1 } else { 3 } {
            if self.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let request = gemini::build_stream_request(&spec, key.expose_secret())?;
            let wire_sha256: [u8; 32] = Sha256::digest(&request.body).into();
            let prepared = match &self.live_budget {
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
            if self.live_budget.is_none() {
                self.ledger.admit_analysis(
                    id,
                    &self.scope,
                    &self.owner_id,
                    self.worker_instance_id,
                )?;
            }
            let opened = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => Err(SasooError::OutcomeUnknown(
                    "Provider stream request was interrupted; remote outcome unknown".into(),
                )),
                response = self.transport.send_stream(request) => response,
            };
            let now = i64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?
                    .as_millis(),
            )
            .map_err(|_| SasooError::Internal("Clock is outside supported range".into()))?;
            let outcome = match opened {
                Ok((status, stream)) => {
                    gemini::consume_sse_stream(
                        &spec.model,
                        status,
                        stream,
                        Some(&self.cancel),
                        &mut on_event,
                    )
                    .await
                }
                Err(_) => {
                    let outcome = transport_error_outcome(
                        "Provider stream transport failed; remote outcome unknown",
                        now,
                    );
                    on_event(ProviderEvent::TransportError(
                        "Provider stream transport failed; remote outcome unknown".into(),
                    ));
                    on_event(ProviderEvent::Terminal(outcome.clone()));
                    outcome
                }
            };
            for save_attempt in 0..3 {
                match self.ledger.append_outcome(id, &outcome) {
                    Ok(()) => break,
                    Err(SasooError::StorageBusy(_)) if save_attempt < 2 => {
                        tokio::time::sleep(Duration::from_millis(50)).await
                    }
                    Err(error) => return Err(error),
                }
            }
            if let Some(budget) = &self.live_budget {
                self.ledger.settle_live_permit(id, &outcome, budget)?;
            }
            if outcome.terminal == RequestOutcome::OutcomeUnknown {
                return Err(SasooError::ProviderTransport(
                    "Provider stream transport failed; remote outcome unknown".into(),
                ));
            }
            if self.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let retry = is_retryable(&outcome);
            if !retry || attempt == 2 || spec.single_attempt {
                return Ok((id, outcome));
            }
            tokio::select! {
                _ = self.cancel.cancelled() => return Err(SasooError::Conflict("Analysis cancellation was requested".into())),
                _ = tokio::time::sleep(Duration::from_secs(RETRY_DELAYS_SECS[attempt])) => {}
            }
        }
        unreachable!()
    }
}

impl ProviderGateway for LedgerGateway {
    fn scope(&self) -> CommitScope { self.scope.clone() }

    fn call(&self, mut spec: NewRequestSpec) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
        Box::pin(async move {
            if self.live_budget.is_none() && self.transport.is_external() {
                return Err(SasooError::Forbidden("External provider transport requires a frozen live budget".into()));
            }
            if let Some(budget) = &self.live_budget {
                spec.max_output_tokens.get_or_insert(budget.max_output_tokens);
            }
            let key = self.keys.get(&spec.provider).ok_or_else(|| SasooError::CredentialUnavailable("Provider credential is unavailable".into()))?;
            for attempt in 0..if spec.single_attempt { 1 } else { 3 } {
                if self.cancel.is_cancelled() { return Err(SasooError::Conflict("Analysis cancellation was requested".into())); }
                // Validate and build before recording dispatch; the request is never logged.
                let request = match spec.provider {
                    ProviderId::OpenAi => openai::build_request(&spec, key.expose_secret())?,
                    ProviderId::Gemini => gemini::build_request(&spec, key.expose_secret())?,
                };
                let wire_sha256: [u8;32] = Sha256::digest(&request.body).into();
                let prepared = match &self.live_budget {
                    Some(budget) => self.ledger.prepare_admit_live(&self.scope, &self.owner_id, self.worker_instance_id, spec.clone(), budget, wire_sha256)?,
                    None => self.ledger.prepare_request(&PublicationScope::Analysis(self.scope.clone()), spec.clone())?,
                };
                let id = prepared.spec.id;
                if self.live_budget.is_none() {
                    self.ledger.admit_analysis(id, &self.scope, &self.owner_id, self.worker_instance_id)?;
                }
                let received = tokio::select! {
                    biased;
                    _ = self.cancel.cancelled() => Err(SasooError::OutcomeUnknown("Provider request was interrupted; remote outcome unknown".into())),
                    response = self.transport.send(request) => response,
                };
                let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?.as_millis()).map_err(|_| SasooError::Internal("Clock is outside supported range".into()))?;
                let outcome = match received {
                    Ok(response) => match spec.provider {
                        ProviderId::OpenAi => openai::parse_response(&spec.model, response.status, &response.body, now),
                        ProviderId::Gemini => gemini::parse_response(&spec.model, response.status, &response.body, now),
                    },
                    Err(_) => transport_error_outcome("Provider transport failed; remote outcome unknown", now),
                };
                // The same outcome is retried in storage only; it never re-enters transport.
                for save_attempt in 0..3 {
                    match self.ledger.append_outcome(id, &outcome) {
                        Ok(()) => break,
                        Err(SasooError::StorageBusy(_)) if save_attempt < 2 => tokio::time::sleep(Duration::from_millis(50)).await,
                        Err(error) => return Err(error),
                    }
                }
                if let Some(budget) = &self.live_budget { self.ledger.settle_live_permit(id,&outcome,budget)?; }
                if outcome.terminal == RequestOutcome::OutcomeUnknown {
                    return Err(SasooError::ProviderTransport("Provider transport failed; remote outcome unknown".into()));
                }
                if self.cancel.is_cancelled() { return Err(SasooError::Conflict("Analysis cancellation was requested".into())); }
                let retry = is_retryable(&outcome);
                if !retry || attempt == 2 || spec.single_attempt { return Ok((id, outcome)); }
                tokio::select! {
                    _ = self.cancel.cancelled() => return Err(SasooError::Conflict("Analysis cancellation was requested".into())),
                    _ = tokio::time::sleep(Duration::from_secs(RETRY_DELAYS_SECS[attempt])) => {}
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
    pub fn new(gateway: Arc<LedgerGateway>, max_upload_requests: u32, max_poll_requests: u32) -> Result<Self> {
        if gateway.live_budget.as_ref().is_none_or(|b| b.provider != ProviderId::Gemini)
            || max_upload_requests == 0 || max_upload_requests > 2 || max_poll_requests == 0 {
            return Err(SasooError::InvalidInput("Gemini Files API requires a frozen live budget and bounded upload/poll count".into()));
        }
        Ok(Self {gateway,max_upload_requests,max_poll_requests,uploads:AtomicU32::new(0),polls:AtomicU32::new(0)})
    }
}

impl Transport for GeminiFilesTransport {
    fn send(&self, request: crate::providers::transport::HttpRequest) -> BoxFuture<'_, Result<crate::providers::transport::HttpResponse>> {
        Box::pin(async move {
            let kind = if request.method == "POST" && request.url.starts_with(gemini::UPLOAD_URL) { "upload" }
                else if request.method == "GET" && request.url.starts_with(gemini::FILES_URL) { "poll" }
                else { return Err(SasooError::Forbidden("Files transport accepts only Gemini upload or status URLs".into())); };
            let (count,max) = if kind == "upload" { (&self.uploads,self.max_upload_requests) } else { (&self.polls,self.max_poll_requests) };
            if count.fetch_add(1,Ordering::SeqCst) >= max { return Err(SasooError::BudgetBlocked("Gemini Files API request limit reached".into())); }
            let budget = self.gateway.live_budget.as_ref().expect("checked at construction");
            let fingerprint = format!("{}:{}:{}",request.method,
                Sha256::digest(request.url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>(),
                Sha256::digest(&request.body).iter().map(|b| format!("{b:02x}")).collect::<String>());
            let spec = NewRequestSpec {provider:ProviderId::Gemini,single_attempt:true,model:budget.model.clone(),
                input:ProviderInput {parts:vec![InputPart::Text(fingerprint)]},
                instructions:Some(format!("gemini_files_{kind}")),schema:None,strict_schema:false,effort:None,previous_id:None,
                store:false,max_output_tokens:Some(1),service_tier:None,source_identity:Some(budget.source_sha256)};
            let wire_sha256 = Sha256::digest(&request.body).into();
            let prepared = self.gateway.ledger.prepare_admit_live(&self.gateway.scope,&self.gateway.owner_id,self.gateway.worker_instance_id,spec,budget,wire_sha256)?;
            let id = prepared.spec.id;
            let response = tokio::select! {
                biased;
                _ = self.gateway.cancel.cancelled() => Err(SasooError::OutcomeUnknown("Files request interrupted; remote outcome unknown".into())),
                response = self.gateway.transport.send(request) => response,
            };
            let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?.as_millis()).map_err(|_| SasooError::Internal("Clock is outside supported range".into()))?;
            let outcome = match &response {
                Ok(result) => ProviderOutcome {remote_id:None,terminal:if (200..300).contains(&result.status) { RequestOutcome::Completed } else { RequestOutcome::Failed },
                    content:Some(serde_json::json!({"files_operation":kind,"http_status":result.status})),
                    usage:UsageState::Unknown {reason:"files_api_usage_not_reported".into()},raw_response:Vec::new(),received_at:now},
                Err(_) => transport_error_outcome("Files API transport failed; remote outcome unknown",now),
            };
            self.gateway.ledger.append_outcome(id,&outcome)?;
            self.gateway.ledger.settle_live_permit(id,&outcome,budget)?;
            response
        })
    }
    fn send_stream(&self, _req: crate::providers::transport::HttpRequest) -> BoxFuture<'_, Result<(u16, crate::providers::transport::ResponseStream)>> {
        Box::pin(async { Err(SasooError::Unsupported("Files API streaming is unavailable".into())) })
    }
}
