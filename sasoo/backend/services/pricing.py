"""
Sasoo - Unified Pricing Module

Single source of truth for LLM pricing across all services.
All prices are in USD per 1 million tokens.

Verified against ai.google.dev/gemini-api/docs/pricing on 2026-08-16 (paid tier);
3.8 Flash 항목은 2026-09-05에 같은 페이지로 확인했다.
Image models bill their image output separately from text output. IMAGE_PRICING
holds legacy per-image estimates; IMAGE_TOKEN_PRICING prices reported usage.

일부 모델은 단가가 날짜로 갈린다. Google이 "$0.75 through December 31, 2026.
$1.50 starting January 1, 2027." 꼴로 고시하기 때문이다. 스칼라 하나로는 두 기간을
같이 담을 수 없어서 어느 값을 넣든 반대쪽 기간에서 조용히 틀린다. 표준가는
PRICING에 두고, 한시 도입가는 만료일과 함께 INTRO_PRICING에 둔다. calc_cost가
기준일로 고른다.
"""

import json
import uuid
from collections.abc import Mapping
from datetime import date, datetime, timezone
from decimal import Decimal, ROUND_HALF_EVEN
from math import isfinite
from typing import Final, NamedTuple

# Pricing table (USD per 1M tokens). 한시 할인이 끝난 뒤의 표준가.
PRICING: dict[str, dict[str, float]] = {
    "gemini-4-hydrogen": {"input": 1.50, "output": 7.50, "cached_input": 0.075},
    # --- Gemini 3.x text ---
    "gemini-3.1-pro-preview": {"input": 2.00, "output": 12.00},
    # NOTE: >200K-token prompts are billed at $4.00 / $18.00. calc_cost applies
    # the flat rate, so long-context calls under-report. See PRO_LONG_CONTEXT.
    "gemini-3.8-flash": {"input": 1.50, "output": 7.50},  # 2026-09-02 발표(GA), 공식 pricing 확인함 (ai.google.dev, 2026-09-05); 3.7과 고시 동일, output은 thinking 토큰 포함. 2026-12-31까지는 INTRO_PRICING이 우선
    "gemini-3.7-flash": {"input": 1.50, "output": 7.50},  # 2026-08-13 발표(GA), 공식 pricing 확인함 (ai.google.dev, 2026-08-16); output은 thinking 토큰 포함. 2026-12-31까지는 INTRO_PRICING이 우선
    "gemini-3.6-flash": {"input": 1.50, "output": 7.50},  # 2026-07-21 발표, 공식 pricing 확인함 (ai.google.dev, 2026-08-16); output은 thinking 토큰 포함. 2026-12-31까지는 INTRO_PRICING이 우선
    "gemini-3.5-flash-lite": {"input": 0.30, "output": 2.50},  # 2026-07-21 발표, 공식 pricing 확인함 (ai.google.dev, 2026-07-24); output은 thinking 토큰 포함
    "gemini-3.5-flash": {"input": 1.50, "output": 9.00},
    "gemini-3-flash-preview": {"input": 0.50, "output": 3.00},
    "gemini-3.1-flash-lite": {"input": 0.25, "output": 1.50},

    # --- Gemini image models ---
    "gemini-3-pro-image": {"input": 2.00, "output": 12.00},
    "gemini-3.1-flash-image": {"input": 0.50, "output": 3.00},
    "gemini-nano-banana-2.1": {"input": 1.50, "output": 7.50},

    # --- Legacy IDs kept so historical rows in the DB still price correctly ---
    "gemini-3.1-flash-lite-preview": {"input": 0.25, "output": 1.50},
    "gemini-3-pro-image-preview": {"input": 2.00, "output": 12.00},
    "gemini-3.1-flash-image-preview": {"input": 0.50, "output": 3.00},
    "gemini-2.5-flash": {"input": 0.30, "output": 2.50},
    "gemini-2.0-flash": {"input": 0.10, "output": 0.40},
    "claude-sonnet-4-20250514": {"input": 3.00, "output": 15.00},
    "claude-sonnet-4-5-20250929": {"input": 3.00, "output": 15.00},

    # OpenAI Standard rates, verified in the 2026-09-23 migration research.
    "gpt-5.6-luna": {"input": 0.20, "cached_input": 0.02, "cache_write": 0.25, "output": 1.20},
    "gpt-6-luna": {"input": 0.10, "cached_input": 0.01, "cache_write": 0.125, "output": 0.50},
}


