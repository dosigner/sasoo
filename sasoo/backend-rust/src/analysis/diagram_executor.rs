//! Visualization & diagram generation executor wired to Gemini Decisions API
//! (`gemini-decision-1`) and Nano Banana 3 (`gemini-nano-banana-3` transparent
//! PNG / `svg_layering` / opaque raster).
use crate::{
    analysis::{
        decisions::{
            RenderModeChoice, VisualizationDecisionReport, interpret_visualization_decision,
            visualization_decision_spec,
        },
        graph::{
            InputCoverage, PhaseExecutor, ProviderGateway, RunContext, StageInput, StageOutput,
        },
        pricing::{price, rates_for_model},
        stage::{choice, python_dumps},
    },
    error::{Result, SasooError},
    providers::{
        gemini::{
            self, GeneratedImage, ImageBackground, ImageRequestSpec, ImageResponseFormatOptions,
            NANO_BANANA_3_MODEL,
        },
        types::{InputPart, ProviderInput, ProviderOutcome, RequestOutcome, UsageState},
    },
    types::{Json, LocalRequestId},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Requested rendering mode for a diagram or visualization target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualizationRenderMode {
    /// Use `gemini-decision-1` (`v1beta/decisions`) to pick `svg_layering`,
    /// `transparent`, or `opaque`.
    #[default]
    Auto,
    Opaque,
    Transparent,
    SvgLayering,
}

impl VisualizationRenderMode {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "opaque" | "default" | "png" => Ok(Self::Opaque),
            "transparent" | "transparent_png" => Ok(Self::Transparent),
            "svg" | "svg_layering" | "layered_svg" => Ok(Self::SvgLayering),
            other => Err(SasooError::InvalidInput(format!(
                "Unsupported visualization render_mode `{other}`"
            ))),
        }
    }
}

/// One diagram/illustration target to render with Nano Banana 3.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualizationTarget {
    pub id: i64,
    pub title: String,
    pub description: String,
    #[serde(default = "default_diagram_type")]
    pub diagram_type: String,
    #[serde(default = "default_style")]
    pub style: String,
    #[serde(default = "default_aspect_ratio")]
    pub aspect_ratio: String,
    #[serde(default = "default_image_size")]
    pub image_size: String,
    #[serde(default)]
    pub render_mode: VisualizationRenderMode,
}

fn default_diagram_type() -> String {
    "structure".into()
}
fn default_style() -> String {
    "default".into()
}
fn default_aspect_ratio() -> String {
    "3:2".into()
}
fn default_image_size() -> String {
    "1K".into()
}

/// Decoded, validated visualization output artifact and billing record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderedVisualization {
    pub id: i64,
    pub title: String,
    pub diagram_type: String,
    pub model_used: String,
    pub render_mode: String,
    pub image_path: Option<String>,
    pub image_url: Option<String>,
    pub svg_path: Option<String>,
    pub svg_url: Option<String>,
    pub width: u32,
    pub height: u32,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
    pub cost_usd: Option<f64>,
    pub decision: Option<VisualizationDecisionReport>,
    pub request_ids: Vec<LocalRequestId>,
}

/// Validate a PNG byte stream and extract `(width, height)` from its IHDR chunk.
pub fn validate_and_measure_png(bytes: &[u8]) -> Result<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != PNG_MAGIC {
        return Err(SasooError::Incomplete(
            "Generated image is not a valid PNG".into(),
        ));
    }
    if &bytes[12..16] != b"IHDR" {
        return Err(SasooError::Incomplete(
            "Generated PNG is missing IHDR header".into(),
        ));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return Err(SasooError::Incomplete(
            "Generated PNG has zero dimensions".into(),
        ));
    }
    Ok((width, height))
}

/// Validate an SVG payload returned by `svg_layering`.
pub fn validate_svg(bytes: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| SasooError::Incomplete("Generated SVG is not valid UTF-8".into()))?;
    let trimmed = text.trim();
    if !trimmed.contains("<svg") || !trimmed.contains("</svg>") {
        return Err(SasooError::Incomplete(
            "Generated SVG markup is incomplete".into(),
        ));
    }
    Ok(())
}

