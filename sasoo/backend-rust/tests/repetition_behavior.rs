use sasoo_backend::{
    analysis::{
        completion::validate_stage,
        graph::{AnalysisPhase, InputCoverage, ProviderGateway, StageOutput},
        stage::{self, ChainCall, ChainSource, ModelChoice},
    },
    error::Result,
    providers::{
        transport::BoxFuture,
        types::{NewRequestSpec, ProviderOutcome, RequestOutcome, UsageState},
    },
    types::{AttemptId, CommitScope, ExecutionId, Generation, LocalRequestId, PaperId, ProviderId},
};
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};
use uuid::Uuid;

const KOREAN: &str = "광통신 실험에서는 서로 다른 거리에서 수신 전력과 신호 품질을 측정했다. 연구진은 대기 난류가 커질 때 통신 오류가 어떻게 달라지는지 살펴보았다. 송신기의 빛은 렌즈를 지나고 수신기의 센서는 도착한 광량을 기록한다. 측정 전에 장비의 정렬 상태를 확인하고 주변 온도도 함께 기록했다. 분석 과정에서는 기준 조건과 변화된 조건의 결과를 같은 표에 정리했다. 각 측정값에는 기기의 분해능과 반복 측정에서 생기는 불확실성이 포함된다. 저자는 관측된 차이가 모든 환경에 그대로 적용되는 것은 아니라고 설명한다. 추가 검증을 위해서는 다른 기상 조건에서도 같은 절차를 수행해야 한다. 논문에서 제시한 결과는 실험 장치의 설정과 관측 범위 안에서 해석해야 한다.";

#[test]
fn repetition_detection_on_labeled_synthetic_text() {
    let english = "The experiment measures optical power at several distances and records changes in signal quality. Researchers compare turbulence conditions before interpreting the variation in received intensity. The transmitter directs light through a lens while a detector records the incoming signal. Before each measurement the team checks alignment and notes the temperature of the room. A baseline model provides a reference for estimating the size of the observed error. The paper reports uncertainty associated with the equipment and the repeated measurements. Its conclusions apply to the tested setup rather than every possible atmospheric condition. An independent experiment would be needed to establish whether the same trend appears outdoors.";
    let cases = [
        ("normal_korean", KOREAN.to_string(), false),
        ("normal_english", english.to_string(), false),
        ("single_korean_char_300", "가".repeat(300), true),
        ("korean_no_spaces_600", "가나다라마바사".repeat(100), true),
        ("english_word_loop_50", "repeat ".repeat(50), true),
        (
            "english_phrase_loop_60",
            "alpha beta gamma ".repeat(20),
            true,
        ),
        ("short_loop_299", "가".repeat(299), true),
        ("ascii_loop_499", "a".repeat(499), true),
        ("ascii_loop_500", "a".repeat(500), true),
        ("word_loop_49", "repeat ".repeat(49), false),
    ];
    for (name, text, expected) in cases {
        let actual = stage::is_degenerate_string(&text);
        println!(
            "{name}: chars={} bytes={} words={} detected={actual} expected={expected}",
            text.chars().count(),
            text.len(),
            text.split_whitespace().count()
        );
        assert_eq!(actual, expected, "{name}");
        let response = json!({"text":text}).to_string();
        assert_eq!(
            stage::stage_result_defect(&response).is_some(),
            expected,
            "JSON {name}"
        );
    }
}

#[test]
fn a_long_repeated_character_suffix_must_be_detected() {
    let input = format!("{KOREAN} {}", "가".repeat(700));
    let actual = stage::is_degenerate_string(&input);
    println!(
        "normal_prefix_then_700_korean_chars: chars={} bytes={} detected={actual}, expected=true",
        input.chars().count(),
        input.len()
    );
    assert!(actual, "A long repeated-character suffix must be detected");
}

