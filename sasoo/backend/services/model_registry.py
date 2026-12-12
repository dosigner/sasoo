"""Sasoo - provider x role 모델 레지스트리.

phase가 어떤 모델을 어느 사고량으로 돌릴지 한곳에서 정한다.
services/models.py가 "무엇이 있는가"라면 여기는 "언제 무엇을 쓰는가"다.

Gemini text roles use Hydrogen. Low is used for extraction and triage,
medium for interactive chat and synthesis, and high for demanding reasoning.
OpenAI roles use one Luna model with task-specific effort.
Use xhigh for deep_dive by user choice on 2026-10-07.
The four-paper single-run sweep did not establish a universal optimum.
Other role efforts stay at their existing values.
"""

from dataclasses import dataclass
from typing import Literal

from services.models import (
    MODEL_HYDROGEN,
    MODEL_IMAGE,
    MODEL_IMAGE_OPENAI,
    MODEL_LUNA,
)

Provider = Literal["openai", "gemini"]


@dataclass(frozen=True, slots=True)
class ModelChoice:
    model: str
    effort: str | None


_REGISTRY: dict[str, dict[str, ModelChoice]] = {
    "gemini": {
        "screening": ModelChoice(MODEL_HYDROGEN, "low"),
        "visual": ModelChoice(MODEL_HYDROGEN, "low"),
        "pdf_parse": ModelChoice(MODEL_HYDROGEN, "low"),
        "citation": ModelChoice(MODEL_HYDROGEN, "low"),
        "recipe": ModelChoice(MODEL_HYDROGEN, "medium"),
        "deep_dive": ModelChoice(MODEL_HYDROGEN, "high"),
        "viz_planning": ModelChoice(MODEL_HYDROGEN, "medium"),
        "mermaid": ModelChoice(MODEL_HYDROGEN, "high"),
        "chat": ModelChoice(MODEL_HYDROGEN, "medium"),
        "figure_explain": ModelChoice(MODEL_HYDROGEN, "high"),
        "figure_resolver": ModelChoice(MODEL_HYDROGEN, "low"),
        "table_resolver": ModelChoice(MODEL_HYDROGEN, "low"),
        "subfigure": ModelChoice(MODEL_HYDROGEN, "low"),
        "naming": ModelChoice(MODEL_HYDROGEN, "low"),
        "viz_image_plan": ModelChoice(MODEL_HYDROGEN, "medium"),
        "synthesis": ModelChoice(MODEL_HYDROGEN, "medium"),
        "image": ModelChoice(MODEL_IMAGE, None),
    },
    "openai": {
        "screening": ModelChoice(MODEL_LUNA, "low"),
        "visual": ModelChoice(MODEL_LUNA, "low"),
        # Keep low for PDF parsing; the older box_2d check did not test GPT-6 Luna.
        "pdf_parse": ModelChoice(MODEL_LUNA, "low"),
        "citation": ModelChoice(MODEL_LUNA, "low"),
        "recipe": ModelChoice(MODEL_LUNA, "medium"),
        "deep_dive": ModelChoice(MODEL_LUNA, "xhigh"),
        "viz_planning": ModelChoice(MODEL_LUNA, "medium"),
        "mermaid": ModelChoice(MODEL_LUNA, "high"),  # gemini 열과 같은 의도(2026-09-06)
        "chat": ModelChoice(MODEL_LUNA, "low"),
        "figure_explain": ModelChoice(MODEL_LUNA, "medium"),
        "figure_resolver": ModelChoice(MODEL_LUNA, "low"),
        "table_resolver": ModelChoice(MODEL_LUNA, "low"),
        "subfigure": ModelChoice(MODEL_LUNA, "low"),
        "naming": ModelChoice(MODEL_LUNA, "low"),
        "viz_image_plan": ModelChoice(MODEL_LUNA, "medium"),
        # Phase 5 종합 스테이지, effort는 3편 게이트에서 high와 비교 후 확정(스펙 §5.2)
        "synthesis": ModelChoice(MODEL_LUNA, "medium"),
        "image": ModelChoice(MODEL_IMAGE_OPENAI, None),
    },
}

