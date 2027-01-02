//! Per-concept scoring and the frozen ReaderPlan. Multiple choice is scored here, in Rust.
use crate::{
    analysis::diagnostic::{Answer, CHOICES, PrivateQuiz, QuizItem, RubricResult},
    error::{Result, SasooError},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConceptMastery {
    Demonstrated,
    Partial,
    NeedsSupport,
    Unknown,
}

impl ConceptMastery {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Demonstrated => "demonstrated",
            Self::Partial => "partial",
            Self::NeedsSupport => "needs_support",
            Self::Unknown => "unknown",
        }
    }

    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, x) | (x, Self::Unknown) => x,
            (a, b) if a == b => a,
            _ => Self::Partial,
        }
    }

    /// Reading order: fill gaps before summarising what is already known.
    fn rank(self) -> u8 {
        match self {
            Self::NeedsSupport => 0,
            Self::Partial => 1,
            Self::Unknown => 2,
            Self::Demonstrated => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConceptAssessment {
    pub state: ConceptMastery,
    pub evidence_count: u32,
    pub observed_at_ms: i64,
    /// A hint from one wrong choice, not a confirmed misconception.
    pub misconception_hint: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderPlan {
    /// "quick_check" or "profile".
    pub source: String,
    pub concepts: BTreeMap<String, ConceptAssessment>,
    pub known_concepts: Vec<String>,
    pub focus_concepts: Vec<String>,
    pub reading_order: Vec<String>,
}

impl ReaderPlan {
    pub fn new(source: &str, concepts: BTreeMap<String, ConceptAssessment>) -> Self {
        let mut order: Vec<&String> = concepts.keys().collect();
        order.sort_by_key(|id| concepts[*id].state.rank());
        let pick = |known: bool| {
            order
                .iter()
                .filter(|id| (concepts[**id].state == ConceptMastery::Demonstrated) == known)
                .map(|id| (*id).clone())
                .collect::<Vec<_>>()
        };
        Self {
            source: source.to_owned(),
            known_concepts: pick(true),
            focus_concepts: pick(false),
            reading_order: order.into_iter().cloned().collect(),
            concepts,
        }
    }
}

/// A supported criterion counts only when it quotes the submitted answer verbatim.
fn score_short(item: &QuizItem, text: &str, result: Option<&RubricResult>) -> ConceptMastery {
    let Some(result) = result.filter(|r| r.complete) else {
        return ConceptMastery::Unknown;
    };
    let mut supported = 0;
    for criterion in &item.rubric {
        let Some(evidence) = result
            .criteria
            .iter()
            .find(|e| e.criterion_id == criterion.criterion_id)
        else {
            return ConceptMastery::Unknown;
        };
        if evidence.supported {
            let quote = evidence.quoted_span.as_deref().map(str::trim).unwrap_or("");
            if quote.is_empty() || !text.contains(quote) {
                return ConceptMastery::Unknown;
            }
            supported += 1;
        }
    }
    match supported {
        0 => ConceptMastery::NeedsSupport,
        n if n == item.rubric.len() => ConceptMastery::Demonstrated,
        _ => ConceptMastery::Partial,
    }
}

/// The Q5 free text, when one was given and is worth a grading call.
pub fn short_answer<'a>(
    quiz: &'a PrivateQuiz,
    answers: &'a [Answer],
) -> Option<(&'a QuizItem, &'a str)> {
    let item = quiz.items.iter().find(|i| i.stage == "transfer")?;
    let text = answers
        .iter()
        .find(|a| a.item_id == item.item_id)?
        .short_answer
        .as_deref()?
        .trim();
    (!text.is_empty()).then_some((item, text))
}

pub fn validate_answers(quiz: &PrivateQuiz, answers: &[Answer]) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for answer in answers {
        let item = quiz.items.iter().find(|i| i.item_id == answer.item_id);
        let valid = item.is_some_and(|item| {
            (answer.short_answer.is_none() || item.stage == "transfer")
                && answer.selected_index.is_none_or(|n| n < CHOICES)
                && !(answer.selected_index.is_some() && answer.dont_know)
                && answer
                    .short_answer
                    .as_ref()
                    .is_none_or(|s| s.chars().count() <= 2000)
        });
        if !valid || !seen.insert(&answer.item_id) {
            return Err(SasooError::InvalidInput("Invalid quiz answer".into()));
        }
    }
    Ok(())
}

pub fn score(
    quiz: &PrivateQuiz,
    answers: &[Answer],
    rubric: Option<RubricResult>,
) -> Result<ReaderPlan> {
    validate_answers(quiz, answers)?;
    let now = crate::storage::reading_sessions::now_ms()?;
    let short = short_answer(quiz, answers);
    let mut concepts: BTreeMap<String, ConceptAssessment> = BTreeMap::new();
    for item in &quiz.items {
        let answer = answers.iter().find(|a| a.item_id == item.item_id);
        let mut state = ConceptMastery::Unknown;
        let mut evidence_count = 0;
        let mut hint = None;
        if let Some(choice) = answer.and_then(|a| a.selected_index) {
            evidence_count = 1;
            if choice == item.correct_index {
                state = ConceptMastery::Demonstrated;
            } else {
                state = ConceptMastery::NeedsSupport;
                hint = item
                    .misconceptions
                    .get(choice)
                    .filter(|m| !m.is_empty())
                    .cloned();
            }
        }
        if let Some((_, text)) = short.filter(|(q5, _)| q5.item_id == item.item_id) {
            let graded = score_short(item, text, rubric.as_ref());
            if graded != ConceptMastery::Unknown {
                // An ungraded or unverifiable answer never changes the choice score.
                state = state.combine(graded);
                evidence_count += 1;
            } else if evidence_count == 0 {
                state = ConceptMastery::Unknown;
            }
        }
        let entry =
            concepts
                .entry(item.concept_id.trim().to_owned())
                .or_insert(ConceptAssessment {
                    state: ConceptMastery::Unknown,
                    evidence_count: 0,
                    observed_at_ms: now,
                    misconception_hint: None,
                });
        entry.state = entry.state.combine(state);
        entry.evidence_count += evidence_count;
        entry.misconception_hint = entry.misconception_hint.take().or(hint);
    }
    Ok(ReaderPlan::new("quick_check", concepts))
}
