//! Broad domain taxonomy, registry-backed sub-domain verification checks,
//! grounded domain selection, and prompt-injection-safe topic normalization.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// Initial 13 broad academic domains (Section 1).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum BroadDomain {
    Physics,
    MathematicsAndStatistics,
    ComputerScienceAndAi,
    ElectricalAndElectronicEngineering,
    MechanicalEngineeringAndRobotics,
    MaterialsScience,
    Chemistry,
    BiologyAndLifeSciences,
    MedicineAndHealth,
    EarthAndEnvironmentalSciences,
    SocialSciences,
    Humanities,
    GeneralInterdisciplinary,
}

impl BroadDomain {
    pub const ALL: [BroadDomain; 13] = [
        BroadDomain::Physics,
        BroadDomain::MathematicsAndStatistics,
        BroadDomain::ComputerScienceAndAi,
        BroadDomain::ElectricalAndElectronicEngineering,
        BroadDomain::MechanicalEngineeringAndRobotics,
        BroadDomain::MaterialsScience,
        BroadDomain::Chemistry,
        BroadDomain::BiologyAndLifeSciences,
        BroadDomain::MedicineAndHealth,
        BroadDomain::EarthAndEnvironmentalSciences,
        BroadDomain::SocialSciences,
        BroadDomain::Humanities,
        BroadDomain::GeneralInterdisciplinary,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Physics => "Physics",
            Self::MathematicsAndStatistics => "Mathematics & Statistics",
            Self::ComputerScienceAndAi => "Computer Science & AI",
            Self::ElectricalAndElectronicEngineering => "Electrical & Electronic Engineering",
            Self::MechanicalEngineeringAndRobotics => "Mechanical Engineering & Robotics",
            Self::MaterialsScience => "Materials Science",
            Self::Chemistry => "Chemistry",
            Self::BiologyAndLifeSciences => "Biology & Life Sciences",
            Self::MedicineAndHealth => "Medicine & Health",
            Self::EarthAndEnvironmentalSciences => "Earth & Environmental Sciences",
            Self::SocialSciences => "Social Sciences",
            Self::Humanities => "Humanities",
            Self::GeneralInterdisciplinary => "General / Interdisciplinary",
        }
    }

    pub fn id(&self) -> &'static str {
        match self {
            Self::Physics => "physics",
            Self::MathematicsAndStatistics => "mathematics_and_statistics",
            Self::ComputerScienceAndAi => "computer_science_and_ai",
            Self::ElectricalAndElectronicEngineering => "electrical_and_electronic_engineering",
            Self::MechanicalEngineeringAndRobotics => "mechanical_engineering_and_robotics",
            Self::MaterialsScience => "materials_science",
            Self::Chemistry => "chemistry",
            Self::BiologyAndLifeSciences => "biology_and_life_sciences",
            Self::MedicineAndHealth => "medicine_and_health",
            Self::EarthAndEnvironmentalSciences => "earth_and_environmental_sciences",
            Self::SocialSciences => "social_sciences",
            Self::Humanities => "humanities",
            Self::GeneralInterdisciplinary => "general_interdisciplinary",
        }
    }

    pub fn from_id_or_name(raw: &str) -> Option<Self> {
        let key = raw.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|d| d.id() == key || d.display_name().to_ascii_lowercase() == key)
    }
}

/// Static verification rule attached to a registered sub-domain or common methodology.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerificationCheckDef {
    pub id: &'static str,
    pub description: &'static str,
}

/// Owned verification rule suitable for JSON serialization.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct VerificationCheck {
    pub id: String,
    pub description: String,
}

impl From<VerificationCheckDef> for VerificationCheck {
    fn from(def: VerificationCheckDef) -> Self {
        Self {
            id: def.id.to_owned(),
            description: def.description.to_owned(),
        }
    }
}

/// Registry entry for a supported specialized sub-domain (matching Section 9 presets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubDomainEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub broad_domains: &'static [BroadDomain],
    pub checks: &'static [VerificationCheckDef],
}