ROLES: tuple[str, ...] = tuple(_REGISTRY["gemini"])


def resolve(role: str, provider: str) -> ModelChoice:
    """role과 provider로 (모델, effort)를 정한다.

    Raises:
        KeyError: 등록되지 않은 provider 또는 role.
    """
    try:
        by_role = _REGISTRY[provider]
    except KeyError:
        raise KeyError(f"unknown provider: {provider!r}") from None
    try:
        return by_role[role]
    except KeyError:
        raise KeyError(f"unknown role: {role!r}") from None


# role별 provider 오버라이드. 지금은 비어 있다(DEC-022, 2026-09-06).
# 이력: DEC-019(2026-08-29)가 deep_dive를 OpenAI Luna로 보냈다. Gemini 3.7 Flash가 이 role에서만
# 확률적으로 폭주해 출력 상한에 걸리고, 그때 required가 아닌 부가 필드가 오류 없이 사라졌기
# 때문이다(프롬프트 정형 문구 제거로는 4/4→2/4, Luna는 42/42 무폭주.
# RESEARCH/2026-08-29-provider-chain-token-convergence.md 6장). 대가는 deep_dive 지연 약 90초였다.
# 해제 근거: FLASH_HQ가 3.8 Flash로 올라간 뒤 같은 VLA 6편을 같은 체인·상한으로 재실행해 폭주 0/6,
# 14/14 필드, 출력 2,805~3,444(상한 16k의 18~22%), 16~23초(RESEARCH/2026-09-06-vla6-gemini-3-8.md).
# 기제(provider_for_role, analysis_routes의 체인 갈림 배선)는 남긴다 — 폭주가 재발하면 항목 하나로
# 되돌릴 수 있다. 상한 16k와 salvage_truncated_json은 그대로라 재발 시 손해는 유한하다.
# 잠금: services/test_model_registry.py::TestProviderForRole
_ROLE_PROVIDER_OVERRIDE: dict[str, Provider] = {}


async def provider_for_role(role: str) -> str:
    """role의 유효 provider. 오버라이드가 있고 그 키가 등록돼 있으면 그쪽을 쓴다.

    키가 없으면 조용히 기본 provider로 돌아간다 — deep_dive를 아예 못 돌리는 것보다
    폭주 위험을 안고 돌리는 편이 낫다. 지연 import 이유는 active_provider와 같다.
    """
    from api.settings import _get_all_settings, _resolve_active_provider

    settings = await _get_all_settings()
    base = _resolve_active_provider(settings, settings.get("ai_provider")) or "gemini"
    override = _ROLE_PROVIDER_OVERRIDE.get(role)
    if override and override != base and str(settings.get(f"{override}_api_key") or "").strip():
        return override
    return base


async def active_provider() -> str:
    """현재 유효 provider. 설정(ai_provider)을 키 가용성으로 보정한 값.

    api.settings의 _resolve_active_provider(기존 함수, 재구현하지 않음)를
    그대로 호출한다. None(둘 다 키 없음)이면 "gemini"를 돌려준다 — 이 경우
    어차피 분석 /run이 키 사전 점검에서 거절하므로 여기서 죽지 않는 것이 낫다.

    함수 내부에서 지연 import하는 이유: api.settings가 임포트 시점에 무거운
    라우터 의존성을 끌고 오고, model_registry는 services 계층이라 api 계층을
    모듈 최상단에서 import하면 순환 import가 된다.
    """
    from api.settings import _get_all_settings, _resolve_active_provider

    settings = await _get_all_settings()
    resolved = _resolve_active_provider(settings, settings.get("ai_provider"))
    return resolved or "gemini"
