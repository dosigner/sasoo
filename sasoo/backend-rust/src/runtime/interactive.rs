//! A local approval funds a bounded interactive session. A dropped HTTP consumer
//! does not release the reservation or discard a later provider usage report.
use super::{
    ledger::Ledger,
    synthetic_server::{child_dir, read_file},
    validation_input::development_model,
};
use crate::{
    analysis::{
        model_registry::{StageKind, claude_effort, helium_effort},
        pricing::{price, rates_for_model},
        visualization::IMAGE_MODEL,
    },
    error::{Result, SasooError},
    providers::{
        anthropic, gemini, openai, sse,
        transport::{HttpRequest, HttpsTransport, Transport},
        types::{
            InputPart, NewRequestSpec, ProviderInput, ProviderOutcome, RequestOutcome, UsageState,
            http_error_outcome, now_ms, transport_error_outcome,
        },
    },
    storage::{
        credentials::{CredentialManager, OsKeyStore},
        db::{Db, db_sql_error},
    },
    types::{Json, LocalRequestId, ProviderId},
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rusqlite::{TransactionBehavior, params};
use rust_decimal::Decimal;
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Default)]
pub struct InteractiveRequest {
    pub paper_id: i64,
    pub purpose: String,
    pub prompt: String,
    pub instructions: Option<String>,
    pub images: Vec<(String, Vec<u8>)>,
    pub schema: Option<Json>,
    pub previous_id: Option<String>,
    pub model: Option<String>,
    pub operation_id: Option<String>,
}

