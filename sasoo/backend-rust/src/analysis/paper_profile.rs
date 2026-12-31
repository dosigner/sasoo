//! Local skim `SourceIndex` builder and multi-axis `PaperProfile` classification.
//!
//! Runs zero LLM calls in `local_skim`, enforces grounded confidence thresholds,
//! caps resolve retries at 1, neutralizes untrusted prompt-injection content,
//! restricts suggested stages to a fixed allowlist, and stores overrides separately
//! from the original classification.

use crate::analysis::{
    document_context::{SectionSplitter, extract_reference_count},
    domain_registry::{
        BroadDomain, DomainContext, SubDomainProposal, is_prompt_injection,
        neutralize_prompt_injection, normalize_topic, select_domains,
    },
};
use crate::error::{Result, SasooError};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::LazyLock;

pub const ALLOWED_STAGES: &[&str] = &[
    "screen",
    "resolve",
    "quiz",
    "grade",
    "core_analysis",
    "visual",
    "citation",
    "equation",
    "recipe",
    "explain",
    "internalize",
    "apply",
    "simulate",
    "experiment",
    "validate",
];

pub const AUTO_APPLY_CONFIDENCE_THRESHOLD: f64 = 0.90;
pub const RESOLVE_CONFIDENCE_THRESHOLD: f64 = 0.70;
pub const MAX_RESOLVE_COUNT: u8 = 1;
const MIN_CHARS_PER_PAGE_FOR_TEXT_OK: f64 = 80.0;
const FALLBACK_EXCERPT_CHARS: usize = 1200;

const DISPLAY_GROUNDED_HIGH: &str = "grounded_high_score";
const DISPLAY_NEEDS_VERIFY: &str = "needs_verification";
const DISPLAY_LOW_SCORE: &str = "low_score";
const DISPLAY_MISSING_SCORE: &str = "score_missing";
const DISPLAY_UNGROUNDED_SCORE: &str = "ungrounded_score";
const DISPLAY_RESOLVED: &str = "resolved_verified";
const DISPLAY_OVERRIDDEN: &str = "overridden_by_user";
const DISPLAY_UNKNOWN: &str = "unknown";

fn static_confidence_display(raw: &str) -> &'static str {
    match raw {
        DISPLAY_GROUNDED_HIGH => DISPLAY_GROUNDED_HIGH,
        DISPLAY_NEEDS_VERIFY => DISPLAY_NEEDS_VERIFY,
        DISPLAY_LOW_SCORE => DISPLAY_LOW_SCORE,
        DISPLAY_MISSING_SCORE => DISPLAY_MISSING_SCORE,
        DISPLAY_UNGROUNDED_SCORE => DISPLAY_UNGROUNDED_SCORE,
        DISPLAY_RESOLVED => DISPLAY_RESOLVED,
        DISPLAY_OVERRIDDEN => DISPLAY_OVERRIDDEN,
        _ => DISPLAY_UNKNOWN,
    }
}

/// Source excerpt tracked with a stable ID and optional 1-indexed physical page number.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SourceExcerpt {
    pub source_id: String,
    pub page: Option<u32>,
    pub kind: String,
    pub text: String,
}

/// Extraction coverage metadata recorded during `local_skim`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SkimCoverage {
    pub total_pages: u32,
    pub extracted_chars: usize,
    pub missing_sections: Vec<String>,
    pub used_fallback_excerpts: bool,
    pub text_deficient: bool,
    pub reference_count: usize,
}

/// Purely local structural index of a paper (0 provider calls).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SourceIndex {
    pub title: Option<String>,
    pub venue: Option<String>,
    pub doi: Option<String>,
    pub first_page_label: Option<String>,
    pub abstract_text: Option<String>,
    pub section_headings: Vec<String>,
    pub intro_last_paragraph: Option<String>,
    pub conclusion_text: Option<String>,
    pub figure_captions: Vec<String>,
    pub table_captions: Vec<String>,
    pub excerpts: Vec<SourceExcerpt>,
    pub coverage: SkimCoverage,
}

impl SourceIndex {
    pub fn valid_source_ids(&self) -> BTreeSet<String> {
        self.excerpts.iter().map(|e| e.source_id.clone()).collect()
    }

    pub fn find_excerpt(&self, source_id: &str) -> Option<&SourceExcerpt> {
        self.excerpts.iter().find(|e| e.source_id == source_id)
    }

    pub fn context_text(&self) -> String {
        let mut parts = Vec::new();
        if let Some(t) = &self.title {
            parts.push(t.as_str());
        }
        if let Some(v) = &self.venue {
            parts.push(v.as_str());
        }
        if let Some(a) = &self.abstract_text {
            parts.push(a.as_str());
        }
        if let Some(i) = &self.intro_last_paragraph {
            parts.push(i.as_str());
        }
        if let Some(c) = &self.conclusion_text {
            parts.push(c.as_str());
        }
        if parts.is_empty() {
            for ex in &self.excerpts {
                parts.push(ex.text.as_str());
            }
        }
        parts.join("\n")
    }