/// Safe filename stem (never emits path separators or leading dots).
pub fn safe_artifact_stem(title: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in title.trim().chars() {
        let keep = ch.is_ascii_alphanumeric() || ('\u{AC00}'..='\u{D7A3}').contains(&ch);
        if keep {
            out.push(ch);
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
        if out.chars().count() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "illustration".into()
    } else {
        trimmed.to_owned()
    }
}

/// Build the exact `gemini::ImageRequestSpec` for a target and resolved render mode.
pub fn build_nano_banana_spec(
    model: &str,
    effort: Option<String>,
    target: &VisualizationTarget,
    mode: RenderModeChoice,
) -> Result<ImageRequestSpec> {
    let prompt = format!(
        "Render a scientific illustration based on the following specification. \
         Do not include figure titles or captions inside the image.\n\n\
         Title: {}\nPurpose: {}\nStyle: {}\nDescription:\n{}",
        target.title, target.diagram_type, target.style, target.description
    );
    let mut spec = match mode {
        RenderModeChoice::TransparentPng => {
            let mut s = ImageRequestSpec::transparent_png(prompt);
            s.model = model.to_owned();
            if let Some(rf) = s.response_format.as_mut() {
                rf.aspect_ratio = Some(target.aspect_ratio.clone());
                rf.image_size = Some(target.image_size.clone());
            }
            s
        }
        RenderModeChoice::SvgLayering => {
            let mut s = ImageRequestSpec::svg_layering(prompt);
            s.model = model.to_owned();
            if let Some(rf) = s.response_format.as_mut() {
                rf.aspect_ratio = Some(target.aspect_ratio.clone());
                // `svg_layering` caps raster companion plates at 2K.
                let size = match target.image_size.as_str() {
                    "1K" | "2K" => target.image_size.clone(),
                    _ => "2K".into(),
                };
                rf.image_size = Some(size);
            }
            s
        }
        RenderModeChoice::OpaquePng => ImageRequestSpec {
            model: model.to_owned(),
            input: ProviderInput {
                parts: vec![InputPart::Text(prompt)],
            },
            instructions: None,
            thinking_level: None,
            previous_id: None,
            store: false,
            max_output_tokens: None,
            response_modalities: None,
            response_format: Some(ImageResponseFormatOptions {
                aspect_ratio: Some(target.aspect_ratio.clone()),
                image_size: Some(target.image_size.clone()),
                mime_type: Some("image/png".into()),
                delivery: None,
                background: if model == NANO_BANANA_3_MODEL {
                    Some(ImageBackground::Opaque)
                } else {
                    None
                },
            }),
            task: None,
        },
    };
    spec.thinking_level = effort;
    gemini::validate_thinking_level(&spec.model, spec.thinking_level.as_deref())?;
    Ok(spec)
}

pub type DecodedImages = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    u32,
    u32,
);

