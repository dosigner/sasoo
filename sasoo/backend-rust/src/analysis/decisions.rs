//! Calibrated Decisions API (`gemini-decision-1`) helpers for screening gates
//! and visualization render-mode selection.
use crate::{
    analysis::{
        graph::ProviderGateway,
        pricing::{price, standard_rates},
    },
    error::{Result, SasooError},
    providers::{
        gemini::{
            DECISION_MODEL, DecisionAnswer, DecisionOutcome, DecisionQuestion, DecisionRequestSpec,
            NoulCriteria,
        },
        types::{InputPart, ProviderInput, RequestOutcome, UsageState},
    },
    types::{Json, LocalRequestId},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Calibrated screening decision output produced by `gemini-decision-1`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreeningDecisionReport {
    pub model: String,
    pub domain: String,
    pub domain_confidence: f64,
    pub paper_type: String,
    pub paper_type_confidence: f64,
    pub recipe_applicable: bool,
    pub recipe_probability: f64,
    pub deep_dive_applicable: bool,
    pub deep_dive_probability: f64,
    pub is_experimental: bool,
    pub experimental_probability: f64,
    pub relevance_score: f64,
    pub complexity_score: f64,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
    pub cost_usd: Option<f64>,
}

/// Render mode chosen for Nano Banana 3 diagram generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderModeChoice {
    OpaquePng,
    TransparentPng,
    SvgLayering,
}

impl RenderModeChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpaquePng => "opaque",
            Self::TransparentPng => "transparent",
            Self::SvgLayering => "svg_layering",
        }
    }
}

/// Calibrated visualization render-mode decision produced by `gemini-decision-1`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualizationDecisionReport {
    pub model: String,
    pub diagram_purpose: String,
    pub purpose_confidence: f64,
    pub transparent_probability: f64,
    pub svg_layering_probability: f64,
    pub chosen_mode: RenderModeChoice,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
    pub cost_usd: Option<f64>,
}

/// Build a `v1beta` Decisions API request (`gemini-decision-1`) for paper
/// screening applicability, domain routing, paper type, and relevance/complexity.
pub fn screening_decision_spec(screening_input: &str) -> DecisionRequestSpec {
    let mut questions = BTreeMap::new();
    questions.insert(
        "domain".into(),
        DecisionQuestion::Choice {
            instructions: "Classify the primary scientific domain of this paper.".into(),
            criteria: BTreeMap::from([
                (
                    "optics".into(),
                    "Optics, photonics, lasers, or imaging physics".into(),
                ),
                (
                    "bio".into(),
                    "Biology, medicine, biochemistry, or life sciences".into(),
                ),
                (
                    "ai_ml".into(),
                    "Machine learning, AI, or computer vision/NLP".into(),
                ),
                (
                    "ee".into(),
                    "Electrical, RF, semiconductor, or circuit engineering".into(),
                ),
                (
                    "general".into(),
                    "Other scientific or engineering discipline".into(),
                ),
            ]),
        },
    );
    questions.insert(
        "paper_type".into(),
        DecisionQuestion::Choice {
            instructions: "Classify the publication type of this paper.".into(),
            criteria: BTreeMap::from([
                ("article".into(), "Full original research article".into()),
                (
                    "letter".into(),
                    "Short original letter or communication".into(),
                ),
                (
                    "review".into(),
                    "Review or survey paper summarizing prior work".into(),
                ),
            ]),
        },
    );
    questions.insert(
        "recipe_applicable".into(),
        DecisionQuestion::Noul {
            instructions:
                "Does the paper contain reproducible experimental, training, or design procedures?"
                    .into(),
            criteria: Some(NoulCriteria {
                true_description: Some(
                    "Concrete parameters, materials, equipment, or training steps are reported"
                        .into(),
                ),
                false_description: Some(
                    "Review, opinion, or abstract-only document without reproducible procedure"
                        .into(),
                ),
            }),
        },
    );
    questions.insert(
        "deep_dive_applicable".into(),
        DecisionQuestion::Noul {
            instructions: "Does the paper have substantive methods, evidence, and limitations for deep-dive critique?".into(),
            criteria: Some(NoulCriteria {
                true_description: Some("Substantive technical claims, methods, or analysis".into()),
                false_description: Some("Short editorial or metadata-only stub".into()),
            }),
        },
    );
    questions.insert(
        "is_experimental".into(),
        DecisionQuestion::Noul {
            instructions: "Does the paper report physical laboratory or empirical experiments?"
                .into(),
            criteria: Some(NoulCriteria {
                true_description: Some("Reports measurements or empirical experiments".into()),
                false_description: Some("Purely theoretical or survey paper".into()),
            }),
        },
    );
    questions.insert(
        "relevance".into(),
        DecisionQuestion::Score {
            instructions: "Rate research-paper substance on a 0..2 scale.".into(),
            criteria: vec![
                "No analyzable scientific content".into(),
                "Partial or narrow technical note".into(),
                "Complete scientific paper suitable for full analysis".into(),
            ],
        },
    );
    questions.insert(
        "complexity".into(),
        DecisionQuestion::Score {
            instructions: "Rate technical complexity on a 0..2 scale (0=low, 1=medium, 2=high)."
                .into(),
            criteria: vec![
                "Low complexity".into(),
                "Medium complexity".into(),
                "High multi-stage technical complexity".into(),
            ],
        },
    );
    DecisionRequestSpec {
        model: DECISION_MODEL.into(),
        input: ProviderInput {
            parts: vec![InputPart::Text(screening_input.to_owned())],
        },
        questions,
    }
}

