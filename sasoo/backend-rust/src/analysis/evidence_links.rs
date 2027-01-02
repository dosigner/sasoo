//! Evidence anchor verification against the local `SourceIndex`.
//!
//! Separates physical anchor verification (`location_verified`) from claim support
//! assessment (`claim_validity`), holds malformed JSON or mismatched references
//! before publication, and computes deterministic display fallbacks
//! (`Coordinate` -> `PhysicalPage(page)` -> `Unverified` / `"미확인"`).

use crate::analysis::paper_profile::SourceIndex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::LazyLock;

pub const UNVERIFIED_FALLBACK_LABEL: &str = "미확인";

/// Reference to a physical location or indexed evidence anchor in the paper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceAnchorRef {
    pub page: Option<u32>,
    pub figure_id: Option<String>,
    pub table_id: Option<String>,
    pub excerpt_id: Option<String>,
    pub bbox: Option<[f64; 4]>,
}

/// Model-proposed claim with its raw JSON validity flag and proposed anchors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimRecord {
    pub claim_id: String,
    pub statement: String,
    pub anchors: Vec<EvidenceAnchorRef>,
    pub raw_json_valid: bool,
}

/// Deterministic fallback hierarchy for rendering an anchor link in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorDisplayFallback {
    Coordinate,
    PhysicalPage(u32),
    Unverified,
}

impl AnchorDisplayFallback {
    pub fn display_label(&self) -> String {
        match self {
            Self::Coordinate => "coordinate".to_owned(),
            Self::PhysicalPage(page) => format!("p.{page}"),
            Self::Unverified => UNVERIFIED_FALLBACK_LABEL.to_owned(),
        }
    }

    pub const fn unverified_label() -> &'static str {
        UNVERIFIED_FALLBACK_LABEL
    }
}

/// Scientific support status of a claim, tracked independently from `location_verified`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimValidity {
    Supported,
    Partial,
    Unverified,
    Held { reason: String },
}

/// Verification result for a single claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedClaim {
    pub claim_id: String,
    pub location_verified: bool,
    pub claim_validity: ClaimValidity,
    pub display_fallback: AnchorDisplayFallback,
    pub mismatched_refs: Vec<String>,
}

/// Aggregated evidence verification report partitioning publishable vs held claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceVerificationReport {
    pub claims: Vec<VerifiedClaim>,
    pub published_ids: Vec<String>,
    pub held_ids: Vec<String>,
}

static FIG_LABEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^fig(?:ure)?\.?\s*(\d+[a-z]?)\b").unwrap());
static TABLE_LABEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^table\s*(\d+|[ivx]+)\b").unwrap());

fn normalize_figure_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let stripped = trimmed
        .strip_prefix("src:fig:")
        .or_else(|| trimmed.strip_prefix("figure"))
        .or_else(|| trimmed.strip_prefix("fig."))
        .or_else(|| trimmed.strip_prefix("fig"))
        .unwrap_or(&trimmed);
    stripped
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn normalize_table_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let stripped = trimmed
        .strip_prefix("src:tab:")
        .or_else(|| trimmed.strip_prefix("table"))
        .or_else(|| trimmed.strip_prefix("tab."))
        .or_else(|| trimmed.strip_prefix("tab"))
        .unwrap_or(&trimmed);
    stripped
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn valid_bbox(bbox: [f64; 4]) -> bool {
    bbox.iter().all(|v| v.is_finite() && *v >= 0.0) && bbox[2] > bbox[0] && bbox[3] > bbox[1]
}

fn is_stopword(token: &str) -> bool {
    matches!(
        token,
        "the"
            | "and"
            | "for"
            | "with"
            | "that"
            | "this"
            | "from"
            | "into"
            | "are"
            | "was"
            | "were"
            | "have"
            | "has"
            | "not"
            | "but"
            | "can"
            | "its"
            | "our"
            | "their"
            | "they"
            | "show"
            | "shows"
            | "using"
            | "used"
            | "paper"
            | "study"
    )
}