/// Decode, validate, and optionally persist PNG (+ companion SVG) outputs.
pub fn decode_and_persist_images(
    images: &[GeneratedImage],
    mode: RenderModeChoice,
    stem: &str,
    output_dir: Option<&Path>,
    url_prefix: Option<&str>,
) -> Result<DecodedImages> {
    let mut png_bytes: Option<Vec<u8>> = None;
    let mut svg_bytes: Option<Vec<u8>> = None;
    for img in images {
        let Some(data) = img.data.as_deref() else {
            continue;
        };
        let raw = B64.decode(data).map_err(|_| {
            SasooError::Incomplete("Generated image base64 payload is invalid".into())
        })?;
        if img.mime_type.eq_ignore_ascii_case("image/svg+xml") {
            validate_svg(&raw)?;
            svg_bytes = Some(raw);
        } else if img.mime_type.eq_ignore_ascii_case("image/png") {
            png_bytes = Some(raw);
        }
    }
    let png = png_bytes.ok_or_else(|| {
        SasooError::Incomplete("Gemini image interaction completed without a PNG payload".into())
    })?;
    let (width, height) = validate_and_measure_png(&png)?;
    if mode == RenderModeChoice::SvgLayering && svg_bytes.is_none() {
        return Err(SasooError::Incomplete(
            "Gemini svg_layering completed without a companion SVG payload".into(),
        ));
    }

    let (mut image_path, mut image_url, mut svg_path, mut svg_url) = (None, None, None, None);
    if let Some(dir) = output_dir {
        fs::create_dir_all(dir)?;
        let canonical_dir = dir.canonicalize()?;
        let png_name = format!("{stem}.png");
        let full_png = canonical_dir.join(&png_name);
        if full_png.parent() != Some(canonical_dir.as_path()) {
            return Err(SasooError::Forbidden(
                "Artifact path leaves output directory".into(),
            ));
        }
        fs::write(&full_png, &png)?;
        image_path = Some(full_png.to_string_lossy().into_owned());
        if let Some(prefix) = url_prefix {
            image_url = Some(format!("{}/{png_name}", prefix.trim_end_matches('/')));
        }
        if let Some(svg) = svg_bytes {
            let svg_name = format!("{stem}.svg");
            let full_svg = canonical_dir.join(&svg_name);
            if full_svg.parent() != Some(canonical_dir.as_path()) {
                return Err(SasooError::Forbidden(
                    "SVG artifact path leaves output directory".into(),
                ));
            }
            fs::write(&full_svg, &svg)?;
            svg_path = Some(full_svg.to_string_lossy().into_owned());
            if let Some(prefix) = url_prefix {
                svg_url = Some(format!("{}/{svg_name}", prefix.trim_end_matches('/')));
            }
        }
    }
    Ok((image_path, image_url, svg_path, svg_url, width, height))
}

/// Price a completed image `ProviderOutcome` with modality-aware rates (`$1.50/$7.50/$30.00`).
pub fn price_image_outcome(
    model: &str,
    outcome: &ProviderOutcome,
) -> Result<(Option<u64>, Option<u64>, Option<f64>)> {
    if outcome.terminal != RequestOutcome::Completed {
        return Err(SasooError::Incomplete(
            "Gemini image generation did not complete".into(),
        ));
    }
    match &outcome.usage {
        UsageState::Known(usage) => {
            let rates = rates_for_model(model, outcome.received_at, usage.tokens_in)?;
            let cost = price(usage, &rates, outcome.received_at)?;
            let usd = cost
                .to_string()
                .parse::<f64>()
                .map_err(|_| SasooError::Internal("Image price could not be represented".into()))?;
            Ok((Some(usage.tokens_in), Some(usage.tokens_out), Some(usd)))
        }
        UsageState::Unknown { .. } | UsageState::Conflicting { .. } => Ok((None, None, None)),
    }
}

/// Render a single `VisualizationTarget` via `ProviderGateway` (Decisions API + Nano Banana 3).
pub async fn render_target(
    gateway: &dyn ProviderGateway,
    model: &str,
    effort: Option<String>,
    target: &VisualizationTarget,
    output_dir: Option<&Path>,
    url_prefix: Option<&str>,
) -> Result<RenderedVisualization> {
    let mut request_ids = Vec::new();
    let (chosen_mode, decision) = match target.render_mode {
        VisualizationRenderMode::Auto => {
            let spec =
                visualization_decision_spec(&target.title, &target.description, &target.style);
            let (dec_id, dec_outcome) = gateway.call_decision(spec).await?;
            request_ids.push(dec_id);
            let report = interpret_visualization_decision(&dec_outcome, dec_outcome.received_at)?;
            (report.chosen_mode, Some(report))
        }
        VisualizationRenderMode::Opaque => (RenderModeChoice::OpaquePng, None),
        VisualizationRenderMode::Transparent => (RenderModeChoice::TransparentPng, None),
        VisualizationRenderMode::SvgLayering => (RenderModeChoice::SvgLayering, None),
    };

    let image_spec = build_nano_banana_spec(model, effort, target, chosen_mode)?;
    let (img_id, outcome, images) = gateway.call_image(image_spec).await?;
    request_ids.push(img_id);
    let (img_in, img_out, img_cost) = price_image_outcome(model, &outcome)?;
    let stem = format!("{}_{}", safe_artifact_stem(&target.title), target.id.max(0));
    let (image_path, image_url, svg_path, svg_url, width, height) =
        decode_and_persist_images(&images, chosen_mode, &stem, output_dir, url_prefix)?;

    let (tokens_in, tokens_out, cost_usd) = match (&decision, img_in, img_out, img_cost) {
        (Some(d), Some(ii), Some(io), Some(ic)) => match (d.tokens_in, d.tokens_out, d.cost_usd) {
            (Some(di), Some(do_), Some(dc)) => (Some(di + ii), Some(do_ + io), Some(dc + ic)),
            _ => (None, None, None),
        },
        (None, Some(ii), Some(io), Some(ic)) => (Some(ii), Some(io), Some(ic)),
        _ => (None, None, None),
    };

    Ok(RenderedVisualization {
        id: target.id,
        title: target.title.clone(),
        diagram_type: decision
            .as_ref()
            .map(|d| d.diagram_purpose.clone())
            .unwrap_or_else(|| target.diagram_type.clone()),
        model_used: model.to_owned(),
        render_mode: chosen_mode.as_str().to_owned(),
        image_path,
        image_url,
        svg_path,
        svg_url,
        width,
        height,
        tokens_in,
        tokens_out,
        cost_usd,
        decision,
        request_ids,
    })
}

