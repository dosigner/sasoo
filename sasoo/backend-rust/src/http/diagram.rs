//! HTTP diagram generation endpoints (`POST /api/analysis/{paper_id}/paperbanana`
//! and `POST /api/analysis/{paper_id}/visualizations/{viz_id}/regenerate`) wired
//! to Gemini Decisions API (`gemini-decision-1`) and Nano Banana 3
//! (`gemini-nano-banana-3` transparent PNG / `svg_layering` / opaque PNG) through
//! `LedgerGateway`.
use crate::{
    analysis::{
        decisions::{
            RenderModeChoice, VisualizationDecisionReport, interpret_visualization_decision,
            visualization_decision_spec,
        },
        model_registry::{ModelSettings, resolve_role},
        visualization::{
            VisualizationRenderMode, VisualizationTarget, build_nano_banana_spec,
            decode_and_persist_images, price_image_outcome, safe_artifact_stem,
        },
    },
    error::{Result, SasooError},
    providers::transport::Transport,
    runtime::{
        gateway::LedgerGateway,
        ledger::{Ledger, LiveBudget},
    },
    storage::{
        db::{Db, db_sql_error},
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
    http::Method,
    response::{IntoResponse, Response},
};
use rusqlite::OptionalExtension;
use secrecy::SecretString;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_DIAGRAM_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Deserialize)]
struct PaperBananaRequestBody {
    #[serde(default = "default_style")]
    style: String,
    #[serde(default = "default_language")]
    language: String,
    #[serde(default = "default_true")]
    include_figures: bool,
    #[serde(default = "default_true")]
    include_recipe: bool,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    render_mode: Option<String>,
    #[serde(default = "default_aspect_ratio")]
    aspect_ratio: String,
    #[serde(default = "default_image_size")]
    image_size: String,
}

#[derive(Debug, Default, Deserialize)]
struct RegenerateVisualizationBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    diagram_type: Option<String>,
    #[serde(default)]
    style: Option<String>,
    #[serde(default)]
    render_mode: Option<String>,
    #[serde(default)]
    aspect_ratio: Option<String>,
    #[serde(default)]
    image_size: Option<String>,
}

fn default_style() -> String {
    "default".into()
}
fn default_language() -> String {
    "ko".into()
}
fn default_true() -> bool {
    true
}
fn default_aspect_ratio() -> String {
    "3:2".into()
}
fn default_image_size() -> String {
    "1K".into()
}

/// Explicitly injected HTTP Diagram / Visualization generation service backed by
/// `LedgerGateway` (`call_decision_operation` + `call_image_operation`).
pub struct DiagramService {
    pub db: Db,
    pub library_root: PathBuf,
    pub ledger: Arc<Ledger>,
    pub transport: Arc<dyn Transport>,
    pub keys: HashMap<ProviderId, SecretString>,
    pub owner_id: String,
    pub worker_instance_id: Uuid,
    pub live_budget: Option<LiveBudget>,
}