    /// Returns source IDs of excerpts that look like they contain prompt-injection text.
    /// Excerpts are always treated strictly as untrusted data.
    pub fn detect_injection_flags(&self) -> Vec<String> {
        self.excerpts
            .iter()
            .filter(|e| is_prompt_injection(&e.text))
            .map(|e| e.source_id.clone())
            .collect()
    }
}

static DOI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b10\.\d{4,9}/[^\s,;\]>)]+").unwrap());
static FIRST_PAGE_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(review\s+presentation|review\s+article|mini[- ]review|review|survey|short\s+communication|communication|letters?|perspective|tutorial|preprint|extended\s+abstract|conference\s+paper|workshop\s+paper|poster|original\s+article|research\s+article|brief\s+report|technical\s+note|arxiv:\s*\d{4}\.\d{4,5}(?:v\d+)?)\b",
    )
    .unwrap()
});
static VENUE_CUE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(proceedings\s+of|symposium|workshop\s+on|conference|ieee|acm|spie|cleo|ofc|cvpr|neurips|icml|iclr|optics\s+express|optica|nature|science|phys\.\s*rev\.\s*lett\.|physical\s+review\s+letters|applied\s+optics|light:\s*science)\b",
    )
    .unwrap()
});
static HEADING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:\d+(?:\.\d+)*\.?\s+|[IVX]+\.\s+)?(abstract|introduction|background|related\s+work|theory|methods?|methodology|materials\s+and\s+methods|experimental|experiments?|results(?:\s+and\s+discussion)?|discussion|conclusions?|summary|references|acknowledg(e)?ments?|appendix)\s*$",
    )
    .unwrap()
});
static FIGURE_CAPTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(fig(?:ure)?\.?\s*\d+[a-z]?\s*[:.\-–]\s*.+)$").unwrap());
static TABLE_CAPTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(table\s*(?:\d+|[IVX]+)\s*[:.\-–]\s*.+)$").unwrap());
static PAGE_MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^---\s*PAGE\s+(\d+)\s*---\s*$").unwrap());

fn meta_str(doc_metadata: Option<&Value>, keys: &[&str]) -> Option<String> {
    let meta = doc_metadata?;
    for key in keys {
        if let Some(val) = meta
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(val.to_owned());
        }
    }
    None
}

fn find_page(page_texts: &[String], snippet: &str) -> Option<u32> {
    if page_texts.is_empty() {
        return None;
    }
    let probe: String = snippet
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?
        .chars()
        .take(64)
        .collect();
    if probe.is_empty() {
        return None;
    }
    page_texts
        .iter()
        .position(|p| p.contains(&probe))
        .map(|idx| (idx + 1) as u32)
        .or(Some(1))
}

fn char_prefix(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn char_suffix(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    let start = chars.len().saturating_sub(max_chars);
    chars[start..].iter().collect()
}

fn last_paragraph(text: &str) -> Option<String> {
    let paras: Vec<String> = text
        .split("\n\n")
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|p| !p.is_empty())
        .collect();
    paras.last().cloned()
}