class IntroPrice(NamedTuple):
    """만료일이 있는 한시 도입가. through 당일까지 유효하다."""

    input: float
    output: float
    through: date


# 한시 도입가. 만료일이 지나면 PRICING의 표준가로 자동 복귀한다.
# 확인: ai.google.dev/gemini-api/docs/pricing, 2026-08-16 (paid tier, standard); 3.8은 2026-09-05.
INTRO_PRICING: dict[str, IntroPrice] = {
    "gemini-3.8-flash": IntroPrice(0.75, 3.75, date(2026, 12, 31)),
    "gemini-3.7-flash": IntroPrice(0.75, 3.75, date(2026, 12, 31)),
    "gemini-3.6-flash": IntroPrice(0.75, 3.75, date(2026, 12, 31)),
}

# Prompts above this many tokens are billed at the long-context rate.
PRO_LONG_CONTEXT_THRESHOLD = 200_000
PRO_LONG_CONTEXT: dict[str, dict[str, float]] = {
    "gemini-3.1-pro-preview": {"input": 4.00, "output": 18.00},
}
# flash 계열(3.6/3.7/3.8)에는 프롬프트 길이별 계층이 없다. 1M 문맥 전체가 같은 단가다
# (ai.google.dev/gemini-api/docs/pricing, 2026-08-16 확인, 3.8은 2026-09-05 확인).

# USD per generated image (1K-2K resolution).
IMAGE_PRICING: dict[str, float] = {
    "gemini-3-pro-image": 0.134,
    "gemini-3-pro-image-preview": 0.134,
    "gemini-3.1-flash-image": 0.067,
    "gemini-3.1-flash-image-preview": 0.067,
    # gpt-image-2, 1536x1024 (quality별 출력 토큰 차이로 장당 가격이 갈린다)
    "gpt-image-2:low": 0.005,
    "gpt-image-2:medium": 0.041,
    "gpt-image-2:high": 0.165,
}

# Standard USD rates per million tokens. The Images API reports text and image input totals.
# GPT Image 2.6 rates: developers.openai.com/api/docs/models/gpt-image-2.6-flare (2026-12-07).
IMAGE_TOKEN_PRICING: dict[str, dict[str, float]] = {
    "gpt-image-2.6-flare": {"text_input": 5.0, "image_input": 8.0, "image_output": 30.0},
    "gpt-image-2.6-sunburst": {"text_input": 5.0, "image_input": 8.0, "image_output": 30.0},
    "gpt-image-2.5-flare": {"text_input": 5.0, "image_input": 8.0, "image_output": 30.0},
    "gpt-image-2.5-sunburst": {"text_input": 5.0, "image_input": 8.0, "image_output": 30.0},
    "gemini-nano-banana-2.1": {"input": 1.50, "text_output": 7.50, "image_output": 30.00},
}

_FALLBACK = "gemini-3-flash-preview"
_FALLBACK_OPENAI = "gpt-5.6-luna"
_OPENAI_LONG_CONTEXT_THRESHOLD: Final = 272_000


class PricingUsageError(ValueError):
    def __init__(self, reason: str) -> None:
        self.reason = reason
        super().__init__(reason)


def _token_count(value: object, field: str) -> int:  # noqa: OBJECT_OK - Parse the locked result mapping boundary.
    if not isinstance(value, int) or isinstance(value, bool) or value < 0:
        raise PricingUsageError(f"{field} must be a non-negative integer")
    return value


