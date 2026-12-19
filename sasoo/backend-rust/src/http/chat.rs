//! HTTP Chat SSE endpoint (`POST /api/analysis/{paper_id}/chat`) and discussion
//! endpoints backed by `LedgerGateway::call_stream_operation` and SQLite discussion storage.
use crate::{
    analysis::{
        model_registry::{ModelSettings, resolve_role},
        pricing::{price, rates_for_model},
    },
    error::{Result, SasooError},
    providers::{
        transport::Transport,
        types::{
            InputPart, NewRequestSpec, ProviderEvent, ProviderInput, RequestOutcome, UsageState,
        },
    },
    runtime::{
        gateway::LedgerGateway,
        ledger::{Ledger, LiveBudget},
    },
    storage::{
        db::{Db, db_sql_error},
        discussion::{self, Answer},
        settings::read_settings,
    },
    types::{
        AttemptId, CommitScope, ExecutionId, Generation, OperationKind, OperationScope, PaperEpoch,
        PaperId, ProviderId,
    },
};
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::OptionalExtension;
use secrecy::SecretString;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
use tokio::io::AsyncWriteExt;
use tokio_util::{io::ReaderStream, sync::CancellationToken};
use uuid::Uuid;

const MAX_CHAT_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Deserialize)]
struct ChatHistoryEntry {
    #[serde(default)]
    role: String,
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct ChatRequestBody {
    #[serde(default)]
    message: String,
    #[serde(default = "default_true")]
    persist: bool,
    #[serde(default)]
    history: Vec<ChatHistoryEntry>,
}

fn default_true() -> bool {
    true
}

/// Explicitly injected HTTP Chat SSE service wired to `LedgerGateway::call_stream_operation`.
pub struct ChatService {
    pub db: Db,
    pub ledger: Arc<Ledger>,
    pub transport: Arc<dyn Transport>,
    pub keys: HashMap<ProviderId, SecretString>,
    pub owner_id: String,
    pub worker_instance_id: Uuid,
    pub live_budget: Option<LiveBudget>,
}

impl ChatService {
    fn load_paper(&self, paper_id: PaperId) -> Result<String> {
        let title: Option<String> = self.db.blocking_call(move |conn| {
            conn.query_row("SELECT title FROM papers WHERE id=?1", [paper_id.0], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_sql_error)
        })?;
        title.ok_or_else(|| SasooError::NotFound(format!("Paper {} not found.", paper_id.0)))
    }

    fn resolve_chat_settings(&self) -> Result<ModelSettings> {
        let rows = read_settings(&self.db)?;
        ModelSettings::from_stored_rows(&rows)
    }

    fn build_transcript(
        &self,
        paper_id: PaperId,
        persist: bool,
        history: &[ChatHistoryEntry],
        message: &str,
    ) -> Result<String> {
        let mut lines = Vec::new();
        if persist {
            for row in discussion::active_context(&self.db, paper_id)? {
                let speaker = if row.kind == "user" { "User" } else { "Sasoo" };
                lines.push(format!("{speaker}: {}", row.content));
            }
        } else {
            for item in history {
                if item.content.trim().is_empty() {
                    continue;
                }
                let speaker = if item.role == "user" { "User" } else { "Sasoo" };
                lines.push(format!("{speaker}: {}", item.content));
            }
        }
        lines.push(format!("User: {message}"));
        Ok(lines.join("\n\n"))
    }

    fn sse_frame(payload: &Value) -> Vec<u8> {
        let mut line = String::from("data: ");
        line.push_str(&payload.to_string());
        line.push_str("\n\n");
        line.into_bytes()
    }