/// Builds a purely local `SourceIndex` without invoking any LLM provider.
///
/// The legacy 5,000-character Abstract/Conclusion path in `document_context.rs`
/// remains untouched for backward compatibility.
pub fn local_skim(
    full_text: &str,
    page_texts: &[String],
    doc_metadata: Option<&Value>,
) -> SourceIndex {
    let joined_pages;
    let effective_text = if !full_text.trim().is_empty() {
        full_text
    } else if !page_texts.is_empty() {
        joined_pages = page_texts.join("\n\n");
        &joined_pages
    } else {
        full_text
    };

    let total_pages = if !page_texts.is_empty() {
        page_texts.len() as u32
    } else if let Some(n) = doc_metadata
        .and_then(|m| m.get("total_pages").or_else(|| m.get("page_count")))
        .and_then(Value::as_u64)
    {
        n as u32
    } else {
        let marker_count = PAGE_MARKER_RE.find_iter(effective_text).count();
        if marker_count > 0 {
            marker_count as u32
        } else if !effective_text.trim().is_empty() {
            1
        } else {
            0
        }
    };

    let extracted_chars = effective_text
        .chars()
        .filter(|c| !c.is_whitespace())
        .count();

    let text_deficient = if total_pages == 0 {
        extracted_chars == 0
    } else {
        extracted_chars < 50
            || (extracted_chars as f64 / total_pages as f64) < MIN_CHARS_PER_PAGE_FOR_TEXT_OK
    };

    let first_page_text = page_texts
        .first()
        .map(String::as_str)
        .unwrap_or(effective_text);

    let doi = meta_str(doc_metadata, &["doi"]).or_else(|| {
        DOI_RE.find(effective_text).map(|m| {
            m.as_str()
                .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ')' | ']'))
                .to_owned()
        })
    });

    let first_page_label =
        meta_str(doc_metadata, &["first_page_label", "doc_label"]).or_else(|| {
            first_page_text
                .lines()
                .take(8)
                .map(str::trim)
                .find(|line| !line.is_empty() && FIRST_PAGE_LABEL_RE.is_match(line))
                .map(str::to_owned)
        });

    let venue = meta_str(doc_metadata, &["venue", "journal", "conference"]).or_else(|| {
        first_page_text
            .lines()
            .take(12)
            .map(str::trim)
            .find(|line| {
                !line.is_empty()
                    && line.len() <= 140
                    && VENUE_CUE_RE.is_match(line)
                    && Some(*line) != first_page_label.as_deref()
            })
            .map(str::to_owned)
    });

    let title = meta_str(doc_metadata, &["title"]).or_else(|| {
        first_page_text
            .lines()
            .take(10)
            .map(str::trim)
            .find(|line| {
                line.len() >= 8
                    && line.len() <= 200
                    && !line
                        .chars()
                        .all(|c| c.is_ascii_digit() || c.is_whitespace())
                    && !DOI_RE.is_match(line)
                    && !HEADING_RE.is_match(line)
                    && Some(*line) != first_page_label.as_deref()
                    && Some(*line) != venue.as_deref()
            })
            .map(str::to_owned)
    });

    let splitter = SectionSplitter;
    let sections = splitter.split(effective_text);

    let abstract_text = sections
        .get("abstract")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let intro_last_paragraph = sections.get("introduction").and_then(last_paragraph);
    let conclusion_text = sections
        .get("conclusion")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut section_headings = Vec::new();
    let mut seen_headings = BTreeSet::new();
    let mut figure_captions = Vec::new();
    let mut table_captions = Vec::new();

    for raw_line in effective_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if HEADING_RE.is_match(line) && seen_headings.insert(line.to_ascii_lowercase()) {
            section_headings.push(line.to_owned());
        }
        if FIGURE_CAPTION_RE.is_match(line) {
            figure_captions.push(line.to_owned());
        }
        if TABLE_CAPTION_RE.is_match(line) {
            table_captions.push(line.to_owned());
        }
    }

    let reference_count = extract_reference_count(effective_text);

    let mut missing_sections = Vec::new();
    if abstract_text.is_none() {
        missing_sections.push("abstract".to_owned());
    }
    if intro_last_paragraph.is_none() {
        missing_sections.push("introduction".to_owned());
    }
    if conclusion_text.is_none() {
        missing_sections.push("conclusion".to_owned());
    }

    let mut excerpts = Vec::new();
    if let Some(label) = &first_page_label {
        excerpts.push(SourceExcerpt {
            source_id: "src:meta:first_page_label".to_owned(),
            page: (total_pages > 0).then_some(1),
            kind: "first_page_label".to_owned(),
            text: label.clone(),
        });
    }
    if let Some(abs) = &abstract_text {
        excerpts.push(SourceExcerpt {
            source_id: "src:abstract".to_owned(),
            page: find_page(page_texts, abs),
            kind: "abstract".to_owned(),
            text: abs.clone(),
        });
    }
    if let Some(intro) = &intro_last_paragraph {
        excerpts.push(SourceExcerpt {
            source_id: "src:intro:last_para".to_owned(),
            page: find_page(page_texts, intro),
            kind: "intro_last_paragraph".to_owned(),
            text: intro.clone(),
        });
    }
    if let Some(conc) = &conclusion_text {
        excerpts.push(SourceExcerpt {
            source_id: "src:conclusion".to_owned(),
            page: find_page(page_texts, conc),
            kind: "conclusion".to_owned(),
            text: conc.clone(),
        });
    }
    if !section_headings.is_empty() {
        let joined = section_headings.join("\n");
        excerpts.push(SourceExcerpt {
            source_id: "src:headings".to_owned(),
            page: Some(1),
            kind: "section_headings".to_owned(),
            text: joined,
        });
    }
    for (idx, cap) in figure_captions.iter().enumerate() {
        excerpts.push(SourceExcerpt {
            source_id: format!("src:fig:{}", idx + 1),
            page: find_page(page_texts, cap),
            kind: "figure_caption".to_owned(),
            text: cap.clone(),
        });
    }
    for (idx, cap) in table_captions.iter().enumerate() {
        excerpts.push(SourceExcerpt {
            source_id: format!("src:tab:{}", idx + 1),
            page: find_page(page_texts, cap),
            kind: "table_caption".to_owned(),
            text: cap.clone(),
        });
    }

    let used_fallback_excerpts =
        !missing_sections.is_empty() || excerpts.is_empty() || text_deficient;
    if used_fallback_excerpts {
        let trimmed = effective_text.trim();
        if trimmed.is_empty() {
            excerpts.push(SourceExcerpt {
                source_id: "src:fallback:empty".to_owned(),
                page: (total_pages > 0).then_some(1),
                kind: "fallback_empty".to_owned(),
                text: String::new(),
            });
        } else {
            let front = char_prefix(trimmed, FALLBACK_EXCERPT_CHARS);
            excerpts.push(SourceExcerpt {
                source_id: "src:fallback:front".to_owned(),
                page: (total_pages > 0).then_some(1),
                kind: "fallback_front".to_owned(),
                text: front,
            });
            if trimmed.chars().count() > FALLBACK_EXCERPT_CHARS {
                let back = char_suffix(trimmed, FALLBACK_EXCERPT_CHARS);
                excerpts.push(SourceExcerpt {
                    source_id: "src:fallback:back".to_owned(),
                    page: (total_pages > 0).then_some(total_pages),
                    kind: "fallback_back".to_owned(),
                    text: back,
                });
            }
        }
    }

    SourceIndex {
        title,
        venue,
        doi,
        first_page_label,
        abstract_text,
        section_headings,
        intro_last_paragraph,
        conclusion_text,
        figure_captions,
        table_captions,
        excerpts,
        coverage: SkimCoverage {
            total_pages,
            extracted_chars,
            missing_sections,
            used_fallback_excerpts,
            text_deficient,
            reference_count,
        },
    }
}