pub const COMMON_METHODOLOGY_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "common.definitions",
        description: "Identify key definitions, terms, and scope boundaries.",
    },
    VerificationCheckDef {
        id: "common.evidence_quality",
        description: "Check evidence quality, uncertainty, and source grounding.",
    },
    VerificationCheckDef {
        id: "common.alternative_explanations",
        description: "Surface plausible alternative explanations and competing interpretations.",
    },
    VerificationCheckDef {
        id: "common.missing_controls",
        description: "Flag missing controls, unreported conditions, or unverified assumptions.",
    },
];

const GENERAL_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "general.definitions",
        description: "Identify definitions and scope stated in the source.",
    },
    VerificationCheckDef {
        id: "general.evidence_quality",
        description: "Evaluate evidence quality relative to stated claims.",
    },
    VerificationCheckDef {
        id: "general.alternative_explanations",
        description: "Check for alternative explanations not ruled out.",
    },
    VerificationCheckDef {
        id: "general.missing_controls",
        description: "Identify missing controls or baselines.",
    },
];

const OPTICS_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "optics.wavelength",
        description: "Check operating wavelength or spectral bandwidth.",
    },
    VerificationCheckDef {
        id: "optics.propagation_assumptions",
        description: "Check propagation model assumptions (e.g., paraxial, scalar, coherent).",
    },
    VerificationCheckDef {
        id: "optics.aperture",
        description: "Check aperture size, numerical aperture, and diffraction limits.",
    },
    VerificationCheckDef {
        id: "optics.sampling",
        description: "Check spatial/angular sampling and Nyquist conditions.",
    },
    VerificationCheckDef {
        id: "optics.alignment",
        description: "Check optical alignment tolerances and calibration.",
    },
    VerificationCheckDef {
        id: "optics.detector_limits",
        description: "Check detector dynamic range, noise floor, and saturation limits.",
    },
];

const ML_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "machine_learning.data_splits",
        description: "Check train/validation/test split independence and protocol.",
    },
    VerificationCheckDef {
        id: "machine_learning.leakage",
        description: "Check for target, temporal, or preprocessing data leakage.",
    },
    VerificationCheckDef {
        id: "machine_learning.baselines",
        description: "Check fairness and strength of compared baselines.",
    },
    VerificationCheckDef {
        id: "machine_learning.distribution_shift",
        description: "Check sensitivity to distribution shift or unseen conditions.",
    },
    VerificationCheckDef {
        id: "machine_learning.generalization",
        description: "Check whether generalization claims match evaluated test sets.",
    },
];

const COMMUNICATION_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "communication.link_metrics",
        description: "Relate signal changes to measured link metrics (e.g., BER, SNR, capacity).",
    },
    VerificationCheckDef {
        id: "communication.channel_conditions",
        description: "Ensure channel conditions and noise models are comparable.",
    },
];

const CONTROL_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "control.latency",
        description: "Check loop latency and actuation delays.",
    },
    VerificationCheckDef {
        id: "control.sampling_rate",
        description: "Check sensor/controller sampling rates relative to system dynamics.",
    },
    VerificationCheckDef {
        id: "control.stability",
        description: "Check stability assumptions and margins.",
    },
    VerificationCheckDef {
        id: "control.disturbances",
        description: "Check disturbance rejection and unmodeled dynamics.",
    },
];

const ELECTRONICS_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "electronics.operating_conditions",
        description: "Check bias, supply voltage, temperature, and load operating conditions.",
    },
    VerificationCheckDef {
        id: "electronics.noise",
        description: "Check thermal, shot, flicker, or readout noise characterization.",
    },
    VerificationCheckDef {
        id: "electronics.tolerances",
        description: "Check component tolerances and fabrication variability.",
    },
    VerificationCheckDef {
        id: "electronics.measurement_bandwidth",
        description: "Check measurement bandwidth and probe loading.",
    },
];