fn content_tokens(text: &str) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            let is_numeric = current.chars().any(|c| c.is_ascii_digit());
            if (current.chars().count() >= 3 || is_numeric) && !is_stopword(&current) {
                tokens.insert(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if !current.is_empty() {
        let is_numeric = current.chars().any(|c| c.is_ascii_digit());
        if (current.chars().count() >= 3 || is_numeric) && !is_stopword(&current) {
            tokens.insert(current);
        }
    }
    tokens
}

struct IndexedCaptions<'a> {
    figure_map: Vec<(String, &'a str)>,
    table_map: Vec<(String, &'a str)>,
}

impl<'a> IndexedCaptions<'a> {
    fn from_index(index: &'a SourceIndex) -> Self {
        let mut figure_map = Vec::new();
        for (idx, cap) in index.figure_captions.iter().enumerate() {
            let ordinal = (idx + 1).to_string();
            figure_map.push((ordinal, cap.as_str()));
            if let Some(caps) = FIG_LABEL_RE.captures(cap.trim())
                && let Some(label) = caps.get(1)
            {
                let norm = normalize_figure_id(label.as_str());
                if !norm.is_empty() {
                    figure_map.push((norm, cap.as_str()));
                }
            }
        }
        let mut table_map = Vec::new();
        for (idx, cap) in index.table_captions.iter().enumerate() {
            let ordinal = (idx + 1).to_string();
            table_map.push((ordinal, cap.as_str()));
            if let Some(caps) = TABLE_LABEL_RE.captures(cap.trim())
                && let Some(label) = caps.get(1)
            {
                let norm = normalize_table_id(label.as_str());
                if !norm.is_empty() {
                    table_map.push((norm, cap.as_str()));
                }
            }
        }
        Self {
            figure_map,
            table_map,
        }
    }

    fn find_figure(&self, raw_id: &str) -> Option<&'a str> {
        let norm = normalize_figure_id(raw_id);
        if norm.is_empty() {
            return None;
        }
        self.figure_map
            .iter()
            .find(|(key, _)| key == &norm)
            .map(|(_, cap)| *cap)
    }

    fn find_table(&self, raw_id: &str) -> Option<&'a str> {
        let norm = normalize_table_id(raw_id);
        if norm.is_empty() {
            return None;
        }
        self.table_map
            .iter()
            .find(|(key, _)| key == &norm)
            .map(|(_, cap)| *cap)
    }
}

