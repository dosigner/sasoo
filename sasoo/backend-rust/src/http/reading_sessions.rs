//! Production-integrated HTTP endpoints for Phase 0 local skim and reading sessions.
//!
//! Runs zero remote provider calls for `GET /api/papers/{id}/skim` and session creation,
//! resolves the active model strictly from persisted `Settings` via `model_registry.rs` (Q2: A),
//! assesses field familiarity against the researcher's `Profile` (Q1: B), and enforces
//! `request_id` idempotency, `expected_revision` optimistic concurrency (409), and owner isolation.

use std::{str::FromStr, sync::Arc};

use axum::{
    Json,
    body::to_bytes,
    extract::Request,
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{
    library::LibraryReader,
    settings::{parse_research_areas, parse_research_topics},
};
use crate::{
    analysis::{
        domain_registry::{
            BroadDomain, FamiliarityAssessment, LocalDomainHints, SubDomainProposal,
            assess_field_familiarity, infer_local_domain_hints,
        },
        model_registry::{
            ModelSettings, active_reading_model, display_name_for_model,
            model_settings_from_profile_key, provider_profile_key,
            resolve_effective_model_settings,
        },
        paper_profile::{
            AxisProposal, ContributionKind, EvidenceProfile, Methodology, PaperProfile,
            ProfileOverride, PublicationFormat, ResearchType, ScreenOutput, SourceIndex,
            apply_override, classify, enrich_source_index_from_artifacts, local_skim,
        },
        screening::screen_only_boundary,
        stage::legacy_paper_type_for_research_type,
    },
    error::{Result, SasooError},
    pdf::legacy_context::load_legacy_document,
    storage::{
        credentials::{CredentialManager, OsKeyStore, SecretState},
        db::{DbAccess, db_sql_error},
        migrations::ensure_reading_sessions_schema,
        reading_sessions::{
            Event, NewReadingSession, ReadingSession, SessionId, create_session, get_session,
            list_sessions_for_paper, save_override_json_idempotent, save_profile_json_idempotent,
            transition_idempotent,
        },
        settings::read_settings,
    },
    types::{PaperId, ProviderId},
};
use secrecy::ExposeSecret;

pub const READING_POLICY_VERSION: &str = "reading-policy-v1";
const DEFAULT_OWNER: &str = "local";
const MAX_BODY_BYTES: usize = 512 * 1024;

#[derive(Serialize)]
struct ActiveModelView {
    provider: String,
    model: String,
    display_name: String,
    profile_key: String,
    has_api_key: bool,
}

#[derive(Serialize)]
struct EffectiveClassificationView {
    research_type: ResearchType,
    publication_format: PublicationFormat,
    methodologies: Vec<Methodology>,
    broad_domain: BroadDomain,
    primary_sub_domain: String,
    secondary_sub_domains: Vec<String>,
    legacy_paper_type: &'static str,
    overridden: bool,
    plan_invalidated: bool,
    needs_resolve: bool,
    use_general_strategy: bool,
}

#[derive(Serialize)]
pub(super) struct ReadingSessionView {
    session: ReadingSession,
    active_model: ActiveModelView,
    source_index: SourceIndex,
    local_domain_hints: LocalDomainHints,
    familiarity: FamiliarityAssessment,
    paper_profile: Option<PaperProfile>,
    effective_classification: Option<EffectiveClassificationView>,
    screen_boundary: Option<crate::analysis::screening::ScreenOnlyBoundary>,
    #[serde(flatten)]
    pub(super) flow: super::reading_flow::FlowView,
}

#[derive(Serialize)]
struct PaperSkimView {
    paper_id: i64,
    document_revision: String,
    source_index: SourceIndex,
    local_domain_hints: LocalDomainHints,
    familiarity: FamiliarityAssessment,
    active_model: ActiveModelView,
    latest_session: Option<ReadingSessionView>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct CreateSessionBody {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    bootstrap_from_legacy_screening: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenSessionBody {
    request_id: String,
    expected_revision: u64,
    #[serde(default)]
    screen_output: Option<ScreenOutput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OverrideSessionBody {
    request_id: String,
    expected_revision: u64,
    #[serde(default)]
    research_type: Option<ResearchType>,
    #[serde(default)]
    publication_format: Option<PublicationFormat>,
    #[serde(default)]
    methodologies: Option<Vec<Methodology>>,
    #[serde(default)]
    primary_sub_domain: Option<String>,
    #[serde(default)]
    secondary_sub_domains: Option<Vec<String>>,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelSessionBody {
    request_id: String,
    expected_revision: u64,
}

pub(super) struct LoadedPaperSource {
    title: String,
    openalex_field: Option<String>,
    document_revision: String,
    pub(super) source_index: SourceIndex,
}

struct LoadedProfileContext {
    research_areas: Vec<String>,
    research_topics: Vec<String>,
    model_settings: ModelSettings,
    has_api_key: bool,
}

pub(super) fn error_response(error: SasooError) -> Response {
    let (status, message) = match error {
        SasooError::NotFound(m) => (StatusCode::NOT_FOUND, m),
        SasooError::Conflict(m) | SasooError::FenceLost(m) => (StatusCode::CONFLICT, m),
        SasooError::InvalidInput(m) => (StatusCode::UNPROCESSABLE_ENTITY, m),
        SasooError::Forbidden(m) => (StatusCode::FORBIDDEN, m),
        SasooError::BudgetBlocked(m) => (StatusCode::PAYMENT_REQUIRED, m),
        SasooError::CredentialUnavailable(m) => (StatusCode::BAD_REQUEST, m),
        SasooError::StorageBusy(m) | SasooError::Incomplete(m) | SasooError::Unsupported(m) => {
            (StatusCode::SERVICE_UNAVAILABLE, m)
        }
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Reading session request failed".into(),
        ),
    };
    (status, Json(json!({ "detail": message }))).into_response()
}

pub(super) fn owner_from_request(req: &Request) -> String {
    req.headers()
        .get("x-sasoo-owner")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(DEFAULT_OWNER)
        .to_owned()
}

fn active_model_view(settings: &ModelSettings, has_api_key: bool) -> Result<ActiveModelView> {
    let model = active_reading_model(settings)?;
    let profile_key = provider_profile_key(settings)?;
    let provider = match settings.ai_provider {
        ProviderId::Gemini => "gemini",
        ProviderId::OpenAi => "openai",
    };
    Ok(ActiveModelView {
        provider: provider.to_owned(),
        model: model.to_owned(),
        display_name: display_name_for_model(model).to_owned(),
        profile_key,
        has_api_key,
    })
}

fn load_profile_context(reader: &LibraryReader) -> Result<LoadedProfileContext> {
    let rows = read_settings(&reader.db)?;
    let credentials =
        CredentialManager::for_db(Arc::new(OsKeyStore), reader.db.clone(), &reader.root)
            .with_legacy_read_only(&reader.root);
    let model_settings = resolve_effective_model_settings(&rows, &credentials)?;
    let has_api_key = matches!(
        credentials.read_secret_state(model_settings.ai_provider),
        Ok(SecretState::Readable(secret)) if !secret.expose_secret().trim().is_empty()
    );
    let research_areas = rows
        .get("research_areas")
        .map(|raw| parse_research_areas(raw))
        .unwrap_or_default();
    let research_topics = rows
        .get("research_topics")
        .map(|raw| {
            parse_research_topics(raw)
                .into_iter()
                .flat_map(|t| std::iter::once(t.name).chain(t.keywords))
                .collect()
        })
        .unwrap_or_default();
    Ok(LoadedProfileContext {
        research_areas,
        research_topics,
        model_settings,
        has_api_key,
    })
}

fn split_legacy_pages(full_text: &str) -> Vec<String> {
    let trimmed = full_text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.contains("--- Page ") {
        let mut pages = Vec::new();
        let mut current = String::new();
        for line in trimmed.lines() {
            let line_trimmed = line.trim();
            if line_trimmed.starts_with("--- Page ") && line_trimmed.ends_with(" ---") {
                if !current.trim().is_empty() {
                    pages.push(std::mem::take(&mut current));
                }
                continue;
            }
            if !current.is_empty() {
                current.push('\n');
            }
            current.push_str(line);
        }
        if !current.trim().is_empty() {
            pages.push(current);
        }
        if !pages.is_empty() {
            return pages;
        }
    }
    vec![trimmed.to_owned()]
}

pub(super) fn load_paper_source(
    reader: &LibraryReader,
    paper_id: PaperId,
) -> Result<LoadedPaperSource> {
    let (title, folder_name, openalex_field, db_figure_captions, db_table_captions) =
        reader.db.blocking_call(move |conn| {
            let mut cols_stmt = conn
                .prepare("PRAGMA table_info(papers)")
                .map_err(db_sql_error)?;
            let cols: Vec<String> = cols_stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(db_sql_error)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db_sql_error)?;
            let has_openalex_field = cols.iter().any(|c| c == "openalex_field");
            let has_domain = cols.iter().any(|c| c == "domain");
            let field_expr = if has_openalex_field && has_domain {
                "COALESCE(NULLIF(trim(openalex_field), ''), NULLIF(trim(domain), ''))"
            } else if has_openalex_field {
                "NULLIF(trim(openalex_field), '')"
            } else if has_domain {
                "NULLIF(trim(domain), '')"
            } else {
                "NULL"
            };
            let sql = format!("SELECT title, folder_name, {field_expr} FROM papers WHERE id = ?1");
            let paper_row: Option<(String, String, Option<String>)> = conn
                .query_row(&sql, [paper_id.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .map_err(db_sql_error)?;
            let (title, folder_name, openalex_field) = paper_row
                .ok_or_else(|| SasooError::NotFound(format!("Paper {} not found.", paper_id.0)))?;

            let mut fig_captions = Vec::new();
            let has_figures: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='figures')",
                    [],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)?;
            if has_figures {
                let mut stmt = conn
                    .prepare(
                        "SELECT caption FROM figures WHERE paper_id = ?1 AND caption IS NOT NULL AND trim(caption) != '' ORDER BY id ASC",
                    )
                    .map_err(db_sql_error)?;
                fig_captions = stmt
                    .query_map([paper_id.0], |r| r.get::<_, String>(0))
                    .map_err(db_sql_error)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(db_sql_error)?;
            }

            let mut tab_captions = Vec::new();
            let has_tables: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='tables')",
                    [],
                    |r| r.get(0),
                )
                .map_err(db_sql_error)?;
            if has_tables {
                let mut stmt = conn
                    .prepare(
                        "SELECT caption FROM tables WHERE paper_id = ?1 AND caption IS NOT NULL AND trim(caption) != '' ORDER BY id ASC",
                    )
                    .map_err(db_sql_error)?;
                tab_captions = stmt
                    .query_map([paper_id.0], |r| r.get::<_, String>(0))
                    .map_err(db_sql_error)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(db_sql_error)?;
            }

            Ok((title, folder_name, openalex_field, fig_captions, tab_captions))
        })?;

    #[cfg(feature = "pdf-xberg-native")]
    if let Some(candidate) = &reader.native_pdf
        && super::pdf_candidate::is_native(candidate, paper_id)?
    {
        let (receipt, document) = candidate.load(paper_id, None)?;
        let pages = crate::pdf::artifacts::page_text(&document);
        let full_text = crate::pdf::artifacts::full_text(&pages);
        let mut source_index = local_skim(&full_text, &pages, None);

        let mut fig_captions = db_figure_captions;
        let mut tab_captions = db_table_captions;
        for block in &document.blocks {
            match &block.content {
                crate::pdf::BlockContent::Figure {
                    caption: Some(caption),
                    ..
                } => fig_captions.push(caption.clone()),
                crate::pdf::BlockContent::Table {
                    caption: Some(caption),
                    ..
                } => tab_captions.push(caption.clone()),
                _ => {}
            }
        }
        let ref_count = (!document.references.is_empty()).then_some(document.references.len());
        enrich_source_index_from_artifacts(
            &mut source_index,
            &fig_captions,
            &tab_captions,
            ref_count,
        );
        if source_index.title.is_none() && !title.trim().is_empty() {
            source_index.title = Some(title.clone());
        }
        return Ok(LoadedPaperSource {
            title,
            openalex_field,
            document_revision: format!("{}:{}", receipt.version, receipt.source_sha256),
            source_index,
        });
    }

    let row = Map::from_iter([("folder_name".into(), Value::String(folder_name))]);
    let legacy_doc = reader
        .paper_dir(&row)
        .ok()
        .and_then(|dir| load_legacy_document(&dir).ok())
        .and_then(|loaded| loaded.document);
    let full_text = legacy_doc
        .as_ref()
        .map(|doc| doc.full_text.as_str())
        .unwrap_or("");
    let pages = split_legacy_pages(full_text);
    let mut source_index = local_skim(full_text, &pages, None);
    enrich_source_index_from_artifacts(
        &mut source_index,
        &db_figure_captions,
        &db_table_captions,
        None,
    );
    if source_index.title.is_none() && !title.trim().is_empty() {
        source_index.title = Some(title.clone());
    }
    let rev_hash = format!("{:x}", Sha256::digest(full_text.as_bytes()));
    let short_rev = &rev_hash[..16];
    Ok(LoadedPaperSource {
        title,
        openalex_field,
        document_revision: format!("legacy:{short_rev}"),
        source_index,
    })
}

fn parse_effective_profile(session: &ReadingSession) -> Option<PaperProfile> {
    let mut profile: PaperProfile = session
        .profile_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())?;
    if let Some(raw_override) = session.override_json.as_deref() {
        if let Ok(overrides) = serde_json::from_str::<Vec<ProfileOverride>>(raw_override) {
            for item in overrides {
                profile = apply_override(&profile, item);
            }
        } else if let Ok(single) = serde_json::from_str::<ProfileOverride>(raw_override) {
            profile = apply_override(&profile, single);
        }
    }
    Some(profile)
}