def _fallback_for(model: str) -> str:
    """미등록 모델의 폴백 단가 — provider를 넘어가는 오산 금지(스펙 R7-1)."""
    return _FALLBACK_OPENAI if model.startswith("gpt-") else _FALLBACK


def _rate(model: str, as_of: date) -> dict[str, float]:
    """기준일에 유효한 (input, output) 단가.

    폴백은 공급사별로 갈린다 — gpt-* 를 Gemini 단가로 계산하면 비용이 조용히
    오산된다(스펙 R7-1, services/test_pricing.py가 잠근다).
    """
    intro = INTRO_PRICING.get(model)
    if intro is not None and as_of <= intro.through:
        return {"input": intro.input, "output": intro.output}
    return PRICING.get(model) or PRICING[_fallback_for(model)]


def calc_cost(
    model: str,
    input_tokens: int,
    output_tokens: int,
    *,
    as_of: date | None = None,
    cached_input_tokens: int = 0,
    cache_write_tokens: int = 0,
) -> float:
    """
    Calculate USD cost for a single LLM call.

    Args:
        model: Model identifier (e.g., "gemini-3.5-flash")
        input_tokens: Number of input tokens
        output_tokens: Number of output tokens
        as_of: 단가 기준일. 생략하면 오늘(UTC). 호출 시점에 과금되는 값을 계산하는
            함수이므로 기본값이 맞다. 원장에는 이 값을 계산해 그때그때 적재하고,
            지금은 과거 행을 다시 계산하는 경로가 없다. 테스트는 날짜를 고정해서 준다.
            로컬 타임존을 쓰면 같은 호출이 기계 설정에 따라 다른 단가를 받는다.

            과거 행을 재계산하는 경로를 새로 만든다면 반드시 그 행이 기록된 시각을
            as_of로 넘겨라. 기본값(오늘)으로 계산하면 한시 도입가가 만료된 뒤부터
            도입가 기간에 만들어진 행이 2배로 계산된다.

    Returns:
        Total cost in USD, rounded to 8 decimal places
    """
    for field, count in (
        ("input_tokens", input_tokens), ("output_tokens", output_tokens),
        ("cached_input_tokens", cached_input_tokens), ("cache_write_tokens", cache_write_tokens),
    ):
        _token_count(count, field)
    if cached_input_tokens + cache_write_tokens > input_tokens:
        raise PricingUsageError("Cache token counts exceed total input tokens")
    priced_model = model if model in PRICING else _fallback_for(model)
    if (
        input_tokens > PRO_LONG_CONTEXT_THRESHOLD
        and priced_model in PRO_LONG_CONTEXT
    ):
        pricing = PRO_LONG_CONTEXT[priced_model]
    else:
        pricing = _rate(priced_model, as_of or datetime.now(timezone.utc).date())

    long_context = priced_model.startswith("gpt-") and input_tokens > _OPENAI_LONG_CONTEXT_THRESHOLD
    rates = {key: Decimal(str(rate)) for key, rate in pricing.items()}
    input_cost = (
        (input_tokens - cached_input_tokens - cache_write_tokens) * rates["input"]
        + cached_input_tokens * rates.get("cached_input", rates["input"])
        + cache_write_tokens * rates.get("cache_write", rates["input"])
    ) * (2 if long_context else 1)
    output_cost = output_tokens * rates["output"] * (Decimal("1.5") if long_context else 1)
    cost = (input_cost + output_cost) / 1_000_000
    return float(cost.quantize(Decimal("0.00000001"), rounding=ROUND_HALF_EVEN))