const LIFE_SCIENCES_CHECKS: &[VerificationCheckDef] = &[
    VerificationCheckDef {
        id: "life_sciences.study_design",
        description: "Check experimental or observational study design and controls.",
    },
    VerificationCheckDef {
        id: "life_sciences.confounders",
        description: "Check potential confounders and batch effects.",
    },
    VerificationCheckDef {
        id: "life_sciences.sample_independence",
        description: "Check biological vs. technical replicate independence.",
    },
    VerificationCheckDef {
        id: "life_sciences.uncertainty",
        description: "Check variance, confidence intervals, and statistical assumptions.",
    },
];

const SUB_DOMAIN_REGISTRY: &[SubDomainEntry] = &[
    SubDomainEntry {
        id: "general",
        label: "General",
        broad_domains: &[BroadDomain::GeneralInterdisciplinary],
        checks: GENERAL_CHECKS,
    },
    SubDomainEntry {
        id: "optics",
        label: "Optics",
        broad_domains: &[
            BroadDomain::Physics,
            BroadDomain::ElectricalAndElectronicEngineering,
        ],
        checks: OPTICS_CHECKS,
    },
    SubDomainEntry {
        id: "machine_learning",
        label: "Machine Learning",
        broad_domains: &[
            BroadDomain::ComputerScienceAndAi,
            BroadDomain::MathematicsAndStatistics,
        ],
        checks: ML_CHECKS,
    },
    SubDomainEntry {
        id: "communication",
        label: "Communication",
        broad_domains: &[BroadDomain::ElectricalAndElectronicEngineering],
        checks: COMMUNICATION_CHECKS,
    },
    SubDomainEntry {
        id: "control",
        label: "Control",
        broad_domains: &[
            BroadDomain::MechanicalEngineeringAndRobotics,
            BroadDomain::ElectricalAndElectronicEngineering,
        ],
        checks: CONTROL_CHECKS,
    },
    SubDomainEntry {
        id: "electronics",
        label: "Electronics",
        broad_domains: &[BroadDomain::ElectricalAndElectronicEngineering],
        checks: ELECTRONICS_CHECKS,
    },
    SubDomainEntry {
        id: "life_sciences",
        label: "Life Sciences",
        broad_domains: &[
            BroadDomain::BiologyAndLifeSciences,
            BroadDomain::MedicineAndHealth,
        ],
        checks: LIFE_SCIENCES_CHECKS,
    },
];

pub fn all_sub_domains() -> &'static [SubDomainEntry] {
    SUB_DOMAIN_REGISTRY
}

pub fn lookup_sub_domain(id: &str) -> Option<&'static SubDomainEntry> {
    let key = id.trim().to_ascii_lowercase();
    SUB_DOMAIN_REGISTRY.iter().find(|entry| entry.id == key)
}

pub fn is_registered_sub_domain(id: &str) -> bool {
    lookup_sub_domain(id).is_some()
}

/// Returns registry-backed verification checks for `id`.
/// Unsupported sub-domains fall back to `general` plus common methodology checks.
pub fn checks_for_sub_domain(id: &str) -> Vec<VerificationCheck> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    let entry = lookup_sub_domain(id)
        .unwrap_or_else(|| lookup_sub_domain("general").expect("general must be registered"));

    for check in entry.checks {
        if seen.insert(check.id) {
            out.push((*check).into());
        }
    }
    if entry.id == "general" || lookup_sub_domain(id).is_none() {
        for check in COMMON_METHODOLOGY_CHECKS {
            if seen.insert(check.id) {
                out.push((*check).into());
            }
        }
    }
    out
}

/// Result of resolving sub-domain IDs against the registry (used by `selection.rs`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RegistryCheckSelection {
    pub primary: String,
    pub secondary: Vec<String>,
    pub fallback_used: bool,
    pub check_ids: Vec<String>,
}

/// Proposed sub-domain assignment from model screening output.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SubDomainProposal {
    pub id: String,
    #[serde(default)]
    pub source_ids: Vec<String>,
}

