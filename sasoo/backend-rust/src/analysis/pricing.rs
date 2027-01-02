use crate::error::{Result, SasooError};
use crate::types::UtcMillis;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::Value;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutputModalityUsage {
    /// Raw `total_output_tokens` reported by Gemini Interactions (excludes thought tokens).
    pub total_output_tokens: u64,
    /// Raw `total_thought_tokens` reported by Gemini Interactions (billed at text/thought rate).
    pub thought_tokens: u64,
    /// Sum of `output_tokens_by_modality` entries with `modality == "text"`.
    pub text_tokens: u64,
    /// Sum of `output_tokens_by_modality` entries with `modality == "image"`.
    pub image_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KnownUsage {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub tokens_cached: Option<u64>,
    pub tokens_cache_write: Option<u64>,
    pub output_modalities: Option<OutputModalityUsage>,
}

#[derive(Debug, Clone)]
pub struct PinnedRates {
    pub model: String,
    pub source_sha256: &'static str,
    pub valid_utc_day: i64,
    pub priced_tokens_in: u64,
    pub input: Decimal,
    pub output: Decimal,
    /// Separate per-1M USD rate for image output tokens (e.g. Nano Banana 2.1 / 3).
    pub image_output: Option<Decimal>,
    pub cached_input: Decimal,
    pub cache_write: Decimal,
    pub long_context: bool,
}

// Standard implicit cache reads, USD per million tokens.
pub const HELIUM_CACHED_INPUT: &str = "0.075";

/// Provenance tag for the current standard pricing schedule verified on 2026-12-14.
/// Separate from `LEGACY_RATES_SOURCE_SHA256`, which reproduces the frozen Python
/// `services/pricing.py` fixture in `tests/pricing_contract.rs`.
pub const STANDARD_RATES_SOURCE: &str = "official-standard-pricing-2026-12-14";
pub const LEGACY_RATES_SOURCE_SHA256: &str =
    "1667bf86faa63cc1652aab82469030e6362967ce88878592b7d33616d8a1934b";

fn invalid(reason: &str) -> SasooError {
    SasooError::InvalidInput(reason.into())
}
fn decimal(value: &str) -> Decimal {
    Decimal::from_str(value).expect("Pinned decimal rate must be valid")
}

fn non_negative_u64(value: Option<&Value>, field: &str) -> Result<u64> {
    value
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid(&format!("{field} must be a non-negative integer")))
}

/// Parse and cross-check `output_tokens_by_modality` against `total_output_tokens`
/// and `total_thought_tokens`. Per the official Gemini Interactions schema,
/// `output_tokens_by_modality` partitions `total_output_tokens`, while
/// `total_thought_tokens` is reported separately and must not be double-counted.
pub fn parse_output_modalities(
    modalities: &Value,
    total_output_tokens: u64,
    thought_tokens: u64,
    expected_tokens_out: u64,
) -> Result<OutputModalityUsage> {
    let items = modalities
        .as_array()
        .ok_or_else(|| invalid("output_tokens_by_modality must be an array"))?;
    let mut text_tokens = 0u64;
    let mut image_tokens = 0u64;
    for item in items {
        let obj = item
            .as_object()
            .ok_or_else(|| invalid("output_tokens_by_modality item must be an object"))?;
        let modality = obj
            .get("modality")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("output_tokens_by_modality modality must be a string"))?;
        let tokens = non_negative_u64(obj.get("tokens"), "modality tokens")?;
        match modality {
            "text" => {
                text_tokens = text_tokens
                    .checked_add(tokens)
                    .ok_or_else(|| invalid("Output modality token count overflows"))?;
            }
            "image" => {
                image_tokens = image_tokens
                    .checked_add(tokens)
                    .ok_or_else(|| invalid("Output modality token count overflows"))?;
            }
            "audio" | "video" | "document" if tokens == 0 => {}
            "audio" | "video" | "document" => {
                return Err(invalid(
                    "Unsupported non-zero output modality cannot be priced",
                ));
            }
            _ => {
                return Err(invalid("Unknown output modality in usage"));
            }
        }
    }
    let modality_sum = text_tokens
        .checked_add(image_tokens)
        .ok_or_else(|| invalid("Output modality token count overflows"))?;
    if modality_sum != total_output_tokens {
        return Err(invalid(
            "Output modality token counts do not match total_output_tokens",
        ));
    }
    if total_output_tokens
        .checked_add(thought_tokens)
        .is_none_or(|sum| sum != expected_tokens_out)
    {
        return Err(invalid(
            "Output and thought token counts do not match tokens_out",
        ));
    }
    Ok(OutputModalityUsage {
        total_output_tokens,
        thought_tokens,
        text_tokens,
        image_tokens,
    })
}