fn build_effective_classification(profile: &PaperProfile) -> EffectiveClassificationView {
    let mut research_type = profile.research_type.value;
    let mut publication_format = profile.publication_format.value;
    let mut methodologies = profile.methodologies.value.clone();
    let mut primary_sub_domain = profile.domain_context.primary.clone();
    let mut secondary_sub_domains = profile.domain_context.secondary.clone();
    let overridden = !profile.overrides.is_empty();

    for ov in &profile.overrides {
        if let Some(rt) = ov.research_type {
            research_type = rt;
        }
        if let Some(fmt) = ov.publication_format {
            publication_format = fmt;
        }
        if let Some(ref methods) = ov.methodologies {
            methodologies = methods.clone();
        }
        if let Some(ref primary) = ov.primary_sub_domain {
            primary_sub_domain = primary.clone();
        }
        if let Some(ref secondary) = ov.secondary_sub_domains {
            secondary_sub_domains = secondary.clone();
        }
    }

    EffectiveClassificationView {
        research_type,
        publication_format,
        methodologies,
        broad_domain: profile.domain_context.broad_domain,
        primary_sub_domain,
        secondary_sub_domains,
        legacy_paper_type: legacy_paper_type_for_research_type(research_type, publication_format),
        overridden,
        plan_invalidated: profile.plan_invalidated,
        needs_resolve: profile.needs_resolve,
        use_general_strategy: profile.use_general_strategy,
    }
}

