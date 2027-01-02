use rust_decimal::Decimal;
use sasoo_backend::{
    analysis::{
        model_registry::{
            ALL_STAGE_KINDS, ModelSettings, StageKind, active_reading_model,
            model_settings_from_profile_key, provider_profile_key, reading_stage_rates,
            resolve_reading_stage, validate_reading_stage_effort, validate_reading_stage_request,
        },
        pricing::{KnownUsage, price},
    },
    providers::{
        anthropic, gemini,
        types::{InputPart, NewRequestSpec, ProviderInput},
    },
    types::ProviderId,
};
use std::str::FromStr;

fn settings_for(provider: ProviderId, model: &str) -> ModelSettings {
    match provider {
        ProviderId::Gemini => {
            ModelSettings::new(ProviderId::Gemini, ProviderId::Gemini, "gpt-6-luna", model).unwrap()
        }
        ProviderId::OpenAi => ModelSettings::new(
            ProviderId::OpenAi,
            ProviderId::OpenAi,
            model,
            gemini::HELIUM,
        )
        .unwrap(),
        ProviderId::Anthropic => ModelSettings::new(
            ProviderId::Anthropic,
            ProviderId::OpenAi,
            "gpt-6-luna",
            gemini::HELIUM,
        )
        .unwrap(),
    }
}

fn dummy_spec(
    provider: ProviderId,
    model: &str,
    effort: Option<&str>,
    max_output_tokens: Option<u32>,
) -> NewRequestSpec {
    NewRequestSpec {
        provider,
        single_attempt: true,
        model: model.into(),
        input: ProviderInput {
            parts: vec![InputPart::Text("hello".into())],
        },
        instructions: Some("sys".into()),
        schema: None,
        strict_schema: false,
        effort: effort.map(str::to_owned),
        previous_id: None,
        store: false,
        max_output_tokens,
        service_tier: None,
        source_identity: None,
    }
}

#[test]
fn all_six_production_models_resolve_all_fifteen_reading_stages() {
    let cases = [
        (
            ProviderId::Gemini,
            gemini::HELIUM,
            "Gemini Helium",
            4096u32,
            16384u32,
        ),
        (
            ProviderId::Gemini,
            gemini::HYDROGEN,
            "Gemini 4 Hydrogen",
            2048u32,
            8192u32,
        ),
        (
            ProviderId::Gemini,
            "gemini-4-neon",
            "Gemini 4 Neon",
            2048u32,
            8192u32,
        ),
        (
            ProviderId::OpenAi,
            "gpt-6-luna",
            "GPT-6 Luna",
            2048u32,
            8192u32,
        ),
        (
            ProviderId::OpenAi,
            "gpt-6.1-terra",
            "GPT-6.1 Terra",
            2048u32,
            8192u32,
        ),
        (
            ProviderId::Anthropic,
            anthropic::MODEL,
            "Claude Sonnet 5.6",
            4096u32,
            16384u32,
        ),
    ];

    for (provider, model, display, screen_cap, core_cap) in cases {
        let settings = settings_for(provider, model);
        assert_eq!(active_reading_model(&settings).unwrap(), model);

        let key = provider_profile_key(&settings).unwrap();
        let roundtrip = model_settings_from_profile_key(&key).unwrap();
        assert_eq!(roundtrip.ai_provider, provider);
        assert_eq!(active_reading_model(&roundtrip).unwrap(), model);

        for stage in ALL_STAGE_KINDS {
            let policy = resolve_reading_stage(stage, &settings).unwrap();
            assert_eq!(policy.provider, provider);
            assert_eq!(policy.model, model);
            assert_eq!(policy.display_name, display);
            if stage == StageKind::Skim {
                assert!(policy.local_only);
                assert_eq!(policy.max_output_tokens, 0);
                assert!(policy.effort.is_none());
            } else {
                assert!(!policy.local_only);
                assert!(policy.effort.is_some());
                assert!(policy.max_output_tokens > 0);
            }
        }
        assert_eq!(
            resolve_reading_stage(StageKind::Screen, &settings)
                .unwrap()
                .max_output_tokens,
            screen_cap
        );
        assert_eq!(
            resolve_reading_stage(StageKind::Core, &settings)
                .unwrap()
                .max_output_tokens,
            core_cap
        );
    }

    // Legacy 2027 profile aliases decode cleanly onto the unified registry.
    assert_eq!(
        active_reading_model(&model_settings_from_profile_key("helium_v1").unwrap()).unwrap(),
        gemini::HELIUM
    );
    assert_eq!(
        active_reading_model(&model_settings_from_profile_key("neon_v1").unwrap()).unwrap(),
        "gemini-4-neon"
    );
    assert_eq!(
        active_reading_model(&model_settings_from_profile_key("luna_v1").unwrap()).unwrap(),
        "gpt-6-luna"
    );
}