/// Parse raw Gemini Interactions `usage` JSON (`total_input_tokens`,
/// `total_output_tokens`, `total_thought_tokens`, optional `output_tokens_by_modality`,
/// `total_cached_tokens`, `total_tool_use_tokens`, `total_tokens`).
pub fn reported_interactions_usage(usage: &Value) -> Result<KnownUsage> {
    if !usage.is_object() {
        return Err(invalid("Interactions usage must be an object"));
    }
    let tokens_in = non_negative_u64(usage.get("total_input_tokens"), "total_input_tokens")?;
    let total_output_tokens =
        non_negative_u64(usage.get("total_output_tokens"), "total_output_tokens")?;
    let thought_tokens =
        non_negative_u64(usage.get("total_thought_tokens"), "total_thought_tokens")?;
    let tokens_out = total_output_tokens
        .checked_add(thought_tokens)
        .ok_or_else(|| invalid("Output and thought token counts overflow"))?;
    let tokens_cached = match usage.get("total_cached_tokens") {
        None | Some(Value::Null) => None,
        other => Some(non_negative_u64(other, "total_cached_tokens")?),
    };
    let tool_use_tokens = match usage.get("total_tool_use_tokens") {
        None | Some(Value::Null) => 0u64,
        other => non_negative_u64(other, "total_tool_use_tokens")?,
    };
    if let Some(total_value) = usage.get("total_tokens").filter(|v| !v.is_null()) {
        let total = non_negative_u64(Some(total_value), "total_tokens")?;
        let minimum = tokens_in
            .checked_add(tokens_out)
            .and_then(|n| n.checked_add(tool_use_tokens))
            .ok_or_else(|| invalid("Token total overflows"))?;
        if total < minimum {
            return Err(invalid(
                "total_tokens is smaller than component token counts",
            ));
        }
    }
    let output_modalities = match usage.get("output_tokens_by_modality") {
        None | Some(Value::Null) => None,
        Some(modalities) => Some(parse_output_modalities(
            modalities,
            total_output_tokens,
            thought_tokens,
            tokens_out,
        )?),
    };
    let result = KnownUsage {
        tokens_in,
        tokens_out,
        tokens_cached,
        tokens_cache_write: None,
        output_modalities,
    };
    validate_usage(&result)?;
    Ok(result)
}

/// Parse raw Gemini Decisions API `usage` JSON (`gemini-decision-1` produces 0 output tokens).
pub fn reported_decision_usage(usage: &Value) -> Result<KnownUsage> {
    if !usage.is_object() {
        return Err(invalid("Decision usage must be an object"));
    }
    let tokens_in = non_negative_u64(usage.get("total_input_tokens"), "total_input_tokens")?;
    let tokens_out = match usage.get("total_output_tokens") {
        None | Some(Value::Null) => 0u64,
        other => non_negative_u64(other, "total_output_tokens")?,
    };
    if tokens_out != 0 {
        return Err(invalid("Decisions API must report 0 output tokens"));
    }
    let thought_tokens = match usage.get("total_thought_tokens") {
        None | Some(Value::Null) => 0u64,
        other => non_negative_u64(other, "total_thought_tokens")?,
    };
    if thought_tokens != 0 {
        return Err(invalid("Decisions API must report 0 thought tokens"));
    }
    if let Some(total_value) = usage.get("total_tokens").filter(|v| !v.is_null()) {
        let total = non_negative_u64(Some(total_value), "total_tokens")?;
        if total < tokens_in {
            return Err(invalid("total_tokens is smaller than total_input_tokens"));
        }
    }
    let result = KnownUsage {
        tokens_in,
        tokens_out: 0,
        tokens_cached: None,
        tokens_cache_write: None,
        output_modalities: None,
    };
    validate_usage(&result)?;
    Ok(result)
}