/// Build a `v1beta` Decisions API request (`gemini-decision-1`) to select the
/// optimal Nano Banana 3 rendering mode (`svg_layering`, `transparent`, or `opaque`).
pub fn visualization_decision_spec(
    title: &str,
    description: &str,
    style: &str,
) -> DecisionRequestSpec {
    let prompt =
        format!("Diagram request:\nTitle: {title}\nStyle: {style}\nDescription:\n{description}");
    let mut questions = BTreeMap::new();
    questions.insert(
        "diagram_purpose".into(),
        DecisionQuestion::Choice {
            instructions: "Classify the primary visual purpose of this scientific illustration."
                .into(),
            criteria: BTreeMap::from([
                (
                    "structure".into(),
                    "System architecture, optical/experimental setup, or component layout".into(),
                ),
                (
                    "process".into(),
                    "Multi-step experimental or algorithmic workflow".into(),
                ),
                (
                    "comparison".into(),
                    "Baseline vs proposed visual comparison".into(),
                ),
            ]),
        },
    );
    questions.insert(
        "needs_svg_layering".into(),
        DecisionQuestion::Noul {
            instructions: "Should this diagram be generated as an editable layered SVG with crisp vector text and shapes?".into(),
            criteria: Some(NoulCriteria {
                true_description: Some("Schematic, block diagram, flowchart, or architecture with editable text labels and boxes".into()),
                false_description: Some("Photorealistic or textured artistic illustration best rendered as raster PNG".into()),
            }),
        },
    );
    questions.insert(
        "needs_transparent_background".into(),
        DecisionQuestion::Noul {
            instructions: "Should this raster illustration use a transparent alpha background for overlaying on slides or documents?".into(),
            criteria: Some(NoulCriteria {
                true_description: Some("Isolated apparatus, icon, molecule, or slide-overlay figure requesting transparent background".into()),
                false_description: Some("Full-bleed figure card or opaque canvas background".into()),
            }),
        },
    );
    DecisionRequestSpec {
        model: DECISION_MODEL.into(),
        input: ProviderInput {
            parts: vec![InputPart::Text(prompt)],
        },
        questions,
    }
}

fn decision_cost(
    outcome: &DecisionOutcome,
    at: i64,
) -> Result<(Option<u64>, Option<u64>, Option<f64>)> {
    match &outcome.usage {
        UsageState::Known(usage) => {
            let rates = standard_rates(DECISION_MODEL, at, usage.tokens_in)?;
            let cost = price(usage, &rates, at)?;
            let usd = cost.to_string().parse::<f64>().map_err(|_| {
                SasooError::Internal("Decision price could not be represented".into())
            })?;
            Ok((Some(usage.tokens_in), Some(usage.tokens_out), Some(usd)))
        }
        UsageState::Unknown { .. } | UsageState::Conflicting { .. } => Ok((None, None, None)),
    }
}

fn require_completed(outcome: &DecisionOutcome) -> Result<()> {
    if outcome.terminal != RequestOutcome::Completed {
        return Err(SasooError::Incomplete(
            "Gemini Decisions API did not complete".into(),
        ));
    }
    Ok(())
}

fn expect_choice(outcome: &DecisionOutcome, key: &str) -> Result<(String, f64)> {
    match outcome.answers.get(key) {
        Some(DecisionAnswer::Choice {
            choice, confidence, ..
        }) => Ok((choice.clone(), *confidence)),
        _ => Err(SasooError::Incomplete(format!(
            "Decision answer `{key}` is missing or not a choice"
        ))),
    }
}