/// Research nature axis (independent of publication venue and length).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ResearchType {
    Original,
    Review,
    Tutorial,
    Perspective,
    Unknown,
}

/// Publication format axis (independent of research nature).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PublicationFormat {
    JournalArticle,
    Letter,
    ConferenceFull,
    ConferenceShort,
    Preprint,
    Unknown,
}

/// Multi-select methodology axis.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Methodology {
    Theoretical,
    Experimental,
    Computational,
    Synthesis,
}

/// Kind of scientific contribution reported by the paper.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ContributionKind {
    Method,
    Device,
    Discovery,
    Benchmark,
    Synthesis,
    Other(String),
}

/// Evidence modality and reproducibility summary.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct EvidenceProfile {
    pub theory: bool,
    pub simulation: bool,
    pub lab: bool,
    pub field: bool,
    pub has_figures: bool,
    pub has_tables: bool,
    pub has_equations: bool,
    pub complexity: Option<String>,
    pub reproducibility: Option<String>,
    pub rationale: String,
    pub source_ids: Vec<String>,
}

/// Prerequisite concept ranked by dependency order.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PrerequisiteItem {
    pub concept_id: String,
    pub label: String,
    pub depends_on: Vec<String>,
    pub source_ids: Vec<String>,
    pub importance: String,
}

/// Resolution state for an individual classification axis.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AxisResolution {
    AutoApplied,
    NeedsResolve,
    FallbackUnknown,
    Resolved,
    Overridden,
}

/// Verified classification decision for one axis.
/// `confidence_display` is intentionally NEVER labeled as a probability.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AxisDecision<T> {
    pub value: T,
    pub confidence: Option<f64>,
    pub confidence_display: &'static str,
    pub source_ids: Vec<String>,
    pub conflict: bool,
    pub resolution: AxisResolution,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for AxisDecision<T> {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct AxisDecisionWire<U> {
            value: U,
            confidence: Option<f64>,
            confidence_display: String,
            source_ids: Vec<String>,
            conflict: bool,
            resolution: AxisResolution,
        }

        let wire = AxisDecisionWire::<T>::deserialize(deserializer)?;
        Ok(Self {
            value: wire.value,
            confidence: wire.confidence,
            confidence_display: static_confidence_display(&wire.confidence_display),
            source_ids: wire.source_ids,
            conflict: wire.conflict,
            resolution: wire.resolution,
        })
    }
}

/// Raw axis proposal produced by the model during Screen or Resolve.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AxisProposal<T> {
    pub value: T,
    pub confidence: Option<f64>,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub conflict: bool,
}