pub fn reported_usage(value: &Value) -> Result<KnownUsage> {
    if value.get("usage_complete") == Some(&Value::Bool(false)) {
        return Err(invalid("Incomplete usage cannot be priced"));
    }
    let count = |field: &str| non_negative_u64(value.get(field), field);
    let optional = |field: &str| match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        _ => count(field).map(Some),
    };
    let tokens_in = count("tokens_in")?;
    let tokens_out = count("tokens_out")?;
    let output_modalities = match value.get("output_tokens_by_modality") {
        None | Some(Value::Null) => None,
        Some(modalities) => {
            let total_output_tokens = count("total_output_tokens")?;
            let thought_tokens = count("tokens_thought")?;
            Some(parse_output_modalities(
                modalities,
                total_output_tokens,
                thought_tokens,
                tokens_out,
            )?)
        }
    };
    let result = KnownUsage {
        tokens_in,
        tokens_out,
        tokens_cached: optional("tokens_cached")?,
        tokens_cache_write: optional("tokens_cache_write")?,
        output_modalities,
    };
    validate_usage(&result)?;
    Ok(result)
}

fn validate_usage(usage: &KnownUsage) -> Result<()> {
    if usage
        .tokens_cached
        .unwrap_or(0)
        .checked_add(usage.tokens_cache_write.unwrap_or(0))
        .is_none_or(|n| n > usage.tokens_in)
    {
        return Err(invalid("Cache token counts exceed total input tokens"));
    }
    if let Some(m) = &usage.output_modalities {
        if m.text_tokens
            .checked_add(m.image_tokens)
            .is_none_or(|sum| sum != m.total_output_tokens)
        {
            return Err(invalid(
                "Output modality token counts do not match total_output_tokens",
            ));
        }
        if m.total_output_tokens
            .checked_add(m.thought_tokens)
            .is_none_or(|sum| sum != usage.tokens_out)
        {
            return Err(invalid(
                "Output and thought token counts do not match tokens_out",
            ));
        }
    }
    Ok(())
}

pub fn price(usage: &KnownUsage, rates: &PinnedRates, at: UtcMillis) -> Result<Decimal> {
    validate_usage(usage)?;
    if usage.tokens_in != rates.priced_tokens_in {
        return Err(invalid("Pinned rates belong to different input usage"));
    }
    if at.div_euclid(86_400_000) != rates.valid_utc_day {
        return Err(invalid("Pinned rates belong to a different UTC date"));
    }
    if rates.model.starts_with("gpt-") && rates.long_context != (usage.tokens_in > 272_000) {
        return Err(invalid("Pinned rates belong to a different context tier"));
    }
    if [
        rates.input,
        rates.output,
        rates.cached_input,
        rates.cache_write,
    ]
    .iter()
    .any(|v| *v < Decimal::ZERO)
        || rates.image_output.is_some_and(|v| v < Decimal::ZERO)
    {
        return Err(invalid("Rates must be non-negative"));
    }
    let (cached, written) = if rates.model.starts_with("gpt-") {
        match (usage.tokens_cached, usage.tokens_cache_write) {
            (Some(c), Some(w)) => (c, w),
            _ => (0, usage.tokens_in),
        }
    } else if matches!(
        rates.model.as_str(),
        crate::providers::gemini::HYDROGEN | crate::providers::gemini::HELIUM | "gemini-4-neon"
    ) {
        (usage.tokens_cached.unwrap_or(0), 0)
    } else if rates.model == crate::providers::anthropic::MODEL {
        (
            usage.tokens_cached.unwrap_or(0),
            usage.tokens_cache_write.unwrap_or(0),
        )
    } else {
        (0, 0)
    };
    let ordinary = usage.tokens_in - cached - written;
    let mul = |tokens: u64, rate: Decimal| {
        Decimal::from(tokens)
            .checked_mul(rate)
            .ok_or_else(|| invalid("Cost exceeds decimal range"))
    };
    let add = |a: Decimal, b: Decimal| {
        a.checked_add(b)
            .ok_or_else(|| invalid("Cost exceeds decimal range"))
    };
    let input = add(
        add(
            mul(ordinary, rates.input)?,
            mul(cached, rates.cached_input)?,
        )?,
        mul(written, rates.cache_write)?,
    )?;
    let input = input
        .checked_mul(if rates.long_context {
            decimal("2")
        } else {
            Decimal::ONE
        })
        .ok_or_else(|| invalid("Cost exceeds decimal range"))?;
    let raw_output = match (rates.image_output, &usage.output_modalities) {
        (Some(image_rate), Some(modalities)) => {
            let text_and_thought = modalities
                .text_tokens
                .checked_add(modalities.thought_tokens)
                .ok_or_else(|| invalid("Cost exceeds decimal range"))?;
            add(
                mul(text_and_thought, rates.output)?,
                mul(modalities.image_tokens, image_rate)?,
            )?
        }
        (Some(_), None) if usage.tokens_out == 0 => Decimal::ZERO,
        (Some(_), None) => {
            return Err(invalid("Image model output modality breakdown is required"));
        }
        (None, Some(modalities)) if modalities.image_tokens > 0 => {
            return Err(invalid(
                "Image output tokens cannot be priced with a text-only model rate",
            ));
        }
        (None, _) => mul(usage.tokens_out, rates.output)?,
    };
    let output = raw_output
        .checked_mul(if rates.long_context {
            decimal("1.5")
        } else {
            Decimal::ONE
        })
        .ok_or_else(|| invalid("Cost exceeds decimal range"))?;
    let total = add(input, output)?
        .checked_div(decimal("1000000"))
        .ok_or_else(|| invalid("Cost exceeds decimal range"))?;
    Ok(total.round_dp_with_strategy(8, RoundingStrategy::MidpointNearestEven))
}