    /// Handle `POST /api/analysis/{paper_id}/chat` as a chunked SSE stream.
    pub async fn chat_stream(&self, paper_id: PaperId, body_bytes: &[u8]) -> Result<Response> {
        let payload: ChatRequestBody = serde_json::from_slice(body_bytes)
            .map_err(|_| SasooError::InvalidInput("Invalid chat request JSON".into()))?;
        let message = payload.message.trim().to_owned();
        if message.is_empty() {
            return Err(SasooError::InvalidInput("Message is required.".into()));
        }
        let paper_title = self.load_paper(paper_id)?;
        let model_settings = self.resolve_chat_settings()?;
        let chat_choice = resolve_role("chat", &model_settings)?;
        if chat_choice.provider != ProviderId::Gemini {
            return Err(SasooError::Unsupported(
                "Rust HTTP chat SSE currently supports Gemini Interactions models only".into(),
            ));
        }
        if !self.keys.contains_key(&ProviderId::Gemini) {
            return Err(SasooError::CredentialUnavailable(
                "Gemini API key is unavailable".into(),
            ));
        }

        let transcript =
            self.build_transcript(paper_id, payload.persist, &payload.history, &message)?;
        let user_message_id = if payload.persist {
            Some(discussion::append_user(
                &self.db,
                paper_id,
                message.clone(),
            )?)
        } else {
            None
        };

        let op_scope = OperationScope {
            paper_id,
            operation_id: Uuid::new_v4(),
            paper_epoch: PaperEpoch(0),
            source_sha256: None,
            expected_versions: vec![],
            kind: OperationKind::Chat,
        };
        let spec = NewRequestSpec {
            provider: ProviderId::Gemini,
            single_attempt: self.live_budget.is_some(),
            model: chat_choice.model.clone(),
            input: ProviderInput {
                parts: vec![InputPart::Text(transcript)],
            },
            instructions: Some(format!(
                "You are Sasoo, a concise scientific co-scientist helping the user analyze the paper \"{paper_title}\"."
            )),
            schema: None,
            strict_schema: false,
            effort: chat_choice.effort.clone(),
            previous_id: None,
            store: false,
            max_output_tokens: None,
            service_tier: None,
            source_identity: None,
        };

        let cancel = CancellationToken::new();
        let gateway = LedgerGateway {
            ledger: self.ledger.clone(),
            scope: CommitScope {
                paper_id,
                execution_id: ExecutionId(Uuid::nil()),
                attempt_id: AttemptId(Uuid::nil()),
                generation: Generation(0),
            },
            transport: self.transport.clone(),
            keys: self.keys.clone(),
            cancel: cancel.clone(),
            owner_id: self.owner_id.clone(),
            worker_instance_id: self.worker_instance_id,
            live_budget: self.live_budget.clone(),
        };

        let db = self.db.clone();
        let persist = payload.persist;
        let model_used = chat_choice.model;
        let (mut writer, reader) = tokio::io::duplex(64 * 1024);

        tokio::spawn(async move {
            if persist {
                let meta = json!({
                    "type": "meta",
                    "user_message_id": user_message_id,
                    "reset": Value::Null,
                });
                if writer.write_all(&Self::sse_frame(&meta)).await.is_err()
                    || writer.flush().await.is_err()
                {
                    cancel.cancel();
                    return;
                }
            }

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ProviderEvent>();
            let writer_cancel = cancel.clone();
            let writer_task = tokio::spawn(async move {
                let mut assembled = String::new();
                while let Some(event) = rx.recv().await {
                    if let ProviderEvent::Token(text) = event {
                        assembled.push_str(&text);
                        let frame = Self::sse_frame(&json!({
                            "type": "token",
                            "content": text,
                        }));
                        if writer.write_all(&frame).await.is_err() || writer.flush().await.is_err()
                        {
                            writer_cancel.cancel();
                            break;
                        }
                    }
                }
                (writer, assembled)
            });

            let stream_result = gateway
                .call_stream_operation(&op_scope, spec, |ev| {
                    let _ = tx.send(ev);
                })
                .await;
            drop(tx);

            let Ok((mut writer, assembled)) = writer_task.await else {
                return;
            };

            let save_interrupted = |db: &Db, content: String, model: String| {
                if persist {
                    let _ = discussion::append_answer(
                        db,
                        paper_id,
                        Answer {
                            content,
                            status: "interrupted".into(),
                            model_used: Some(model),
                            tokens_in: None,
                            tokens_out: None,
                            cost_usd: None,
                            context: None,
                        },
                    );
                }
            };

            let terminal_event = match stream_result {
                Ok((req_id, outcome)) => {
                    if outcome.terminal == RequestOutcome::Completed {
                        match &outcome.usage {
                            UsageState::Known(usage) => {
                                let priced = rates_for_model(
                                    &model_used,
                                    outcome.received_at,
                                    usage.tokens_in,
                                )
                                .and_then(|rates| price(usage, &rates, outcome.received_at))
                                .and_then(|d| {
                                    d.to_string().parse::<f64>().map_err(|_| {
                                        SasooError::Internal("Cannot format chat cost".into())
                                    })
                                });
                                match priced {
                                    Ok(cost_usd) => {
                                        let final_text = if assembled.is_empty() {
                                            outcome
                                                .content
                                                .as_ref()
                                                .and_then(|c| c.get("text"))
                                                .and_then(Value::as_str)
                                                .unwrap_or("")
                                                .to_owned()
                                        } else {
                                            assembled
                                        };
                                        let message_id = if persist {
                                            discussion::append_answer(
                                                &db,
                                                paper_id,
                                                Answer {
                                                    content: final_text,
                                                    status: "complete".into(),
                                                    model_used: Some(model_used.clone()),
                                                    tokens_in: i64::try_from(usage.tokens_in).ok(),
                                                    tokens_out: i64::try_from(usage.tokens_out)
                                                        .ok(),
                                                    cost_usd: Some(cost_usd),
                                                    context: Some(json!({
                                                        "request_id": req_id.0.to_string(),
                                                        "remote_id": outcome.remote_id,
                                                    })),
                                                },
                                            )
                                            .ok()
                                        } else {
                                            None
                                        };
                                        json!({
                                            "type": "done",
                                            "tokens_in": usage.tokens_in,
                                            "tokens_out": usage.tokens_out,
                                            "cost_usd": cost_usd,
                                            "message_id": message_id,
                                            "context_tokens": usage.tokens_in,
                                            "model_used": model_used,
                                            "request_id": req_id.0.to_string(),
                                        })
                                    }
                                    Err(_) => {
                                        save_interrupted(&db, assembled, model_used);
                                        json!({
                                            "type": "error",
                                            "message": "응답 사용량을 확인하지 못했습니다",
                                            "tokens_in": Value::Null,
                                            "tokens_out": Value::Null,
                                            "cost_usd": Value::Null,
                                            "request_id": req_id.0.to_string(),
                                        })
                                    }
                                }
                            }
                            UsageState::Unknown { .. } | UsageState::Conflicting { .. } => {
                                save_interrupted(&db, assembled, model_used);
                                json!({
                                    "type": "error",
                                    "message": "응답 사용량을 확인하지 못했습니다",
                                    "tokens_in": Value::Null,
                                    "tokens_out": Value::Null,
                                    "cost_usd": Value::Null,
                                    "request_id": req_id.0.to_string(),
                                })
                            }
                        }
                    } else {
                        save_interrupted(&db, assembled, model_used);
                        json!({
                            "type": "error",
                            "message": "응답이 완료되지 않았습니다",
                            "tokens_in": Value::Null,
                            "tokens_out": Value::Null,
                            "cost_usd": Value::Null,
                            "request_id": req_id.0.to_string(),
                        })
                    }
                }
                Err(err) => {
                    save_interrupted(&db, assembled, model_used);
                    json!({
                        "type": "error",
                        "message": err.to_string(),
                        "tokens_in": Value::Null,
                        "tokens_out": Value::Null,
                        "cost_usd": Value::Null,
                    })
                }
            };

            let _ = writer.write_all(&Self::sse_frame(&terminal_event)).await;
            let _ = writer.flush().await;
            let _ = writer.shutdown().await;
        });

        let mut response = Response::new(Body::from_stream(ReaderStream::new(reader)));
        *response.status_mut() = StatusCode::OK;
        response.headers_mut().insert(
            "content-type",
            HeaderValue::from_static("text/event-stream; charset=utf-8"),
        );
        response
            .headers_mut()
            .insert("cache-control", HeaderValue::from_static("no-cache"));
        response
            .headers_mut()
            .insert("x-accel-buffering", HeaderValue::from_static("no"));
        Ok(response)
    }

