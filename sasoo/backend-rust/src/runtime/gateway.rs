//! Scoped provider dispatch with a durable record for each HTTP attempt.
use crate::{
    analysis::graph::ProviderGateway,
    error::{Result, SasooError},
    providers::{
        gemini, openai,
        transport::{BoxFuture, Transport},
        types::{NewRequestSpec, ProviderOutcome, RequestOutcome, RETRY_DELAYS_SECS, is_retryable, transport_error_outcome},
    },
    runtime::ledger::Ledger,
    types::{CommitScope, LocalRequestId, ProviderId, PublicationScope},
};
use secrecy::{ExposeSecret, SecretString};
use std::{collections::HashMap, sync::Arc, time::{Duration, SystemTime, UNIX_EPOCH}};
use tokio_util::sync::CancellationToken;

pub struct LedgerGateway {
    pub ledger: Arc<Ledger>,
    pub scope: CommitScope,
    pub transport: Arc<dyn Transport>,
    pub keys: HashMap<ProviderId, SecretString>,
    pub cancel: CancellationToken,
    pub owner_id: String,
    pub worker_instance_id: uuid::Uuid,
}

impl ProviderGateway for LedgerGateway {
    fn scope(&self) -> CommitScope { self.scope.clone() }

    fn call(&self, spec: NewRequestSpec) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
        Box::pin(async move {
            let key = self.keys.get(&spec.provider).ok_or_else(|| SasooError::CredentialUnavailable("Provider credential is unavailable".into()))?;
            for attempt in 0..if spec.single_attempt { 1 } else { 3 } {
                if self.cancel.is_cancelled() { return Err(SasooError::Conflict("Analysis cancellation was requested".into())); }
                // Validate and build before recording dispatch; the request is never logged.
                let request = match spec.provider {
                    ProviderId::OpenAi => openai::build_request(&spec, key.expose_secret())?,
                    ProviderId::Gemini => gemini::build_request(&spec, key.expose_secret())?,
                };
                let prepared = self.ledger.prepare_request(&PublicationScope::Analysis(self.scope.clone()), spec.clone())?;
                let id = prepared.spec.id;
                self.ledger.admit_analysis(id, &self.scope, &self.owner_id, self.worker_instance_id)?;
                let received = self.transport.send(request).await;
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
                if self.cancel.is_cancelled() { return Err(SasooError::Conflict("Analysis cancellation was requested".into())); }
                if outcome.terminal == RequestOutcome::OutcomeUnknown {
                    return Err(SasooError::ProviderTransport("Provider transport failed; remote outcome unknown".into()));
                }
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