/// Current standard API rates (USD per 1M tokens, Paid Standard tier, global endpoint).
///
/// Verified 2026-12-14 against official pricing tables:
/// - `gpt-6-luna` (OpenAI, effective 2026-09-22): input $0.10, output $0.50,
///   cached input $0.01, cache write $0.125 (30m retention); >272k input: 2x input, 1.5x output.
/// - `gpt-6.1-terra` (OpenAI, effective 2026-10-26): input $1.00, output $5.00,
///   cached input $0.05, cache write $1.25 (30m retention); >272k input: 2x input, 1.5x output.
/// - `gemini-4-hydrogen` (Google Gemini API, GA 2026-11-12, 1M flat context):
///   input $1.50, output incl. thinking $7.50 (implicit cache read $0.075 documented;
///   non-global regional endpoints carry a +10% uplift not represented here).
/// - `gemini-4-neon` (Google Gemini API, GA 2026-11-18, Paid tier only, 1M flat context):
///   input $3.00, output incl. thinking $15.00 (implicit cache read $0.15 documented).
/// - `gemini-nano-banana-3` (GA 2026-12-08) / `gemini-nano-banana-2.1` (GA 2026-10-06):
///   input $1.50, text & thinking output $7.50, image output $30.00.
/// - `gemini-decision-1` (v1beta, 0 output tokens): input $0.10, output $0.00.
///
/// Never falls back silently to another model; unknown models return an error.
pub fn standard_rates(model: &str, at: UtcMillis, tokens_in: u64) -> Result<PinnedRates> {
    let (input, output, image_output, cached, write) = match model {
        "gpt-6-luna" => ("0.10", "0.50", None, "0.01", "0.125"),
        "gpt-6.1-terra" => ("1.00", "5.00", None, "0.05", "1.25"),
        crate::providers::gemini::HELIUM => ("1.50", "7.50", None, HELIUM_CACHED_INPUT, "1.50"),
        "gemini-4-hydrogen" => ("1.50", "7.50", None, HELIUM_CACHED_INPUT, "1.50"),
        "gemini-4-neon" => ("3.00", "15.00", None, "0.15", "3.00"),
        "gemini-nano-banana-3" | "gemini-nano-banana-2.1" => {
            ("1.50", "7.50", Some("30.00"), "1.50", "1.50")
        }
        "gemini-decision-1" => ("0.10", "0.00", None, "0.10", "0.10"),
        crate::providers::anthropic::MODEL => ("2.00", "10.00", None, "0.10", "2.50"),
        _ => return Err(invalid("Standard model rate is unavailable")),
    };
    Ok(PinnedRates {
        model: model.into(),
        source_sha256: match model {
            crate::providers::gemini::HELIUM => "google-ai-studio-helium-standard-2026-12-20",
            crate::providers::anthropic::MODEL => "anthropic-standard-pricing-2027-01-02",
            _ => STANDARD_RATES_SOURCE,
        },
        valid_utc_day: at.div_euclid(86_400_000),
        priced_tokens_in: tokens_in,
        input: decimal(input),
        output: decimal(output),
        image_output: image_output.map(decimal),
        cached_input: decimal(cached),
        cache_write: decimal(write),
        long_context: model.starts_with("gpt-") && tokens_in > 272_000,
    })
}