/// Pipeline `PhaseExecutor` for `AnalysisPhase::Visualization`, wired to
/// `choice(ctx, "image")` (`gemini-nano-banana-3`) and optional Decisions API
/// render-mode selection.
pub struct VisualizationExecutor {
    pub targets: Vec<VisualizationTarget>,
    pub output_dir: Option<PathBuf>,
    pub url_prefix: Option<String>,
}

impl PhaseExecutor for VisualizationExecutor {
    fn run<'a>(
        &'a self,
        ctx: &'a RunContext,
        gateway: &'a dyn ProviderGateway,
        _input: &'a StageInput,
    ) -> crate::providers::transport::BoxFuture<'a, Result<StageOutput>> {
        Box::pin(async move {
            let image_choice = choice(ctx, "image")?;
            let mut items = Vec::with_capacity(self.targets.len());
            let mut request_ids = Vec::new();
            let mut total_in = 0u64;
            let mut total_out = 0u64;
            let mut total_cost = 0.0f64;
            let mut usage_complete = true;

            for target in &self.targets {
                let rendered = render_target(
                    gateway,
                    &image_choice.model,
                    image_choice.effort.clone(),
                    target,
                    self.output_dir.as_deref(),
                    self.url_prefix.as_deref(),
                )
                .await?;
                request_ids.extend(rendered.request_ids.iter().copied());
                match (rendered.tokens_in, rendered.tokens_out, rendered.cost_usd) {
                    (Some(i), Some(o), Some(c)) => {
                        total_in = total_in.saturating_add(i);
                        total_out = total_out.saturating_add(o);
                        total_cost += c;
                    }
                    _ => usage_complete = false,
                }
                items.push(json!({
                    "id": rendered.id,
                    "title": rendered.title,
                    "tool": "paperbanana",
                    "diagram_type": rendered.diagram_type,
                    "status": "completed",
                    "provider": "gemini",
                    "model_used": rendered.model_used,
                    "image_model": rendered.model_used,
                    "render_mode": rendered.render_mode,
                    "image_path": rendered.image_path,
                    "image_url": rendered.image_url,
                    "svg_path": rendered.svg_path,
                    "svg_url": rendered.svg_url,
                    "width": rendered.width,
                    "height": rendered.height,
                    "cost_usd": rendered.cost_usd,
                    "decision": rendered.decision,
                }));
            }

            let result_text = python_dumps(&json!({"items": items}), false);
            let payload: Json = json!({
                "phase": "visualization",
                "result": result_text,
                "model_used": image_choice.model,
                "tokens_in": if usage_complete { json!(total_in) } else { Json::Null },
                "tokens_out": if usage_complete { json!(total_out) } else { Json::Null },
                "cost_usd": if usage_complete { json!(total_cost) } else { Json::Null },
                "usage_complete": usage_complete,
            });
            Ok(StageOutput {
                payload,
                request_ids,
                coverage: InputCoverage::Full,
                artifact_refs: vec![],
                skip_reason: None,
            })
        })
    }
}