/// Rebuild the view after a flow step committed.
pub(super) fn session_view(reader: &LibraryReader, session: ReadingSession) -> Result<Value> {
    let paper = load_paper_source(reader, PaperId(session.paper_id))?;
    let profile_ctx = load_profile_context(reader)?;
    let mut view = build_session_view(session, &paper, &profile_ctx)?;
    view.flow = super::reading_flow::flow_view(reader, &view.session)?;
    serde_json::to_value(view)
        .map_err(|_| SasooError::Internal("Failed to serialize reading session view".into()))
}

fn build_session_view(
    session: ReadingSession,
    paper: &LoadedPaperSource,
    profile_ctx: &LoadedProfileContext,
) -> Result<ReadingSessionView> {
    let session_model_settings = model_settings_from_profile_key(&session.provider_profile)
        .unwrap_or_else(|_| profile_ctx.model_settings.clone());
    let active_model = active_model_view(&session_model_settings, profile_ctx.has_api_key)?;
    let local_domain_hints = infer_local_domain_hints(
        &paper.source_index.context_text(),
        paper.openalex_field.as_deref(),
    );
    let paper_profile = parse_effective_profile(&session);
    let effective_classification = paper_profile.as_ref().map(build_effective_classification);
    let screen_boundary = paper_profile.as_ref().map(screen_only_boundary);

    let (broad, subs) = if let Some(ref eff) = effective_classification {
        let mut all_subs = vec![eff.primary_sub_domain.clone()];
        all_subs.extend(eff.secondary_sub_domains.iter().cloned());
        (eff.broad_domain, all_subs)
    } else {
        (
            local_domain_hints.broad_domain,
            local_domain_hints.sub_domains.clone(),
        )
    };
    let familiarity = assess_field_familiarity(
        &profile_ctx.research_areas,
        &profile_ctx.research_topics,
        broad,
        &subs,
        &paper.source_index.context_text(),
    );

    Ok(ReadingSessionView {
        session,
        active_model,
        source_index: paper.source_index.clone(),
        local_domain_hints,
        familiarity,
        paper_profile,
        effective_classification,
        screen_boundary,
        flow: Default::default(),
    })
}