/// Resolve current standard rates for supported modern models, falling back to
/// `legacy_rates` only for historical Python-era models preserved for replay.
pub fn rates_for_model(model: &str, at: UtcMillis, tokens_in: u64) -> Result<PinnedRates> {
    match standard_rates(model, at, tokens_in) {
        Ok(rates) => Ok(rates),
        Err(_) => legacy_rates(model, at, tokens_in),
    }
}

pub fn python_quantize_8(text: &str) -> Result<String> {
    let value = Decimal::from_str(text)
        .map_err(|_| invalid("Invalid decimal value"))?
        .round_dp_with_strategy(8, RoundingStrategy::MidpointNearestEven);
    let mut scaled = value;
    scaled.rescale(8);
    python_decimal_str(&scaled.to_string())
}

// Rates are copied from the frozen Python `services/pricing.py` revision for
// historical contract reproduction (`tests/pricing_contract.rs`), not current prices.
pub fn legacy_rates(model: &str, at: UtcMillis, tokens_in: u64) -> Result<PinnedRates> {
    if model == crate::providers::gemini::HELIUM {
        return standard_rates(model, at, tokens_in);
    }
    let selected = match model {
        crate::providers::gemini::HYDROGEN => model,
        "gemini-3.1-pro-preview" => model,
        "gemini-3.8-flash" => model,
        "gemini-3.7-flash" => model,
        "gemini-3.6-flash" => model,
        "gemini-3.5-flash-lite" => model,
        "gemini-3.5-flash" => model,
        "gemini-3-flash-preview" => model,
        "gemini-3.1-flash-lite" => model,
        "gemini-3-pro-image" => model,
        "gemini-3.1-flash-image" => model,
        "gemini-nano-banana-2.1" => model,
        "gemini-3.1-flash-lite-preview" => model,
        "gemini-3-pro-image-preview" => model,
        "gemini-3.1-flash-image-preview" => model,
        "gemini-2.5-flash" => model,
        "gemini-2.0-flash" => model,
        "claude-sonnet-4-20250514" => model,
        "claude-sonnet-4-5-20250929" => model,
        "gpt-5.6-luna" => model,
        "gpt-6-luna" => model,
        _ if model.starts_with("gpt-") => "gpt-5.6-luna",
        _ => "gemini-3-flash-preview",
    };
    let (input, output, cached, write) = match selected {
        crate::providers::gemini::HYDROGEN => ("1.5", "7.5", "0.075", "1.5"),
        "gemini-3.1-pro-preview" => ("2.0", "12.0", "2.0", "2.0"),
        "gemini-3.8-flash" => ("1.5", "7.5", "1.5", "1.5"),
        "gemini-3.7-flash" => ("1.5", "7.5", "1.5", "1.5"),
        "gemini-3.6-flash" => ("1.5", "7.5", "1.5", "1.5"),
        "gemini-3.5-flash-lite" => ("0.3", "2.5", "0.3", "0.3"),
        "gemini-3.5-flash" => ("1.5", "9.0", "1.5", "1.5"),
        "gemini-3-flash-preview" => ("0.5", "3.0", "0.5", "0.5"),
        "gemini-3.1-flash-lite" => ("0.25", "1.5", "0.25", "0.25"),
        "gemini-3-pro-image" => ("2.0", "12.0", "2.0", "2.0"),
        "gemini-3.1-flash-image" => ("0.5", "3.0", "0.5", "0.5"),
        "gemini-nano-banana-2.1" => ("1.5", "7.5", "1.5", "1.5"),
        "gemini-3.1-flash-lite-preview" => ("0.25", "1.5", "0.25", "0.25"),
        "gemini-3-pro-image-preview" => ("2.0", "12.0", "2.0", "2.0"),
        "gemini-3.1-flash-image-preview" => ("0.5", "3.0", "0.5", "0.5"),
        "gemini-2.5-flash" => ("0.3", "2.5", "0.3", "0.3"),
        "gemini-2.0-flash" => ("0.1", "0.4", "0.1", "0.1"),
        "claude-sonnet-4-20250514" => ("3.0", "15.0", "3.0", "3.0"),
        "claude-sonnet-4-5-20250929" => ("3.0", "15.0", "3.0", "3.0"),
        "gpt-5.6-luna" => ("0.2", "1.2", "0.02", "0.25"),
        "gpt-6-luna" => ("0.1", "0.5", "0.01", "0.125"),
        _ => return Err(invalid("Pinned model rate is unavailable")),
    };
    let (input, output) = if matches!(
        selected,
        "gemini-3.8-flash" | "gemini-3.7-flash" | "gemini-3.6-flash"
    ) && at < 1798761600000
    {
        ("0.75", "3.75")
    } else if selected == "gemini-3.1-pro-preview" && tokens_in > 200_000 {
        ("4.0", "18.0")
    } else {
        (input, output)
    };
    let (cached, write) =
        if selected.starts_with("gpt-") || selected == crate::providers::gemini::HYDROGEN {
            (cached, write)
        } else {
            (input, input)
        };
    Ok(PinnedRates {
        model: selected.into(),
        source_sha256: LEGACY_RATES_SOURCE_SHA256,
        valid_utc_day: at.div_euclid(86_400_000),
        priced_tokens_in: tokens_in,
        input: decimal(input),
        output: decimal(output),
        image_output: None,
        cached_input: decimal(cached),
        cache_write: decimal(write),
        long_context: selected.starts_with("gpt-") && tokens_in > 272_000,
    })
}

