use rust_decimal::Decimal;
use sasoo_backend::analysis::pricing::{
    KnownUsage, legacy_rates, price, python_decimal_str, python_quantize_8, reported_usage,
};
use serde_json::Value;
use std::str::FromStr;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../contract-fixtures/rust-backend-v2/pricing.json"
    ))
    .unwrap()
}
fn timestamp(day: &str) -> i64 {
    match day {
        "2026-11-13" => 1794528000000,
        "2026-12-31" => 1798675200000,
        "2027-01-01" => 1798761600000,
        _ => panic!("unowned fixture day"),
    }
}

#[test]
fn frozen_python_prices_and_half_even_ties_match() {
    for case in fixture()["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        if id.starts_with("decimal:tie:") {
            assert_eq!(
                python_quantize_8(case["input"].as_str().unwrap()).unwrap(),
                case["expected"].as_str().unwrap()
            );
        } else if id.starts_with("cost:") {
            let input = &case["input"];
            let at = timestamp(input["as_of"].as_str().unwrap());
            let usage = KnownUsage {
                tokens_in: input["tokens_in"].as_u64().unwrap(),
                tokens_out: input["tokens_out"].as_u64().unwrap(),
                tokens_cached: Some(0),
                tokens_cache_write: Some(0),
                output_modalities: None,
            };
            let rates =
                legacy_rates(input["model"].as_str().unwrap(), at, usage.tokens_in).unwrap();
            assert_eq!(
                price(&usage, &rates, at).unwrap(),
                Decimal::from_str(&case["expected"]["cost_usd"].to_string()).unwrap(),
                "{id}"
            );
        }
    }
}

#[test]
fn unknown_is_rejected_and_cache_bound_does_not_double_count_reasoning() {
    let at = timestamp("2026-11-13");
    for case in fixture()["cases"].as_array().unwrap() {
        if let Some(input) = case.get("input")
            && case["id"].as_str().unwrap().starts_with("usage:")
        {
            assert_eq!(
                reported_usage(input).unwrap_err().to_string(),
                case["expected"]["reason"].as_str().unwrap()
            );
        }
    }
    let rates = legacy_rates("gpt-6-luna", at, 1000).unwrap();
    let upper = KnownUsage {
        tokens_in: 1000,
        tokens_out: 100,
        tokens_cached: None,
        tokens_cache_write: None,
        output_modalities: None,
    };
    assert_eq!(
        price(&upper, &rates, at).unwrap(),
        Decimal::from_str("0.000175").unwrap()
    );
    let invalid = KnownUsage {
        tokens_in: 1000,
        tokens_out: 100,
        tokens_cached: Some(600),
        tokens_cache_write: Some(500),
        output_modalities: None,
    };
    assert!(price(&invalid, &rates, at).is_err());
    assert!(price(&upper, &rates, at + 86_400_000).is_err());
    assert!(reported_usage(&serde_json::json!({"tokens_in":true,"tokens_out":0})).is_err());
    let with_reasoning=reported_usage(&serde_json::json!({"tokens_in":1000,"tokens_out":100,"tokens_thinking":90,"tokens_cached":0,"tokens_cache_write":0})).unwrap();
    assert_eq!(
        price(&with_reasoning, &rates, at).unwrap(),
        Decimal::from_str("0.00015").unwrap()
    );
}

#[test]
fn decimal_string_forms_preserve_scale_and_exponent() {
    for (input, expected) in [
        ("0.000000015", "1.5E-8"),
        ("1.2300", "1.2300"),
        ("1.0E+2", "1.0E+2"),
        ("0.00000000", "0E-8"),
        ("-0.00000000", "-0E-8"),
        ("0.0000010", "0.0000010"),
    ] {
        assert_eq!(python_decimal_str(input).unwrap(), expected);
    }
    assert!(python_decimal_str("NaN").is_err());
    assert!(python_decimal_str("Infinity").is_err());
    assert!(python_decimal_str("1e2147483648").is_err());
}