#[test]
fn character_run_boundaries_and_normal_formats() {
    let cases = [
        ("31 letters", format!("start {} end", "a".repeat(31)), false),
        (
            "32 letters in middle",
            format!("start {} end", "a".repeat(32)),
            true,
        ),
        ("32 korean letters", format!("{} 끝", "가".repeat(32)), true),
        ("32 supplementary letters", "𐐀".repeat(32), true),
        ("decomposed syllables", "가".repeat(32), false),
        (
            "code",
            format!("let separator = \"{}\";", "-".repeat(80)),
            false,
        ),
        (
            "code long identifier",
            format!("let {} = 1;", "a".repeat(32)),
            true,
        ),
        ("divider", "-".repeat(100), false),
        ("long divider compression", "-".repeat(700), true),
        (
            "table",
            format!("| name | value |\n|{}|{}|", "-".repeat(60), "-".repeat(60)),
            false,
        ),
        ("number", "0".repeat(100), false),
        ("long number compression", "0".repeat(700), true),
        ("spaces", " ".repeat(100), false),
        ("symbols", "=".repeat(100), false),
        ("emoji", "😀".repeat(100), false),
        (
            "unit",
            "The wavelength is 800 nm and the duration is 100 ms.".into(),
            false,
        ),
        ("short phrase loop", "alpha beta ".repeat(20), false),
    ];
    for (name, text, expected) in cases {
        let actual = stage::is_degenerate_string(&text);
        println!("{name}: {actual}, expected {expected}");
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn optional_repeated_field_is_removed_but_required_is_not() {
    let schema = json!({"type":"object", "properties":{"title":{"type":"string"},"optional":{"type":"string"}},"required":["title"]});
    let bad_optional = json!({"title":"valid", "optional":"가".repeat(500)}).to_string();
    let pruned = stage::drop_degenerate_fields(&bad_optional, &schema).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&pruned).unwrap(),
        json!({"title":"valid"})
    );
    let bad_required = json!({"title":"가".repeat(500), "optional":"valid"}).to_string();
    assert_eq!(stage::drop_degenerate_fields(&bad_required, &schema), None);
}

struct Gateway {
    replies: Mutex<VecDeque<String>>,
    calls: Mutex<usize>,
}
impl ProviderGateway for Gateway {
    fn scope(&self) -> CommitScope {
        CommitScope {
            paper_id: PaperId(1),
            execution_id: ExecutionId(Uuid::nil()),
            attempt_id: AttemptId(Uuid::nil()),
            generation: Generation(1),
        }
    }
    fn call(&self, _: NewRequestSpec) -> BoxFuture<'_, Result<(LocalRequestId, ProviderOutcome)>> {
        Box::pin(async move {
            *self.calls.lock().unwrap() += 1;
            let text = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected call");
            Ok((
                LocalRequestId(Uuid::new_v4()),
                ProviderOutcome {
                    remote_id: None,
                    terminal: RequestOutcome::Completed,
                    content: Some(
                        json!({"text":text,"tokens_in":10,"tokens_out":10,"model":"fixture","usage_complete":true}),
                    ),
                    usage: UsageState::Unknown {
                        reason: "synthetic".into(),
                    },
                    raw_response: vec![],
                    received_at: 1,
                },
            ))
        })
    }
}
fn call_spec() -> ChainCall<'static> {
    ChainCall {
        phase: "deep_dive",
        prompt_chain: "test".into(),
        prompt_fallback: "test".into(),
        system_instruction: String::new(),
        previous_id: None,
        source: ChainSource::None,
        restart_context: String::new(),
        choice: ModelChoice {
            provider: ProviderId::OpenAi,
            model: "fixture".into(),
            effort: None,
        },
        schema: json!({"type":"object","properties":{"title":{"type":"string"},"optional":{"type":"string"}},"required":["title"]}),
        single_attempt: false,
        max_output_tokens: None,
    }
}
#[tokio::test]
async fn retries_a_detected_loop_and_returns_the_second_valid_response() {
    let gateway = Gateway {
        replies: Mutex::new(VecDeque::from([
            json!({"title":"가".repeat(500)}).to_string(),
            json!({"title":"문제가 없는 결과"}).to_string(),
        ])),
        calls: Mutex::new(0),
    };
    let mut ids = vec![];
    let (out, _) = stage::run_chain_stage(&gateway, &mut ids, &call_spec())
        .await
        .unwrap();
    assert_eq!(*gateway.calls.lock().unwrap(), 2);
    assert_eq!(ids.len(), 2);
    assert_eq!(
        stage::stage_result_defect(out["text"].as_str().unwrap()),
        None
    );
    assert_eq!(out["tokens_in"], 20);
    assert_eq!(out["tokens_out"], 20);
}