/// Derives a grounded Phase 0 `ScreenOutput` from an existing v1.4.0 `screening` result
/// stored in `analysis_results` or runtime artifacts, spending zero additional tokens.
fn bootstrap_screen_output_from_legacy(
    reader: &LibraryReader,
    paper_id: PaperId,
    paper: &LoadedPaperSource,
) -> Option<ScreenOutput> {
    let screening_json: Option<Value> = reader
        .runtime
        .as_ref()
        .and_then(|rt| rt.results(paper_id).ok())
        .map(|mut results| results["screening"].take())
        .filter(|v| v.is_object() && !v.as_object().unwrap().is_empty())
        .or_else(|| {
            reader
                .db
                .blocking_call(move |conn| {
                    let raw: Option<String> = conn
                        .query_row(
                            "SELECT result FROM analysis_results WHERE paper_id = ?1 AND phase = 'screening' ORDER BY created_at DESC, id DESC LIMIT 1",
                            [paper_id.0],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(db_sql_error)?;
                    Ok(raw.and_then(|text| serde_json::from_str::<Value>(&text).ok()))
                })
                .ok()
                .flatten()
        });

    let screening = screening_json?;
    let source_ids: Vec<String> = paper
        .source_index
        .excerpts
        .iter()
        .take(2)
        .map(|e| e.source_id.clone())
        .collect();
    if source_ids.is_empty() {
        return None;
    }

    let legacy_type = crate::analysis::stage::paper_type(&screening);
    let research_type_val = match legacy_type {
        "review" => ResearchType::Review,
        "article" | "letter" => ResearchType::Original,
        _ => ResearchType::Unknown,
    };
    let pub_format_val = match legacy_type {
        "letter" => PublicationFormat::Letter,
        _ => PublicationFormat::JournalArticle,
    };

    let mut methods = Vec::new();
    let method_text = screening["methodology"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    if method_text.contains("theor") || method_text.contains("analytic") {
        methods.push(Methodology::Theoretical);
    }
    if method_text.contains("exper") || screening["is_experimental"].as_bool() == Some(true) {
        methods.push(Methodology::Experimental);
    }
    if method_text.contains("comput")
        || method_text.contains("simulat")
        || method_text.contains("learning")
        || method_text.contains("neural")
    {
        methods.push(Methodology::Computational);
    }
    if research_type_val == ResearchType::Review
        || method_text.contains("review")
        || method_text.contains("survey")
    {
        methods.push(Methodology::Synthesis);
    }
    if methods.is_empty() {
        methods.push(Methodology::Experimental);
    }

    let hints = infer_local_domain_hints(
        &paper.source_index.context_text(),
        paper.openalex_field.as_deref(),
    );
    let primary_sub = hints.sub_domains.first().map(|id| SubDomainProposal {
        id: id.clone(),
        source_ids: source_ids.clone(),
    });
    let secondary_subs: Vec<SubDomainProposal> = hints
        .sub_domains
        .iter()
        .skip(1)
        .take(2)
        .map(|id| SubDomainProposal {
            id: id.clone(),
            source_ids: source_ids.clone(),
        })
        .collect();
    let raw_topics: Vec<String> = screening["key_topics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let summary = screening["summary"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(paper.title.as_str())
        .to_owned();

    Some(ScreenOutput {
        research_type: AxisProposal {
            value: research_type_val,
            confidence: Some(0.91),
            source_ids: source_ids.clone(),
            conflict: false,
        },
        publication_format: AxisProposal {
            value: pub_format_val,
            confidence: Some(0.78),
            source_ids: source_ids.clone(),
            conflict: false,
        },
        methodologies: AxisProposal {
            value: methods,
            confidence: Some(0.90),
            source_ids: source_ids.clone(),
            conflict: false,
        },
        contributions: vec![if research_type_val == ResearchType::Review {
            ContributionKind::Synthesis
        } else {
            ContributionKind::Method
        }],
        evidence: EvidenceProfile {
            theory: method_text.contains("theor"),
            simulation: method_text.contains("simulat") || method_text.contains("comput"),
            lab: screening["is_experimental"].as_bool() == Some(true),
            field: false,
            has_figures: !paper.source_index.figure_captions.is_empty(),
            has_tables: !paper.source_index.table_captions.is_empty(),
            has_equations: paper.source_index.context_text().contains('='),
            complexity: screening["complexity"].as_str().map(str::to_owned),
            reproducibility: None,
            rationale: "기존 1차 스크리닝 분석 결과와 로컬 문서 구조에서 정리한 분류예요.".into(),
            source_ids: source_ids.clone(),
        },
        prerequisites: Vec::new(),
        broad_domain: hints.broad_domain,
        primary_sub_domain: primary_sub,
        secondary_sub_domains: secondary_subs,
        raw_topics,
        summary,
        suggested_stages: vec!["core_analysis".into()],
        analysis_readiness: Some(if paper.source_index.coverage.text_deficient {
            "low".into()
        } else {
            "high".into()
        }),
        personal_interest: Some("unknown".into()),
        screen_only: true,
    })
}

pub(super) fn ensure_writable(reader: &LibraryReader) -> Result<()> {
    if reader.db.access() == DbAccess::ReadOnly {
        return Err(SasooError::Forbidden(
            "Reading session mutations require a writable library".into(),
        ));
    }
    ensure_reading_sessions_schema(&reader.db)
}

fn has_reading_sessions_table(reader: &LibraryReader) -> Result<bool> {
    reader.db.blocking_call(|conn| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reading_sessions')",
            [],
            |r| r.get(0),
        )
        .map_err(db_sql_error)
    })
}

fn parse_paper_id(raw: &str) -> Result<PaperId> {
    let id = raw
        .parse::<i64>()
        .map_err(|_| SasooError::InvalidInput("Invalid paper_id".into()))?;
    if id <= 0 {
        return Err(SasooError::InvalidInput("paper_id must be positive".into()));
    }
    Ok(PaperId(id))
}

pub(super) async fn read_json_body<T: for<'de> Deserialize<'de>>(req: &mut Request) -> Result<T> {
    let bytes = to_bytes(std::mem::take(req.body_mut()), MAX_BODY_BYTES)
        .await
        .map_err(|_| SasooError::InvalidInput("Request body could not be read".into()))?;
    if bytes.is_empty() {
        return serde_json::from_slice(b"{}")
            .map_err(|e| SasooError::InvalidInput(format!("Invalid JSON payload: {e}")));
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| SasooError::InvalidInput(format!("Invalid JSON payload: {e}")))
}

fn handle_get_skim(reader: &LibraryReader, paper_id: PaperId, owner: &str) -> Result<Value> {
    let paper = load_paper_source(reader, paper_id)?;
    let profile_ctx = load_profile_context(reader)?;
    let active_model = active_model_view(&profile_ctx.model_settings, profile_ctx.has_api_key)?;
    let local_domain_hints = infer_local_domain_hints(
        &paper.source_index.context_text(),
        paper.openalex_field.as_deref(),
    );

    let latest_session = if has_reading_sessions_table(reader)? {
        list_sessions_for_paper(&reader.db, paper_id.0, owner)?
            .into_iter()
            .find(|s| s.document_revision == paper.document_revision)
            .map(|session| {
                let mut view = build_session_view(session, &paper, &profile_ctx)?;
                view.flow = super::reading_flow::flow_view(reader, &view.session)?;
                Ok::<_, SasooError>(view)
            })
            .transpose()?
    } else {
        None
    };

    let familiarity = latest_session
        .as_ref()
        .map(|s| s.familiarity.clone())
        .unwrap_or_else(|| {
            assess_field_familiarity(
                &profile_ctx.research_areas,
                &profile_ctx.research_topics,
                local_domain_hints.broad_domain,
                &local_domain_hints.sub_domains,
                &paper.source_index.context_text(),
            )
        });

    serde_json::to_value(PaperSkimView {
        paper_id: paper_id.0,
        document_revision: paper.document_revision,
        source_index: paper.source_index,
        local_domain_hints,
        familiarity,
        active_model,
        latest_session,
    })
    .map_err(|_| SasooError::Internal("Failed to serialize paper skim view".into()))
}

fn handle_list_sessions(reader: &LibraryReader, paper_id: PaperId, owner: &str) -> Result<Value> {
    let paper = load_paper_source(reader, paper_id)?;
    let profile_ctx = load_profile_context(reader)?;
    let sessions = if has_reading_sessions_table(reader)? {
        list_sessions_for_paper(&reader.db, paper_id.0, owner)?
            .into_iter()
            .map(|s| build_session_view(s, &paper, &profile_ctx))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    Ok(json!({ "paper_id": paper_id.0, "sessions": sessions }))
}

fn handle_create_session(
    reader: &LibraryReader,
    paper_id: PaperId,
    owner: &str,
    body: CreateSessionBody,
) -> Result<(StatusCode, Value)> {
    ensure_writable(reader)?;
    let paper = load_paper_source(reader, paper_id)?;
    let profile_ctx = load_profile_context(reader)?;
    let profile_key = provider_profile_key(&profile_ctx.model_settings)?;

    if let Some(ref req_id) = body.request_id {
        let req_id = req_id.trim();
        if !req_id.is_empty() {
            let owner_owned = owner.to_owned();
            let req_owned = req_id.to_owned();
            let existing: Option<String> = reader.db.blocking_call(move |conn| {
                conn.query_row(
                    "SELECT session_id FROM reading_session_requests WHERE owner = ?1 AND request_id = ?2 AND action = 'create'",
                    rusqlite::params![owner_owned, req_owned],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_sql_error)
            })?;
            if let Some(existing_id) = existing {
                let sid = SessionId::from_str(&existing_id)?;
                let session = get_session(&reader.db, sid, owner)?;
                let view = build_session_view(session, &paper, &profile_ctx)?;
                let value = serde_json::to_value(view).map_err(|_| {
                    SasooError::Internal("Failed to serialize reading session view".into())
                })?;
                return Ok((StatusCode::OK, value));
            }
        }
    }

    let mut session = create_session(
        &reader.db,
        NewReadingSession {
            owner: owner.to_owned(),
            paper_id: paper_id.0,
            provider_profile: profile_key,
            policy_version: READING_POLICY_VERSION.to_owned(),
            document_revision: paper.document_revision.clone(),
        },
    )?;

    if let Some(ref req_id) = body.request_id {
        let req_id = req_id.trim();
        if !req_id.is_empty() {
            let owner_owned = owner.to_owned();
            let req_owned = req_id.to_owned();
            let sid_str = session.session_id.to_string();
            let payload = serde_json::to_string(&session).map_err(|_| {
                SasooError::Internal("Failed to serialize created reading session".into())
            })?;
            let now = session.created_at_ms;
            reader.db.blocking_call(move |conn| {
                conn.execute(
                    "INSERT OR IGNORE INTO reading_session_requests(owner, request_id, session_id, action, response_json, created_at_ms) VALUES (?1, ?2, ?3, 'create', ?4, ?5)",
                    rusqlite::params![owner_owned, req_owned, sid_str, payload, now],
                )
                .map_err(db_sql_error)?;
                Ok(())
            })?;
        }
    }

    if body.bootstrap_from_legacy_screening
        && let Some(raw_screen) = bootstrap_screen_output_from_legacy(reader, paper_id, &paper)
        && let Ok(classified) = classify(&paper.source_index, raw_screen)
        && let Ok(profile_json) = serde_json::to_string(&classified)
    {
        let boot_req = format!("bootstrap-legacy-{}", session.session_id);
        let outcome = save_profile_json_idempotent(
            &reader.db,
            session.session_id,
            owner,
            &boot_req,
            "screen",
            session.revision,
            &profile_json,
            true,
        )?;
        session = outcome.session;
    }

    let view = build_session_view(session, &paper, &profile_ctx)?;
    let value = serde_json::to_value(view)
        .map_err(|_| SasooError::Internal("Failed to serialize reading session view".into()))?;
    Ok((StatusCode::CREATED, value))
}

fn handle_get_session(reader: &LibraryReader, session_id: SessionId, owner: &str) -> Result<Value> {
    if !has_reading_sessions_table(reader)? {
        return Err(SasooError::NotFound(format!(
            "Reading session {session_id} not found"
        )));
    }
    let session = get_session(&reader.db, session_id, owner)?;
    let session = super::reading_flow::sync_core(reader, session)?;
    session_view(reader, session)
}

fn handle_screen_session(
    reader: &LibraryReader,
    session_id: SessionId,
    owner: &str,
    body: ScreenSessionBody,
) -> Result<Value> {
    ensure_writable(reader)?;
    let current = get_session(&reader.db, session_id, owner)?;
    let paper = load_paper_source(reader, PaperId(current.paper_id))?;
    let profile_ctx = load_profile_context(reader)?;

    let raw_screen = match body.screen_output {
        Some(raw) => raw,
        None => bootstrap_screen_output_from_legacy(reader, PaperId(current.paper_id), &paper)
            .ok_or_else(|| {
                SasooError::InvalidInput(
                    "screen_output is required when no prior screening analysis exists".into(),
                )
            })?,
    };
    let classified = classify(&paper.source_index, raw_screen)?;
    let profile_json = serde_json::to_string(&classified)
        .map_err(|_| SasooError::Internal("Failed to serialize PaperProfile".into()))?;

    let outcome = save_profile_json_idempotent(
        &reader.db,
        session_id,
        owner,
        &body.request_id,
        "screen",
        body.expected_revision,
        &profile_json,
        true,
    )?;
    let view = build_session_view(outcome.session, &paper, &profile_ctx)?;
    serde_json::to_value(view)
        .map_err(|_| SasooError::Internal("Failed to serialize reading session view".into()))
}

fn handle_override_session(
    reader: &LibraryReader,
    session_id: SessionId,
    owner: &str,
    body: OverrideSessionBody,
) -> Result<Value> {
    ensure_writable(reader)?;
    if body.research_type.is_none()
        && body.publication_format.is_none()
        && body.methodologies.is_none()
        && body.primary_sub_domain.is_none()
        && body.secondary_sub_domains.is_none()
    {
        return Err(SasooError::InvalidInput(
            "At least one classification override field is required".into(),
        ));
    }
    if let Some(ref subs) = body.secondary_sub_domains
        && subs.len() > 2
    {
        return Err(SasooError::InvalidInput(
            "secondary_sub_domains accepts at most 2 items".into(),
        ));
    }

    let current = get_session(&reader.db, session_id, owner)?;
    let paper = load_paper_source(reader, PaperId(current.paper_id))?;
    let profile_ctx = load_profile_context(reader)?;

    let mut overrides: Vec<ProfileOverride> = current
        .override_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    overrides.push(ProfileOverride {
        research_type: body.research_type,
        publication_format: body.publication_format,
        methodologies: body.methodologies,
        primary_sub_domain: body.primary_sub_domain,
        secondary_sub_domains: body.secondary_sub_domains,
        reason: if body.reason.trim().is_empty() {
            "사용자 분류 수정".into()
        } else {
            body.reason.trim().to_owned()
        },
        source: "user".into(),
    });
    let override_json = serde_json::to_string(&overrides)
        .map_err(|_| SasooError::Internal("Failed to serialize classification override".into()))?;

    let outcome = save_override_json_idempotent(
        &reader.db,
        session_id,
        owner,
        &body.request_id,
        body.expected_revision,
        &override_json,
    )?;
    let view = build_session_view(outcome.session, &paper, &profile_ctx)?;
    serde_json::to_value(view)
        .map_err(|_| SasooError::Internal("Failed to serialize reading session view".into()))
}

fn handle_cancel_session(
    reader: &LibraryReader,
    session_id: SessionId,
    owner: &str,
    body: CancelSessionBody,
) -> Result<Value> {
    ensure_writable(reader)?;
    let current = get_session(&reader.db, session_id, owner)?;
    let paper = load_paper_source(reader, PaperId(current.paper_id))?;
    let profile_ctx = load_profile_context(reader)?;
    let outcome = transition_idempotent(
        &reader.db,
        session_id,
        owner,
        &body.request_id,
        "cancel",
        body.expected_revision,
        Event::Cancel,
    )?;
    let view = build_session_view(outcome.session, &paper, &profile_ctx)?;
    serde_json::to_value(view)
        .map_err(|_| SasooError::Internal("Failed to serialize reading session view".into()))
}

pub(crate) async fn dispatch(
    reader: &LibraryReader,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    if let Some(response) = super::reading_flow::dispatch(reader, path, req).await {
        return Some(response);
    }
    // 1. /api/papers/{paper_id}/skim
    if let Some(rest) = path.strip_prefix("/api/papers/") {
        if let Some(id_raw) = rest.strip_suffix("/skim")
            && !id_raw.contains('/')
            && req.method() == Method::GET
        {
            let owner = owner_from_request(req);
            let paper_id = match parse_paper_id(id_raw) {
                Ok(id) => id,
                Err(err) => return Some(error_response(err)),
            };
            let reader = reader.clone();
            return Some(
                match tokio::task::spawn_blocking(move || {
                    handle_get_skim(&reader, paper_id, &owner)
                })
                .await
                {
                    Ok(Ok(value)) => Json(value).into_response(),
                    Ok(Err(err)) => error_response(err),
                    Err(_) => error_response(SasooError::Internal("Skim worker stopped".into())),
                },
            );
        }

        // 2. /api/papers/{paper_id}/reading-sessions
        if let Some(id_raw) = rest.strip_suffix("/reading-sessions")
            && !id_raw.contains('/')
        {
            let owner = owner_from_request(req);
            let paper_id = match parse_paper_id(id_raw) {
                Ok(id) => id,
                Err(err) => return Some(error_response(err)),
            };
            match *req.method() {
                Method::GET => {
                    let reader = reader.clone();
                    return Some(
                        match tokio::task::spawn_blocking(move || {
                            handle_list_sessions(&reader, paper_id, &owner)
                        })
                        .await
                        {
                            Ok(Ok(value)) => Json(value).into_response(),
                            Ok(Err(err)) => error_response(err),
                            Err(_) => error_response(SasooError::Internal(
                                "Reading session list worker stopped".into(),
                            )),
                        },
                    );
                }
                Method::POST => {
                    let body: CreateSessionBody = match read_json_body(req).await {
                        Ok(body) => body,
                        Err(err) => return Some(error_response(err)),
                    };
                    let reader = reader.clone();
                    return Some(
                        match tokio::task::spawn_blocking(move || {
                            handle_create_session(&reader, paper_id, &owner, body)
                        })
                        .await
                        {
                            Ok(Ok((status, value))) => (status, Json(value)).into_response(),
                            Ok(Err(err)) => error_response(err),
                            Err(_) => error_response(SasooError::Internal(
                                "Reading session create worker stopped".into(),
                            )),
                        },
                    );
                }
                _ => return None,
            }
        }
    }

    // 3. /api/reading-sessions/{session_id}[/{action}]
    if let Some(rest) = path.strip_prefix("/api/reading-sessions/") {
        let owner = owner_from_request(req);
        let (id_raw, action) = match rest.split_once('/') {
            Some((id, act)) => (id, Some(act)),
            None => (rest, None),
        };
        let session_id = match SessionId::from_str(id_raw) {
            Ok(id) => id,
            Err(err) => return Some(error_response(err)),
        };

        match (req.method().clone(), action) {
            (Method::GET, None) => {
                let reader = reader.clone();
                return Some(
                    match tokio::task::spawn_blocking(move || {
                        handle_get_session(&reader, session_id, &owner)
                    })
                    .await
                    {
                        Ok(Ok(value)) => Json(value).into_response(),
                        Ok(Err(err)) => error_response(err),
                        Err(_) => error_response(SasooError::Internal(
                            "Reading session reader stopped".into(),
                        )),
                    },
                );
            }
            (Method::POST, Some("screen")) => {
                let body: ScreenSessionBody = match read_json_body(req).await {
                    Ok(body) => body,
                    Err(err) => return Some(error_response(err)),
                };
                let reader = reader.clone();
                return Some(
                    match tokio::task::spawn_blocking(move || {
                        handle_screen_session(&reader, session_id, &owner, body)
                    })
                    .await
                    {
                        Ok(Ok(value)) => Json(value).into_response(),
                        Ok(Err(err)) => error_response(err),
                        Err(_) => error_response(SasooError::Internal(
                            "Reading session screen worker stopped".into(),
                        )),
                    },
                );
            }
            (Method::POST, Some("override")) => {
                let body: OverrideSessionBody = match read_json_body(req).await {
                    Ok(body) => body,
                    Err(err) => return Some(error_response(err)),
                };
                let reader = reader.clone();
                return Some(
                    match tokio::task::spawn_blocking(move || {
                        handle_override_session(&reader, session_id, &owner, body)
                    })
                    .await
                    {
                        Ok(Ok(value)) => Json(value).into_response(),
                        Ok(Err(err)) => error_response(err),
                        Err(_) => error_response(SasooError::Internal(
                            "Reading session override worker stopped".into(),
                        )),
                    },
                );
            }
            (Method::POST, Some("cancel")) => {
                let body: CancelSessionBody = match read_json_body(req).await {
                    Ok(body) => body,
                    Err(err) => return Some(error_response(err)),
                };
                let reader = reader.clone();
                return Some(
                    match tokio::task::spawn_blocking(move || {
                        handle_cancel_session(&reader, session_id, &owner, body)
                    })
                    .await
                    {
                        Ok(Ok(value)) => Json(value).into_response(),
                        Ok(Err(err)) => error_response(err),
                        Err(_) => error_response(SasooError::Internal(
                            "Reading session cancel worker stopped".into(),
                        )),
                    },
                );
            }
            _ => return None,
        }
    }

    None
}