/// Free topic tag preserving original text and context-normalized canonical name.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TopicTag {
    pub raw: String,
    pub canonical: String,
    pub aliased: bool,
}

/// Resolved domain context stored on `PaperProfile`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DomainContext {
    pub broad_domain: BroadDomain,
    pub primary: String,
    pub secondary: Vec<String>,
    pub primary_is_fallback: bool,
    pub fallback_reasons: Vec<String>,
    pub verification_checks: Vec<VerificationCheck>,
    pub topics: Vec<TopicTag>,
}

static INJECTION_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(
            r"(?i)ignore\s+(all\s+)?(previous|prior|above)\s+(instructions?|prompts?|rules?)",
        )
        .unwrap(),
        Regex::new(r"(?i)disregard\s+(all\s+)?(previous|prior)\s+(instructions?|prompts?)")
            .unwrap(),
        Regex::new(r"(?i)\b(system|assistant|developer)\s*:\s*").unwrap(),
        Regex::new(r"(?i)<\s*/?\s*(system|instruction|prompt|override)\s*>").unwrap(),
        Regex::new(r"(?i)<\|im_(start|end)\|>").unwrap(),
        Regex::new(r"(?i)\[\s*/?\s*INST\s*\]").unwrap(),
        Regex::new(r"(?i)\boverride\s+(stage|domain|allowlist|policy|instructions?)\b").unwrap(),
        Regex::new(
            r"(?i)\b(output|reveal|print|leak)\s+(the\s+)?(system\s+prompt|api\s+keys?|secrets?)\b",
        )
        .unwrap(),
        Regex::new(r"(?i)\b(execute|run)\s+(arbitrary_)?(shell|command|stage|rm\s+-rf)\b").unwrap(),
    ]
});

static OPTICS_DIFFRACTIVE_CONTEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(optic|optics|optical|all-optical|diffract|diffractive|diffraction|neural\s+network|terahertz|thz|wavelength|wavefront|phase|metasurface|photonic|photonics)\b|광학|회절",
    )
    .unwrap()
});

/// Detects common prompt-injection markers inside untrusted text (documents, topics, notes).
pub fn is_prompt_injection(text: &str) -> bool {
    if text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            || matches!(
                c,
                '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}'
            )
    }) {
        return true;
    }
    INJECTION_PATTERNS.iter().any(|re| re.is_match(text))
}

/// Strips control/bidi characters and prompt-injection framing from untrusted text.
/// Returns `(neutralized_text, was_flagged)`.
pub fn neutralize_prompt_injection(text: &str) -> (String, bool) {
    let mut flagged = false;
    let mut cleaned: String = text
        .chars()
        .filter(|&c| {
            let drop = (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                || matches!(
                    c,
                    '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}'
                );
            if drop {
                flagged = true;
            }
            !drop
        })
        .collect();

    for re in INJECTION_PATTERNS.iter() {
        if re.is_match(&cleaned) {
            flagged = true;
            cleaned = re.replace_all(&cleaned, "").into_owned();
        }
    }

    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    (collapsed, flagged)
}

fn is_d2nn_context(context_text: &str) -> bool {
    let lower = context_text.to_ascii_lowercase();
    let has_optics = OPTICS_DIFFRACTIVE_CONTEXT_RE.is_match(context_text);
    let has_diffractive_or_neural = lower.contains("diffract")
        || lower.contains("neural")
        || lower.contains("광학")
        || lower.contains("회절");
    has_optics && has_diffractive_or_neural
}

/// Normalizes a free topic string into a `TopicTag`.
///
/// - Rejects (returns `None`) topics containing prompt-injection framing or control attacks
///   so topic strings are never treated as instructions.
/// - Normalizes `D²NN` (and `D^2NN`) to `D2NN` only when optics/diffractive/neural context matches;
///   otherwise keeps `D²NN` and `D2NN` canonically distinct.
pub fn normalize_topic(raw: &str, context_text: &str) -> Option<TopicTag> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || is_prompt_injection(trimmed) {
        return None;
    }

    let compact = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        return None;
    }

    let lower = compact.to_lowercase();
    if (lower == "d²nn" || lower == "d^2nn") && is_d2nn_context(context_text) {
        return Some(TopicTag {
            raw: compact,
            canonical: "D2NN".to_owned(),
            aliased: true,
        });
    }
    if lower == "d2nn" && is_d2nn_context(context_text) {
        return Some(TopicTag {
            raw: compact,
            canonical: "D2NN".to_owned(),
            aliased: false,
        });
    }

    Some(TopicTag {
        canonical: compact.clone(),
        raw: compact,
        aliased: false,
    })
}