fn expect_noul(outcome: &DecisionOutcome, key: &str) -> Result<f64> {
    match outcome.answers.get(key) {
        Some(DecisionAnswer::Noul { noul, .. }) => Ok(*noul),
        _ => Err(SasooError::Incomplete(format!(
            "Decision answer `{key}` is missing or not a noul probability"
        ))),
    }
}

fn expect_score(outcome: &DecisionOutcome, key: &str) -> Result<f64> {
    match outcome.answers.get(key) {
        Some(DecisionAnswer::Score { score, .. }) => Ok(*score),
        _ => Err(SasooError::Incomplete(format!(
            "Decision answer `{key}` is missing or not a score"
        ))),
    }
}

/// Interpret a completed `DecisionOutcome` into a typed `ScreeningDecisionReport`.
pub fn interpret_screening_decision(
    outcome: &DecisionOutcome,
    at: i64,
) -> Result<ScreeningDecisionReport> {
    require_completed(outcome)?;
    let (domain, domain_confidence) = expect_choice(outcome, "domain")?;
    let (paper_type, paper_type_confidence) = expect_choice(outcome, "paper_type")?;
    let recipe_probability = expect_noul(outcome, "recipe_applicable")?;
    let deep_dive_probability = expect_noul(outcome, "deep_dive_applicable")?;
    let experimental_probability = expect_noul(outcome, "is_experimental")?;
    let relevance_score = expect_score(outcome, "relevance")?;
    let complexity_score = expect_score(outcome, "complexity")?;
    let (tokens_in, tokens_out, cost_usd) = decision_cost(outcome, at)?;
    Ok(ScreeningDecisionReport {
        model: DECISION_MODEL.into(),
        domain,
        domain_confidence,
        paper_type,
        paper_type_confidence,
        recipe_applicable: recipe_probability >= 0.5,
        recipe_probability,
        deep_dive_applicable: deep_dive_probability >= 0.5,
        deep_dive_probability,
        is_experimental: experimental_probability >= 0.5,
        experimental_probability,
        relevance_score,
        complexity_score,
        tokens_in,
        tokens_out,
        cost_usd,
    })
}

/// Interpret a completed `DecisionOutcome` into a Nano Banana 3 render-mode choice.
pub fn interpret_visualization_decision(
    outcome: &DecisionOutcome,
    at: i64,
) -> Result<VisualizationDecisionReport> {
    require_completed(outcome)?;
    let (diagram_purpose, purpose_confidence) = expect_choice(outcome, "diagram_purpose")?;
    let svg_layering_probability = expect_noul(outcome, "needs_svg_layering")?;
    let transparent_probability = expect_noul(outcome, "needs_transparent_background")?;
    let chosen_mode = if svg_layering_probability >= 0.65 {
        RenderModeChoice::SvgLayering
    } else if transparent_probability >= 0.65 {
        RenderModeChoice::TransparentPng
    } else {
        RenderModeChoice::OpaquePng
    };
    let (tokens_in, tokens_out, cost_usd) = decision_cost(outcome, at)?;
    Ok(VisualizationDecisionReport {
        model: DECISION_MODEL.into(),
        diagram_purpose,
        purpose_confidence,
        transparent_probability,
        svg_layering_probability,
        chosen_mode,
        tokens_in,
        tokens_out,
        cost_usd,
    })
}

/// Execute screening decisions through a scoped `ProviderGateway`.
pub async fn evaluate_screening_decisions(
    gateway: &dyn ProviderGateway,
    screening_input: &str,
) -> Result<(LocalRequestId, ScreeningDecisionReport)> {
    let spec = screening_decision_spec(screening_input);
    let (id, outcome) = gateway.call_decision(spec).await?;
    let report = interpret_screening_decision(&outcome, outcome.received_at)?;
    Ok((id, report))
}

/// Execute visualization render-mode decisions through a scoped `ProviderGateway`.
pub async fn evaluate_visualization_decisions(
    gateway: &dyn ProviderGateway,
    title: &str,
    description: &str,
    style: &str,
) -> Result<(LocalRequestId, VisualizationDecisionReport)> {
    let spec = visualization_decision_spec(title, description, style);
    let (id, outcome) = gateway.call_decision(spec).await?;
    let report = interpret_visualization_decision(&outcome, outcome.received_at)?;
    Ok((id, report))
}

/// Serialize a `ScreeningDecisionReport` into JSON suitable for attaching as
/// sidecar evidence without mutating frozen screening fields.
pub fn decision_report_json<T: Serialize>(report: &T) -> Result<Json> {
    serde_json::to_value(report)
        .map_err(|e| SasooError::Internal(format!("Cannot encode decision report: {e}")))
}