/// Input payload from the selected model for the `screen_v2` stage.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ScreenOutput {
    pub research_type: AxisProposal<ResearchType>,
    pub publication_format: AxisProposal<PublicationFormat>,
    pub methodologies: AxisProposal<Vec<Methodology>>,
    #[serde(default)]
    pub contributions: Vec<ContributionKind>,
    pub evidence: EvidenceProfile,
    #[serde(default)]
    pub prerequisites: Vec<PrerequisiteItem>,
    pub broad_domain: BroadDomain,
    #[serde(default)]
    pub primary_sub_domain: Option<SubDomainProposal>,
    #[serde(default)]
    pub secondary_sub_domains: Vec<SubDomainProposal>,
    #[serde(default)]
    pub raw_topics: Vec<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub suggested_stages: Vec<String>,
    #[serde(default)]
    pub analysis_readiness: Option<String>,
    #[serde(default)]
    pub personal_interest: Option<String>,
    #[serde(default)]
    pub screen_only: bool,
}

/// Patch payload from the single allowed `resolve_v2` pass.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct ResolvePatch {
    pub research_type: Option<AxisProposal<ResearchType>>,
    pub publication_format: Option<AxisProposal<PublicationFormat>>,
    pub methodologies: Option<AxisProposal<Vec<Methodology>>>,
    pub evidence: Option<EvidenceProfile>,
    pub primary_sub_domain: Option<SubDomainProposal>,
    pub secondary_sub_domains: Option<Vec<SubDomainProposal>>,
    pub suggested_stages: Option<Vec<String>>,
}

/// Reader override stored separately from the original classification.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ProfileOverride {
    pub research_type: Option<ResearchType>,
    pub publication_format: Option<PublicationFormat>,
    pub methodologies: Option<Vec<Methodology>>,
    pub primary_sub_domain: Option<String>,
    pub secondary_sub_domains: Option<Vec<String>>,
    pub reason: String,
    pub source: String,
}

/// Validated multi-axis profile produced by Rust from `SourceIndex` + model proposal.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PaperProfile {
    pub research_type: AxisDecision<ResearchType>,
    pub publication_format: AxisDecision<PublicationFormat>,
    pub methodologies: AxisDecision<Vec<Methodology>>,
    pub contributions: Vec<ContributionKind>,
    pub evidence: EvidenceProfile,
    pub prerequisites: Vec<PrerequisiteItem>,
    pub domain_context: DomainContext,
    pub summary: String,
    pub suggested_stages: Vec<String>,
    pub rejected_stages: Vec<String>,
    pub rejected_topics: Vec<String>,
    pub injection_flags: Vec<String>,
    pub needs_resolve: bool,
    pub resolve_count: u8,
    pub use_general_strategy: bool,
    pub text_deficient: bool,
    pub analysis_readiness: Option<String>,
    pub personal_interest: Option<String>,
    pub screen_stops_at_profile_ready: bool,
    pub plan_invalidated: bool,
    pub overrides: Vec<ProfileOverride>,
    pub original_snapshot: Option<Box<PaperProfile>>,
}

impl PaperProfile {
    /// Returns the effective research type, applying user overrides without altering original fields.
    pub fn effective_research_type(&self) -> ResearchType {
        self.overrides
            .iter()
            .rev()
            .find_map(|o| o.research_type)
            .unwrap_or(self.research_type.value)
    }

    /// Returns the effective publication format, applying user overrides without altering original fields.
    pub fn effective_publication_format(&self) -> PublicationFormat {
        self.overrides
            .iter()
            .rev()
            .find_map(|o| o.publication_format)
            .unwrap_or(self.publication_format.value)
    }

    /// Returns the effective methodology set, applying user overrides without altering original fields.
    pub fn effective_methodologies(&self) -> &[Methodology] {
        self.overrides
            .iter()
            .rev()
            .find_map(|o| o.methodologies.as_deref())
            .unwrap_or(&self.methodologies.value)
    }
}

fn is_valid_confidence(conf: Option<f64>) -> Option<f64> {
    conf.filter(|c| c.is_finite() && (0.0..=1.0).contains(c))
}

fn all_sources_grounded(source_ids: &[String], valid_ids: &BTreeSet<String>) -> bool {
    !source_ids.is_empty()
        && source_ids
            .iter()
            .all(|id| !id.trim().is_empty() && valid_ids.contains(id))
}