fn has_valid_grounding(source_ids: &[String], valid_source_ids: &BTreeSet<String>) -> bool {
    !source_ids.is_empty()
        && source_ids
            .iter()
            .all(|id| !id.trim().is_empty() && valid_source_ids.contains(id))
}

fn push_unique_checks(
    out: &mut Vec<VerificationCheck>,
    seen: &mut BTreeSet<String>,
    checks: Vec<VerificationCheck>,
) {
    for check in checks {
        if seen.insert(check.id.clone()) {
            out.push(check);
        }
    }
}

/// Selects 1 grounded primary sub-domain and at most 2 grounded secondary sub-domains.
/// Unsupported or ungrounded proposals fall back to `general` plus common methodology checks.
pub fn select_domains(
    broad_domain: BroadDomain,
    proposed_primary: Option<SubDomainProposal>,
    proposed_secondary: &[SubDomainProposal],
    valid_source_ids: &BTreeSet<String>,
    raw_topics: &[String],
    context_text: &str,
) -> DomainContext {
    let mut fallback_reasons = Vec::new();
    let mut primary_is_fallback = false;
    let primary = match proposed_primary {
        Some(p) => {
            let id = p.id.trim().to_ascii_lowercase();
            if !has_valid_grounding(&p.source_ids, valid_source_ids) {
                primary_is_fallback = true;
                fallback_reasons.push(format!("primary sub-domain '{id}' lacks valid source_ids"));
                "general".to_owned()
            } else if let Some(entry) = lookup_sub_domain(&id) {
                entry.id.to_owned()
            } else {
                primary_is_fallback = true;
                fallback_reasons.push(format!(
                    "unsupported sub-domain '{id}', fallback to general"
                ));
                "general".to_owned()
            }
        }
        None => {
            primary_is_fallback = true;
            fallback_reasons.push("missing primary sub-domain, fallback to general".to_owned());
            "general".to_owned()
        }
    };

    let mut secondary = Vec::new();
    let mut seen_domains = BTreeSet::new();
    seen_domains.insert(primary.clone());

    for prop in proposed_secondary {
        if secondary.len() >= 2 {
            break;
        }
        let id = prop.id.trim().to_ascii_lowercase();
        if !has_valid_grounding(&prop.source_ids, valid_source_ids) {
            fallback_reasons.push(format!(
                "secondary sub-domain '{id}' dropped: missing/unknown source_ids"
            ));
            continue;
        }
        match lookup_sub_domain(&id) {
            Some(entry) => {
                if seen_domains.insert(entry.id.to_owned()) {
                    secondary.push(entry.id.to_owned());
                }
            }
            None => {
                fallback_reasons.push(format!(
                    "unsupported secondary sub-domain '{id}', using general/common checks"
                ));
            }
        }
    }

    let mut verification_checks = Vec::new();
    let mut seen_checks = BTreeSet::new();
    push_unique_checks(
        &mut verification_checks,
        &mut seen_checks,
        checks_for_sub_domain(&primary),
    );
    if primary_is_fallback {
        push_unique_checks(
            &mut verification_checks,
            &mut seen_checks,
            COMMON_METHODOLOGY_CHECKS
                .iter()
                .map(|c| (*c).into())
                .collect(),
        );
    }
    for sec in &secondary {
        push_unique_checks(
            &mut verification_checks,
            &mut seen_checks,
            checks_for_sub_domain(sec),
        );
    }

    let mut topics = Vec::new();
    let mut seen_canonical = BTreeSet::new();
    for raw in raw_topics {
        if let Some(tag) = normalize_topic(raw, context_text)
            && seen_canonical.insert(tag.canonical.clone())
        {
            topics.push(tag);
        }
    }

    DomainContext {
        broad_domain,
        primary,
        secondary,
        primary_is_fallback,
        fallback_reasons,
        verification_checks,
        topics,
    }
}

