//! Quick Check schema and server-side validation. `PrivateQuiz` holds the answer key; only
//! `PublicQuiz` may leave the server, and `Debug` never prints key material.
use crate::{
    analysis::paper_profile::SourceIndex,
    error::{Result, SasooError},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt};

pub const QUIZ_STAGES: [&str; 5] = [
    "foundation",
    "mechanism",
    "interpretation",
    "application",
    "transfer",
];
pub const CHOICES: usize = 4;

/// shortcut: a phrase list, so a paraphrased paper result slips through. The prompt also
/// forbids it and the conclusion is withheld from quiz input; add a model check if it leaks.
const UNSEEN_RESULT_PHRASES: [&str; 8] = [
    "in this paper",
    "this paper reports",
    "the authors report",
    "in this study",
    "이 논문에서",
    "본 논문",
    "저자들은",
    "이 연구에서",
];

#[derive(Clone, Serialize, Deserialize)]
pub struct Criterion {
    pub criterion_id: String,
    pub description: String,
    pub expected_key: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct QuizItem {
    pub item_id: String,
    pub stage: String,
    pub concept_id: String,
    pub prerequisite_source_ids: Vec<String>,
    pub prompt: String,
    pub choices: Vec<String>,
    pub correct_index: usize,
    /// One entry per choice, empty for the correct one.
    #[serde(default)]
    pub misconceptions: Vec<String>,
    #[serde(default)]
    pub supplement_module: String,
    /// Q5 only.
    #[serde(default)]
    pub rubric: Vec<Criterion>,
}

pub type RawQuizProposal = PrivateQuiz;

#[derive(Clone, Serialize, Deserialize)]
pub struct PrivateQuiz {
    pub items: Vec<QuizItem>,
}

impl fmt::Debug for PrivateQuiz {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PrivateQuiz({} items, [REDACTED])", self.items.len())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PublicItem {
    pub item_id: String,
    pub stage: String,
    pub concept_id: String,
    pub prompt: String,
    pub choices: Vec<String>,
    pub allow_short_answer: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PublicQuiz {
    pub items: Vec<PublicItem>,
}

impl PrivateQuiz {
    pub fn to_public_dto(&self) -> PublicQuiz {
        let items = self
            .items
            .iter()
            .map(|item| PublicItem {
                item_id: item.item_id.clone(),
                stage: item.stage.clone(),
                concept_id: item.concept_id.clone(),
                prompt: item.prompt.clone(),
                choices: item.choices.clone(),
                allow_short_answer: item.stage == "transfer",
            })
            .collect();
        PublicQuiz { items }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub item_id: String,
    #[serde(default)]
    pub selected_index: Option<usize>,
    #[serde(default)]
    pub dont_know: bool,
    #[serde(default)]
    pub short_answer: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CriterionEvidence {
    pub criterion_id: String,
    pub supported: bool,
    #[serde(default)]
    pub quoted_span: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RubricResult {
    pub complete: bool,
    pub criteria: Vec<CriterionEvidence>,
}

fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn distinct<'a>(values: impl IntoIterator<Item = &'a String>) -> bool {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .all(|v| !v.trim().is_empty() && seen.insert(normalized(v)))
}

pub fn validate_quiz(index: &SourceIndex, quiz: RawQuizProposal) -> Result<PrivateQuiz> {
    let fail = |reason: &str| Err(SasooError::InvalidInput(format!("Invalid quiz: {reason}")));
    if quiz.items.len() != QUIZ_STAGES.len() {
        return fail("exactly five items are required");
    }
    if !distinct(quiz.items.iter().map(|i| &i.item_id))
        || !distinct(quiz.items.iter().map(|i| &i.prompt))
    {
        return fail("item ids and prompts must be present and unique");
    }
    let sources = index.valid_source_ids();
    for (item, stage) in quiz.items.iter().zip(QUIZ_STAGES) {
        if item.stage != stage {
            return fail("stage order");
        }
        if item.concept_id.trim().is_empty() {
            return fail("concept_id");
        }
        let prompt = normalized(&item.prompt);
        if UNSEEN_RESULT_PHRASES.iter().any(|p| prompt.contains(p)) {
            return fail("asks about an unseen paper result");
        }
        if item.prerequisite_source_ids.is_empty()
            || !item
                .prerequisite_source_ids
                .iter()
                .all(|id| sources.contains(id))
        {
            return fail("prerequisite source");
        }
        if item.choices.len() != CHOICES || !distinct(&item.choices) {
            return fail("four distinct choices are required");
        }
        if item.correct_index >= CHOICES {
            return fail("answer position");
        }
        let rubric_ok = distinct(item.rubric.iter().map(|c| &c.criterion_id))
            && item
                .rubric
                .iter()
                .all(|c| !c.description.trim().is_empty() && !c.expected_key.trim().is_empty());
        if !rubric_ok || (stage == "transfer" && item.rubric.is_empty()) {
            return fail("rubric");
        }
    }
    Ok(quiz)
}