fn filter_valid_sources(source_ids: &[String], valid_ids: &BTreeSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for id in source_ids {
        if valid_ids.contains(id) && seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    out
}

fn evaluate_axis<T: Clone>(
    proposal: AxisProposal<T>,
    fallback: T,
    valid_ids: &BTreeSet<String>,
) -> AxisDecision<T> {
    let Some(conf) = is_valid_confidence(proposal.confidence) else {
        return AxisDecision {
            value: fallback,
            confidence: None,
            confidence_display: DISPLAY_MISSING_SCORE,
            source_ids: filter_valid_sources(&proposal.source_ids, valid_ids),
            conflict: proposal.conflict,
            resolution: AxisResolution::FallbackUnknown,
        };
    };

    if !all_sources_grounded(&proposal.source_ids, valid_ids) {
        return AxisDecision {
            value: fallback,
            confidence: Some(conf),
            confidence_display: DISPLAY_UNGROUNDED_SCORE,
            source_ids: Vec::new(),
            conflict: proposal.conflict,
            resolution: AxisResolution::FallbackUnknown,
        };
    }

    let grounded_ids = filter_valid_sources(&proposal.source_ids, valid_ids);

    if proposal.conflict
        || (RESOLVE_CONFIDENCE_THRESHOLD..AUTO_APPLY_CONFIDENCE_THRESHOLD).contains(&conf)
    {
        return AxisDecision {
            value: proposal.value,
            confidence: Some(conf),
            confidence_display: DISPLAY_NEEDS_VERIFY,
            source_ids: grounded_ids,
            conflict: proposal.conflict,
            resolution: AxisResolution::NeedsResolve,
        };
    }

    if conf >= AUTO_APPLY_CONFIDENCE_THRESHOLD {
        AxisDecision {
            value: proposal.value,
            confidence: Some(conf),
            confidence_display: DISPLAY_GROUNDED_HIGH,
            source_ids: grounded_ids,
            conflict: false,
            resolution: AxisResolution::AutoApplied,
        }
    } else {
        AxisDecision {
            value: fallback,
            confidence: Some(conf),
            confidence_display: DISPLAY_LOW_SCORE,
            source_ids: grounded_ids,
            conflict: proposal.conflict,
            resolution: AxisResolution::FallbackUnknown,
        }
    }
}

fn resolve_axis<T: Clone>(
    current: &AxisDecision<T>,
    patch: Option<AxisProposal<T>>,
    fallback: T,
    valid_ids: &BTreeSet<String>,
) -> AxisDecision<T> {
    if current.resolution != AxisResolution::NeedsResolve {
        return current.clone();
    }
    let Some(proposal) = patch else {
        return AxisDecision {
            value: fallback,
            confidence: current.confidence,
            confidence_display: DISPLAY_UNKNOWN,
            source_ids: current.source_ids.clone(),
            conflict: current.conflict,
            resolution: AxisResolution::FallbackUnknown,
        };
    };

    let Some(conf) = is_valid_confidence(proposal.confidence) else {
        return AxisDecision {
            value: fallback,
            confidence: None,
            confidence_display: DISPLAY_MISSING_SCORE,
            source_ids: Vec::new(),
            conflict: proposal.conflict,
            resolution: AxisResolution::FallbackUnknown,
        };
    };

    if !all_sources_grounded(&proposal.source_ids, valid_ids) {
        return AxisDecision {
            value: fallback,
            confidence: Some(conf),
            confidence_display: DISPLAY_UNGROUNDED_SCORE,
            source_ids: Vec::new(),
            conflict: proposal.conflict,
            resolution: AxisResolution::FallbackUnknown,
        };
    }

    if !proposal.conflict && conf >= AUTO_APPLY_CONFIDENCE_THRESHOLD {
        AxisDecision {
            value: proposal.value,
            confidence: Some(conf),
            confidence_display: DISPLAY_RESOLVED,
            source_ids: filter_valid_sources(&proposal.source_ids, valid_ids),
            conflict: false,
            resolution: AxisResolution::Resolved,
        }
    } else {
        AxisDecision {
            value: fallback,
            confidence: Some(conf),
            confidence_display: if proposal.conflict {
                DISPLAY_NEEDS_VERIFY
            } else {
                DISPLAY_LOW_SCORE
            },
            source_ids: filter_valid_sources(&proposal.source_ids, valid_ids),
            conflict: proposal.conflict,
            resolution: AxisResolution::FallbackUnknown,
        }
    }
}

fn filter_stages(proposed: &[String]) -> (Vec<String>, Vec<String>) {
    let mut allowed = Vec::new();
    let mut rejected = Vec::new();
    let mut seen = BTreeSet::new();

    for raw in proposed {
        let trimmed = raw.trim();
        if ALLOWED_STAGES.contains(&trimmed) {
            if seen.insert(trimmed.to_owned()) {
                allowed.push(trimmed.to_owned());
            }
        } else {
            rejected.push(raw.clone());
        }
    }
    (allowed, rejected)
}

fn sanitize_evidence(
    evidence: EvidenceProfile,
    valid_ids: &BTreeSet<String>,
) -> (EvidenceProfile, bool) {
    let (rationale, flagged) = neutralize_prompt_injection(&evidence.rationale);
    let source_ids = filter_valid_sources(&evidence.source_ids, valid_ids);
    (
        EvidenceProfile {
            rationale,
            source_ids,
            ..evidence
        },
        flagged,
    )
}

fn sanitize_prerequisites(
    items: Vec<PrerequisiteItem>,
    valid_ids: &BTreeSet<String>,
) -> (Vec<PrerequisiteItem>, bool) {
    let mut any_flagged = false;
    let out = items
        .into_iter()
        .map(|item| {
            let (label, f1) = neutralize_prompt_injection(&item.label);
            let (concept_id, f2) = neutralize_prompt_injection(&item.concept_id);
            let (importance, f3) = neutralize_prompt_injection(&item.importance);
            any_flagged |= f1 || f2 || f3;
            PrerequisiteItem {
                concept_id,
                label,
                depends_on: item.depends_on,
                source_ids: filter_valid_sources(&item.source_ids, valid_ids),
                importance,
            }
        })
        .collect();
    (out, any_flagged)
}

/// Validates a raw model `ScreenOutput` against a locally constructed `SourceIndex`.
///
/// - Axes remain independent (a `Review` at a `ConferenceShort` stays `Review`).
/// - Ungrounded high confidence or missing confidence falls back to `Unknown`.
/// - Stage proposals are restricted to `ALLOWED_STAGES`.
/// - Prompt-injection content inside excerpts, topics, summaries, or stages is flagged/neutralized.
pub fn classify(index: &SourceIndex, raw: ScreenOutput) -> Result<PaperProfile> {
    let valid_ids = index.valid_source_ids();
    let mut injection_flags = index.detect_injection_flags();

    let research_type = evaluate_axis(raw.research_type, ResearchType::Unknown, &valid_ids);
    let publication_format = evaluate_axis(
        raw.publication_format,
        PublicationFormat::Unknown,
        &valid_ids,
    );
    let methodologies = evaluate_axis(raw.methodologies, Vec::new(), &valid_ids);

    let (evidence, ev_flagged) = sanitize_evidence(raw.evidence, &valid_ids);
    if ev_flagged {
        injection_flags.push("screen:evidence.rationale".to_owned());
    }
    let (prerequisites, pre_flagged) = sanitize_prerequisites(raw.prerequisites, &valid_ids);
    if pre_flagged {
        injection_flags.push("screen:prerequisites".to_owned());
    }

    let (summary, sum_flagged) = neutralize_prompt_injection(&raw.summary);
    if sum_flagged {
        injection_flags.push("screen:summary".to_owned());
    }

    let context_text = index.context_text();
    let mut rejected_topics = Vec::new();
    for topic in &raw.raw_topics {
        if is_prompt_injection(topic) {
            injection_flags.push(format!(
                "topic:{}",
                topic.chars().take(48).collect::<String>()
            ));
            rejected_topics.push(topic.clone());
        } else if normalize_topic(topic, &context_text).is_none() && !topic.trim().is_empty() {
            rejected_topics.push(topic.clone());
        }
    }

    let domain_context = select_domains(
        raw.broad_domain,
        raw.primary_sub_domain,
        &raw.secondary_sub_domains,
        &valid_ids,
        &raw.raw_topics,
        &context_text,
    );

    let (suggested_stages, rejected_stages) = filter_stages(&raw.suggested_stages);
    if rejected_stages
        .iter()
        .any(|s| is_prompt_injection(s) || s.to_ascii_lowercase().contains("ignore"))
    {
        injection_flags.push("screen:suggested_stages".to_owned());
    }

    let needs_resolve = research_type.resolution == AxisResolution::NeedsResolve
        || publication_format.resolution == AxisResolution::NeedsResolve
        || methodologies.resolution == AxisResolution::NeedsResolve;

    let use_general_strategy = research_type.resolution == AxisResolution::FallbackUnknown
        || publication_format.resolution == AxisResolution::FallbackUnknown
        || methodologies.resolution == AxisResolution::FallbackUnknown
        || domain_context.primary_is_fallback;

    Ok(PaperProfile {
        research_type,
        publication_format,
        methodologies,
        contributions: raw.contributions,
        evidence,
        prerequisites,
        domain_context,
        summary,
        suggested_stages,
        rejected_stages,
        rejected_topics,
        injection_flags,
        needs_resolve,
        resolve_count: 0,
        use_general_strategy,
        text_deficient: index.coverage.text_deficient,
        analysis_readiness: raw.analysis_readiness,
        personal_interest: raw.personal_interest,
        screen_stops_at_profile_ready: raw.screen_only,
        plan_invalidated: false,
        overrides: Vec::new(),
        original_snapshot: None,
    })
}

/// Applies the single allowed resolve pass to ambiguous axes.
/// Returns `SasooError::Conflict` if `profile.resolve_count >= 1`.
pub fn resolve_once(
    index: &SourceIndex,
    profile: &PaperProfile,
    patch: ResolvePatch,
) -> Result<PaperProfile> {
    if profile.resolve_count >= MAX_RESOLVE_COUNT {
        return Err(SasooError::Conflict(
            "resolve cap of 1 already reached".to_owned(),
        ));
    }

    let valid_ids = index.valid_source_ids();
    let research_type = resolve_axis(
        &profile.research_type,
        patch.research_type,
        ResearchType::Unknown,
        &valid_ids,
    );
    let publication_format = resolve_axis(
        &profile.publication_format,
        patch.publication_format,
        PublicationFormat::Unknown,
        &valid_ids,
    );
    let methodologies = resolve_axis(
        &profile.methodologies,
        patch.methodologies,
        Vec::new(),
        &valid_ids,
    );

    let mut injection_flags = profile.injection_flags.clone();
    let evidence = if let Some(ev) = patch.evidence {
        let (clean_ev, flagged) = sanitize_evidence(ev, &valid_ids);
        if flagged {
            injection_flags.push("resolve:evidence.rationale".to_owned());
        }
        clean_ev
    } else {
        profile.evidence.clone()
    };

    let domain_context =
        if patch.primary_sub_domain.is_some() || patch.secondary_sub_domains.is_some() {
            let raw_topics: Vec<String> = profile
                .domain_context
                .topics
                .iter()
                .map(|t| t.raw.clone())
                .collect();
            let secondary = patch.secondary_sub_domains.unwrap_or_default();
            select_domains(
                profile.domain_context.broad_domain,
                patch.primary_sub_domain,
                &secondary,
                &valid_ids,
                &raw_topics,
                &index.context_text(),
            )
        } else {
            profile.domain_context.clone()
        };

    let (suggested_stages, rejected_stages) = if let Some(stages) = patch.suggested_stages {
        let (allowed, mut rejected) = filter_stages(&stages);
        let mut all_rejected = profile.rejected_stages.clone();
        all_rejected.append(&mut rejected);
        (allowed, all_rejected)
    } else {
        (
            profile.suggested_stages.clone(),
            profile.rejected_stages.clone(),
        )
    };

    let use_general_strategy = research_type.resolution == AxisResolution::FallbackUnknown
        || publication_format.resolution == AxisResolution::FallbackUnknown
        || methodologies.resolution == AxisResolution::FallbackUnknown
        || domain_context.primary_is_fallback;

    let mut updated = profile.clone();
    updated.research_type = research_type;
    updated.publication_format = publication_format;
    updated.methodologies = methodologies;
    updated.evidence = evidence;
    updated.domain_context = domain_context;
    updated.suggested_stages = suggested_stages;
    updated.rejected_stages = rejected_stages;
    updated.injection_flags = injection_flags;
    updated.needs_resolve = false;
    updated.resolve_count = profile.resolve_count + 1;
    updated.use_general_strategy = use_general_strategy;
    Ok(updated)
}

/// Records a user/reader override SEPARATELY from the original classification
/// and marks `plan_invalidated = true`. Original decision fields are never overwritten.
pub fn apply_override(profile: &PaperProfile, override_data: ProfileOverride) -> PaperProfile {
    let mut updated = profile.clone();
    if updated.original_snapshot.is_none() {
        updated.original_snapshot = Some(Box::new(profile.clone()));
    }
    updated.overrides.push(override_data);
    updated.plan_invalidated = true;
    updated
}

/// Enriches a locally skimmed `SourceIndex` with extracted figure captions (PR #202),
/// table captions (PR #204), and positional references (PR #205) without duplicating
/// entries or reducing already-detected counts.
pub fn enrich_source_index_from_artifacts(
    index: &mut SourceIndex,
    figure_captions: &[String],
    table_captions: &[String],
    extracted_reference_count: Option<usize>,
) {
    let mut seen_figs: BTreeSet<String> = index
        .figure_captions
        .iter()
        .map(|c| c.trim().to_ascii_lowercase())
        .collect();
    for caption in figure_captions {
        let trimmed = caption.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen_figs.insert(key) {
            let next_num = index.figure_captions.len() + 1;
            index.figure_captions.push(trimmed.to_owned());
            index.excerpts.push(SourceExcerpt {
                source_id: format!("src:fig:{next_num}"),
                page: None,
                kind: "figure_caption".to_owned(),
                text: trimmed.to_owned(),
            });
        }
    }

    let mut seen_tables: BTreeSet<String> = index
        .table_captions
        .iter()
        .map(|c| c.trim().to_ascii_lowercase())
        .collect();
    for caption in table_captions {
        let trimmed = caption.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen_tables.insert(key) {
            let next_num = index.table_captions.len() + 1;
            index.table_captions.push(trimmed.to_owned());
            index.excerpts.push(SourceExcerpt {
                source_id: format!("src:tab:{next_num}"),
                page: None,
                kind: "table_caption".to_owned(),
                text: trimmed.to_owned(),
            });
        }
    }

    if let Some(count) = extracted_reference_count
        && count > index.coverage.reference_count
    {
        index.coverage.reference_count = count;
    }
}