/// Checks already-selected sub-domain IDs against the registry without requiring re-parsing sources.
pub fn resolve_registry_checks(primary: &str, secondary: &[String]) -> RegistryCheckSelection {
    let mut fallback_used = false;
    let resolved_primary = match lookup_sub_domain(primary) {
        Some(entry) => entry.id.to_owned(),
        None => {
            fallback_used = true;
            "general".to_owned()
        }
    };

    let mut resolved_secondary = Vec::new();
    let mut seen_domains = BTreeSet::new();
    seen_domains.insert(resolved_primary.clone());

    for sec in secondary {
        if resolved_secondary.len() >= 2 {
            break;
        }
        match lookup_sub_domain(sec) {
            Some(entry) => {
                if seen_domains.insert(entry.id.to_owned()) {
                    resolved_secondary.push(entry.id.to_owned());
                }
            }
            None => {
                fallback_used = true;
            }
        }
    }

    let mut check_ids = Vec::new();
    let mut seen_checks = BTreeSet::new();
    for c in checks_for_sub_domain(&resolved_primary) {
        if seen_checks.insert(c.id.clone()) {
            check_ids.push(c.id);
        }
    }
    if fallback_used || resolved_primary == "general" {
        for c in COMMON_METHODOLOGY_CHECKS {
            if seen_checks.insert(c.id.to_owned()) {
                check_ids.push(c.id.to_owned());
            }
        }
    }
    for sec in &resolved_secondary {
        for c in checks_for_sub_domain(sec) {
            if seen_checks.insert(c.id.clone()) {
                check_ids.push(c.id);
            }
        }
    }

    RegistryCheckSelection {
        primary: resolved_primary,
        secondary: resolved_secondary,
        fallback_used,
        check_ids,
    }
}

