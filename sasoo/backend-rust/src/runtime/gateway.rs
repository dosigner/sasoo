//! Scoped provider dispatch with a durable record for each HTTP attempt.
use crate::{
    analysis::graph::ProviderGateway,
    error::{Result, SasooError},
    providers::{
        anthropic, gemini, openai,
        transport::{BoxFuture, Transport},
        types::{
            InputPart, NewRequestSpec, ProviderEvent, ProviderInput, ProviderOutcome,
            RETRY_DELAYS_SECS, RequestOutcome, UsageState, is_retryable, transport_error_outcome,
        },
    },
    runtime::ledger::{Ledger, LiveBudget},
    types::{CommitScope, LocalRequestId, OperationScope, ProviderId, PublicationScope},
};
use secrecy::{ExposeSecret, SecretString};
use serde_json::json;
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
            let (context, output, input_rate, output_rate, _) =
                super::validation_input::model_budget_spec(provider, model).unwrap_or((
                    context,
                    output,
                    input_rate,
                    output_rate,
                    "15.00",
                ));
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
#[derive(Clone, Copy)]
enum DispatchScope<'a> {
    Analysis(&'a CommitScope),
    Operation(&'a OperationScope),
}

impl LedgerGateway {
    fn check_external_budget(&self) -> Result<()> {
        if self.live_budget.is_none() && self.transport.is_external() {
            return Err(SasooError::Forbidden(
                "External provider transport requires a frozen live budget".into(),
            ));
        }
        Ok(())
    }

    fn prepare_and_admit(
        &self,
        scope: DispatchScope<'_>,
        spec: NewRequestSpec,
        wire_sha256: [u8; 32],
    ) -> Result<LocalRequestId> {
        match scope {
            DispatchScope::Analysis(commit_scope) => {
                let prepared = match &self.live_budget {
                    Some(budget) => self.ledger.prepare_admit_live(
                        commit_scope,
                        &self.owner_id,
                        self.worker_instance_id,
                        spec,
                        budget,
                        wire_sha256,
                    )?,
                    None => self
                        .ledger
                        .prepare_request(&PublicationScope::Analysis(commit_scope.clone()), spec)?,
                };
                let id = prepared.spec.id;
                if self.live_budget.is_none() {
                    self.ledger.admit_analysis(
                        id,
                        commit_scope,
                        &self.owner_id,
                        self.worker_instance_id,
                    )?;
                }
                Ok(id)
            }
            DispatchScope::Operation(op_scope) => {
                if let Some(budget) = &self.live_budget {
                    budget.check_reservation(&spec)?;
                }
                let prepared = self
                    .ledger
                    .prepare_request(&PublicationScope::Operation(op_scope.clone()), spec)?;
                let id = prepared.spec.id;
                self.ledger.mark_dispatched(id)?;
                Ok(id)
            }
        }
    }

    async fn append_and_settle(
        &self,
        scope: DispatchScope<'_>,
        id: LocalRequestId,
        outcome: &ProviderOutcome,
    ) -> Result<()> {
        for save_attempt in 0..3 {
            // Live settlement writes the outcome and permit in one event.
            let saved = match (scope, &self.live_budget) {
                (DispatchScope::Analysis(_), Some(budget)) => {
                    self.ledger.settle_live_permit(id, outcome, budget)
                }
                _ => self.ledger.append_outcome(id, outcome),
            };
            match saved {
                Ok(()) => break,
                Err(SasooError::StorageBusy(_)) if save_attempt < 2 => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Scoped streaming Gemini Interactions dispatch preserving the exact ledger,
    /// live-budget, cancellation, retry, and unknown-outcome contracts.
    pub async fn call_stream(
        &self,
        spec: NewRequestSpec,
        on_event: impl FnMut(ProviderEvent),
    ) -> Result<(LocalRequestId, ProviderOutcome)> {
        self.call_stream_scoped(DispatchScope::Analysis(&self.scope), spec, on_event)
            .await
    }

    /// Operation-scoped streaming Gemini Interactions dispatch (e.g., HTTP Chat SSE).
    pub async fn call_stream_operation(
        &self,
        op_scope: &OperationScope,
        spec: NewRequestSpec,
        on_event: impl FnMut(ProviderEvent),
    ) -> Result<(LocalRequestId, ProviderOutcome)> {
        self.call_stream_scoped(DispatchScope::Operation(op_scope), spec, on_event)
            .await
    }

    async fn call_stream_scoped(
        &self,
        scope: DispatchScope<'_>,
        mut spec: NewRequestSpec,
        mut on_event: impl FnMut(ProviderEvent),
    ) -> Result<(LocalRequestId, ProviderOutcome)> {
        if spec.provider != ProviderId::Gemini {
            return Err(SasooError::Unsupported(
                "SSE streaming is currently implemented for Gemini Interactions only".into(),
            ));
        }
        self.check_external_budget()?;
        if let Some(budget) = &self.live_budget {
            spec.max_output_tokens
                .get_or_insert(budget.max_output_tokens);
        }
        let key = self.keys.get(&spec.provider).ok_or_else(|| {
            SasooError::CredentialUnavailable("Provider credential is unavailable".into())
        })?;
        for delay in
            RETRY_DELAYS_SECS
                .map(Some)
                .into_iter()
                .chain([None])
                .skip(if spec.single_attempt {
                    RETRY_DELAYS_SECS.len()
                } else {
                    0
                })
        {
            if self.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let request = gemini::build_stream_request(&spec, key.expose_secret())?;
            let wire_sha256: [u8; 32] = Sha256::digest(&request.body).into();
            let id = self.prepare_and_admit(scope, spec.clone(), wire_sha256)?;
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
            self.append_and_settle(scope, id, &outcome).await?;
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
            let Some(delay) = delay.filter(|_| retry) else {
                return Ok((id, outcome));
            };
            tokio::select! {
                _ = self.cancel.cancelled() => return Err(SasooError::Conflict("Analysis cancellation was requested".into())),
                _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            }
        }
        unreachable!()
    }

    /// Analysis-scoped ledgered dispatch for Gemini `v1beta` Decisions API (`gemini-decision-1`).
    pub async fn call_decision(
        &self,
        spec: gemini::DecisionRequestSpec,
    ) -> Result<(LocalRequestId, gemini::DecisionOutcome)> {
        self.call_decision_scoped(DispatchScope::Analysis(&self.scope), spec)
            .await
    }

    /// Operation-scoped ledgered dispatch for Gemini `v1beta` Decisions API (`gemini-decision-1`).
    pub async fn call_decision_operation(
        &self,
        op_scope: &OperationScope,
        spec: gemini::DecisionRequestSpec,
    ) -> Result<(LocalRequestId, gemini::DecisionOutcome)> {
        self.call_decision_scoped(DispatchScope::Operation(op_scope), spec)
            .await
    }

    async fn call_decision_scoped(
        &self,
        scope: DispatchScope<'_>,
        spec: gemini::DecisionRequestSpec,
    ) -> Result<(LocalRequestId, gemini::DecisionOutcome)> {
        self.check_external_budget()?;
        let key = self.keys.get(&ProviderId::Gemini).ok_or_else(|| {
            SasooError::CredentialUnavailable("Provider credential is unavailable".into())
        })?;
        let single_attempt = self.live_budget.is_some();
        for delay in RETRY_DELAYS_SECS
            .map(Some)
            .into_iter()
            .chain([None])
            .skip(if single_attempt {
                RETRY_DELAYS_SECS.len()
            } else {
                0
            })
        {
            if self.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let request = gemini::build_decision_request(&spec, key.expose_secret())?;
            let wire_sha256: [u8; 32] = Sha256::digest(&request.body).into();
            let ledger_spec = NewRequestSpec {
                provider: ProviderId::Gemini,
                single_attempt,
                model: spec.model.clone(),
                input: spec.input.clone(),
                instructions: Some("gemini_decisions_v1beta".into()),
                schema: None,
                strict_schema: false,
                effort: None,
                previous_id: None,
                store: false,
                max_output_tokens: Some(1),
                service_tier: None,
                source_identity: self.live_budget.as_ref().map(|b| b.source_sha256),
            };
            let id = self.prepare_and_admit(scope, ledger_spec, wire_sha256)?;
            let received = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => Err(SasooError::OutcomeUnknown(
                    "Decision request was interrupted; remote outcome unknown".into(),
                )),
                response = self.transport.send(request) => response,
            };
            let now = i64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?
                    .as_millis(),
            )
            .map_err(|_| SasooError::Internal("Clock is outside supported range".into()))?;
            let (decision, ledger_outcome) = match received {
                Ok(response) => {
                    let parsed = gemini::parse_decision_response(
                        &spec.model,
                        response.status,
                        &response.body,
                        now,
                    );
                    let mut content = json!({
                        "model": spec.model,
                        "answers": &parsed.answers,
                        "prompt_feedback": &parsed.prompt_feedback,
                        "error": &parsed.error,
                    });
                    if !(200..300).contains(&response.status) {
                        content["http_status"] = json!(response.status);
                    }
                    let outcome = ProviderOutcome {
                        remote_id: None,
                        terminal: parsed.terminal,
                        content: Some(content),
                        usage: parsed.usage.clone(),
                        raw_response: parsed.raw_response.clone(),
                        received_at: parsed.received_at,
                    };
                    (parsed, outcome)
                }
                Err(_) => {
                    let outcome = transport_error_outcome(
                        "Decision transport failed; remote outcome unknown",
                        now,
                    );
                    let parsed = gemini::DecisionOutcome {
                        terminal: RequestOutcome::OutcomeUnknown,
                        model: spec.model.clone(),
                        answers: std::collections::BTreeMap::new(),
                        prompt_feedback: None,
                        usage: outcome.usage.clone(),
                        error: outcome.content.clone(),
                        http_status: None,
                        raw_response: Vec::new(),
                        received_at: now,
                    };
                    (parsed, outcome)
                }
            };
            self.append_and_settle(scope, id, &ledger_outcome).await?;
            if ledger_outcome.terminal == RequestOutcome::OutcomeUnknown {
                return Err(SasooError::ProviderTransport(
                    "Decision transport failed; remote outcome unknown".into(),
                ));
            }
            if self.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let retry = is_retryable(&ledger_outcome);
            let Some(delay) = delay.filter(|_| retry) else {
                return Ok((id, decision));
            };
            tokio::select! {
                _ = self.cancel.cancelled() => return Err(SasooError::Conflict("Analysis cancellation was requested".into())),
                _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            }
        }
        unreachable!()
    }

    /// Analysis-scoped ledgered dispatch for Gemini image generation (`gemini-nano-banana-3`
    /// transparent PNG, `svg_layering`, or opaque raster).
    pub async fn call_image(
        &self,
        spec: gemini::ImageRequestSpec,
    ) -> Result<(LocalRequestId, ProviderOutcome, Vec<gemini::GeneratedImage>)> {
        self.call_image_scoped(DispatchScope::Analysis(&self.scope), spec)
            .await
    }

    /// Operation-scoped ledgered dispatch for Gemini image generation (e.g., PaperBanana /
    /// visualization regenerate HTTP endpoints).
    pub async fn call_image_operation(
        &self,
        op_scope: &OperationScope,
        spec: gemini::ImageRequestSpec,
    ) -> Result<(LocalRequestId, ProviderOutcome, Vec<gemini::GeneratedImage>)> {
        self.call_image_scoped(DispatchScope::Operation(op_scope), spec)
            .await
    }

    async fn call_image_scoped(
        &self,
        scope: DispatchScope<'_>,
        mut spec: gemini::ImageRequestSpec,
    ) -> Result<(LocalRequestId, ProviderOutcome, Vec<gemini::GeneratedImage>)> {
        self.check_external_budget()?;
        if let Some(budget) = &self.live_budget {
            spec.max_output_tokens
                .get_or_insert(budget.max_output_tokens);
        }
        let key = self.keys.get(&ProviderId::Gemini).ok_or_else(|| {
            SasooError::CredentialUnavailable("Provider credential is unavailable".into())
        })?;
        let single_attempt = self.live_budget.is_some();
        for delay in RETRY_DELAYS_SECS
            .map(Some)
            .into_iter()
            .chain([None])
            .skip(if single_attempt {
                RETRY_DELAYS_SECS.len()
            } else {
                0
            })
        {
            if self.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let request = gemini::build_image_request(&spec, key.expose_secret())?;
            let wire_sha256: [u8; 32] = Sha256::digest(&request.body).into();
            let ledger_spec = NewRequestSpec {
                provider: ProviderId::Gemini,
                single_attempt,
                model: spec.model.clone(),
                input: spec.input.clone(),
                instructions: spec
                    .instructions
                    .clone()
                    .or_else(|| Some("gemini_image_generation".into())),
                schema: None,
                strict_schema: false,
                effort: spec.thinking_level.clone(),
                previous_id: spec.previous_id.clone(),
                store: spec.store,
                max_output_tokens: spec.max_output_tokens.or(Some(4096)),
                service_tier: None,
                source_identity: self.live_budget.as_ref().map(|b| b.source_sha256),
            };
            let id = self.prepare_and_admit(scope, ledger_spec, wire_sha256)?;
            let received = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => Err(SasooError::OutcomeUnknown(
                    "Image request was interrupted; remote outcome unknown".into(),
                )),
                response = self.transport.send(request) => response,
            };
            let now = i64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| SasooError::Internal("Clock is before Unix epoch".into()))?
                    .as_millis(),
            )
            .map_err(|_| SasooError::Internal("Clock is outside supported range".into()))?;
            let (outcome, images) = match received {
                Ok(response) => {
                    let parsed =
                        gemini::parse_response(&spec.model, response.status, &response.body, now);
                    let images = if parsed.terminal == RequestOutcome::Completed {
                        serde_json::from_slice::<serde_json::Value>(&response.body)
                            .map(|v| gemini::extract_output_images(&v))
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    (parsed, images)
                }
                Err(_) => (
                    transport_error_outcome("Image transport failed; remote outcome unknown", now),
                    Vec::new(),
                ),
            };
            self.append_and_settle(scope, id, &outcome).await?;
            if outcome.terminal == RequestOutcome::OutcomeUnknown {
                return Err(SasooError::ProviderTransport(
                    "Image transport failed; remote outcome unknown".into(),
                ));
            }
            if self.cancel.is_cancelled() {
                return Err(SasooError::Conflict(
                    "Analysis cancellation was requested".into(),
                ));
            }
            let retry = is_retryable(&outcome);
            let Some(delay) = delay.filter(|_| retry) else {
                return Ok((id, outcome, images));
            };
            tokio::select! {
                _ = self.cancel.cancelled() => return Err(SasooError::Conflict("Analysis cancellation was requested".into())),
                _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            }
        }
        unreachable!()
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
            if spec.provider == ProviderId::Gemini {
                gemini::normalize_legacy_effort(&mut spec);
            }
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
            let allow_production_retry = live_budget.as_ref().is_some_and(|b| b.production);
            let retry_delays = RETRY_DELAYS_SECS.map(Some).into_iter().chain([None]);
            for delay in retry_delays.skip(if spec.single_attempt && !allow_production_retry {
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
                    ProviderId::Anthropic => anthropic::build_request(&spec, key.expose_secret())?,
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
                            ProviderId::Anthropic => anthropic::parse_response(
                                &model,
                                response.status,
                                &response.body,
                                now,
                            ),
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
                // Never retry 408/504 or unknown outcomes in production (they settle as remote_unknown).
                let retry = if allow_production_retry {
                    outcome.terminal == RequestOutcome::Failed
                        && matches!(
                            crate::providers::types::http_status(&outcome),
                            Some(429 | 500 | 502 | 503 | 529)
                        )
                } else {
                    is_retryable(&outcome)
                };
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

    fn call_decision(
        &self,
        spec: gemini::DecisionRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, gemini::DecisionOutcome)>> {
        Box::pin(async move { LedgerGateway::call_decision(self, spec).await })
    }

    fn call_image(
        &self,
        spec: gemini::ImageRequestSpec,
    ) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome, Vec<gemini::GeneratedImage>)>> {
        Box::pin(async move { LedgerGateway::call_image(self, spec).await })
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
            let prepared = self.gateway.ledger.prepare_admit_live_files(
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