impl DiagramService {
    fn load_paper(&self, paper_id: PaperId) -> Result<(String, String)> {
        let row: Option<(String, String)> = self.db.blocking_call(move |conn| {
            conn.query_row(
                "SELECT title, folder_name FROM papers WHERE id=?1",
                [paper_id.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_sql_error)
        })?;
        let (title, folder) = row
            .ok_or_else(|| SasooError::NotFound(format!("Paper {} not found.", paper_id.0)))?;
        let mut comps = Path::new(&folder).components();
        if !matches!(comps.next(), Some(Component::Normal(name)) if !name.to_string_lossy().starts_with('.'))
            || comps.next().is_some()
        {
            return Err(SasooError::Forbidden(
                "Paper folder name is outside the library boundary".into(),
            ));
        }
        Ok((title, folder))
    }

    fn gateway(&self, paper_id: PaperId) -> LedgerGateway {
        LedgerGateway {
            ledger: self.ledger.clone(),
            scope: CommitScope {
                paper_id,
                execution_id: ExecutionId(Uuid::nil()),
                attempt_id: AttemptId(Uuid::nil()),
                generation: Generation(0),
            },
            transport: self.transport.clone(),
            keys: self.keys.clone(),
            cancel: CancellationToken::new(),
            owner_id: self.owner_id.clone(),
            worker_instance_id: self.worker_instance_id,
            live_budget: self.live_budget.clone(),
        }
    }

    async fn render_operation(
        &self,
        paper_id: PaperId,
        target: &VisualizationTarget,
        output_dir: &Path,
        url_prefix: &str,
    ) -> Result<(
        String,
        RenderModeChoice,
        Option<VisualizationDecisionReport>,
        String,
        String,
        Option<String>,
        Option<String>,
        u32,
        u32,
        Option<f64>,
        Vec<String>,
    )> {
        let settings = ModelSettings::from_stored_rows(&read_settings(&self.db)?)?;
        let image_choice = resolve_role("image", &settings)?;
        if image_choice.provider != ProviderId::Gemini {
            return Err(SasooError::Unsupported(
                "Rust HTTP diagram generation currently supports Gemini image models only".into(),
            ));
        }
        if !self.keys.contains_key(&ProviderId::Gemini) {
            return Err(SasooError::CredentialUnavailable(
                "Gemini API key is unavailable".into(),
            ));
        }

        let op_scope = OperationScope {
            paper_id,
            operation_id: Uuid::new_v4(),
            paper_epoch: PaperEpoch(0),
            source_sha256: None,
            expected_versions: vec![],
            kind: OperationKind::Visualization,
        };
        let gateway = self.gateway(paper_id);
        let mut request_ids = Vec::new();

        let (chosen_mode, decision) = match target.render_mode {
            VisualizationRenderMode::Auto => {
                let dec_spec = visualization_decision_spec(
                    &target.title,
                    &target.description,
                    &target.style,
                );
                let (dec_id, dec_outcome) =
                    gateway.call_decision_operation(&op_scope, dec_spec).await?;
                request_ids.push(dec_id.0.to_string());
                let report =
                    interpret_visualization_decision(&dec_outcome, dec_outcome.received_at)?;
                (report.chosen_mode, Some(report))
            }
            VisualizationRenderMode::Opaque => (RenderModeChoice::OpaquePng, None),
            VisualizationRenderMode::Transparent => (RenderModeChoice::TransparentPng, None),
            VisualizationRenderMode::SvgLayering => (RenderModeChoice::SvgLayering, None),
        };

        let image_spec = build_nano_banana_spec(
            &image_choice.model,
            image_choice.effort.clone(),
            target,
            chosen_mode,
        )?;
        let (img_id, outcome, images) =
            gateway.call_image_operation(&op_scope, image_spec).await?;
        request_ids.push(img_id.0.to_string());

        let (_img_in, _img_out, img_cost) = price_image_outcome(&image_choice.model, &outcome)?;
        let total_cost = match (&decision, img_cost) {
            (Some(d), Some(ic)) => d.cost_usd.map(|dc| dc + ic),
            (None, Some(ic)) => Some(ic),
            _ => None,
        };

        let stem = format!("{}_{}", safe_artifact_stem(&target.title), target.id.max(0));
        let (image_path, image_url, svg_path, svg_url, width, height) =
            decode_and_persist_images(&images, chosen_mode, &stem, Some(output_dir), Some(url_prefix))?;
        let image_path = image_path
            .ok_or_else(|| SasooError::Internal("Persisted image path is missing".into()))?;
        let image_url = image_url
            .ok_or_else(|| SasooError::Internal("Persisted image URL is missing".into()))?;

        Ok((
            image_choice.model,
            chosen_mode,
            decision,
            image_path,
            image_url,
            svg_path,
            svg_url,
            width,
            height,
            total_cost,
            request_ids,
        ))
    }

    /// Handle `POST /api/analysis/{paper_id}/paperbanana`.
    pub async fn generate_paperbanana(
        &self,
        paper_id: PaperId,
        body_bytes: &[u8],
    ) -> Result<Value> {
        let req: PaperBananaRequestBody = serde_json::from_slice(body_bytes)
            .map_err(|_| SasooError::InvalidInput("Invalid PaperBanana request JSON".into()))?;
        let (paper_title, folder) = self.load_paper(paper_id)?;
        let render_mode = match req.render_mode.as_deref() {
            Some(raw) => VisualizationRenderMode::parse(raw)?,
            None => VisualizationRenderMode::Auto,
        };
        let description = req.description.unwrap_or_else(|| {
            format!(
                "Visual summary for \"{paper_title}\" (language={}, include_figures={}, include_recipe={})",
                req.language, req.include_figures, req.include_recipe
            )
        });
        let target = VisualizationTarget {
            id: paper_id.0,
            title: req.title.unwrap_or_else(|| paper_title.clone()),
            description,
            diagram_type: "structure".into(),
            style: req.style,
            aspect_ratio: req.aspect_ratio,
            image_size: req.image_size,
            render_mode,
        };
        let output_dir = self.library_root.join(&folder).join("paperbanana");
        let url_prefix = format!("/static/library/{folder}/paperbanana");
        let (
            model_used,
            chosen_mode,
            decision,
            image_path,
            image_url,
            svg_path,
            svg_url,
            width,
            height,
            cost_usd,
            request_ids,
        ) = self
            .render_operation(paper_id, &target, &output_dir, &url_prefix)
            .await?;

        Ok(json!({
            "paper_id": paper_id.0,
            "image_path": image_path,
            "image_url": image_url,
            "width": width,
            "height": height,
            "model_used": model_used,
            "render_mode": chosen_mode.as_str(),
            "svg_path": svg_path,
            "svg_url": svg_url,
            "cost_usd": cost_usd,
            "decision": decision,
            "request_ids": request_ids,
        }))
    }

    /// Handle `POST /api/analysis/{paper_id}/visualizations/{viz_id}/regenerate`.
    pub async fn regenerate_visualization(
        &self,
        paper_id: PaperId,
        viz_id: i64,
        body_bytes: &[u8],
    ) -> Result<Value> {
        let req: RegenerateVisualizationBody = if body_bytes.is_empty() {
            RegenerateVisualizationBody::default()
        } else {
            serde_json::from_slice(body_bytes).map_err(|_| {
                SasooError::InvalidInput("Invalid visualization regenerate request JSON".into())
            })?
        };
        let (paper_title, folder) = self.load_paper(paper_id)?;
        let render_mode = match req.render_mode.as_deref() {
            Some(raw) => VisualizationRenderMode::parse(raw)?,
            None => VisualizationRenderMode::Auto,
        };
        let title = req
            .title
            .unwrap_or_else(|| format!("{paper_title} Figure {viz_id}"));
        let description = req
            .description
            .unwrap_or_else(|| format!("Regenerated schematic diagram for {title}"));
        let diagram_type = req.diagram_type.unwrap_or_else(|| "structure".into());
        let target = VisualizationTarget {
            id: viz_id,
            title: title.clone(),
            description: description.clone(),
            diagram_type: diagram_type.clone(),
            style: req.style.unwrap_or_else(default_style),
            aspect_ratio: req.aspect_ratio.unwrap_or_else(default_aspect_ratio),
            image_size: req.image_size.unwrap_or_else(default_image_size),
            render_mode,
        };
        let output_dir = self.library_root.join(&folder).join("visualizations");
        let url_prefix = format!("/static/library/{folder}/visualizations");
        let (
            model_used,
            chosen_mode,
            decision,
            image_path,
            image_url,
            svg_path,
            svg_url,
            width,
            height,
            cost_usd,
            request_ids,
        ) = self
            .render_operation(paper_id, &target, &output_dir, &url_prefix)
            .await?;

        Ok(json!({
            "id": viz_id,
            "title": title,
            "description": description,
            "tool": "paperbanana",
            "diagram_type": decision.as_ref().map(|d| d.diagram_purpose.as_str()).unwrap_or(&diagram_type),
            "status": "completed",
            "provider": "gemini",
            "model_used": model_used,
            "image_model": model_used,
            "render_mode": chosen_mode.as_str(),
            "image_path": image_path,
            "image_url": image_url,
            "svg_path": svg_path,
            "svg_url": svg_url,
            "width": width,
            "height": height,
            "cost_usd": cost_usd,
            "decision": decision,
            "request_ids": request_ids,
        }))
    }
}

pub(crate) async fn dispatch(
    service: Arc<DiagramService>,
    path: &str,
    req: &mut Request,
) -> Option<Response> {
    if req.method() != Method::POST {
        return None;
    }
    let rest = path.strip_prefix("/api/analysis/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    let paper_id = match parts.first().and_then(|s| s.parse::<i64>().ok()) {
        Some(id) if id > 0 => PaperId(id),
        _ => return None,
    };
    let result = match parts.as_slice() {
        [_, "paperbanana"] => {
            let body = std::mem::replace(req.body_mut(), Body::empty());
            let bytes = match to_bytes(body, MAX_DIAGRAM_BODY_BYTES).await {
                Ok(b) => b,
                Err(_) => {
                    return Some(super::analysis::error_response(SasooError::InvalidInput(
                        "Invalid PaperBanana request size".into(),
                    )));
                }
            };
            service
                .generate_paperbanana(paper_id, &bytes)
                .await
                .map(|v| Json(v).into_response())
        }
        [_, "visualizations", viz_str, "regenerate"] => {
            let viz_id = match viz_str.parse::<i64>() {
                Ok(v) if v > 0 => v,
                _ => {
                    return Some(super::analysis::error_response(SasooError::InvalidInput(
                        "Invalid visualization ID".into(),
                    )));
                }
            };
            let body = std::mem::replace(req.body_mut(), Body::empty());
            let bytes = match to_bytes(body, MAX_DIAGRAM_BODY_BYTES).await {
                Ok(b) => b,
                Err(_) => {
                    return Some(super::analysis::error_response(SasooError::InvalidInput(
                        "Invalid visualization regenerate request size".into(),
                    )));
                }
            };
            service
                .regenerate_visualization(paper_id, viz_id, &bytes)
                .await
                .map(|v| Json(v).into_response())
        }
        _ => return None,
    };
    Some(result.unwrap_or_else(super::analysis::error_response))
}