impl InteractiveRequest {
    pub fn new(paper_id: i64, purpose: &str, prompt: String) -> Self {
        Self {
            paper_id,
            purpose: purpose.into(),
            prompt,
            ..Self::default()
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approvals {
    pub approvals: Vec<Approval>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub approval_id: Uuid,
    pub paper_id: i64,
    pub purpose: String,
    pub provider: ProviderId,
    pub model: String,
    pub credential_epoch: i64,
    pub max_requests: u32,
    pub max_output_tokens: u32,
    pub max_usd: String,
    pub image_max_usd: Option<String>,
}

/// Reader purposes take model, output cap and effort from the reading stage policy.
fn reading_stage(purpose: &str) -> Option<StageKind> {
    match purpose {
        "quiz" => Some(StageKind::Quiz),
        "grade" => Some(StageKind::Grade),
        "explain" => Some(StageKind::Explain),
        _ => None,
    }
}

fn blocked() -> SasooError {
    SasooError::BudgetBlocked("Interactive approval is absent, invalid or exhausted".into())
}

impl Approval {
    // Long-context GPT cache writes can cost 2 x 0.125 per million.
    fn limits(&self) -> (String, u64, u32, &'static str, &'static str) {
        if self.purpose != "image"
            && let Ok((context, limit, input, output, _)) =
                super::validation_input::model_budget_spec(self.provider, &self.model)
        {
            return (self.model.clone(), context, limit, input, output);
        }
        let (model, context, limit, input, output) = development_model(self.provider);
        let input = if self.provider == ProviderId::OpenAi {
            "0.25"
        } else {
            input
        };
        (model.to_owned(), context, limit, input, output)
    }

    pub fn reservation(&self) -> Result<Decimal> {
        let (model, context, limit, input, output) = self.limits();
        if self.approval_id.is_nil()
            || self.paper_id <= 0
            || self.credential_epoch <= 0
            || !(1..=100).contains(&self.max_requests)
            || !(1..=limit).contains(&self.max_output_tokens)
            || !matches!(
                self.purpose.as_str(),
                "chat" | "figure" | "visualization" | "image" | "experiment"
            ) && reading_stage(&self.purpose).is_none()
        {
            return Err(blocked());
        }
        let reserve = if self.purpose == "image" {
            if !matches!(
                (self.provider, self.model.as_str()),
                (ProviderId::Gemini, IMAGE_MODEL)
                    | (
                        ProviderId::OpenAi,
                        "gpt-image-2.6-flare" | "gpt-image-2.6-sunburst"
                    )
            ) {
                return Err(blocked());
            }
            self.image_max_usd
                .as_deref()
                .ok_or_else(blocked)?
                .parse::<Decimal>()
                .map_err(|_| blocked())?
        } else {
            if self.model != model || self.image_max_usd.is_some() {
                return Err(blocked());
            }
            (Decimal::from(context) * input.parse::<Decimal>().map_err(|_| blocked())?
                + Decimal::from(self.max_output_tokens)
                    * output.parse::<Decimal>().map_err(|_| blocked())?)
                / Decimal::from(1_000_000)
        };
        if reserve <= Decimal::ZERO
            || reserve > self.max_usd.parse::<Decimal>().map_err(|_| blocked())?
        {
            return Err(blocked());
        }
        Ok(reserve)
    }
}

fn approval(root: &Path, paper_id: i64, purpose: &str) -> Result<Approval> {
    if read_file(root, ".sasoo-rust-development", 64).map_err(|_| blocked())?
        != b"isolated-replay-v1\n"
    {
        return Err(blocked());
    }
    let raw = read_file(root, "interactive-approval.json", 64 * 1024).map_err(|_| blocked())?;
    let all: Approvals = serde_json::from_slice(&raw).map_err(|_| blocked())?;
    let mut entries = all
        .approvals
        .into_iter()
        .filter(|a| a.paper_id == paper_id && a.purpose == purpose);
    let policy = entries.next().ok_or_else(blocked)?;
    if entries.next().is_some() {
        return Err(blocked());
    }
    policy.reservation()?;
    Ok(policy)
}

fn production_policy(db: &Db, root: &Path, paper_id: i64, purpose: &str) -> Result<Approval> {
    let role = match purpose {
        // Same provider and text model as chat; cap and effort come from the stage below.
        "quiz" | "grade" | "explain" => "chat",
        "chat" => "chat",
        "figure" => "figure_explain",
        "visualization" => "mermaid",
        "image" => "image",
        "experiment" => "recipe",
        _ => return Err(blocked()),
    };
    let rows = crate::storage::settings::read_settings(db)?;
    let credentials = CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root)
        .with_legacy_read_only(root);
    let model_settings =
        crate::analysis::model_registry::resolve_effective_model_settings(&rows, &credentials)?;
    let choice = crate::analysis::model_registry::resolve_role(role, &model_settings)?;
    if credentials.read_secret(choice.provider)?.is_none() {
        return Err(SasooError::CredentialUnavailable(
            if purpose == "image" {
                "이미지 생성에는 OpenAI 또는 Google API 키가 필요합니다. 설정에서 키를 입력해 주세요."
            } else {
                "선택한 AI 공급사의 API 키가 설정되지 않았습니다. 설정에서 API 키를 입력해 주세요."
            }
            .into(),
        ));
    }
    let epoch = credentials.epoch(choice.provider)?;
    let (max_output_tokens, image_max_usd, max_usd) = if purpose == "image" {
        (16_000, Some("0.50".to_owned()), "5.00".to_owned())
    } else {
        let (context, limit, input_rate, output_rate, _) =
            super::validation_input::model_budget_spec(choice.provider, &choice.model)?;
        let out = match reading_stage(purpose) {
            Some(stage) => {
                crate::analysis::model_registry::resolve_reading_stage(stage, &model_settings)?
                    .max_output_tokens
                    .min(limit)
            }
            None => 16_000.min(limit),
        };
        let reserve = (Decimal::from(context)
            * input_rate.parse::<Decimal>().map_err(|_| blocked())?
            + Decimal::from(out) * output_rate.parse::<Decimal>().map_err(|_| blocked())?)
            / Decimal::from(1_000_000);
        let ceiling = reserve.max(Decimal::from(5));
        (out, None, ceiling.to_string())
    };
    let policy = Approval {
        approval_id: Uuid::new_v4(),
        paper_id,
        purpose: purpose.to_owned(),
        provider: choice.provider,
        model: choice.model,
        credential_epoch: epoch.0,
        max_requests: 1,
        max_output_tokens,
        max_usd,
        image_max_usd,
    };
    policy.reservation()?;
    Ok(policy)
}

pub(crate) fn policy_for(
    db: &Db,
    root: &Path,
    production: bool,
    paper_id: i64,
    purpose: &str,
) -> Result<Approval> {
    if production {
        production_policy(db, root, paper_id, purpose)
    } else {
        approval(root, paper_id, purpose)
    }
}

pub fn approved_model(root: &Path, paper_id: i64, purpose: &str) -> Option<String> {
    approval(root, paper_id, purpose).ok().map(|p| p.model)
}

pub fn approved_model_for(
    db: &Db,
    root: &Path,
    production: bool,
    paper_id: i64,
    purpose: &str,
) -> Option<String> {
    policy_for(db, root, production, paper_id, purpose)
        .ok()
        .map(|p| p.model)
}

pub fn enabled(root: &Path, paper_id: i64, purpose: &str) -> bool {
    approval(root, paper_id, purpose).is_ok()
}

pub fn enabled_for(db: &Db, root: &Path, production: bool, paper_id: i64, purpose: &str) -> bool {
    policy_for(db, root, production, paper_id, purpose).is_ok()
}

fn wire(req: InteractiveRequest, p: &Approval, key: &str, stream: bool) -> Result<HttpRequest> {
    if req.model.as_ref().is_some_and(|m| m != &p.model)
        || req.prompt.trim().is_empty()
        || req.prompt.len() > 2 * 1024 * 1024
        || req.images.len() > 8
        || (p.purpose == "image"
            && (stream
                || !req.images.is_empty()
                || req.schema.is_some()
                || req.previous_id.is_some()))
    {
        return Err(blocked());
    }
    if p.purpose == "image" && p.provider == ProviderId::OpenAi {
        return Ok(HttpRequest {
            method:"POST".into(),url:openai::IMAGES_URL.into(),
            headers:vec![("authorization".into(),format!("Bearer {key}")),("content-type".into(),"application/json".into())],
            body:serde_json::to_vec(&json!({"model":p.model,"prompt":req.prompt,"size":"1536x1024","quality":"high","output_format":"png"})).map_err(|_|blocked())?,
        });
    }
    let spec = NewRequestSpec {
        provider: p.provider,
        single_attempt: true,
        model: p.model.clone(),
        input: ProviderInput {
            parts: vec![InputPart::Text(req.prompt)],
        },
        instructions: req.instructions,
        schema: req.schema,
        strict_schema: true,
        // Every provider's stage table agrees on these three efforts.
        effort: match reading_stage(&p.purpose) {
            Some(StageKind::Grade) => Some("low".to_owned()),
            Some(_) => Some("medium".to_owned()),
            None => match p.provider {
                ProviderId::Anthropic => Some(claude_effort(&p.purpose)),
                _ => (p.model == gemini::HELIUM).then(|| helium_effort(&p.purpose)),
            }
            .map(str::to_owned),
        },
        previous_id: req.previous_id,
        store: false,
        max_output_tokens: Some(p.max_output_tokens),
        service_tier: None,
        source_identity: None,
    };
    let mut wire = match p.provider {
        ProviderId::OpenAi => openai::build_request(&spec, key)?,
        ProviderId::Gemini => gemini::build_request(&spec, key)?,
        ProviderId::Anthropic => anthropic::build_request(&spec, key)?,
    };
    let mut body: Json = serde_json::from_slice(&wire.body).map_err(|_| blocked())?;
    if stream {
        body["stream"] = json!(true);
    }
    if p.purpose == "image" {
        // Match the 3:2 landscape of the GPT Image request.
        body["response_format"]["aspect_ratio"] = json!("3:2");
        body["response_format"]["image_size"] = json!("2K");
        body["generation_config"] = json!({"thinking_level":"high"});
    }
    if !req.images.is_empty() {
        let text = body.get_mut("input").map(Json::take);
        let mut content = match p.provider {
            ProviderId::OpenAi => vec![json!({"type":"input_text","text":text})],
            ProviderId::Gemini => vec![json!({"type":"text","text":text})],
            ProviderId::Anthropic => Vec::new(),
        };
        let mut size = 0usize;
        for (mime, bytes) in req.images {
            size = size.saturating_add(bytes.len());
            if size > 12 * 1024 * 1024
                || bytes.is_empty()
                || !matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/webp")
            {
                return Err(SasooError::InvalidInput(
                    "Unsupported interactive image".into(),
                ));
            }
            let data = B64.encode(bytes);
            content.push(match p.provider {
                ProviderId::OpenAi => {
                    json!({"type":"input_image","image_url":format!("data:{mime};base64,{data}")})
                }
                ProviderId::Gemini => json!({"type":"image","mime_type":mime,"data":data}),
                ProviderId::Anthropic => {
                    json!({"type":"image","source":{"type":"base64","media_type":mime,"data":data}})
                }
            });
        }
        match p.provider {
            ProviderId::OpenAi => body["input"] = json!([{"role":"user","content":content}]),
            ProviderId::Gemini => body["input"] = json!([{"type":"user_input","content":content}]),
            // The text block is already in the message; images go before it.
            ProviderId::Anthropic => body["messages"][0]["content"]
                .as_array_mut()
                .ok_or_else(blocked)?
                .splice(0..0, content)
                .for_each(drop),
        }
    }
    wire.body = serde_json::to_vec(&body).map_err(|_| blocked())?;
    Ok(wire)
}

// Check the credential again under the same write lock as the reservation.
// Persist hashes and usage only, never prompts, inline images or API keys.
#[cfg(test)]
fn admit(db: &Db, p: &Approval, request: &HttpRequest) -> Result<LocalRequestId> {
    admit_with_mode(db, p, request, None, false)
}

fn admit_with_mode(
    db: &Db,
    p: &Approval,
    request: &HttpRequest,
    operation_id: Option<String>,
    production: bool,
) -> Result<LocalRequestId> {
    let reserve = p.reservation()?;
    let ceiling = p.max_usd.parse::<Decimal>().map_err(|_| blocked())?;
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(p).map_err(|_| blocked())?)
    );
    let id = LocalRequestId(Uuid::new_v4());
    let p = p.clone();
    let (_, _, _, input, output) = p.limits();
    let provider = crate::analysis::stage::provider_name(p.provider);
    let spec = json!({
        "purpose":p.purpose, "approval_hash":hash,
        "spec":{"provider":p.provider, "model":p.model, "single_attempt":true,
                "max_output_tokens":p.max_output_tokens},
        "request_sha256":format!("{:x}",Sha256::digest(&request.body)),
        "reservation_usd":reserve.to_string(),
        "cached_input_usd_per_million":(p.model==gemini::HELIUM).then_some(crate::analysis::pricing::HELIUM_CACHED_INPUT),
        "input_usd_per_million":(p.purpose!="image").then_some(input),
        "output_usd_per_million":(p.purpose!="image").then_some(output)
    })
    .to_string();
    db.blocking_call(move |conn| {
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_sql_error)?;
        if !production && matches!(p.purpose.as_str(),"chat"|"image") {
            let setting=if p.purpose=="chat" {"ai_provider"} else {"image_provider"};
            let mismatch:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1 AND value!=?2)",params![setting,provider],|r|r.get(0)).map_err(db_sql_error)?;
            if mismatch { return Err(SasooError::BudgetBlocked("Selected provider differs from the interactive approval".into())); }
        }
        if production {
            super::ledger::check_monthly_budget_tx(&tx, reserve)?;
        }
        let valid:bool=tx.query_row(
            if production {
                "SELECT EXISTS(SELECT 1 FROM papers WHERE id=?1)
                 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)
                 AND EXISTS(SELECT 1 FROM runtime_credential_epochs WHERE provider=?2 AND epoch=?3)"
            } else {
                "SELECT EXISTS(SELECT 1 FROM papers WHERE id=?1)
                 AND NOT EXISTS(SELECT 1 FROM runtime_tombstones WHERE paper_id=?1)
                 AND EXISTS(SELECT 1 FROM runtime_credential_epochs WHERE provider=?2 AND epoch=?3)
                 AND NOT EXISTS(SELECT 1 FROM runtime_permits WHERE class IN ('live_validation','interactive') AND state IN ('reserved','remote_unknown'))"
            },
            params![p.paper_id,provider,p.credential_epoch],|r|r.get(0)).map_err(db_sql_error)?;
        if !valid {return Err(blocked());}
        let session=p.approval_id.to_string();
        if !production {
            let (used,bad):(u32,u32)=tx.query_row(
                "SELECT count(*),count(CASE WHEN json_extract(r.spec_json,'$.approval_hash') IS NOT ?2 OR p.state!='settled_known' THEN 1 END)
                 FROM runtime_permits p LEFT JOIN runtime_requests r USING(request_id) WHERE p.class='interactive' AND p.policy_version=?1",
                params![session,hash],|r|Ok((r.get(0)?,r.get(1)?))).map_err(db_sql_error)?;
            if bad>0 || used>=p.max_requests || reserve.checked_mul(Decimal::from(used+1)).is_none_or(|n|n>ceiling) { return Err(blocked());}
        }
        let now=now_ms();
        let rid=id.0.to_string();
        let op_id = operation_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        tx.execute("INSERT INTO runtime_requests(request_id,paper_id,operation_id,state,spec_json,created_at_ms,dispatched_at_ms)
            VALUES(?1,?2,?3,'dispatched',?4,?5,?5)",params![rid,p.paper_id,op_id,spec,now]).map_err(db_sql_error)?;
        tx.execute("INSERT INTO runtime_permits(request_id,provider,class,reservation_decimal,policy_version,state,created_at_ms)
            VALUES(?1,?2,'interactive',?3,?4,'reserved',?5)",params![rid,provider,reserve.to_string(),session,now]).map_err(db_sql_error)?;
        tx.commit().map_err(db_sql_error)?;
        Ok(id)
    })
}