def calc_result_cost(result: Mapping[str, object], *, model: str | None = None) -> float:  # noqa: OBJECT_OK - Locked migration API.
    """Price reported usage, using a cache-write upper bound when details are absent."""
    prior_total = result.get("cost_usd_prior_attempts")
    if prior_total is not None:
        if (not isinstance(prior_total, (int, float)) or isinstance(prior_total, bool)
                or not isfinite(prior_total) or prior_total < 0):
            raise PricingUsageError("Prior-attempt total must be a finite non-negative cost")
        return float(prior_total)
    used_model = result.get("model", model)
    if not isinstance(used_model, str) or not used_model:
        raise PricingUsageError("A model is required to price usage")
    if result.get("usage_complete") is False:
        raise PricingUsageError("Incomplete usage cannot be priced")
    tokens_in = _token_count(result.get("tokens_in"), "tokens_in")
    tokens_out = _token_count(result.get("tokens_out"), "tokens_out")
    if used_model == "gemini-4-hydrogen":
        cached = result.get("tokens_cached")
        return calc_cost(used_model, tokens_in, tokens_out,
                         cached_input_tokens=0 if cached is None else _token_count(cached, "tokens_cached"))
    if not used_model.startswith("gpt-"):
        return calc_cost(used_model, tokens_in, tokens_out)
    cached, written = result.get("tokens_cached"), result.get("tokens_cache_write")
    cached_count = 0 if cached is None else _token_count(cached, "tokens_cached")
    write_count = 0 if written is None else _token_count(written, "tokens_cache_write")
    if cached_count + write_count > tokens_in:
        raise PricingUsageError("Cache token counts exceed total input tokens")
    if cached is None or written is None:
        return calc_cost(used_model, tokens_in, tokens_out, cache_write_tokens=tokens_in)
    return calc_cost(used_model, tokens_in, tokens_out,
                     cached_input_tokens=cached_count, cache_write_tokens=write_count)


def calc_image_cost(model: str, image_count: int = 1, *, usage: Mapping | None = None) -> float:
    """Price request usage for token-billed images, or a legacy per-image estimate."""
    base_model = model.split(":", 1)[0]
    rates = IMAGE_TOKEN_PRICING.get(base_model)
    if base_model == "gemini-nano-banana-2.1":
        if not isinstance(usage, Mapping):
            raise PricingUsageError("Gemini image token usage is missing")
        tokens_in = _token_count(usage.get("total_input_tokens"), "total_input_tokens")
        tokens_out = _token_count(usage.get("total_output_tokens"), "total_output_tokens")
        thoughts = _token_count(usage.get("total_thought_tokens"), "total_thought_tokens")
        modalities = usage.get("output_tokens_by_modality")
        if not isinstance(modalities, list):
            raise PricingUsageError("Gemini image output modality usage is missing")
        image_out = 0
        for item in modalities:
            if not isinstance(item, Mapping):
                raise PricingUsageError("Invalid Gemini output modality usage")
            count = _token_count(item.get("tokens"), "modality tokens")
            if item.get("modality") == "image":
                image_out += count
        if image_out == 0 or image_out > tokens_out:
            raise PricingUsageError("Invalid Gemini image output token count")
        amount = (
            Decimal(tokens_in) * Decimal(str(rates["input"]))
            + Decimal(tokens_out - image_out + thoughts) * Decimal(str(rates["text_output"]))
            + Decimal(image_out) * Decimal(str(rates["image_output"]))
        ) / Decimal(1_000_000)
        return float(amount.quantize(Decimal("0.00000001"), rounding=ROUND_HALF_EVEN))
    if rates is not None:
        if not isinstance(usage, Mapping) or not isinstance(usage.get("input_tokens_details"), Mapping):
            raise PricingUsageError("Image token usage is missing")
        details = usage["input_tokens_details"]
        text_in = _token_count(details.get("text_tokens"), "text_tokens")
        image_in = _token_count(details.get("image_tokens"), "image_tokens")
        tokens_in = _token_count(usage.get("input_tokens"), "input_tokens")
        tokens_out = _token_count(usage.get("output_tokens"), "output_tokens")
        if text_in + image_in != tokens_in:
            raise PricingUsageError("Image input token details do not match total")
        # Usage covers the entire request, including every generated image.
        return round((text_in * rates["text_input"] + image_in * rates["image_input"]
                      + tokens_out * rates["image_output"]) / 1_000_000, 8)
    price = IMAGE_PRICING.get(model, IMAGE_PRICING["gemini-3.1-flash-image"])
    return round(price * image_count, 8)


