//! Quick Check, profile reuse, reader-free Core run, reader explanation and the opt-in record.
use axum::{
    Json,
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::str::FromStr;

use super::{
    library::LibraryReader,
    reading_sessions::{
        ensure_writable, error_response, load_paper_source, owner_from_request, read_json_body,
        session_view,
    },
};
use crate::{
    analysis::{
        diagnostic::{Answer, PrivateQuiz, PublicQuiz, RubricResult, validate_quiz},
        model_registry::{StageKind, model_settings_from_profile_key, resolve_reading_stage},
        reader_plan::{ConceptMastery, ReaderPlan, score, short_answer, validate_answers},
        reading_prompts::{self, Prompt},
    },
    error::{Result, SasooError},
    runtime::{interactive::InteractiveRequest, reading::ReadingModel},
    storage::{
        reading_flow::{self as store, Commit, Step},
        reading_sessions::{
            Event, ReadingSession, SessionId, SessionState, get_session, transition_for_owner,
        },
        settings::read_settings,
    },
    types::PaperId,
};

const OPEN: &[SessionState] = &[SessionState::Skimmed, SessionState::Screened];
const SKIPPABLE: &[SessionState] = &[
    SessionState::Skimmed,
    SessionState::Screened,
    SessionState::QuizReady,
];
const WAITING: &str = "waiting_for_valid_quiz";

/// Reader-flow fields added to the session view. Never carries an answer key.
#[derive(Default, Serialize)]
pub(super) struct FlowView {
    quiz: Option<PublicQuiz>,
    quiz_waiting: bool,
    reader_plan: Option<ReaderPlan>,
    core_execution_id: Option<String>,
    explanation: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepBody {
    request_id: String,
    expected_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitBody {
    request_id: String,
    expected_revision: u64,
    answers: Vec<Answer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExplainBody {
    request_id: String,
    expected_revision: u64,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    locale: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnabledBody {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConceptBody {
    concept_id: String,
    state: ConceptMastery,
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| SasooError::Internal("Failed to encode".into()))
}

fn snapshot_value(
    reader: &LibraryReader,
    session: &ReadingSession,
    kind: &str,
) -> Result<Option<Value>> {
    Ok(
        store::latest_snapshot(&reader.db, session.session_id, &session.owner, kind, None)?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
    )
}

pub(super) fn flow_view(reader: &LibraryReader, session: &ReadingSession) -> Result<FlowView> {
    let quiz = if session.state == SessionState::QuizReady {
        store::latest_quiz(&reader.db, session.session_id, &session.owner)?
            .and_then(|(_, public, _)| serde_json::from_str(&public).ok())
    } else {
        None
    };
    let core_execution_id = snapshot_value(reader, session, "core_run")?
        .and_then(|v| v["execution_id"].as_str().map(str::to_owned));
    let explanation = snapshot_value(reader, session, "explanation")?
        .filter(|v| v["core_ref"].as_str() == session.core_ref.as_deref());
    Ok(FlowView {
        quiz,
        quiz_waiting: session.last_error.as_deref() == Some(WAITING),
        reader_plan: session
            .reader_plan_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok()),
        core_execution_id,
        explanation,
    })
}

/// Bring the session up to date with its Core execution. The execution id is the fence token.
pub(super) fn sync_core(reader: &LibraryReader, session: ReadingSession) -> Result<ReadingSession> {
    if !matches!(
        session.state,
        SessionState::Analyzing | SessionState::ReaderReady
    ) || ensure_writable(reader).is_err()
    {
        return Ok(session);
    }
    let Some(execution) = snapshot_value(reader, &session, "core_run")?
        .and_then(|v| v["execution_id"].as_str().map(str::to_owned))
    else {
        return Ok(session);
    };
    let id = execution.clone();
    let state: Option<String> = reader.db.blocking_call(move |conn| {
        use rusqlite::OptionalExtension;
        conn.query_row(
            "SELECT state FROM runtime_executions WHERE execution_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(crate::storage::db::db_sql_error)
    })?;
    let move_to = |session: &ReadingSession, event| {
        transition_for_owner(
            &reader.db,
            session.session_id,
            &session.owner,
            session.revision,
            event,
        )
    };
    match state.as_deref() {
        Some("completed" | "partial") => {
            let mut session = session;
            if session.state == SessionState::ReaderReady {
                // A restart parks analyzing sessions in reader_ready; the run still finished.
                session = move_to(
                    &session,
                    Event::StartAnalyzing {
                        worker_id: execution.clone(),
                    },
                )?;
            }
            move_to(
                &session,
                Event::PublishCore {
                    core_ref: execution.clone(),
                    worker_id: execution,
                },
            )
        }
        Some("failed" | "cancelled") if session.state == SessionState::Analyzing => {
            move_to(&session, Event::RecoverInterrupted)
        }
        _ => Ok(session),
    }
}

fn model_for(reader: &LibraryReader, req: &Request) -> ReadingModel {
    req.extensions()
        .get::<ReadingModel>()
        .cloned()
        .unwrap_or_else(|| {
            ReadingModel::ledger(reader.db.clone(), reader.root.clone(), reader.production)
        })
}

/// One ledgered call with the session's pinned model. No retry, no provider fallback.
async fn call(
    model: &ReadingModel,
    session: &ReadingSession,
    purpose: &str,
    prompt: Prompt,
) -> Result<Value> {
    let pinned = session
        .provider_profile
        .split_once(':')
        .map(|(_, model)| model.to_owned());
    let mut request = InteractiveRequest::new(session.paper_id, purpose, prompt.input);
    request.instructions = Some(prompt.instructions);
    request.schema = Some(prompt.schema);
    // The ledger refuses the call when Settings no longer select this model.
    request.model = pinned;
    let reply = (model.0)(request).await?;
    let text = reply["text"].as_str().unwrap_or_default().trim();
    let text = text.strip_prefix("```json").unwrap_or(text);
    let text = text.strip_suffix("```").unwrap_or(text);
    serde_json::from_str(text.trim())
        .map_err(|_| SasooError::Incomplete("Model reply is not valid JSON".into()))
}

/// Upper bound on the output side, for the reservation record. The ledger does the accounting.
fn output_estimate(session: &ReadingSession, stage: StageKind) -> Result<String> {
    let settings = model_settings_from_profile_key(&session.provider_profile)?;
    let policy = resolve_reading_stage(stage, &settings)?;
    Ok(format!("output_tokens<={}", policy.max_output_tokens))
}

struct Flow {
    reader: LibraryReader,
    model: ReadingModel,
    id: SessionId,
    owner: String,
}

impl Flow {
    fn begin(
        &self,
        request_id: &str,
        action: &'static str,
        revision: u64,
        allowed: &'static [SessionState],
        stage: Option<StageKind>,
    ) -> Result<Option<Step>> {
        ensure_writable(&self.reader)?;
        let session = get_session(&self.reader.db, self.id, &self.owner)?;
        let estimate = match stage {
            Some(stage) => output_estimate(&session, stage)?,
            None => "0".into(),
        };
        store::begin(
            &self.reader.db,
            self.id,
            &self.owner,
            request_id,
            action,
            revision,
            allowed,
            estimate,
        )
    }

    fn view(&self) -> Result<Value> {
        let session = get_session(&self.reader.db, self.id, &self.owner)?;
        session_view(&self.reader, session)
    }

    /// Release the reservation when the step fails, then report the original error.
    fn finish<T>(&self, step: &Step, result: Result<T>) -> Result<T> {
        if result.is_err() {
            store::abort(&self.reader.db, step)?;
        }
        result
    }

    async fn quiz(&self, body: StepBody) -> Result<Value> {
        let Some(step) = self.begin(
            &body.request_id,
            "quiz",
            body.expected_revision,
            OPEN,
            Some(StageKind::Quiz),
        )?
        else {
            return self.view();
        };
        let result = self.make_quiz(&step).await;
        let change = self.finish(&step, result)?;
        let result = store::commit(&self.reader.db, step.clone(), change);
        self.finish(&step, result)?;
        self.view()
    }

    async fn make_quiz(&self, step: &Step) -> Result<Commit> {
        let paper = load_paper_source(&self.reader, PaperId(step.session.paper_id))?;
        let prerequisites = step
            .session
            .profile_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .map(|p| p["prerequisites"].clone())
            .unwrap_or_else(|| json!([]));
        let prompt = reading_prompts::quiz(&paper.source_index, &prerequisites);
        let quiz = call(&self.model, &step.session, "quiz", prompt)
            .await
            .and_then(|raw| {
                serde_json::from_value::<PrivateQuiz>(raw)
                    .map_err(|_| SasooError::InvalidInput("Invalid quiz".into()))
            })
            .and_then(|raw| validate_quiz(&paper.source_index, raw));
        match quiz {
            Ok(quiz) => Ok(Commit {
                quiz: Some((encode(&quiz.to_public_dto())?, encode(&quiz)?)),
                events: vec![Event::QuizPrepared],
                ..Commit::default()
            }),
            // The session waits where it is; the reader may try again or skip.
            Err(SasooError::InvalidInput(_) | SasooError::Incomplete(_)) => Ok(Commit {
                last_error: Some(WAITING),
                ..Commit::default()
            }),
            Err(error) => Err(error),
        }
    }

    async fn submit(&self, body: SubmitBody) -> Result<Value> {
        let Some(step) = self.begin(
            &body.request_id,
            "submit",
            body.expected_revision,
            &[SessionState::QuizReady],
            Some(StageKind::Grade),
        )?
        else {
            return self.view();
        };
        let result = self.score_quiz(&step, &body.answers).await;
        let change = self.finish(&step, result)?;
        let result = store::commit(&self.reader.db, step.clone(), change);
        self.finish(&step, result)?;
        self.view()
    }

    async fn score_quiz(&self, step: &Step, answers: &[Answer]) -> Result<Commit> {
        let (attempt, _, key) = store::latest_quiz(&self.reader.db, self.id, &self.owner)?
            .ok_or_else(|| SasooError::NotFound("No quiz for this session".into()))?;
        let quiz: PrivateQuiz = serde_json::from_str(&key)
            .map_err(|_| SasooError::Internal("Stored quiz is invalid".into()))?;
        validate_answers(&quiz, answers)?;
        let rubric: Option<RubricResult> = match short_answer(&quiz, answers) {
            // A failed grading call leaves the free text unscored; it is not retried.
            Some((item, text)) => call(
                &self.model,
                &step.session,
                "grade",
                reading_prompts::grade(item, text),
            )
            .await
            .ok()
            .and_then(|raw| serde_json::from_value(raw).ok()),
            None => None,
        };
        let plan = score(&quiz, answers, rubric)?;
        Ok(Commit {
            quiz_result: Some((attempt, encode(&plan)?)),
            reader_plan: Some(plan),
            events: vec![Event::ReaderReady],
            ..Commit::default()
        })
    }

    fn reuse(&self, body: StepBody) -> Result<Value> {
        let Some(step) = self.begin(
            &body.request_id,
            "reuse",
            body.expected_revision,
            SKIPPABLE,
            None,
        )?
        else {
            return self.view();
        };
        let change = Commit {
            reader_plan: Some(ReaderPlan::new("profile", Default::default())),
            events: vec![Event::SkipQuiz],
            ..Commit::default()
        };
        let result = store::commit(&self.reader.db, step.clone(), change);
        self.finish(&step, result)?;
        self.view()
    }

    async fn deep(&self, body: StepBody) -> Result<Value> {
        let Some(step) = self.begin(
            &body.request_id,
            "deep",
            body.expected_revision,
            &[SessionState::ReaderReady],
            None,
        )?
        else {
            return self.view();
        };
        let result = match &self.reader.runtime {
            Some(service) => service.run_core(PaperId(step.session.paper_id)).await,
            None => Err(SasooError::Unsupported("Analysis is not available".into())),
        };
        let execution = self.finish(&step, result)?;
        let change = Commit {
            snapshot: Some(json!({"type":"core_run","execution_id":execution}).to_string()),
            events: vec![Event::StartAnalyzing {
                worker_id: execution,
            }],
            ..Commit::default()
        };
        let result = store::commit(&self.reader.db, step.clone(), change);
        self.finish(&step, result)?;
        self.view()
    }

    /// The verified Core: this session's execution, still current, with a finished body stage.
    fn core(&self, session: &ReadingSession) -> Result<Value> {
        let service = self
            .reader
            .runtime
            .as_ref()
            .ok_or_else(|| SasooError::Unsupported("Analysis is not available".into()))?;
        let results = service.results(PaperId(session.paper_id))?;
        let body_done = results["status"]["phases"]
            .as_array()
            .is_some_and(|phases| {
                phases.iter().any(|p| {
                    matches!(p["phase"].as_str(), Some("deep_dive" | "review_map"))
                        && p["status"] == "completed"
                })
            });
        if results["status"]["execution_id"].as_str() != session.core_ref.as_deref() || !body_done {
            return Err(SasooError::Conflict(
                "The Core analysis for this session is not available".into(),
            ));
        }
        let mut core = json!({});
        for phase in ["screening", "deep_dive", "review_map"] {
            let value = &results["current_results"][phase];
            if !value.is_null() {
                core[phase] = value.clone();
            }
        }
        Ok(core)
    }

    /// Profile fields, this session's concept states and the opt-in record. No answers.
    fn reader_context(&self, session: &ReadingSession) -> Result<Value> {
        let rows = read_settings(&self.reader.db)?;
        let get = |key: &str| rows.get(key).cloned().unwrap_or_default();
        let paper_id = session.paper_id;
        let paper_level: Option<String> = self.reader.db.blocking_call(move |conn| {
            // Older libraries have no per-paper level column.
            Ok(conn
                .query_row(
                    "SELECT explanation_level FROM papers WHERE id=?1",
                    [paper_id],
                    |r| r.get(0),
                )
                .ok()
                .flatten())
        })?;
        let level = paper_level
            .filter(|l| !l.trim().is_empty())
            .or_else(|| rows.get("default_explanation_level").cloned())
            .unwrap_or_else(|| "masters".into());
        let mut concepts = serde_json::Map::new();
        let record = store::read_record(&self.reader.db, &self.owner)?;
        if record.enabled {
            for item in record.concepts {
                concepts.insert(item.concept_id, json!({"state": item.state}));
            }
        }
        let plan: ReaderPlan = session
            .reader_plan_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        for (id, assessment) in plan.concepts {
            concepts.insert(
                id,
                json!({"state": assessment.state, "hint": assessment.misconception_hint}),
            );
        }
        Ok(json!({
            "explanation_level": level,
            "research_context": get("research_context"),
            "field_expertise": get("field_expertise"),
            "reading_experience": get("reading_experience"),
            "research_role": get("research_role"),
            "concepts": concepts,
        }))
    }

    async fn explain(&self, body: ExplainBody) -> Result<Value> {
        let goal = body.goal.unwrap_or_else(|| "learn".into());
        let locale = body.locale.unwrap_or_else(|| "ko".into());
        if reading_prompts::goal(&goal).is_none() || !matches!(locale.as_str(), "ko" | "en") {
            return Err(SasooError::InvalidInput(
                "Unsupported goal or locale".into(),
            ));
        }
        let Some(step) = self.begin(
            &body.request_id,
            "explain",
            body.expected_revision,
            &[SessionState::Published],
            Some(StageKind::Explain),
        )?
        else {
            return self.view();
        };
        let result = self.make_explanation(&step, &goal, &locale).await;
        let change = self.finish(&step, result)?;
        let result = store::commit(&self.reader.db, step.clone(), change);
        self.finish(&step, result)?;
        self.view()
    }

    async fn make_explanation(&self, step: &Step, goal: &str, locale: &str) -> Result<Commit> {
        let core_ref = step.session.core_ref.clone().unwrap_or_default();
        let core = self.core(&step.session)?;
        let context = self.reader_context(&step.session)?;
        let key = reading_prompts::reader_key(&self.owner, &core_ref, &context, goal, locale);
        let stored = store::latest_snapshot(
            &self.reader.db,
            self.id,
            &self.owner,
            "explanation",
            Some(&key),
        )?;
        let snapshot = match stored {
            // Re-record the hit so the view shows the explanation that was asked for.
            Some(snapshot) => snapshot,
            None => {
                let prompt = reading_prompts::explain(&core, &context, goal, locale);
                let content = call(&self.model, &step.session, "explain", prompt).await?;
                if content["headline"].as_str().is_none()
                    || content["summary_ko"].as_str().is_none()
                {
                    return Err(SasooError::Incomplete("Explanation is incomplete".into()));
                }
                json!({"type":"explanation","reader_key":key,"core_ref":core_ref,"goal":goal,"locale":locale,"content":content})
                    .to_string()
            }
        };
        Ok(Commit {
            snapshot: Some(snapshot),
            ..Commit::default()
        })
    }
}

fn respond(result: Result<(StatusCode, Value)>) -> Response {
    match result {
        Ok((status, value)) => (status, Json(value)).into_response(),
        Err(error) => error_response(error),
    }
}

async fn record(
    reader: &LibraryReader,
    req: &mut Request,
    concept: bool,
) -> Result<(StatusCode, Value)> {
    let owner = owner_from_request(req);
    if req.method() != Method::GET {
        ensure_writable(reader)?;
        if concept {
            let body: ConceptBody = read_json_body(req).await?;
            store::edit_concept(&reader.db, &owner, &body.concept_id, body.state)?;
        } else if req.method() == Method::PUT {
            let body: EnabledBody = read_json_body(req).await?;
            store::set_record_enabled(&reader.db, &owner, body.enabled)?;
        } else {
            store::reset_record(&reader.db, &owner)?;
        }
    }
    let record = store::read_record(&reader.db, &owner)?;
    let value = serde_json::to_value(record)
        .map_err(|_| SasooError::Internal("Failed to encode".into()))?;
    Ok((StatusCode::OK, value))
}

async fn step(flow: Flow, action: &str, req: &mut Request) -> Result<(StatusCode, Value)> {
    let value = match action {
        "quiz" => flow.quiz(read_json_body(req).await?).await?,
        "submit" => flow.submit(read_json_body(req).await?).await?,
        "reuse" => flow.reuse(read_json_body(req).await?)?,
        "deep" => {
            return Ok((
                StatusCode::ACCEPTED,
                flow.deep(read_json_body(req).await?).await?,
            ));
        }
        _ => flow.explain(read_json_body(req).await?).await?,
    };
    Ok((StatusCode::OK, value))
}

pub(super) async fn dispatch(
    reader: &LibraryReader,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    if path == "/api/reading-record" || path == "/api/reading-record/concept" {
        return Some(respond(
            record(reader, req, path.ends_with("/concept")).await,
        ));
    }
    let (id, action) = path
        .strip_prefix("/api/reading-sessions/")?
        .split_once('/')?;
    if req.method() != Method::POST
        || !matches!(action, "quiz" | "submit" | "reuse" | "deep" | "explain")
    {
        return None;
    }
    let id = match SessionId::from_str(id) {
        Ok(id) => id,
        Err(error) => return Some(error_response(error)),
    };
    let flow = Flow {
        model: model_for(reader, req),
        owner: owner_from_request(req),
        reader: reader.clone(),
        id,
    };
    Some(respond(step(flow, action, req).await))
}
