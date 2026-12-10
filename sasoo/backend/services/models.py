"""
Sasoo - Model IDs

Single source of truth for every LLM model string used across the backend.
Pair with services/pricing.py: every ID here must have a PRICING entry.

Gemini text roles use Hydrogen with per-role thinking levels from model_registry.
Historical model IDs keep their original pricing. Image renderers have separate IDs.
"""

# Text models
MODEL_FLASH_LITE = "gemini-3.5-flash-lite"
MODEL_HYDROGEN = "gemini-4-hydrogen"
MODEL_FLASH_HQ = MODEL_HYDROGEN  # Legacy name used by existing text call sites.
MODEL_PRO = "gemini-3.1-pro-preview"

# 이전 세대 flash. 현재 어느 단계도 쓰지 않는다. DB에 3.6과 3.7이 만든 행이 남아 있어
# 단가 계산을 위해 상수와 PRICING 항목을 유지한다(services/test_model_pins.py가 잠근다).
MODEL_FLASH_PREV = "gemini-3.7-flash"

# OpenAI 텍스트 모델 — provider 중립화(스펙 2026-07-31 + 개정 1)
MODEL_GPT6_LUNA = "gpt-6-luna"
MODEL_LUNA = MODEL_GPT6_LUNA

# Image generation
MODEL_IMAGE = "gemini-nano-banana-2.1"
MODEL_IMAGE_OPENAI = "gpt-image-2.6-flare"
MODEL_IMAGE_SUNBURST = "gpt-image-2.6-sunburst"


def current_image_model(model: str) -> str:
    """Use the current renderer for a new request from a saved plan."""
    if model == "gpt-image-2.5-flare":
        return MODEL_IMAGE_OPENAI
    if model == "gpt-image-2.5-sunburst":
        return MODEL_IMAGE_SUNBURST
    return model


# ---------------------------------------------------------------------------
# Phase -> model mapping (the analysis pipeline)
# ---------------------------------------------------------------------------

MODEL_SCREENING = MODEL_HYDROGEN
MODEL_CITATION = MODEL_FLASH_HQ      # searches the full paper -> needs MRCR
MODEL_VISUAL = MODEL_FLASH_HQ        # reads figures -> needs vision
# recipe도 FLASH_HQ를 쓴다(아래 실측은 3.7 시절). 2026-08-16~17 사이 잠시 3.6에 묶어 뒀다가 풀었다.
# 묶은 근거는 "3.7만 폭주 반복에 빠진다"였는데, 전수 검사 결과 3.6도 같은 자리에서
# 같은 방식으로 폭주했다(3.6 recipe 행 6개 중 4개, 그중 하나는 $0.5662). 원인은
# 모델이 아니라 마지막 자리에 있던 자유서술 필드(score_rationale)였고, 그 필드를
# 없애면서 폭주가 갈 자리 자체가 사라졌다.
# 격리 실측(paper 45, 각 5회): 3.7이 검증된 파라미터를 회당 19.4개, 3.6은 14.0개.
# 비용은 3.7이 회당 $0.0318로 3.6($0.0386)보다 싸다.
# 잠금: services/test_model_pins.py, api/test_recipe_output_bounds.py
MODEL_RECIPE = MODEL_FLASH_HQ
MODEL_DEEP_DIVE = MODEL_FLASH_HQ     # 실효 운영값. PRO 승격은 품질/비용 A/B 후 결정
MODEL_VIZ_PLANNING = MODEL_FLASH_HQ  # 실효 운영값
MODEL_MERMAID = MODEL_FLASH_HQ       # 실효 운영값
MODEL_CHAT = MODEL_FLASH_HQ          # the only path the user watches live
MODEL_FIGURE_EXPLAIN = MODEL_FLASH_HQ
