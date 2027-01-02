//! Quick Check: server-side validation, answer-key isolation and local scoring.
use sasoo_backend::analysis::{
    diagnostic::{Answer, RawQuizProposal, RubricResult, validate_quiz},
    paper_profile::{SourceIndex, local_skim},
    reader_plan::{ConceptMastery, score},
};
use serde_json::{Value, json};

const KEY: &str = "MUST_NOT_LEAK_KEY_991";
const HINT: &str = "MUST_NOT_LEAK_MISCONCEPTION_772";

fn index() -> SourceIndex {
    let text = "Wavefront\n\nAbstract\nWe study intensity detection.\n\n1. Introduction\nPhase retrieval needs priors.";
    local_skim(text, &[text.to_owned()], None)
}

fn raw() -> Value {
    let stages = [
        "foundation",
        "mechanism",
        "interpretation",
        "application",
        "transfer",
    ];
    let items: Vec<Value> = stages
        .iter()
        .enumerate()
        .map(|(i, stage)| {
            json!({
                "item_id": format!("q{}", i + 1),
                "stage": stage,
                "concept_id": format!("concept {i}"),
                "prerequisite_source_ids": ["src:abstract"],
                "prompt": format!("question {i}?"),
                "choices": ["a", "b", "c", "d"],
                "correct_index": 1,
                "misconceptions": [HINT, "", HINT, HINT],
                "supplement_module": "basics",
                "rubric": if i == 4 { json!([{"criterion_id":"c1","description":"held-out test","expected_key":KEY}]) } else { json!([]) },
            })
        })
        .collect();
    json!({ "items": items })
}

fn proposal(value: Value) -> RawQuizProposal {
    serde_json::from_value(value).unwrap()
}

fn answer(id: usize, choice: Option<usize>, dont_know: bool, short: Option<&str>) -> Answer {
    Answer {
        item_id: format!("q{id}"),
        selected_index: choice,
        dont_know,
        short_answer: short.map(str::to_owned),
    }
}

#[test]
fn invalid_proposals_are_rejected() {
    assert!(validate_quiz(&index(), proposal(raw())).is_ok());
    let mutate = |f: &dyn Fn(&mut Value)| {
        let mut value = raw();
        f(&mut value);
        validate_quiz(&index(), proposal(value))
    };
    assert!(
        mutate(&|v| {
            v["items"].as_array_mut().unwrap().pop();
        })
        .is_err()
    );
    assert!(
        mutate(&|v| {
            let x = v["items"][0].clone();
            v["items"].as_array_mut().unwrap().push(x);
        })
        .is_err()
    );
    assert!(mutate(&|v| v["items"][1]["prompt"] = v["items"][0]["prompt"].clone()).is_err());
    assert!(mutate(&|v| v["items"][0]["stage"] = json!("transfer")).is_err());
    assert!(mutate(&|v| v["items"][0]["choices"] = json!(["a", "b", "c"])).is_err());
    assert!(mutate(&|v| v["items"][0]["choices"] = json!(["a", "a", "c", "d"])).is_err());
    assert!(mutate(&|v| v["items"][0]["correct_index"] = json!(4)).is_err());
    assert!(mutate(&|v| v["items"][0]["prerequisite_source_ids"] = json!(["src:nope"])).is_err());
    assert!(mutate(&|v| v["items"][4]["rubric"] = json!([])).is_err());
    assert!(mutate(&|v| v["items"][0]["prompt"] = json!("이 논문에서 보고한 정확도는?")).is_err());
}

#[test]
fn public_dto_and_debug_never_carry_the_key() {
    let quiz = validate_quiz(&index(), proposal(raw())).unwrap();
    let public = serde_json::to_string(&quiz.to_public_dto()).unwrap();
    for secret in [KEY, HINT, "correct_index", "expected_key", "misconception"] {
        assert!(!public.contains(secret), "{secret} leaked");
    }
    let debug = format!("{quiz:?}");
    assert!(!debug.contains(KEY) && !debug.contains(HINT));
}

#[test]
fn multiple_choice_is_scored_locally_per_concept() {
    let quiz = validate_quiz(&index(), proposal(raw())).unwrap();
    let plan = score(
        &quiz,
        &[
            answer(1, Some(1), false, None),
            answer(2, Some(0), false, None),
            answer(3, None, true, None),
        ],
        None,
    )
    .unwrap();
    let state = |c: &str| plan.concepts[c].state;
    assert_eq!(state("concept 0"), ConceptMastery::Demonstrated);
    assert_eq!(state("concept 1"), ConceptMastery::NeedsSupport);
    assert_eq!(state("concept 2"), ConceptMastery::Unknown);
    assert_eq!(state("concept 3"), ConceptMastery::Unknown);
    assert_eq!(plan.known_concepts, ["concept 0"]);
    assert_eq!(plan.reading_order[0], "concept 1");
    assert_eq!(plan.reading_order.last().unwrap(), "concept 0");
    assert!(score(&quiz, &[answer(9, Some(0), false, None)], None).is_err());
    assert!(score(&quiz, &[answer(1, Some(0), true, None)], None).is_err());
    assert!(score(&quiz, &[answer(1, Some(4), false, None)], None).is_err());
    assert!(
        score(
            &quiz,
            &[
                answer(1, Some(0), false, None),
                answer(1, Some(1), false, None)
            ],
            None
        )
        .is_err()
    );
}

#[test]
fn short_answer_counts_only_with_a_verbatim_quote() {
    let quiz = validate_quiz(&index(), proposal(raw())).unwrap();
    let text = "Use a held-out turbulence set.";
    let grade = |quote: &str| -> RubricResult {
        serde_json::from_value(json!({"complete":true,"criteria":[{"criterion_id":"c1","supported":true,"quoted_span":quote}]})).unwrap()
    };
    let run = |rubric| {
        score(&quiz, &[answer(5, None, false, Some(text))], rubric)
            .unwrap()
            .concepts["concept 4"]
            .state
    };
    assert_eq!(
        run(Some(grade("held-out turbulence set"))),
        ConceptMastery::Demonstrated
    );
    assert_eq!(run(Some(grade("invented span"))), ConceptMastery::Unknown);
    assert_eq!(run(None), ConceptMastery::Unknown);
    let plan = score(
        &quiz,
        &[answer(5, None, false, Some(text))],
        Some(grade("held-out")),
    )
    .unwrap();
    assert!(!serde_json::to_string(&plan).unwrap().contains("turbulence"));
}
