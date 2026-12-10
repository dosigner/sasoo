//! Reconstruct the inputs of a sequential replay or validated PDF analysis.
use crate::{
    analysis::{
        config::ConfigSnapshot, document_context::build_document_context_from_text,
        graph::AnalysisPhase, visual::VisualSnapshot,
    },
    error::{Result, SasooError},
    types::{Hash256, Json, ProviderId, VersionId},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

fn phase_name(phase: AnalysisPhase) -> &'static str {
    use AnalysisPhase::*;
    match phase {
        Screening => "screening",
        Citation => "citation",
        Visual => "visual",
        Recipe => "recipe",
        DeepDive => "deep_dive",
        ReviewMap => "review_map",
        Synthesis => "synthesis",
        Visualization => "visualization",
    }
}

/// `stages` are the already validated stored rows and their input hashes.
/// Replay and live PDF runs share the sequential stage ordering.
pub fn verify_core_inputs(
    full_text: &str,
    config: &ConfigSnapshot,
    visual: &VisualSnapshot,
    visual_sha256: Option<Hash256>,
    source_hash: &str,
    stages: &HashMap<AnalysisPhase, (VersionId, Json, String)>,
) -> Result<()> {
    use AnalysisPhase::*;
    let invalid = || SasooError::Incomplete("Stage input identity differs".into());
    let frozen = config.snapshot();
    if full_text.trim().is_empty()
        || (visual_sha256.is_some() != (frozen.limits.get("synthetic_pdf_input") == Some(&1)))
        || frozen.provider_roles.is_empty()
        || frozen
            .provider_roles
            .values()
            .any(|p| *p != ProviderId::OpenAi)
        || !frozen.provider_roles.contains_key("visual")
        || !frozen.provider_roles.contains_key("deep_dive")
        || (visual_sha256.is_some()
            && visual.contract.get("visual_state").and_then(Json::as_str) != Some("ready"))
    {
        return Err(invalid());
    }
    let single_attempt = match frozen.limits.get("single_attempt").copied().unwrap_or(0) {
        0 => false,
        1 => true,
        _ => return Err(invalid()),
    };
    let end = match (
        stages.contains_key(&Synthesis),
        stages.contains_key(&ReviewMap),
    ) {
        (true, false) => Synthesis,
        (false, true) => ReviewMap,
        _ => return Err(invalid()),
    };
    let mut phases = vec![Screening, Citation, Visual, Recipe, DeepDive, end];
    if end == Synthesis && crate::analysis::visualization::enabled(config) {
        let (_, row, _) = stages.get(&Visualization).ok_or_else(invalid)?;
        let (_, recipe, _) = stages.get(&Recipe).ok_or_else(invalid)?;
        let (_, deep, _) = stages.get(&DeepDive).ok_or_else(invalid)?;
        let mut expected = crate::analysis::visualization::plan(
            recipe,
            deep,
            crate::analysis::visualization::html_enabled(config),
        )?;
        let actual = row["result"]
            .as_str()
            .and_then(|text| serde_json::from_str::<Json>(text).ok())
            .ok_or_else(invalid)?;
        if !crate::analysis::visualization::matches_execution(
            config,
            &mut expected,
            &actual,
            full_text,
        )? {
            return Err(invalid());
        }
        phases.push(Visualization);
    }
    if stages.len() != phases.len() {
        return Err(invalid());
    }
    let doc = if visual_sha256.is_some() {
        build_document_context_from_text(full_text, None, "synthetic-text")
    } else {
        let pdf = &frozen.pdf_identity;
        let options: String = pdf
            .options_hash
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        build_document_context_from_text(
            full_text,
            Some(
                json!({"pdf_sha256":source_hash,"text_sha256":format!("{:x}",Sha256::digest(full_text.as_bytes())),"options_sha256":options}),
            ),
            &format!("{}@{}", pdf.engine, pdf.engine_revision),
        )
    };
    let mut prior: Vec<Json> = Vec::new();
    for phase in phases {
        let (version_id, payload, recorded_hash) = stages.get(&phase).ok_or_else(invalid)?;
        let visual_input = (phase == Visual).then(|| {
            json!({
                "contract": visual.contract,
                "figures": visual.figures,
                "tables": visual.tables,
            })
        });
        // Visualization and synthesis consume the same pre-synthesis results.
        let inputs = if phase == Visualization {
            &prior[..prior.len() - 1]
        } else {
            &prior
        };
        let input = json!({
            "phase": phase_name(phase), "doc": doc,
            "config_sha256": config.sha256(), "prior": inputs,
            "visual": visual_input, "visual_fixture_sha256": visual_sha256,
            "single_attempt": single_attempt,
        });
        let bytes = serde_json::to_vec(&input).map_err(|_| invalid())?;
        let actual = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        if actual != *recorded_hash {
            return Err(invalid());
        }
        prior.push(json!({
            "phase": phase_name(phase), "version_id": version_id, "payload": payload,
            "remote_id": payload.get("interaction_id").and_then(Json::as_str),
            "in_chain": matches!(phase, Visual | Recipe | DeepDive),
        }));
    }
    Ok(())
}