pub async fn call(
    db: &Db,
    root: &Path,
    request: InteractiveRequest,
    cancel: CancellationToken,
    tokens: Option<mpsc::Sender<String>>,
) -> Result<Json> {
    call_for(db, root, false, request, cancel, tokens).await
}

pub async fn call_for(
    db: &Db,
    root: &Path,
    production: bool,
    request: InteractiveRequest,
    cancel: CancellationToken,
    tokens: Option<mpsc::Sender<String>>,
) -> Result<Json> {
    if db.path().parent() != Some(root) {
        return Err(SasooError::Forbidden(
            "Interactive approval must belong to the active database".into(),
        ));
    }
    let p = policy_for(db, root, production, request.paper_id, &request.purpose)?;
    let credentials = if production {
        CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root)
            .with_legacy_read_only(root)
    } else {
        CredentialManager::for_db(Arc::new(OsKeyStore), db.clone(), root)
    };
    if credentials.epoch(p.provider)?.0 != p.credential_epoch {
        return Err(blocked());
    }
    let key = credentials.read_secret(p.provider)?.ok_or_else(|| {
        SasooError::CredentialUnavailable("Interactive credential is unavailable".into())
    })?;
    let operation_id = request.operation_id.clone();
    let wire = wire(request, &p, key.expose_secret(), tokens.is_some())?;
    let ledger = Ledger::open(db.clone(), child_dir(root, "interactive-spool", true)?)?;
    dispatch_with_mode(
        db,
        p,
        wire,
        ledger,
        Arc::new(HttpsTransport::new()?),
        cancel,
        tokens,
        operation_id,
        production,
    )
    .await
}