/// Cross-checks every claim's anchors against `SourceIndex`, separates physical
/// location verification from claim support, and holds malformed or mismatched claims.
pub fn verify_evidence(index: &SourceIndex, claims: &[ClaimRecord]) -> EvidenceVerificationReport {
    let captions = IndexedCaptions::from_index(index);
    let total_pages = index.coverage.total_pages;

    let mut verified_claims = Vec::with_capacity(claims.len());
    let mut published_ids = Vec::new();
    let mut held_ids = Vec::new();

    for claim in claims {
        if !claim.raw_json_valid {
            held_ids.push(claim.claim_id.clone());
            verified_claims.push(VerifiedClaim {
                claim_id: claim.claim_id.clone(),
                location_verified: false,
                claim_validity: ClaimValidity::Held {
                    reason: "invalid_raw_json".to_owned(),
                },
                display_fallback: AnchorDisplayFallback::Unverified,
                mismatched_refs: vec!["raw_json:invalid".to_owned()],
            });
            continue;
        }

        let mut mismatched_refs = Vec::new();
        let mut has_any_ref = false;
        let mut evidence_texts: Vec<&str> = Vec::new();
        let mut best_coordinate = false;
        let mut best_page: Option<u32> = None;

        for anchor in &claim.anchors {
            let anchor_has_ref = anchor.page.is_some()
                || anchor.figure_id.is_some()
                || anchor.table_id.is_some()
                || anchor.excerpt_id.is_some();
            if anchor_has_ref {
                has_any_ref = true;
            }

            let mut anchor_page_ok: Option<u32> = None;
            if let Some(page) = anchor.page {
                if total_pages > 0 && (1..=total_pages).contains(&page) {
                    anchor_page_ok = Some(page);
                } else {
                    mismatched_refs.push(format!("page:{page}"));
                }
            }

            let mut excerpt_page: Option<u32> = None;
            if let Some(excerpt_id) = &anchor.excerpt_id {
                match index.find_excerpt(excerpt_id) {
                    Some(excerpt) => {
                        evidence_texts.push(excerpt.text.as_str());
                        excerpt_page = excerpt.page;
                        if let (Some(claimed_page), Some(actual_page)) =
                            (anchor_page_ok, excerpt.page)
                            && claimed_page != actual_page
                        {
                            mismatched_refs.push(format!(
                                "excerpt_page_mismatch:{excerpt_id}:expected_{actual_page}_got_{claimed_page}"
                            ));
                        }
                    }
                    None => {
                        mismatched_refs.push(format!("excerpt_id:{excerpt_id}"));
                    }
                }
            }

            if let Some(figure_id) = &anchor.figure_id {
                match captions.find_figure(figure_id) {
                    Some(cap) => evidence_texts.push(cap),
                    None => mismatched_refs.push(format!("figure_id:{figure_id}")),
                }
            }

            if let Some(table_id) = &anchor.table_id {
                match captions.find_table(table_id) {
                    Some(cap) => evidence_texts.push(cap),
                    None => mismatched_refs.push(format!("table_id:{table_id}")),
                }
            }

            let mut bbox_ok = false;
            if let Some(bbox) = anchor.bbox {
                if valid_bbox(bbox) {
                    bbox_ok = true;
                } else {
                    mismatched_refs.push("bbox:invalid".to_owned());
                }
            }

            let resolved_valid_page = anchor_page_ok.or_else(|| {
                excerpt_page.filter(|p| total_pages > 0 && (1..=total_pages).contains(p))
            });
            if let Some(page) = resolved_valid_page {
                if best_page.is_none() {
                    best_page = Some(page);
                }
                if bbox_ok {
                    best_coordinate = true;
                }
            }
        }

        if !has_any_ref {
            mismatched_refs.push("anchors:missing".to_owned());
        }

        let display_fallback = if !mismatched_refs.is_empty() {
            AnchorDisplayFallback::Unverified
        } else if best_coordinate {
            AnchorDisplayFallback::Coordinate
        } else if let Some(page) = best_page {
            AnchorDisplayFallback::PhysicalPage(page)
        } else {
            AnchorDisplayFallback::Unverified
        };

        if !mismatched_refs.is_empty() {
            let reason = if !has_any_ref {
                "missing_evidence_anchor".to_owned()
            } else {
                format!("mismatched_refs: {}", mismatched_refs.join(", "))
            };
            held_ids.push(claim.claim_id.clone());
            verified_claims.push(VerifiedClaim {
                claim_id: claim.claim_id.clone(),
                location_verified: false,
                claim_validity: ClaimValidity::Held { reason },
                display_fallback,
                mismatched_refs,
            });
            continue;
        }

        // Physical anchor exists in SourceIndex; evaluate scientific support separately.
        let location_verified = true;
        let claim_validity = evaluate_claim_support(&claim.statement, &evidence_texts);

        if matches!(
            claim_validity,
            ClaimValidity::Supported | ClaimValidity::Partial
        ) {
            published_ids.push(claim.claim_id.clone());
        }

        verified_claims.push(VerifiedClaim {
            claim_id: claim.claim_id.clone(),
            location_verified,
            claim_validity,
            display_fallback,
            mismatched_refs,
        });
    }

    EvidenceVerificationReport {
        claims: verified_claims,
        published_ids,
        held_ids,
    }
}

fn evaluate_claim_support(statement: &str, evidence_texts: &[&str]) -> ClaimValidity {
    let trimmed = statement.trim();
    if trimmed.is_empty() {
        return ClaimValidity::Unverified;
    }
    // A bare physical page number without any excerpt/figure/table text verifies location only,
    // never automatically marking the claim as Supported.
    if evidence_texts.is_empty() {
        return ClaimValidity::Unverified;
    }
    let stmt_tokens = content_tokens(trimmed);
    if stmt_tokens.is_empty() {
        return ClaimValidity::Unverified;
    }
    let mut ref_tokens = BTreeSet::new();
    for text in evidence_texts {
        ref_tokens.extend(content_tokens(text));
    }
    if ref_tokens.is_empty() {
        return ClaimValidity::Unverified;
    }
    let overlap = stmt_tokens.intersection(&ref_tokens).count();
    if overlap == 0 {
        ClaimValidity::Unverified
    } else if overlap >= 2 || overlap * 10 >= stmt_tokens.len() * 3 {
        ClaimValidity::Supported
    } else {
        ClaimValidity::Partial
    }
}