#[tokio::test]
async fn inspect_repeated_required_field_after_retry() {
    let initial = json!({"title":"가".repeat(500)}).to_string();
    let gateway = Gateway {
        replies: Mutex::new(VecDeque::from([initial.clone(), initial])),
        calls: Mutex::new(0),
    };
    let mut ids = vec![];
    let (out, _) = stage::run_chain_stage(&gateway, &mut ids, &call_spec())
        .await
        .unwrap();
    let actual = stage::stage_result_defect(out["text"].as_str().unwrap());
    println!(
        "required_repeated_retry: calls={} defect_after_retry={actual:?}",
        ids.len()
    );
    assert_eq!(ids.len(), 2);
    assert_eq!(actual, Some("degenerate repetition detected"));
}

#[tokio::test]
async fn repeated_optional_field_is_pruned_after_retry() {
    let text = json!({"title":"valid", "optional":"가".repeat(500)}).to_string();
    let gateway = Gateway {
        replies: Mutex::new(VecDeque::from([text.clone(), text])),
        calls: Mutex::new(0),
    };
    let mut ids = vec![];
    let (out, _) = stage::run_chain_stage(&gateway, &mut ids, &call_spec())
        .await
        .unwrap();
    let result: Value = serde_json::from_str(out["text"].as_str().unwrap()).unwrap();
    assert_eq!(ids.len(), 2);
    assert_eq!(result["title"], "valid");
    assert!(result.get("optional").is_none());
    assert!(result.get("_partial").is_some());
    assert_eq!(
        stage::stage_result_defect(out["text"].as_str().unwrap()),
        None
    );
    let verdict = validate_stage(
        AnalysisPhase::Recipe,
        &StageOutput {
            payload: json!({"result":out["text"]}),
            request_ids: ids,
            coverage: InputCoverage::Full,
            artifact_refs: vec![],
            skip_reason: None,
        },
    );
    assert!(matches!(
        verdict,
        sasoo_backend::types::StageVerdict::Partial { .. }
    ));
    assert_eq!(out["tokens_in"], 20);
    assert_eq!(out["tokens_out"], 20);
}

#[tokio::test]
async fn repeated_required_recipe_must_not_be_accepted_after_retry() {
    let doc: Value = serde_json::from_slice(
        &std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/stage/stages-v1.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let original = doc["recipe"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "recipe_gemini_chain_restart_optics")
        .unwrap()["rows"][0]["result"]
        .as_str()
        .unwrap();
    let mut result: Value = serde_json::from_str(original).unwrap();
    result["safety_notes"] = json!("");
    let good = result.to_string();
    let control = validate_stage(
        AnalysisPhase::Recipe,
        &StageOutput {
            payload: json!({"result":good}),
            request_ids: vec![],
            coverage: InputCoverage::Full,
            artifact_refs: vec![],
            skip_reason: None,
        },
    );
    println!("recipe_control_completion: {control:?}");
    assert!(matches!(control, sasoo_backend::types::StageVerdict::Valid));
    result["objective"] = json!("가".repeat(500));
    let text = result.to_string();
    assert_eq!(
        stage::stage_result_defect(&text),
        Some("degenerate repetition detected")
    );
    let gateway = Gateway {
        replies: Mutex::new(VecDeque::from([text.clone(), text])),
        calls: Mutex::new(0),
    };
    let mut spec = call_spec();
    spec.phase = "recipe";
    spec.schema = stage::stage_schema("recipe").unwrap();
    let mut ids = vec![];
    let (out, _) = stage::run_chain_stage(&gateway, &mut ids, &spec)
        .await
        .unwrap();
    assert_eq!(ids.len(), 2);
    assert_eq!(out["tokens_in"], 20);
    assert_eq!(out["tokens_out"], 20);
    let verdict = validate_stage(
        AnalysisPhase::Recipe,
        &StageOutput {
            payload: json!({"result":out["text"]}),
            request_ids: ids,
            coverage: InputCoverage::Full,
            artifact_refs: vec![],
            skip_reason: None,
        },
    );
    println!("recipe_required_repeat_after_retry_completion: {verdict:?}");
    assert!(
        !matches!(verdict, sasoo_backend::types::StageVerdict::Valid),
        "repeated required result must not be marked valid"
    );
}