#[cfg(test)]
async fn dispatch(
    db: &Db,
    p: Approval,
    wire: HttpRequest,
    ledger: Ledger,
    transport: Arc<dyn Transport>,
    cancel: CancellationToken,
    tokens: Option<mpsc::Sender<String>>,
) -> Result<Json> {
    dispatch_with_mode(db, p, wire, ledger, transport, cancel, tokens, None, false).await
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_with_mode(
    db: &Db,
    p: Approval,
    wire: HttpRequest,
    ledger: Ledger,
    transport: Arc<dyn Transport>,
    cancel: CancellationToken,
    tokens: Option<mpsc::Sender<String>>,
    operation_id: Option<String>,
    production: bool,
) -> Result<Json> {
    if cancel.is_cancelled() || tokens.as_ref().is_some_and(|tx| tx.is_closed()) {
        return Err(SasooError::Conflict(
            "Interactive call was cancelled".into(),
        ));
    }
    let id = admit_with_mode(db, &p, &wire, operation_id, production)?;
    let stop = cancel.clone();
    let producer = tokio::spawn(async move {
        let outcome = receive(&p, transport.as_ref(), wire, tokens, &stop)
            .await
            .unwrap_or_else(|_| {
                transport_error_outcome("Interactive transport outcome unknown", now_ms())
            });
        settle(&ledger, id, &p, outcome)
    });
    tokio::select! {
        biased;
        _=cancel.cancelled()=>Err(SasooError::OutcomeUnknown("Interactive response cancelled; usage may arrive later".into())),
        result=producer=>result.map_err(|_|SasooError::OutcomeUnknown("Interactive producer interrupted".into()))?,
    }
}

async fn receive(
    p: &Approval,
    transport: &dyn Transport,
    wire: HttpRequest,
    tokens: Option<mpsc::Sender<String>>,
    cancel: &CancellationToken,
) -> Result<ProviderOutcome> {
    if let Some(tokens) = tokens {
        let (status, stream) = transport.send_stream(wire).await?;
        if !(200..300).contains(&status) {
            return Ok(http_error_outcome(status, &[], now_ms()));
        }
        return sse::collect(stream, p.provider, &p.model, tokens, cancel).await;
    }
    let response = transport.send(wire).await?;
    if !(200..300).contains(&response.status) {
        return Ok(http_error_outcome(response.status, &[], now_ms()));
    }
    if p.purpose == "image" && p.provider == ProviderId::OpenAi {
        let body: Json = serde_json::from_slice(&response.body).map_err(|_| blocked())?;
        let usage = &body["usage"];
        let out = json!({"image_base64":body["data"][0]["b64_json"],"model":p.model,"incomplete":false,
            "tokens_in":usage["input_tokens"],"tokens_out":usage["output_tokens"],
            "image_cost":image_cost(usage)});
        return Ok(crate::providers::types::outcome_from_result(
            out,
            &[],
            now_ms(),
        ));
    }
    let parse = match p.provider {
        ProviderId::OpenAi => openai::parse_response,
        ProviderId::Gemini => gemini::parse_response,
        ProviderId::Anthropic => anthropic::parse_response,
    };
    Ok(parse(&p.model, response.status, &response.body, now_ms()))
}

// Match the shipped GPT Image 2.6 token rates. Missing modality counts
// must stay unknown, even when the service supplied an aggregate total.
fn image_cost(usage: &Json) -> Option<Decimal> {
    let details = &usage["input_tokens_details"];
    let text = details["text_tokens"].as_u64()?;
    let image = details["image_tokens"].as_u64()?;
    if text.checked_add(image)? != usage["input_tokens"].as_u64()? {
        return None;
    }
    let output = usage["output_tokens"].as_u64()?;
    Some(
        (Decimal::from(text) * Decimal::from(5)
            + Decimal::from(image) * Decimal::from(8)
            + Decimal::from(output) * Decimal::from(30))
            / Decimal::from(1_000_000),
    )
}

fn settle(
    ledger: &Ledger,
    id: LocalRequestId,
    p: &Approval,
    mut outcome: ProviderOutcome,
) -> Result<Json> {
    let status = crate::providers::types::http_status(&outcome);
    let mut result = outcome.content.take().unwrap_or(Json::Null);
    let mut cost = None;
    let state = match &outcome.usage {
        _ if matches!(status, Some(408 | 504))
            || outcome.terminal == RequestOutcome::OutcomeUnknown =>
        {
            "remote_unknown"
        }
        _ if outcome.terminal == RequestOutcome::Failed => "failed",
        UsageState::Known(usage) if p.purpose != "image" => {
            let (_, context, _, _, _) = p.limits();
            cost = rates_for_model(&p.model, outcome.received_at, usage.tokens_in)
                .and_then(|rates| price(usage, &rates, outcome.received_at))
                .ok();
            if usage.tokens_in > context
                || usage.tokens_out > u64::from(p.max_output_tokens)
                || cost.is_none_or(|n| n > p.reservation().unwrap_or(Decimal::ZERO))
            {
                "over_budget"
            } else {
                "settled_known"
            }
        }
        _ if p.purpose == "image" && result["image_base64"].is_string() => {
            cost = result["image_cost"]
                .as_str()
                .and_then(|v| v.parse::<Decimal>().ok());
            match cost {
                Some(amount) if amount > p.reservation()? => "over_budget",
                Some(_) => "settled_known",
                None => "settled_usage_unknown",
            }
        }
        _ => "remote_unknown",
    };
    outcome.raw_response.clear();
    outcome.content =
        Some(json!({"model":p.model,"cost_usd":cost,"http_status":status,"purpose":p.purpose}));
    ledger.append_with_permit(id, &outcome, Some(("interactive", state)))?;
    match state {
        "remote_unknown" => {
            return Err(SasooError::OutcomeUnknown(
                "Interactive usage or remote outcome is unknown".into(),
            ));
        }
        "over_budget" => return Err(blocked()),
        "failed" => {
            return Err(SasooError::ProviderTransport(format!(
                "Provider returned HTTP {}",
                status.unwrap_or_default()
            )));
        }
        _ => {}
    }
    if p.purpose != "image"
        && (outcome.terminal != RequestOutcome::Completed
            || result["text"].as_str().is_none_or(|s| s.trim().is_empty()))
    {
        return Err(SasooError::Incomplete(
            "Interactive response is incomplete".into(),
        ));
    }
    if p.purpose == "image" {
        crate::analysis::visualization::validate_png(
            result["image_base64"].as_str().ok_or_else(blocked)?,
        )?;
    }
    result["model"] = json!(p.model);
    result["cost_usd"] = json!(cost.and_then(|c| c.to_string().parse::<f64>().ok()));
    result["request_id"] = json!(id);
    Ok(result)
}

#[cfg(test)]
#[path = "../../tests/support/interactive.rs"]
mod tests;