#[test]
fn reading_stage_request_guard_rejects_local_cross_provider_and_effort_escalation() {
    let neon = settings_for(ProviderId::Gemini, "gemini-4-neon");
    let luna = settings_for(ProviderId::OpenAi, "gpt-6-luna");

    // Local skim cannot be sent remotely.
    assert!(
        validate_reading_stage_request(
            StageKind::Skim,
            &neon,
            &dummy_spec(ProviderId::Gemini, "gemini-4-neon", Some("low"), Some(256)),
        )
        .is_err()
    );

    // Cross-provider call rejected.
    assert!(
        validate_reading_stage_request(
            StageKind::Screen,
            &neon,
            &dummy_spec(ProviderId::OpenAi, "gpt-6-luna", Some("low"), Some(2048)),
        )
        .is_err()
    );

    // Effort auto-escalation blocked on both providers.
    assert!(
        validate_reading_stage_effort(ProviderId::Gemini, "gemini-4-neon", Some("xhigh")).is_err()
    );
    assert!(
        validate_reading_stage_effort(ProviderId::OpenAi, "gpt-6-luna", Some("xhigh")).is_err()
    );
    assert!(validate_reading_stage_effort(ProviderId::OpenAi, "gpt-6-luna", Some("none")).is_err());
    assert!(validate_reading_stage_effort(ProviderId::OpenAi, "gpt-6-luna", Some("max")).is_err());

    // Valid requests succeed within policy caps; over-cap fails.
    assert!(
        validate_reading_stage_request(
            StageKind::Screen,
            &luna,
            &dummy_spec(ProviderId::OpenAi, "gpt-6-luna", Some("low"), Some(2048)),
        )
        .is_ok()
    );
    assert!(
        validate_reading_stage_request(
            StageKind::Screen,
            &luna,
            &dummy_spec(ProviderId::OpenAi, "gpt-6-luna", Some("low"), Some(2049)),
        )
        .is_err()
    );
}

#[test]
fn strict_reading_pricing_matches_neon_luna_and_rejects_mismatched_models() {
    let at = 1797724800000i64; // 2026-12-20 UTC

    // Neon: 10,000 uncached + 2,000 cached + 2,000 billed output => 0.0603 USD
    let neon = settings_for(ProviderId::Gemini, "gemini-4-neon");
    let neon_usage = KnownUsage {
        tokens_in: 12_000,
        tokens_out: 2_000,
        tokens_cached: Some(2_000),
        tokens_cache_write: None,
        output_modalities: None,
    };
    let neon_rates = reading_stage_rates(&neon, "gemini-4-neon", at, neon_usage.tokens_in).unwrap();
    assert_eq!(
        price(&neon_usage, &neon_rates, at).unwrap(),
        Decimal::from_str("0.0603").unwrap()
    );

    // Luna: 10,000 ordinary + 2,000 cached + 0 write + 2,000 output => 0.00202 USD
    let luna = settings_for(ProviderId::OpenAi, "gpt-6-luna");
    let luna_usage = KnownUsage {
        tokens_in: 12_000,
        tokens_out: 2_000,
        tokens_cached: Some(2_000),
        tokens_cache_write: Some(0),
        output_modalities: None,
    };
    let luna_rates = reading_stage_rates(&luna, "gpt-6-luna", at, luna_usage.tokens_in).unwrap();
    assert_eq!(
        price(&luna_usage, &luna_rates, at).unwrap(),
        Decimal::from_str("0.00202").unwrap()
    );

    // Luna long-context threshold: 272,000 (standard) vs 272,001 (2x input, 1.5x output).
    assert!(
        !reading_stage_rates(&luna, "gpt-6-luna", at, 272_000)
            .unwrap()
            .long_context
    );
    assert!(
        reading_stage_rates(&luna, "gpt-6-luna", at, 272_001)
            .unwrap()
            .long_context
    );

    let claude = settings_for(ProviderId::Anthropic, anthropic::MODEL);
    assert!(reading_stage_rates(&claude, anthropic::MODEL, at, 1_000).is_ok());
    assert!(model_settings_from_profile_key("anthropic:unknown-model").is_err());

    // Mismatched or unknown model rejected with no silent legacy fallback.
    assert!(reading_stage_rates(&neon, "gpt-6-luna", at, 1_000).is_err());
    assert!(reading_stage_rates(&neon, "unknown-model", at, 1_000).is_err());
}