pub fn python_decimal_str(text: &str) -> Result<String> {
    let (sign, text) = if let Some(value) = text.strip_prefix('-') {
        ("-", value)
    } else {
        ("", text.strip_prefix('+').unwrap_or(text))
    };
    let mut exponents = text.split(['e', 'E']);
    let mantissa = exponents.next().unwrap_or("");
    let exponent = exponents
        .next()
        .map_or(Ok(0), |v| v.parse::<i32>())
        .map_err(|_| invalid("Invalid decimal exponent"))?;
    if exponents.next().is_some() {
        return Err(invalid("Invalid decimal value"));
    }
    let mut parts = mantissa.split('.');
    let whole = parts.next().unwrap_or("");
    let fraction = parts.next().unwrap_or("");
    if parts.next().is_some()
        || whole.is_empty() && fraction.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(invalid("Invalid decimal value"));
    }
    let combined = format!("{whole}{fraction}");
    let digits = combined.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let exponent = exponent
        .checked_sub(
            i32::try_from(fraction.len()).map_err(|_| invalid("Decimal exceeds string range"))?,
        )
        .ok_or_else(|| invalid("Decimal exceeds string range"))?;
    let adjusted = exponent
        .checked_add(digits.len() as i32 - 1)
        .ok_or_else(|| invalid("Decimal exceeds string range"))?;
    if exponent > 0 || adjusted < -6 {
        let tail = if digits.len() > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        return Ok(format!(
            "{sign}{}{tail}E{}{adjusted}",
            &digits[..1],
            if adjusted >= 0 { "+" } else { "" }
        ));
    }
    let position = digits.len() as i32 + exponent;
    let fixed = if position <= 0 {
        format!("0.{}{digits}", "0".repeat((-position) as usize))
    } else if position as usize >= digits.len() {
        format!("{digits}{}", "0".repeat(position as usize - digits.len()))
    } else {
        format!(
            "{}.{}",
            &digits[..position as usize],
            &digits[position as usize..]
        )
    };
    Ok(format!("{sign}{fixed}"))
}

/// Use only rates saved at dispatch. The reservation assumes no cache hits.
/// Never substitute a current model rate or the reservation for a missing price.
pub(crate) fn frozen_request_estimate(spec: &Value, usage: &KnownUsage) -> Option<Decimal> {
    validate_usage(usage).ok()?;
    let component = |name: &str, tokens: u64| {
        let field = &spec[name];
        let rate = match field {
            Value::String(s) => Decimal::from_str_exact(s).ok()?,
            Value::Number(n) => Decimal::from_str_exact(&n.to_string()).ok()?,
            _ => return None,
        };
        if rate < Decimal::ZERO {
            return None;
        }
        rate.checked_mul(Decimal::from(tokens))
    };
    let cached = if spec["model"] == crate::providers::gemini::HELIUM {
        usage.tokens_cached.unwrap_or(0)
    } else {
        0
    };
    let mut input = component(
        "input_usd_per_million",
        usage.tokens_in.checked_sub(cached)?,
    )?;
    if cached > 0 {
        input = input.checked_add(component("cached_input_usd_per_million", cached)?)?;
    }
    let output = component("output_usd_per_million", usage.tokens_out)?;
    input
        .checked_add(output)?
        .checked_div(Decimal::from(1_000_000))
}