#[test]
fn current_standard_rates_price_openai_gemini4_and_modality_image_models_independently() {
    use sasoo_backend::{
        analysis::{
            pricing::{
                LEGACY_RATES_SOURCE_SHA256, OutputModalityUsage, STANDARD_RATES_SOURCE,
                reported_interactions_usage, standard_rates,
            },
            stage::result_cost,
        },
        providers::{
            gemini,
            types::{RequestOutcome, UsageState},
        },
    };
    use serde_json::json;

    let at = 1797206400000i64; // 2026-12-14 UTC

    // Separate provenance between current standard rates and frozen legacy Python rates.
    assert_eq!(
        standard_rates("gemini-4-hydrogen", at, 1000)
            .unwrap()
            .source_sha256,
        STANDARD_RATES_SOURCE
    );
    assert_eq!(
        legacy_rates("gemini-3.8-flash", at, 1000)
            .unwrap()
            .source_sha256,
        LEGACY_RATES_SOURCE_SHA256
    );
    // Standard schedule has no silent model fallback.
    assert!(standard_rates("unknown-future-model", at, 1000).is_err());

    // gpt-6-luna: input 0.10, output 0.50, cached 0.01, cache_write 0.125
    let luna_usage = KnownUsage {
        tokens_in: 1_000_000,
        tokens_out: 200_000,
        tokens_cached: Some(300_000),
        tokens_cache_write: Some(200_000),
        output_modalities: None,
    };
    let luna_rates = standard_rates("gpt-6-luna", at, luna_usage.tokens_in).unwrap();
    // >272k long-context multiplier (2x input, 1.5x output):
    // short input = (500_000*0.10 + 300_000*0.01 + 200_000*0.125)/1e6 = 0.05 + 0.003 + 0.025 = 0.078 -> 2x = 0.156
    // short output = (200_000*0.50)/1e6 = 0.10 -> 1.5x = 0.15
    assert_eq!(
        price(&luna_usage, &luna_rates, at).unwrap(),
        Decimal::from_str("0.306").unwrap()
    );

    // gpt-6.1-terra short context (<=272k): input 1.00, output 5.00, cached 0.05, cache_write 1.25
    let terra_usage = KnownUsage {
        tokens_in: 100_000,
        tokens_out: 20_000,
        tokens_cached: Some(40_000),
        tokens_cache_write: Some(10_000),
        output_modalities: None,
    };
    let terra_rates = standard_rates("gpt-6.1-terra", at, terra_usage.tokens_in).unwrap();
    // (50_000*1.00 + 40_000*0.05 + 10_000*1.25 + 20_000*5.00)/1e6 = (50_000 + 2_000 + 12_500 + 100_000)/1e6 = 0.1645
    assert_eq!(
        price(&terra_usage, &terra_rates, at).unwrap(),
        Decimal::from_str("0.1645").unwrap()
    );

    // gemini-4-hydrogen (flat 1M context): input 1.50, output (incl. thought) 7.50
    let hydrogen_usage = reported_interactions_usage(&json!({
        "total_input_tokens": 500_000,
        "total_output_tokens": 4_000,
        "total_thought_tokens": 6_000,
        "total_tokens": 510_000,
        "output_tokens_by_modality": [{"modality": "text", "tokens": 4_000}]
    }))
    .unwrap();
    let hydrogen_rates = standard_rates("gemini-4-hydrogen", at, 500_000).unwrap();
    // (500_000*1.50 + 10_000*7.50)/1e6 = (750_000 + 75_000)/1e6 = 0.825
    assert_eq!(
        price(&hydrogen_usage, &hydrogen_rates, at).unwrap(),
        Decimal::from_str("0.825").unwrap()
    );

    // gemini-4-neon (flat 1M context): input 3.00, output (incl. thought) 15.00
    let neon_usage = reported_interactions_usage(&json!({
        "total_input_tokens": 500_000,
        "total_output_tokens": 4_000,
        "total_thought_tokens": 6_000,
        "total_tokens": 510_000
    }))
    .unwrap();
    let neon_rates = standard_rates("gemini-4-neon", at, 500_000).unwrap();
    // (500_000*3.00 + 10_000*15.00)/1e6 = (1_500_000 + 150_000)/1e6 = 1.65
    assert_eq!(
        price(&neon_usage, &neon_rates, at).unwrap(),
        Decimal::from_str("1.65").unwrap()
    );

    // Nano Banana 3 & 2.1: input 1.50, text/thought 7.50, image 30.00
    for model in ["gemini-nano-banana-3", "gemini-nano-banana-2.1"] {
        // 1. Text-only output (no image tokens).
        let text_only = json!({
            "id": "v1_txt",
            "status": "completed",
            "steps": [{"type": "model_output", "content": [{"type": "text", "text": "only text"}]}],
            "usage": {
                "total_input_tokens": 1000,
                "total_output_tokens": 400,
                "total_thought_tokens": 0,
                "output_tokens_by_modality": [{"modality": "text", "tokens": 400}]
            }
        });
        let outcome = gemini::parse_response(model, 200, text_only.to_string().as_bytes(), at);
        assert_eq!(
            outcome.terminal,
            RequestOutcome::Completed,
            "{model} text-only"
        );
        // (1000*1.50 + 400*7.50) / 1e6 = 0.0045
        assert!(
            (result_cost(outcome.content.as_ref().unwrap(), at).unwrap() - 0.0045).abs() < 1e-12
        );

        // 2. Image-only output (1K image = 1120 tokens -> $0.0336 + $0.0015 input = $0.0351).
        let image_only = json!({
            "id": "v1_img",
            "status": "completed",
            "steps": [{"type": "model_output", "content": [{"type": "image", "mime_type": "image/png", "data": "AA=="}]}],
            "usage": {
                "total_input_tokens": 1000,
                "total_output_tokens": 1120,
                "total_thought_tokens": 0,
                "output_tokens_by_modality": [{"modality": "image", "tokens": 1120}]
            }
        });
        let outcome = gemini::parse_response(model, 200, image_only.to_string().as_bytes(), at);
        assert_eq!(
            outcome.terminal,
            RequestOutcome::Completed,
            "{model} image-only"
        );
        assert!(
            (result_cost(outcome.content.as_ref().unwrap(), at).unwrap() - 0.0351).abs() < 1e-12
        );

        // Older image responses lack the split needed to confirm the price.
        let mut missing_split = image_only.clone();
        missing_split["usage"]
            .as_object_mut()
            .unwrap()
            .remove("output_tokens_by_modality");
        let incomplete =
            gemini::parse_response(model, 200, missing_split.to_string().as_bytes(), at);
        assert_eq!(incomplete.terminal, RequestOutcome::Incomplete);
        let content = incomplete.content.as_ref().unwrap();
        assert_eq!(content["incomplete_reason"], "missing_output_modality");
        assert!(result_cost(content, at).is_err());

        // 3. Mixed text + image output without thought.
        let mixed = json!({
            "id": "v1_mix",
            "status": "completed",
            "steps": [{"type": "model_output", "content": [{"type": "text", "text": "caption"}]}],
            "usage": {
                "total_input_tokens": 1000,
                "total_output_tokens": 1320,
                "total_thought_tokens": 0,
                "output_tokens_by_modality": [
                    {"modality": "text", "tokens": 200},
                    {"modality": "image", "tokens": 1120}
                ]
            }
        });
        let outcome = gemini::parse_response(model, 200, mixed.to_string().as_bytes(), at);
        assert_eq!(outcome.terminal, RequestOutcome::Completed, "{model} mixed");
        // (1000*1.50 + 200*7.50 + 1120*30.00)/1e6 = (1500 + 1500 + 33600)/1e6 = 0.0366
        assert!(
            (result_cost(outcome.content.as_ref().unwrap(), at).unwrap() - 0.0366).abs() < 1e-12
        );

        // 4. Mixed text + image + thought: thought billed once at $7.50, never double-counted.
        let with_thought = json!({
            "id": "v1_th",
            "status": "completed",
            "steps": [{"type": "model_output", "content": [{"type": "text", "text": "caption"}]}],
            "usage": {
                "total_input_tokens": 1000,
                "total_output_tokens": 1320,
                "total_thought_tokens": 300,
                "total_tokens": 2620,
                "output_tokens_by_modality": [
                    {"modality": "text", "tokens": 200},
                    {"modality": "image", "tokens": 1120}
                ]
            }
        });
        let outcome = gemini::parse_response(model, 200, with_thought.to_string().as_bytes(), at);
        assert_eq!(
            outcome.terminal,
            RequestOutcome::Completed,
            "{model} with thought"
        );
        // (1000*1.50 + (200 + 300)*7.50 + 1120*30.00)/1e6 = (1500 + 3750 + 33600)/1e6 = 0.03885
        assert!(
            (result_cost(outcome.content.as_ref().unwrap(), at).unwrap() - 0.03885).abs() < 1e-12
        );

        // 5. Missing output_tokens_by_modality on image model with non-zero output -> rejected!
        let missing_mod = json!({
            "id": "v1_miss",
            "status": "completed",
            "steps": [{"type": "model_output", "content": [{"type": "text", "text": "x"}]}],
            "usage": {
                "total_input_tokens": 1000,
                "total_output_tokens": 1120,
                "total_thought_tokens": 0
            }
        });
        let outcome = gemini::parse_response(model, 200, missing_mod.to_string().as_bytes(), at);
        assert_eq!(
            outcome.terminal,
            RequestOutcome::Incomplete,
            "{model} missing modality"
        );
        assert!(matches!(outcome.usage, UsageState::Unknown { .. }));
        assert!(result_cost(outcome.content.as_ref().unwrap(), at).is_err());
    }

    // Inconsistent usage cases must never finalize a cost.
    for bad_usage in [
        // Modality sum exceeds total_output_tokens.
        json!({"total_input_tokens": 100, "total_output_tokens": 100, "total_thought_tokens": 10, "output_tokens_by_modality": [{"modality": "text", "tokens": 60}, {"modality": "image", "tokens": 60}]}),
        // Modality sum falls short of total_output_tokens.
        json!({"total_input_tokens": 100, "total_output_tokens": 100, "total_thought_tokens": 10, "output_tokens_by_modality": [{"modality": "text", "tokens": 50}]}),
        // total_tokens smaller than sum of components.
        json!({"total_input_tokens": 100, "total_output_tokens": 50, "total_thought_tokens": 20, "total_tokens": 150}),
        // Unsupported non-zero output modality.
        json!({"total_input_tokens": 100, "total_output_tokens": 50, "total_thought_tokens": 0, "output_tokens_by_modality": [{"modality": "audio", "tokens": 50}]}),
        // Missing total_thought_tokens.
        json!({"total_input_tokens": 100, "total_output_tokens": 50}),
    ] {
        assert!(
            reported_interactions_usage(&bad_usage).is_err(),
            "{bad_usage}"
        );
        let resp = json!({"id": "v1_bad", "status": "completed", "steps": [], "usage": bad_usage});
        let outcome =
            gemini::parse_response("gemini-nano-banana-3", 200, resp.to_string().as_bytes(), at);
        assert_eq!(outcome.terminal, RequestOutcome::Incomplete);
        assert!(matches!(outcome.usage, UsageState::Unknown { .. }));
        assert!(result_cost(outcome.content.as_ref().unwrap(), at).is_err());
    }

    // Image output tokens on a text-only model rate are rejected.
    let img_on_text = KnownUsage {
        tokens_in: 100,
        tokens_out: 1120,
        tokens_cached: None,
        tokens_cache_write: None,
        output_modalities: Some(OutputModalityUsage {
            total_output_tokens: 1120,
            thought_tokens: 0,
            text_tokens: 0,
            image_tokens: 1120,
        }),
    };
    assert!(
        price(
            &img_on_text,
            &standard_rates("gemini-4-hydrogen", at, 100).unwrap(),
            at
        )
        .is_err()
    );
}