    pub fn list_discussion(&self, paper_id: PaperId) -> Result<Value> {
        let _ = self.load_paper(paper_id)?;
        let messages = discussion::list_messages(&self.db, paper_id)?;
        Ok(json!({
            "paper_id": paper_id.0,
            "messages": messages,
        }))
    }

    pub fn reset_discussion(&self, paper_id: PaperId) -> Result<Value> {
        let _ = self.load_paper(paper_id)?;
        let id = discussion::append_reset(&self.db, paper_id, "manual".into())?;
        Ok(json!({
            "paper_id": paper_id.0,
            "reset_id": id,
            "reason": "manual",
        }))
    }
}

pub(crate) async fn dispatch(
    service: Arc<ChatService>,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    let rest = path.strip_prefix("/api/analysis/")?;
    let (id_str, action) = rest.split_once('/')?;
    if !matches!(action, "chat" | "discussion" | "discussion/reset") {
        return None;
    }
    let paper_id = match id_str.parse::<i64>() {
        Ok(id) if id > 0 => PaperId(id),
        _ => {
            return Some(super::analysis::error_response(SasooError::InvalidInput(
                "Invalid paper ID".into(),
            )));
        }
    };
    let result = match (req.method(), action) {
        (&Method::POST, "chat") => {
            let body = std::mem::replace(req.body_mut(), Body::empty());
            let bytes = match to_bytes(body, MAX_CHAT_BODY_BYTES).await {
                Ok(b) => b,
                Err(_) => {
                    return Some(super::analysis::error_response(SasooError::InvalidInput(
                        "Invalid chat request size".into(),
                    )));
                }
            };
            service.chat_stream(paper_id, &bytes).await
        }
        (&Method::GET, "discussion") => service
            .list_discussion(paper_id)
            .map(|v| Json(v).into_response()),
        (&Method::POST, "discussion/reset") => service
            .reset_discussion(paper_id)
            .map(|v| Json(v).into_response()),
        _ => return None,
    };
    Some(result.unwrap_or_else(super::analysis::error_response))
}