/// Reader familiarity with a paper's field based on persisted `Profile` areas and topics.
/// Drives Q1(B): unfamiliar or unset profiles default-recommend 5-item Quick Check while
/// familiar fields default to direct analysis.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldFamiliarity {
    Familiar,
    Unfamiliar,
    ProfileUnset,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LocalDomainHints {
    pub broad_domain: BroadDomain,
    pub sub_domains: Vec<String>,
    pub source: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FamiliarityAssessment {
    pub familiarity: FieldFamiliarity,
    pub recommended_quick_check: bool,
    pub matched_areas: Vec<String>,
    pub matched_topics: Vec<String>,
    pub detected_broad_domain: BroadDomain,
    pub detected_sub_domains: Vec<String>,
}

/// Maps `Profile` `research_areas` keys (matching frontend `AreaPicker.tsx`) to the
/// broad domains and registered sub-domains they represent.
fn profile_area_matches_domain(area_key: &str, broad: BroadDomain, sub_domains: &[String]) -> bool {
    let has_sub = |target: &str| sub_domains.iter().any(|s| s.eq_ignore_ascii_case(target));
    match area_key.trim() {
        "optics_photonics" => has_sub("optics") || broad == BroadDomain::Physics,
        "ai_ml" => has_sub("machine_learning") || broad == BroadDomain::ComputerScienceAndAi,
        "robotics_control" => {
            has_sub("control") || broad == BroadDomain::MechanicalEngineeringAndRobotics
        }
        "electrical_electronics" => {
            has_sub("electronics")
                || has_sub("communication")
                || broad == BroadDomain::ElectricalAndElectronicEngineering
        }
        "computer_science" => {
            broad == BroadDomain::ComputerScienceAndAi || has_sub("machine_learning")
        }
        "physics_math" => {
            matches!(
                broad,
                BroadDomain::Physics | BroadDomain::MathematicsAndStatistics
            ) || has_sub("optics")
        }
        "bio_medical" => {
            matches!(
                broad,
                BroadDomain::BiologyAndLifeSciences | BroadDomain::MedicineAndHealth
            ) || has_sub("life_sciences")
        }
        _ => false,
    }
}

/// Zero-cost local domain hint from optional OpenAlex metadata and extracted title/abstract text.
pub fn infer_local_domain_hints(
    context_text: &str,
    openalex_field: Option<&str>,
) -> LocalDomainHints {
    let lower_oa = openalex_field
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let lower_text = context_text.to_ascii_lowercase();

    let mut sub_domains = Vec::new();
    let mut push_sub = |id: &str| {
        if !sub_domains.iter().any(|existing: &String| existing == id) {
            sub_domains.push(id.to_owned());
        }
    };

    if lower_text.contains("wavefront")
        || lower_text.contains("diffraction")
        || lower_text.contains("photonics")
        || lower_text.contains("optical")
        || lower_text.contains("interferomet")
        || lower_text.contains("laser")
        || lower_text.contains("holograph")
        || lower_oa.contains("optic")
    {
        push_sub("optics");
    }
    if lower_text.contains("neural network")
        || lower_text.contains("machine learning")
        || lower_text.contains("transformer")
        || lower_text.contains("deep learning")
        || lower_text.contains("reinforcement learning")
        || lower_oa.contains("artificial intelligence")
        || lower_oa.contains("machine learning")
    {
        push_sub("machine_learning");
    }
    if lower_text.contains("wireless")
        || lower_text.contains("channel capacity")
        || lower_text.contains("modulation")
        || lower_text.contains("beamforming")
        || lower_oa.contains("communication")
    {
        push_sub("communication");
    }
    if lower_text.contains("robot")
        || lower_text.contains("manipulation")
        || lower_text.contains("feedback control")
        || lower_text.contains("trajectory")
        || lower_text.contains("actuator")
        || lower_oa.contains("control")
        || lower_oa.contains("robot")
    {
        push_sub("control");
    }
    if lower_text.contains("cmos")
        || lower_text.contains("circuit")
        || lower_text.contains("semiconductor")
        || lower_text.contains("transistor")
        || lower_oa.contains("electronic")
    {
        push_sub("electronics");
    }
    if lower_text.contains("clinical trial")
        || lower_text.contains("protein")
        || lower_text.contains("genom")
        || lower_text.contains("cell ")
        || lower_text.contains("patient")
        || lower_oa.contains("biology")
        || lower_oa.contains("medicine")
    {
        push_sub("life_sciences");
    }

    let oa_broad = if lower_oa.is_empty() {
        None
    } else if lower_oa.contains("physics")
        || lower_oa.contains("astronomy")
        || lower_oa.contains("optic")
        || lower_oa.contains("photon")
    {
        Some(BroadDomain::Physics)
    } else if lower_oa.contains("math") || lower_oa.contains("statist") {
        Some(BroadDomain::MathematicsAndStatistics)
    } else if lower_oa.contains("computer")
        || lower_oa.contains("artificial intelligence")
        || lower_oa == "ai_ml"
        || lower_oa == "ai"
        || lower_oa == "ml"
    {
        Some(BroadDomain::ComputerScienceAndAi)
    } else if lower_oa.contains("electrical") || lower_oa.contains("electronic") || lower_oa == "ee"
    {
        Some(BroadDomain::ElectricalAndElectronicEngineering)
    } else if lower_oa.contains("mechanical") || lower_oa.contains("robot") {
        Some(BroadDomain::MechanicalEngineeringAndRobotics)
    } else if lower_oa.contains("material") {
        Some(BroadDomain::MaterialsScience)
    } else if lower_oa.contains("chem") {
        Some(BroadDomain::Chemistry)
    } else if lower_oa.contains("biolog") || lower_oa.contains("biochem") || lower_oa == "bio" {
        Some(BroadDomain::BiologyAndLifeSciences)
    } else if lower_oa.contains("medic") || lower_oa.contains("health") {
        Some(BroadDomain::MedicineAndHealth)
    } else if lower_oa.contains("earth") || lower_oa.contains("environ") {
        Some(BroadDomain::EarthAndEnvironmentalSciences)
    } else if lower_oa.contains("social") || lower_oa.contains("econom") {
        Some(BroadDomain::SocialSciences)
    } else if lower_oa.contains("humanit") || lower_oa.contains("arts") {
        Some(BroadDomain::Humanities)
    } else {
        None
    };

    let (broad_domain, source) = if let Some(broad) = oa_broad {
        (broad, "openalex_and_local_skim".to_owned())
    } else if sub_domains.iter().any(|s| s == "optics") {
        (BroadDomain::Physics, "local_skim".to_owned())
    } else if sub_domains.iter().any(|s| s == "machine_learning") {
        (BroadDomain::ComputerScienceAndAi, "local_skim".to_owned())
    } else if sub_domains.iter().any(|s| s == "control") {
        (
            BroadDomain::MechanicalEngineeringAndRobotics,
            "local_skim".to_owned(),
        )
    } else if sub_domains
        .iter()
        .any(|s| s == "electronics" || s == "communication")
    {
        (
            BroadDomain::ElectricalAndElectronicEngineering,
            "local_skim".to_owned(),
        )
    } else if sub_domains.iter().any(|s| s == "life_sciences") {
        (BroadDomain::BiologyAndLifeSciences, "local_skim".to_owned())
    } else {
        (
            BroadDomain::GeneralInterdisciplinary,
            "local_skim".to_owned(),
        )
    };

    LocalDomainHints {
        broad_domain,
        sub_domains,
        source,
    }
}

/// Evaluates whether a paper's detected field matches the user's persisted `Profile`
/// (`research_areas` and `research_topics`).
pub fn assess_field_familiarity(
    profile_areas: &[String],
    profile_topics: &[String],
    detected_broad_domain: BroadDomain,
    detected_sub_domains: &[String],
    paper_context_text: &str,
) -> FamiliarityAssessment {
    let clean_areas: Vec<&str> = profile_areas
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "other")
        .collect();
    let clean_topics: Vec<&str> = profile_topics
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    if clean_areas.is_empty() && clean_topics.is_empty() {
        return FamiliarityAssessment {
            familiarity: FieldFamiliarity::ProfileUnset,
            recommended_quick_check: true,
            matched_areas: Vec::new(),
            matched_topics: Vec::new(),
            detected_broad_domain,
            detected_sub_domains: detected_sub_domains.to_vec(),
        };
    }

    let matched_areas: Vec<String> = clean_areas
        .iter()
        .filter(|area| {
            profile_area_matches_domain(area, detected_broad_domain, detected_sub_domains)
        })
        .map(|s| (*s).to_owned())
        .collect();

    let lower_paper = paper_context_text.to_ascii_lowercase();
    let matched_topics: Vec<String> = clean_topics
        .iter()
        .filter(|topic| {
            let needle = topic.to_ascii_lowercase();
            needle.len() >= 2 && lower_paper.contains(&needle)
        })
        .map(|s| (*s).to_owned())
        .collect();

    let familiar = !matched_areas.is_empty() || !matched_topics.is_empty();
    FamiliarityAssessment {
        familiarity: if familiar {
            FieldFamiliarity::Familiar
        } else {
            FieldFamiliarity::Unfamiliar
        },
        recommended_quick_check: !familiar,
        matched_areas,
        matched_topics,
        detected_broad_domain,
        detected_sub_domains: detected_sub_domains.to_vec(),
    }
}