def usage_record(kind: str, model: str, result: Mapping[str, object] | None = None, *,  # noqa: OBJECT_OK - Matches calc_result_cost.
                 cost_usd: float | None = None, record_id: str | None = None) -> dict:
    """One paid request of a visualization item: {"id", "kind", "model", "cost_usd", "at"}.

    cost_usd is None when usage was not reported or the request failed without a
    response; it is never guessed as 0. With result, the cost is priced from its usage.
    at is the UTC time in SQLite's created_at format, so a late regeneration is
    counted in the month it ran, not the month its run row was created.
    """
    if result is not None:
        try:
            cost_usd = calc_result_cost(result, model=model)
        except PricingUsageError:
            cost_usd = None
    return {"id": record_id or uuid.uuid4().hex, "kind": kind, "model": model, "cost_usd": cost_usd,
            "at": datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M:%S")}


def records_cost(records: list[dict]) -> float | None:
    """Total of request records, or None when any of them is unknown."""
    costs = [record.get("cost_usd") for record in records]
    return None if any(cost is None for cost in costs) else float(sum(costs))


def deduplicate_usage_records(records: list[dict]) -> list[dict]:
    """Count an identified request once; conflicting costs remain unknown."""
    result: list[dict] = []
    indexes: dict[str, int] = {}
    for record in records:
        if not isinstance(record, dict):
            continue
        identifier = record.get("id")
        if not identifier:
            result.append(dict(record))
            continue
        key = str(identifier)
        if key not in indexes:
            indexes[key] = len(result)
            result.append(dict(record))
        elif result[indexes[key]].get("cost_usd") != record.get("cost_usd"):
            result[indexes[key]]["cost_usd"] = None
    return result


def item_usage_records(item: Mapping[str, object]) -> list[dict]:  # noqa: OBJECT_OK - Stored item JSON.
    """Request records behind one stored visualization item.

    Items saved before records existed become one "legacy" record from their own
    cost field. Unpriced old Mermaid and failed items have none: nothing is invented.
    """
    records = item.get("requests")
    if isinstance(records, list):
        return [record for record in records if isinstance(record, dict)]
    model = str(item.get("model_used") or "unknown")
    # A stable id, so the same legacy item is never counted twice when records merge.
    record_id = f"legacy-{item.get('id')}-{item.get('tool')}"
    # No "at": a legacy item is counted in its run row's month.
    if item.get("cost_usd") is not None:
        return [{"id": record_id, "kind": "legacy", "model": model, "cost_usd": item["cost_usd"]}]
    if item.get("tool") in {"paperbanana", "html"} and item.get("status") == "completed":
        return [{"id": record_id, "kind": "legacy", "model": model, "cost_usd": None}]
    return []


def ledger_entries(row: Mapping[str, object]) -> list[tuple[str, float | None, str]]:  # noqa: OBJECT_OK - DB row.
    """(model, cost, month) per paid request of one analysis_results row.

    cost None means unknown. Visualization rows with request records expand into
    them, each in the month it ran ("at"); other rows, and visualization rows
    saved before records existed, are one entry in the row's created_at month.
    month is "YYYY-MM", or "" when the row has no time.
    """
    row_month = str(row.get("created_at") or "")[:7]
    if row.get("phase") == "visualization" and row.get("result"):
        try:
            data = json.loads(str(row["result"]))
        except ValueError:
            data = None
        if isinstance(data, dict) and "cost_unknown_count" in data:
            records = [r for it in data.get("items") or [] if isinstance(it, dict) for r in item_usage_records(it)]
            records += [r for r in data.get("prior_requests") or [] if isinstance(r, dict)]
            records = deduplicate_usage_records(records)
            return [(str(r.get("model") or "unknown"), r.get("cost_usd"), str(r.get("at") or row_month)[:7])
                    for r in records]
    return [(str(row.get("model_used") or "unknown"), row.get("cost_usd"), row_month)]
