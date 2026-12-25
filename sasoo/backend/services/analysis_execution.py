"""Analysis execution, phase prompts, cache contracts, and result persistence."""

import asyncio
import base64
import hashlib
import json
import logging
import re
import traceback
import uuid
from datetime import datetime, timezone
from pathlib import Path
from typing import Optional


logger = logging.getLogger(__name__)

from models.database import execute_insert, execute_update, fetch_all, fetch_one, get_paper_dir
from models.schemas import AnalysisPhase, AnalysisStatus, PhaseStatus, StageCompletion
from services.odl_parser import is_artifact_refresh_running, schedule_paper_artifacts_refresh
from services.analysis_results import parse_phase_row, get_latest_completed_phase_rows
from services.analysis_completion import build_completion_checks, check_stage_output, completion_progress, visualization_plan_matches, STAGE_OUTPUTS, SETTLED, REVIEW_SKIP_REASON
from services.summary_contract import (
    _SECTION_ANSWER_SCHEMA,
    _TRANSFER_CHECK_SCHEMA,
    parse_summary_json,
    validate_summary_extensions,
)
from services.visualization_policy import (
    _MERMAID_RENDERABLE_TYPES,
    _VIZ_CORE_PURPOSES,
    _gate_viz_items,
    _normalize_viz_plan,
    _viz_plan_shape_error,
    _viz_score,
)
from services.artifact_status import resolve_artifact_status_contract, get_visual_row_counts
from services.concurrency import run_pipeline_blocking
from services.document_context import (
    select_visual_source,
    VISUAL_SOURCE_VERSION,
    build_visual_partial_cache_input,
    compute_input_hash,
    find_cached_phase_result,
    load_or_build_document_context,
    input_coverage,
    source_signature,
)
from services.evidence_repo import ensure_recipe_anchors
# 종합 스테이지의 핵심 수치 검증은 값 가드(#48)와 같은 수치 동치 판정을 쓴다 —
# 리터럴 대조를 새로 짜면 "1,550"과 "1550"이 다른 값이 된다.
from services.evidence_verifier import _numeric_tokens, normalize_text
from services.pricing import PricingUsageError, calc_result_cost, deduplicate_usage_records, item_usage_records, records_cost, usage_record
from services.llm.interactions_client import call_interaction
from services.llm.openai_client import load_pdf_part

from api.analysis_state import _running_analyses, _cancel_events, _analyses_lock
from api.analysis_helpers import (
    _clean_llm_json,
    _is_error_result,
    _stage_result_defect,
    drop_degenerate_fields,
    salvage_truncated_json,
)
# 이 세 상수는 캐시 키 빌더(_citation_cache_key, _visualization_cache_key)에만
# 남는다. 스테이지의 모델/effort는 model_registry가 정하지만, 그 두 키는
# _phase_cache_key를 거치지 않는 바깥 캐시라서 "Gemini 모델을 갈면 무효화"를
# 스스로 담아야 한다. 공급사 격리는 compute_input_hash(provider/model/effort)가
# 따로 하므로 역할이 겹치지 않는다. 테스트가 patch.object로 이 이름을 덮는다.
from services.models import MODEL_CITATION, MODEL_IMAGE_OPENAI, MODEL_IMAGE_SUNBURST, MODEL_MERMAID, MODEL_VIZ_PLANNING, current_image_model
from services.model_registry import (
    ModelChoice,
    active_provider,
    provider_for_role,
    resolve as resolve_model,
)
# 함수 안에서 import하면 모듈 스텁이 깔린 테스트 구성에서 api.settings를 부분 import 상태로
# 오염시킨다(이 파일 상단 주석의 격리 사고와 같은 계열). 상단에서 한 번만 묶는다.
from api.settings import _get_all_settings

def _utcnow() -> datetime:
    return datetime.now(timezone.utc)


def _utcnow_iso() -> str:
    return _utcnow().isoformat()


async def _run_parallel(*coroutines, cancel_event: asyncio.Event) -> list:
    """Settle normal work; task cancellation revokes this worker's ownership."""
    tasks = [asyncio.create_task(coroutine) for coroutine in coroutines]
    group = asyncio.gather(*tasks, return_exceptions=True)
    try:
        results = await asyncio.shield(group)
    except asyncio.CancelledError:
        cancel_event.set()
        # User cancellation uses the event. A lost worker fence must stop writes.
        for task in tasks:
            task.cancel()
        await asyncio.shield(group)
        raise
    for result in results:
        if isinstance(result, BaseException):
            raise result
    return results


async def _run_named_phase(phase: AnalysisPhase, status: AnalysisStatus, coroutine) -> dict:
    try:
        return await coroutine
    except Exception as exc:
        # A sibling may have appended its phase after this one started.
        for item in status.phases:
            if item.phase == phase and item.status == "running":
                item.status = "error"
                item.error_message = f"{type(exc).__name__}: {exc}"
                item.completed_at = _utcnow_iso()
        raise


def _completion_checks(rows: dict, folder_name: str) -> list[dict]:
    return build_completion_checks(rows, item_available=lambda item: _viz_item_reusable(item, folder_name))


async def _get_cached_phase_result(
    paper_id: int,
    phase: str,
    input_text: str,
    *,
    provider: str | None = None,
    model: str | None = None,
    effort: str | None = None,
    allow_checkpoint: bool = False,
) -> Optional[dict]:
    cached = await find_cached_phase_result(
        paper_id, phase, input_text, provider=provider, model=model, effort=effort,
    )
    if cached is None:
        return None
    if phase in STAGE_OUTPUTS and not allow_checkpoint:
        check = check_stage_output(phase, {"id": cached.result_id, "result": cached.result_text,
                                           "model_used": cached.model_used})
        if check["status"] not in SETTLED:
            return None
    fallback_hash = compute_input_hash(input_text, provider=provider, model=model, effort=effort)
    await execute_insert(
        """
        INSERT INTO analysis_cache_events
            (paper_id, phase, input_hash, source_model, estimated_cost_usd, tokens_in, tokens_out)
        VALUES (?, ?, ?, ?, ?, ?, ?)
        """,
        (
            paper_id,
            phase,
            cached.input_hash or fallback_hash,
            cached.model_used or "cached",
            cached.cost_usd,
            cached.tokens_in or 0,
            cached.tokens_out or 0,
        ),
    )
    return {
        "text": cached.result_text,
        "model": cached.model_used or "cached",
        "tokens_in": cached.tokens_in,
        "tokens_out": cached.tokens_out,
        "cost_usd": cached.cost_usd,
        "input_hash": cached.input_hash or fallback_hash,
        "result_id": cached.result_id,
    }


def _config_hash(provider: str | None, model: str | None, effort: str | None) -> str:
    """(provider, model, effort) 지문 — 문서 내용을 포함하지 않는다.

    Task 11(스펙 §D 2단계 조회)의 stage-1 키. input_hash는 문서 전체를 포함해
    GET 상태 조회 시점에 재구성하려면 프롬프트 전체를 다시 만들어야 한다(비용
    큰 중복). 이 지문은 그 비용 없이 "이 설정으로 이미 분석해본 적이 있는가"만
    싸게 판정하기 위한 의도적 단순화다 — 문서가 바뀐 경우까지는 잡지 못하지만,
    Task 6이 바꾼 캐시 키(provider/model/effort)의 후속 조치인 이 배지 기능의
    범위 안에서는 충분하다. compute_input_hash(input_text="")의 퇴화형이라
    별도 해시 스킴을 새로 만들지 않는다.
    """
    return compute_input_hash("", provider=provider, model=model, effort=effort)


def _stale_model_for_row(row: dict, current_hash: str, current_model: str) -> Optional[str]:
    """phase의 최신 행 하나(row)만 보고 stale_model을 판정한다(추가 조회 없음, 순수함수).

    - config_hash가 있고 current_hash와 같으면: 이 설정으로 이미 분석해본 적이
      있다는 뜻 -> stale 아님(None).
    - config_hash가 있고 다르면(config_hash 컬럼 도입 이후 행인데 지금 설정과
      다름 — effort만 바뀐 경우 포함): stale, 옛 model_used를 그대로 싣는다
      (스펙 §D — 캐시 키가 다르면 다른 결과다).
    - config_hash가 NULL이면: config_hash 컬럼은 additive 마이그레이션이라 그
      이전에 쓰인 행은 전부 NULL이다 — 이 경우 "다른 설정으로 분석됨"을 판단할
      근거가 model_used뿐이므로, 옛 model_used를 현재 모델명과 직접 비교한다.
      같으면 stale 아님(리뷰 Important I1 — 안 그러면 아무것도 안 바꾼 사용자의
      기존 분석 전부에 "다른 모델로 분석됨" 배지가 상시 오탐된다), 다르면 stale.
    """
    config_hash = row.get("config_hash")
    if config_hash is not None:
        return None if config_hash == current_hash else row.get("model_used")
    return None if row.get("model_used") == current_model else row.get("model_used")


async def _lookup_phase_result_with_staleness(
    paper_id: int,
    phase: str,
    current_hash: str,
    current_model: str,
    *,
    latest_row: Optional[dict] = None,
) -> Optional[dict]:
    """phase 결과의 2단계 조회(스펙 §D) + 레거시 행 오탐 수정(I1) + 폴링 부하 완화(I2).

    latest_row: 호출측이 이미 들고 있는 이 phase의 최신 analysis_results 행
    (예: get_latest_completed_phase_rows가 SELECT *로 이미 가져온 dict — 거기엔
    config_hash·model_used가 이미 있다). 넘기면 이 함수는 DB를 전혀 조회하지
    않고 그 값만으로 stale을 판정한다 — /status가 2초 간격으로 폴링하며
    phase마다 최대 2쿼리씩 태우던 부하(리뷰 Important I2)를 없앤다. 대가로
    "최신 행은 다른 설정인데 그보다 오래된 행 중 현재 설정과 일치하는 게
    있는가"(stage-1의 전체 이력 매치)는 더 보지 않는다 — 최신 행 하나만 본다.
    None이면(호출측에 미리 가져온 행이 없으면) 아래 2단계 DB 조회로 폴백한다.

    1. 현재 (provider, model, effort) 지문(config_hash)으로 조회 → 히트하면
       이 설정으로 이미 분석해본 적이 있다는 뜻이라 stale_model=None으로 그대로
       쓴다.
    2. 미스면 phase의 최신 행을 stale_model과 함께 돌려준다 — "다른 모델로
       분석됨" 배지 + 재분석 안내(get_analysis_status)의 데이터 소스. 행이
       아예 없으면 None. stale_model 판정은 _stale_model_for_row를 공유한다
       (레거시 행 NULL config_hash 처리 포함).
    """
    if latest_row is not None:
        parsed = dict(latest_row)
        parsed["stale_model"] = _stale_model_for_row(parsed, current_hash, current_model)
        return parsed

    row = await fetch_one(
        """
        SELECT * FROM analysis_results
        WHERE paper_id = ? AND phase = ? AND config_hash = ?
        ORDER BY created_at DESC, id DESC
        LIMIT 1
        """,
        (paper_id, phase, current_hash),
    )
    if row is not None:
        parsed = parse_phase_row(row)
        parsed["stale_model"] = None
        return parsed

    latest = await fetch_one(
        """
        SELECT * FROM analysis_results
        WHERE paper_id = ? AND phase = ?
        ORDER BY created_at DESC, id DESC
        LIMIT 1
        """,
        (paper_id, phase),
    )
    if latest is None:
        return None
    parsed = parse_phase_row(latest)
    parsed["stale_model"] = _stale_model_for_row(parsed, current_hash, current_model)
    return parsed


# 게이트가 applicable=False로 스킵하기 전 요구하는 최소 확신도(잠정값 0.6 — e2e 분포로 재조정).
_GATE_CONFIDENCE_FLOOR = 0.6

# M6: citation phase 캐시 키 한정 버전 태그(현재 소비처: _citation_cache_key,
# _run_citation의 non-top_refs 폴백 input_hash — 둘 다 citation phase). 프롬프트
# 문구가 아닌 "안정 콘텐츠 + 이 버전"으로 캐시 키를 구성한다. 문구를 바꿔도 재과금이
# 없고, citation phase의 계약이 실제로 바뀔 때만 이 값을 올려 1회 무효화한다.
_CITATION_PROMPT_VERSION = "2026-09-01"

# LLM 역할 분류에 보낼 상위 인용 참고문헌 수. 계보 시각화에서 한 화면에 읽히는
# 노드 수가 상한을 정한다. 슬라이스와 프롬프트 문구가 어긋나면 "상위 N개"라고
# 써놓고 다른 개수를 보내게 되므로, 두 자리 모두 이 상수를 쓴다.
_CITATION_TOP_N = 7

# Phase 0(2026-08-06): 캐시 키에 프로필·에이전트 지침(system_instruction)·모델·thinking을
# 포함한다. 값을 올리면 모든 체인 phase 캐시가 무효화된다.
# Phase 1(2026-08-06, Evidence Anchoring): 스펙 §결정 4에 따라 롤아웃 시 1회 bump한다.
# recipe 파라미터에 evidence_quote/evidence_page가 생겨 구 스키마 결과를 재사용하면
# 근거 없는 파라미터가 영구히 남는다. 체인 phase 전체가 1회 재과금되는 것을 알고 하는 선택이다.
_CHAIN_CACHE_VERSION = "2026-08-06-ev1"


def _phase_cache_key(
    *, model: str, thinking: str, system_instruction: str, prompt: str,
    source_signature: str = "", max_output_tokens: int | None = None,
) -> str:
    return "\n\x1f\n".join((
        _CHAIN_CACHE_VERSION, model, thinking, system_instruction or "", prompt,
        source_signature, str(max_output_tokens),
    ))


def _visualization_cache_input(
    *,
    visualization_input,
    previous_results,
    recipe_result,
    deep_dive_result,
    image_provider: str,
    image_quality: str,
    analysis_provider: str = "gemini",
    source_text: str = "",
    source_pdf_sha256: str | None = None,
) -> str:
    """시각화 phase의 캐시 키.

    이 phase는 캐시가 히트하면 계획뿐 아니라 **생성된 이미지까지** 통째로 재사용한다.
    그래서 이미지 공급사와 품질이 키에 들어가야 한다 — 빠지면 사용자가 설정에서 품질을
    바꿔도 예전 이미지가 그대로 나오고, 고른 값이 결과를 바꾸지 않는다(DEC-013이 걷어낸
    거짓 통제와 같은 종류다). 체인 버전도 다른 phase와 같이 담는다.
    """
    return json.dumps(
        {
            "chain_version": _CHAIN_CACHE_VERSION,
            "visualization_policy": "images-124-sequence-3-html-5-v2-sunburst",
            "source_evidence_version": VISUAL_SOURCE_VERSION,
            "source_evidence_signature": source_signature(source_text),
            "source_pdf_sha256": source_pdf_sha256,
            "visualization_input": visualization_input,
            "previous_results": previous_results,
            "recipe_result": recipe_result,
            "deep_dive_result": deep_dive_result,
            "image_provider": image_provider,
            "image_quality": image_quality,
            # This cache reuses the rendered image, so model changes need a new key.
            "image_model": resolve_model("image", image_provider).model,
            "sunburst_model": MODEL_IMAGE_SUNBURST,
            "plan_model": MODEL_VIZ_PLANNING,
            "mermaid_model": MODEL_MERMAID,
            "analysis_provider": analysis_provider,
            "resolved_plan_model": resolve_model("viz_planning", analysis_provider).model,
            "resolved_mermaid_model": resolve_model("mermaid", analysis_provider).model,
            "html_model": resolve_model("viz_image_plan", analysis_provider).model,
            "html_prompt_version": "compact-html-v1",
        },
        ensure_ascii=False,
        sort_keys=True,
    )


def _paper_type(screening: dict) -> str:
    """스크리닝 결과의 논문 유형. paper_type이 없는 과거 행이나 모델 누락은 methodology_type으로 판단한다."""
    value = screening.get("paper_type")
    if value in {"article", "letter", "review"}:
        return value
    return "review" if screening.get("methodology_type") == "review" else "article"


def _screening_gate_decision(
    screening_result_text: Optional[str], phase: str = "recipe"
) -> tuple[bool, str]:
    """스크리닝 결과로 phase(recipe|deep_dive)의 자동 실행 여부를 정한다.

    신규 스크리닝 결과는 phase별 applicable 플래그를 신뢰하고(리뷰 논문은
    recipe만 스킵, deep_dive는 실행), 플래그가 없는 과거 캐시 결과는 기존
    relevance 휴리스틱으로 폴백한다."""
    if not screening_result_text:
        return (False, "")
    try:
        payload = json.loads(_clean_llm_json(screening_result_text))
    except (TypeError, json.JSONDecodeError):
        return (False, "")

    if "relevance_score" not in payload or payload.get("relevance_score") in {None, ""}:
        return (False, "")

    try:
        relevance = float(payload.get("relevance_score"))
    except (TypeError, ValueError):
        return (False, "")

    if relevance < 0.35:
        return (True, "low_relevance_screening")

    # Review는 그림 중심 deep_dive 대신 review_map을 돌린다(_run_deep_dive가 이어서 실행).
    if phase == "deep_dive" and _paper_type(payload) == "review":
        return (True, REVIEW_SKIP_REASON)

    applicable = payload.get(f"{phase}_applicable")
    if applicable is False:
        # 확신이 낮은 오판정으로 phase를 차단하지 않는다: confidence가 floor 미만이면 실행.
        try:
            confidence = float(payload.get("confidence"))
        except (TypeError, ValueError):
            confidence = 1.0  # confidence 미제공(레거시)은 플래그를 신뢰
        if confidence < _GATE_CONFIDENCE_FLOOR:
            return (False, "")
        return (True, f"not_applicable_{phase}")
    if applicable is True:
        return (False, "")

    # 레거시 결과(applicable 플래그 없음): 기존 휴리스틱 유지
    domain = str(payload.get("domain") or "").strip().lower()
    key_topics = payload.get("key_topics") or []
    is_experimental = bool(payload.get("is_experimental", True))
    if relevance < 0.5 and domain in {"general", "unknown"} and (not is_experimental or len(key_topics) < 2):
        return (True, "low_confidence_screening")
    return (False, "")


async def _store_skipped_phase_result(
    *,
    paper_id: int,
    phase: str,
    phase_status: PhaseStatus,
    status: AnalysisStatus,
    progress_pct: float,
    reason: str,
    title: str,
    message: str | None = None,
) -> dict:
    result_text = json.dumps(
        {
            "skipped": True,
            "reason": reason,
            "message": message or (
                f"Review 논문이라 {title} 대신 리뷰 지도를 만들었습니다."
                if reason == REVIEW_SKIP_REASON
                else f"{title} 단계는 스크리닝 신호가 약해 자동 실행을 건너뛰었습니다."
            ),
        },
        ensure_ascii=False,
    )
    await _insert_analysis_result(
        paper_id,
        phase,
        result_text,
        "system",
        0,
        0,
        0.0,
        json.dumps({"phase": phase, "skip_reason": reason}, ensure_ascii=False, sort_keys=True),
    )
    phase_status.status = "completed"
    phase_status.completed_at = _utcnow_iso()
    phase_status.model_used = "system"
    phase_status.tokens_in = 0
    phase_status.tokens_out = 0
    phase_status.cost_usd = 0.0
    status.progress_pct = max(status.progress_pct, progress_pct)
    return {"text": result_text, "model": "system", "tokens_in": 0, "tokens_out": 0}


def _phase_result_snippet(row: Optional[dict], limit: int) -> str:
    if not row:
        return ""
    return str(row.get("result") or "")[:limit]


def _build_chain_restart_context(
    previous_results: Optional[list[str]], per_stage_limit: int = 4000
) -> str:
    """체인 재시작 시 이전 스테이지 결과 텍스트를 프롬프트에 복원하기 위한 컨텍스트를 만든다.

    중간 스테이지가 캐시 히트/스킵되어 previous_interaction_id가 유실되면 서버측 체인
    상태가 끊긴다. 이때 다음 스테이지가 이전 분석 결과를 잃지 않도록, 지금까지 성공한
    이전 스테이지 결과를 스테이지당 per_stage_limit(폴백 경로의 4000자 관례)로 truncate해
    이어붙인다."""
    if not previous_results:
        return ""
    parts = [str(r)[:per_stage_limit] for r in previous_results if r]
    return "\n\n".join(parts)


def _skip_reason(result: Optional[dict]) -> str:
    """skip 행이면 reason(없으면 "skipped"), 아니면 빈 문자열."""
    if not result or not result.get("text"):
        return ""
    try:
        payload = json.loads(_clean_llm_json(str(result["text"])))
    except (TypeError, json.JSONDecodeError):
        return ""
    if not isinstance(payload, dict) or not payload.get("skipped"):
        return ""
    return str(payload.get("reason") or "skipped")


def _result_was_skipped(result: Optional[dict]) -> bool:
    return bool(_skip_reason(result))


async def _insert_analysis_result(
    paper_id: int,
    phase: str,
    result_text: str,
    model_used: str,
    tokens_in: int | None,
    tokens_out: int | None,
    cost_usd: float | None,
    input_text: str,
    interaction_id: str | None = None,
    *,
    provider: str | None = None,
    model: str | None = None,
    effort: str | None = None,
) -> int:
    """analysis_results에 결과를 저장하고 lastrowid를 반환한다.

    반환값은 Evidence 앵커를 이 행에 결속하는 데 쓴다(스펙 §결정 4). 기존 호출부는
    반환값을 쓰지 않으므로 동작이 바뀌지 않는다.
    """
    return await execute_insert(
        """
        INSERT INTO analysis_results
            (paper_id, phase, result, model_used, tokens_in, tokens_out, cost_usd, input_hash, interaction_id, config_hash)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        (
            paper_id,
            phase,
            result_text,
            model_used,
            tokens_in,
            tokens_out,
            cost_usd,
            compute_input_hash(input_text, provider=provider, model=model, effort=effort),
            interaction_id,
            _config_hash(provider, model, effort),
        ),
    )


async def _ensure_recipe_evidence(
    *,
    paper_id: int,
    analysis_result_id,
    recipe_text: str,
    folder_name: str,
) -> None:
    """Recipe 파라미터 근거를 결정론적으로 검증해 evidence_anchors에 기록한다.

    예외를 밖으로 내보내지 않는다 — 검증기 실패가 recipe phase를 죽이면 안 된다.
    실패하면 앵커가 남지 않고, 앵커 부재는 UI에서 '검증 미실행'으로 정직하게 보인다
    (부재를 검증됨으로 표시하는 코드 경로는 존재하지 않는다).
    """
    if not analysis_result_id or not folder_name:
        logger.info(
            "evidence anchoring skipped (paper=%s result_id=%r folder=%r)",
            paper_id, analysis_result_id, folder_name,
        )
        return
    try:
        pdf_path = _find_paper_pdf(get_paper_dir(folder_name))
        await ensure_recipe_anchors(
            paper_id=paper_id,
            analysis_result_id=int(analysis_result_id),
            recipe_text=recipe_text,
            pdf_path=pdf_path,
        )
    except Exception as exc:
        logger.warning(
            "evidence anchoring failed (paper=%s result=%s): %s",
            paper_id, analysis_result_id, exc,
        )


async def _get_visual_contract(
    paper_id: int,
    paper_dir: Path,
    *,
    schedule_refresh: bool,
) -> tuple[dict, int, int]:
    figure_count, table_count = await get_visual_row_counts(paper_id)
    artifact_status = await resolve_artifact_status_contract(
        paper_id=paper_id,
        paper_dir=paper_dir,
        row_count=figure_count + table_count,
        schedule_if_needed=schedule_refresh,
        schedule_error_message="시각 artifact 동기화를 시작하지 못했습니다.",
    )
    return {
        "visual_ready": artifact_status.visual_ready,
        "visual_state": artifact_status.visual_state,
        "visual_error": artifact_status.visual_error,
        "artifacts_ready": artifact_status.visual_ready,
        "artifacts_error": artifact_status.visual_error,
    }, figure_count, table_count


async def _load_visual_snapshot(paper_id: int, paper_dir: Path, *, schedule_refresh: bool) -> tuple:
    contract, _, _ = await _get_visual_contract(paper_id, paper_dir, schedule_refresh=schedule_refresh)
    figures = await fetch_all(
        "SELECT * FROM figures WHERE paper_id = ? "
        "AND COALESCE(extraction_status, 'resolved') != 'rejected'",
        (paper_id,),
    )
    tables = await fetch_all(
        "SELECT * FROM tables WHERE paper_id = ? "
        "AND COALESCE(extraction_status, 'resolved') != 'rejected'",
        (paper_id,),
    )
    return contract, figures, tables

# ---------------------------------------------------------------------------
# Phase execution functions
# ---------------------------------------------------------------------------

_SCREENING_SCHEMA = {
    "type": "object",
    "properties": {
        "domain": {"type": "string", "enum": ["optics", "bio", "ai_ml", "ee", "general"]},
        "agent_recommended": {"type": "string", "enum": ["photon", "cell", "neural", "circuit"]},
        "relevance_score": {"type": "number", "minimum": 0.0, "maximum": 1.0},
        "recipe_applicable": {"type": "boolean"},
        "deep_dive_applicable": {"type": "boolean"},
        "applicability_reason": {"type": "string"},
        "key_topics": {"type": "array", "items": {"type": "string"}},
        "methodology_type": {"type": "string", "enum": ["experimental", "computational", "theoretical", "review"]},
        # required가 아니다: 넣으면 paper_type 없는 기존 행이 partial로 바뀐다. 누락은 _paper_type이 메운다.
        "paper_type": {"type": "string", "enum": ["article", "letter", "review"]},
        "summary": {"type": "string"},
        "is_experimental": {"type": "boolean"},
        "has_figures": {"type": "boolean"},
        "estimated_complexity": {"type": "string", "enum": ["low", "medium", "high"]},
        "confidence": {"type": "number", "minimum": 0.0, "maximum": 1.0},
    },
    "required": [
        "domain", "summary", "relevance_score", "key_topics", "is_experimental",
        "methodology_type", "recipe_applicable", "deep_dive_applicable",
    ],
}

_CITATION_SCHEMA = {
    "type": "object",
    "properties": {
        "ref_analyses": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "ref_id": {"type": "string"},
                    "citation_role": {
                        "type": "string",
                        "enum": ["foundational", "methodological", "comparative",
                                 "supporting", "contrasting", "unclear"],
                    },
                    "evidence_context": {"type": "string"},
                    "why_cited": {"type": "string"},
                },
                "required": ["ref_id", "citation_role", "why_cited"],
            },
        },
        "summary": {"type": "string"},
        "citation_balance": {
            "type": "string",
            "enum": ["balanced", "heavily_reliant", "self_citation_heavy", "diverse"],
        },
        "key_influences": {"type": "array", "items": {"type": "string"}},
        "limitations": {"type": "string"},
    },
    "required": ["ref_analyses", "summary", "citation_balance"],
}


def _result_cost(result: dict) -> float | None:
    try:
        return calc_result_cost(result)
    except PricingUsageError as exc:
        result["text"] = json.dumps({
            "_raw": result.get("raw_text", result.get("text", "")),
            "_parse_error": str(exc),
            "_usage": {key: result.get(key) for key in (
                "tokens_in", "tokens_out", "tokens_cached", "tokens_cache_write", "usage_complete",
            )},
        }, ensure_ascii=False)
        return None


def _combine_retry_usage(first: dict, retry: dict) -> None:
    try:
        retry["cost_usd_prior_attempts"] = calc_result_cost(first) + calc_result_cost(retry)
    except PricingUsageError:
        retry["usage_complete"] = False
    retry["tokens_in"] = None if first.get("tokens_in") is None or retry.get("tokens_in") is None else first["tokens_in"] + retry["tokens_in"]
    retry["tokens_out"] = None if first.get("tokens_out") is None or retry.get("tokens_out") is None else first["tokens_out"] + retry["tokens_out"]


async def _run_screening(
    paper_id: int, screening_input: str, status: AnalysisStatus, *, provider: str = "gemini",
    single_attempt: bool = False,
) -> dict:
    """Phase 1: Screening - classify domain, score relevance, extract topics."""
    phase_status = PhaseStatus(
        phase=AnalysisPhase.SCREENING,
        status="running",
        started_at=_utcnow_iso(),
    )
    status.phases.append(phase_status)
    status.current_phase = AnalysisPhase.SCREENING
    prompt = f"""논문 텍스트:
{screening_input}

위 논문을 후속 분석 단계에 배정하기 위한 스크리닝 평가를 해줘.

판정 기준:
- domain: optics|bio|ai_ml|ee|general 중 하나
- agent_recommended: photon|cell|neural|circuit 중 하나
- relevance_score: 연구 논문으로서 분석할 실질이 있는지 (0.0=분석할 내용 없음, 1.0=분석 가치가 충분한 연구 논문)
- recipe_applicable: 재현 가능한 실험·학습·설계 절차가 논문에 있는지
- deep_dive_applicable: 기여·방법·근거·한계를 분석할 실질 내용이 있는지
- applicability_reason: 위 두 판정의 근거 1문장 (한국어)
- key_topics: 핵심 주제 리스트
- methodology_type: experimental|computational|theoretical|review 중 하나
- paper_type: article|letter|review 중 하나. review는 여러 선행 연구를 모아 한 분야를 정리하는 논문,
  letter는 Letter·Communication처럼 짧은 속보형 원저 논문, 그 밖의 원저 연구는 article
- summary: 2-3문장 요약 (한국어)
- is_experimental: 실험 논문 여부 / has_figures: 그림 포함 여부
- estimated_complexity: low|medium|high 중 하나
- confidence: 이 스크리닝 판정 자체의 확신도 (0.0~1.0)

경계 예시:
- 리뷰 논문: paper_type=review, recipe_applicable=false, deep_dive_applicable=true
- 실험 세부가 없는 사설·초록만 있는 문서: 둘 다 false 가능
불확실하면 applicable을 성급히 false로 두지 말고 confidence를 낮춰.
"""

    choice = resolve_model("screening", provider)
    # 두 메커니즘을 함께 쓴다. _phase_cache_key는 _CHAIN_CACHE_VERSION을 담아
    # 체인 프롬프트를 바꿀 때 전 캐시를 한 번에 무효화하고(main #47),
    # compute_input_hash의 provider/model/effort는 공급사별 결과를 격리한다.
    # model/effort가 양쪽에 이중으로 들어가지만 해시 입력이 늘 뿐 무해하다.
    # 한쪽만 남기면 버전 무효화 또는 공급사 격리가 조용히 사라진다.
    cache_key = _phase_cache_key(
        model=choice.model, thinking=choice.effort or "", system_instruction="", prompt=prompt,
    )
    cached = await _get_cached_phase_result(
        paper_id, "screening", cache_key, provider=provider, model=choice.model, effort=choice.effort,
    )
    if cached is not None:
        phase_status.status = "completed"
        phase_status.completed_at = _utcnow_iso()
        phase_status.model_used = cached["model"]
        phase_status.tokens_in = cached["tokens_in"]
        phase_status.tokens_out = cached["tokens_out"]
        phase_status.cost_usd = cached["cost_usd"]
        status.progress_pct = max(status.progress_pct, 16.0)
        status.total_cost_usd += cached["cost_usd"] or 0.0
        status.total_tokens_in += cached["tokens_in"]
        status.total_tokens_out += cached["tokens_out"]
        return cached

    async def _invoke() -> dict:
        return await call_interaction(
            prompt,
            lane="pipeline",
            model=choice.model,
            thinking_level=choice.effort,
            response_schema=_SCREENING_SCHEMA,
            store=False,
            **({"single_attempt": True} if single_attempt and provider == "openai" else {}),
        )

    result = await _invoke()
    result["raw_text"] = result.get("text", "")
    usage_missing = result.get("usage_complete") is False or result.get("tokens_in") is None or result.get("tokens_out") is None
    defect = _stage_result_defect(result.get("text") or "")
    if usage_missing or result.get("incomplete") or result.get("response_status") in {"incomplete", "failed", "cancelled"} or (single_attempt and defect):
        result["text"] = json.dumps({"_raw": result.get("text", ""), "_parse_error": defect or "응답이 완료되지 않았습니다"})
    elif defect:
        salvaged = salvage_truncated_json(result.get("text") or "", _SCREENING_SCHEMA)
        if salvaged is not None:
            logger.warning(
                "screening %s (tokens_out=%s); 잘린 앞부분을 살려 재시도를 건너뛴다",
                defect, result.get("tokens_out"),
            )
            payload = json.loads(salvaged)
            payload["_partial"] = "잘린 응답에서 복구한 일부 결과입니다."
            result["text"] = json.dumps(payload, ensure_ascii=False)
        else:
            logger.warning(
                "screening %s (tokens_out=%s); retrying once",
                defect, result.get("tokens_out"),
            )
            retry = await _invoke()
            # 재시도 사용량은 attempt별로 비용을 계산해 합산한다(R7-3) — 토큰을
            # 합쳐 한 번에 계산하면 장문 임계값이 잘못 적용되거나(단가 구간 있는
            # 모델) 이후 tokens_in/out 합산과 겹쳐 비용이 이중 계산된다.
            _combine_retry_usage(result, retry)
            result = retry
            result["raw_text"] = result.get("text", "")
            if result.get("incomplete") or result.get("response_status") in {"incomplete", "failed", "cancelled"}:
                result["text"] = json.dumps({"_raw": result["raw_text"], "_parse_error": "응답이 완료되지 않았습니다"})

    # structured output 실패 대비 안전망: 마크다운 펜스 제거 후 JSON 검증
    cleaned_text = _clean_llm_json(result["text"])

    # Validate JSON before storing
    try:
        json.loads(cleaned_text)
        result["text"] = cleaned_text
    except json.JSONDecodeError as exc:
        logger.warning("Phase 1 JSON validation failed: %s", exc)
        result["text"] = json.dumps({"_raw": cleaned_text, "_parse_error": str(exc)})

    cost = _result_cost(result)

    # Store in DB
    await _insert_analysis_result(
        paper_id,
        "screening",
        result["text"],
        result["model"],
        result["tokens_in"],
        result["tokens_out"],
        cost,
        cache_key,
        interaction_id=result.get("interaction_id"),
        provider=provider,
        model=choice.model,
        effort=choice.effort,
    )

    # Update status
    if _is_error_result(result["text"]):
        phase_status.status = "error"
        phase_status.error_message = "LLM 응답을 구조화하지 못했습니다 (JSON 파싱 실패, 1회 재시도 포함)"
    else:
        phase_status.status = "completed"
    phase_status.completed_at = _utcnow_iso()
    phase_status.model_used = result["model"]
    phase_status.tokens_in = result["tokens_in"]
    phase_status.tokens_out = result["tokens_out"]
    phase_status.cost_usd = cost
    status.progress_pct = max(status.progress_pct, 16.0)
    status.total_cost_usd += cost or 0.0
    status.total_tokens_in += result["tokens_in"] or 0
    status.total_tokens_out += result["tokens_out"] or 0

    return result


def _norm_ref_id(raw: object) -> str:
    """ref_id를 병합 비교용으로 정규화한다(대괄호·공백·'ref'/'#' 선행 표기 제거, 소문자).

    선행 숫자가 있으면 그 숫자만 쓴다. LLM이 "[52] Zhiqi Li et al. (2025)"처럼 저자까지
    붙여 돌려줘도 로컬 ref_id "[52]"와 매칭된다(2025_GR00TN1에서 role 7건 전부 유실됐던 결함).
    로컬 ref_id는 parse_references가 항상 "[n]"으로 만들므로 숫자 비교가 안전하다."""
    s = str(raw or "").strip().lower()
    for ch in ("[", "]", "(", ")", "#"):
        s = s.replace(ch, "")
    if s.startswith("ref"):
        s = s[3:]
    s = s.strip()
    leading = re.match(r"\d+", s)
    return str(int(leading.group(0))) if leading else s


# LLM 역할 분류 후보에서 "배경 인용"으로 보는 섹션. 여기서만 인용된 참고문헌은 계보도에
# 올릴 만한 기반·차용·대비 관계가 없을 가능성이 높아 상위 N 선정 전에 뺀다.
_CITATION_BACKGROUND_SECTIONS = frozenset({"introduction", "acknowledgments"})


def _select_citation_top_refs(local_result: dict) -> list:
    """LLM에 보낼 상위 _CITATION_TOP_N 후보.

    섹션 라벨이 하나라도 있는 논문은 배경 섹션 밖에서 1회 이상 인용된 참고문헌만 남긴다.
    순위는 cite_count 순 그대로(재정렬 금지). 모자라도 채우지 않는다 — 실질 인용이 적다는
    것 자체가 정보다. 라벨이 전무하면(섹션 분할 실패) 필터를 건너뛴다.
    프롬프트와 캐시 키가 같은 목록을 봐야 하므로 둘 다 이 함수를 거친다."""
    top = local_result.get("top_cited", [])
    counts = [r.get("section_counts") or {} for r in top]
    if not any(sec for c in counts for sec in c):
        return top[:_CITATION_TOP_N]
    kept = [
        r for r, c in zip(top, counts)
        if any(sec not in _CITATION_BACKGROUND_SECTIONS for sec in c)
    ]
    return kept[:_CITATION_TOP_N]


def _build_top_by_norm(top_cited: list) -> dict:
    """정규화 키 → top_cited 항목. 동일 키 중복 시 첫 항목 우선(원본 병합 루프의 break 의미 보존)."""
    mapping: dict = {}
    for tc in top_cited:
        mapping.setdefault(_norm_ref_id(tc.get("ref_id")), tc)
    return mapping


def _citation_cache_key(local_result: dict, citation_body: str) -> str:
    """인용 phase 캐시 키: 프롬프트 문구가 아닌 안정 콘텐츠 + _CITATION_PROMPT_VERSION.

    문구를 고쳐도 재과금이 없고, 계약이 실제로 바뀔 때 _CITATION_PROMPT_VERSION을 올려 1회 무효화한다.

    이 키는 _phase_cache_key를 거치지 않으므로 모델을 직접 담아야 한다. 담지 않으면
    모델을 갈아도 이 phase만 옛 모델이 만든 인용 분석을 계속 내놓는다. thinking_level은
    호출부에 "low"로 고정돼 있어 담지 않는다. 단계별로 고를 수 있게 바뀌면 같이 담아라."""
    top = [
        {
            "ref_id": r.get("ref_id"),
            "cite_count": r.get("cite_count"),
            "contexts": [
                {"s": (c.get("sentence") or "")[:300], "sec": c.get("section") or ""}
                for c in (r.get("cite_contexts") or [])[:5]
            ],
        }
        for r in _select_citation_top_refs(local_result)
    ]
    payload = {
        "v": _CITATION_PROMPT_VERSION,
        "phase": "citation",
        "model": MODEL_CITATION,
        "total_references": local_result.get("total_references", 0),
        "citation_style": local_result.get("citation_style", ""),
        "self_citation_count": local_result.get("self_citation_count", 0),
        "top": top,
        "body": citation_body[:3000],
    }
    return json.dumps(payload, ensure_ascii=False, sort_keys=True)


async def _run_citation(
    paper_id: int,
    sections: dict[str, str],
    citation_body: str,
    citation_references: str,
    paper_authors: str,
    status: AnalysisStatus,
    *,
    provider: str = "gemini",
) -> dict:
    """Phase 2: Citation Analysis - parse references, count citation frequency, analyze roles."""
    phase_status = PhaseStatus(
        phase=AnalysisPhase.CITATION,
        status="running",
        started_at=_utcnow_iso(),
    )
    status.phases.append(phase_status)
    status.current_phase = AnalysisPhase.CITATION

    choice = resolve_model("citation", provider)

    # --- Step 1: Parse references and count citations locally ---
    from services.citation_analyzer import analyze_citations

    analysis = analyze_citations(
        references_text=citation_references,
        body_text=citation_body,
        sections=sections,
        paper_authors=paper_authors,
    )
    local_result = analysis.to_dict()

    # --- Step 2: LLM analysis of top cited references (배경 섹션 전용 인용은 제외) ---
    top_refs = _select_citation_top_refs(local_result)
    llm_prompt = ""
    if top_refs:
        top_refs_text = ""
        for i, ref in enumerate(top_refs, 1):
            contexts = ref.get("cite_contexts", [])
            ctx_parts = []
            for c in contexts[:5]:
                sentence = (c.get("sentence") or "")[:300]
                sec = (c.get("section") or "").strip()
                ctx_parts.append(f"[{sec or '위치미상'}] {sentence}" if sentence else "")
            ctx_str = "; ".join(p for p in ctx_parts if p)
            top_refs_text += (
                f"{i}. {ref.get('ref_id', '')} {ref.get('authors', '')} "
                f"({ref.get('year', '?')}): \"{ref.get('title', '')}\" "
                f"[{ref.get('journal', '')}] — 인용 {ref.get('cite_count', 0)}회\n"
                f"   인용 맥락: {ctx_str}\n\n"
            )

        llm_prompt = f"""아래는 로컬 파서가 이 논문에서 추출한 참고문헌 통계와 상위 인용 맥락이야.

[인용 데이터]
총 참고문헌 수: {local_result.get('total_references', 0)}
인용 스타일: {local_result.get('citation_style', 'numbered')}
셀프 인용: {local_result.get('self_citation_count', 0)}건 (비율: {local_result.get('self_citation_ratio', 0):.1%})

가장 많이 인용된 상위 {_CITATION_TOP_N}개 참고문헌과 인용 맥락:
{top_refs_text}

[논문 본문 발췌 (맥락용)]
{citation_body[:3000]}

위 데이터에 근거해서만 이 논문 내부의 인용 사용 패턴을 분석해줘.

규칙:
- citation_role은 인용 맥락과 참고문헌의 제목·저널 정보를 근거로 가장 그럴듯한 역할을 골라. 제목·저널도 위에 제공된 데이터니까 이를 근거로 판단하는 건 날조가 아니야.
- "unclear"는 최후 수단이야 — 인용 맥락과 제목·저널 어느 쪽으로도 판단할 수 없을 때만 써.
- evidence_context에는 분류 근거가 된 인용 맥락 문장을 위 자료에서 한 구절 그대로 옮겨 적어. 맥락이 아닌 제목·저널로 판단했다면 "(제목 근거)"라고 적어.
- why_cited는 왜 자주 인용됐는지 2-3문장(한국어)으로 써.
- 참고문헌의 실제 내용·존재 여부·학계 전체 영향력은 검증된 것처럼 말하지 마.
- key_influences는 위에 제시된 참고문헌 안에서만 골라 — 목록에 없는 연구를 추가하지 마.
- summary는 전체 인용 패턴 평가 2-3문장(한국어). limitations에는 상위 {_CITATION_TOP_N}개와 본문 발췌만 본 평가라는 한계를 한 문장으로 남겨.
"""

        cache_key = _citation_cache_key(local_result, citation_body)
        cached = await _get_cached_phase_result(
            paper_id, "citation", cache_key, provider=provider, model=choice.model, effort=choice.effort,
        )
        if cached is not None:
            phase_status.status = "completed"
            phase_status.completed_at = _utcnow_iso()
            phase_status.model_used = cached["model"]
            phase_status.tokens_in = cached["tokens_in"]
            phase_status.tokens_out = cached["tokens_out"]
            phase_status.cost_usd = cached["cost_usd"]
            status.progress_pct = max(status.progress_pct, 16.0)
            status.total_cost_usd += cached["cost_usd"] or 0.0
            status.total_tokens_in += cached["tokens_in"]
            status.total_tokens_out += cached["tokens_out"]
            return cached

        result = None
        try:
            result = await call_interaction(
                llm_prompt,
                lane="pipeline",
                model=choice.model,
                thinking_level=choice.effort,
                response_schema=_CITATION_SCHEMA,
                store=False,
            )
            result["raw_text"] = result.get("text", "")
            phase_status.model_used = result["model"]
            phase_status.tokens_in = result.get("tokens_in")
            phase_status.tokens_out = result.get("tokens_out")
            cost = calc_result_cost(result)
            if result.get("incomplete") or result.get("response_status") in {"incomplete", "failed", "cancelled"}:
                raise ValueError("인용 분석 응답이 완료되지 않았습니다")
            cleaned_text = _clean_llm_json(result["text"])

            llm_data = json.loads(cleaned_text)
            from jsonschema import Draft202012Validator

            if (not Draft202012Validator(_CITATION_SCHEMA).is_valid(llm_data)
                    or not llm_data["summary"].strip()):
                raise ValueError("인용 분석의 필수 해석이 없거나 형식이 잘못됐습니다")

            # Merge LLM analysis into local_result (ref_id 포맷 드리프트 허용)
            ref_analyses = llm_data.get("ref_analyses", [])
            top_cited = local_result.get("top_cited", [])
            top_by_norm = _build_top_by_norm(top_cited)
            for ra in ref_analyses:
                norm = _norm_ref_id(ra.get("ref_id", ""))
                tc = top_by_norm.get(norm)
                if tc is None:
                    logger.warning(
                        "citation merge drop: ref_id=%r (norm=%r) not in top_cited for paper %s",
                        ra.get("ref_id"), norm, paper_id,
                    )
                    continue
                tc["citation_role"] = ra.get("citation_role", "")
                tc["why_cited"] = ra.get("why_cited", "")
                tc["evidence_context"] = ra.get("evidence_context", "")

            local_result["summary"] = llm_data.get("summary", "")
            local_result["citation_balance"] = llm_data.get("citation_balance", "")
            local_result["key_influences"] = llm_data.get("key_influences", [])
            local_result["citation_limitations"] = llm_data.get("limitations", "")
            local_result["interpretation_status"] = "completed"

            phase_status.model_used = result["model"]
            phase_status.tokens_in = result["tokens_in"]
            phase_status.tokens_out = result["tokens_out"]
            phase_status.cost_usd = cost
            status.total_cost_usd += cost or 0.0
            status.total_tokens_in += result["tokens_in"] or 0
            status.total_tokens_out += result["tokens_out"] or 0

        except Exception as exc:
            logger.warning("Citation LLM analysis failed: %s. Using local results only.", exc)
            local_result["interpretation_status"] = "failed"
            local_result["summary"] = f"LLM 분석 실패 ({exc}). 로컬 파싱 결과만 제공됩니다."
            # 최상위 error 키를 남겨 이 열화 결과가 캐시로 재사용되지 않게 한다.
            # (find_cached_phase_result가 _parse_error/error 키를 가진 행을 캐시 미스로 처리)
            # 없으면 일시적 네트워크·인증 실패가 인용 분석을 영구히 무력화한다 — 실측된 결함.
            local_result["error"] = f"citation LLM 분석 실패: {exc}"
            cost = _result_cost(result) if result is not None else None
            if result is not None:
                local_result["_raw"] = result.get("raw_text", result.get("text", ""))
                local_result["_usage"] = {key: result.get(key) for key in ("tokens_in", "tokens_out", "usage_complete")}
            phase_status.cost_usd = cost
            status.total_cost_usd += cost or 0.0
            status.total_tokens_in += phase_status.tokens_in or 0
            status.total_tokens_out += phase_status.tokens_out or 0

    else:
        local_result["summary"] = ""
        local_result["interpretation_status"] = "local_only"
        cost = 0.0

    input_hash_source = (
        _citation_cache_key(local_result, citation_body)
        if top_refs
        else json.dumps(
            {
                "v": _CITATION_PROMPT_VERSION,
                "phase": "citation",
                "citation_body": citation_body,
                "citation_references": citation_references,
                "paper_authors": paper_authors,
            },
            ensure_ascii=False,
            sort_keys=True,
        )
    )

    if not top_refs:
        cached = await _get_cached_phase_result(
            paper_id, "citation", input_hash_source, provider=provider, model=choice.model, effort=choice.effort,
        )
        if cached is not None:
            phase_status.status = "completed"
            phase_status.completed_at = _utcnow_iso()
            phase_status.model_used = cached["model"]
            phase_status.tokens_in = cached["tokens_in"]
            phase_status.tokens_out = cached["tokens_out"]
            phase_status.cost_usd = cached["cost_usd"]
            status.progress_pct = max(status.progress_pct, 16.0)
            status.total_cost_usd += cached["cost_usd"] or 0.0
            status.total_tokens_in += cached["tokens_in"]
            status.total_tokens_out += cached["tokens_out"]
            return cached

    # Store result in DB
    result_json = json.dumps(local_result, ensure_ascii=False)
    await _insert_analysis_result(
        paper_id,
        "citation",
        result_json,
        phase_status.model_used or "local",
        phase_status.tokens_in if top_refs else 0,
        phase_status.tokens_out if top_refs else 0,
        cost,
        input_hash_source,
        provider=provider,
        model=choice.model,
        effort=choice.effort,
    )

    phase_status.status = "error" if "error" in local_result else "completed"
    phase_status.completed_at = _utcnow_iso()
    status.progress_pct = max(status.progress_pct, 16.0)

    return {"text": result_json, "model": phase_status.model_used or "local",
            "tokens_in": phase_status.tokens_in if top_refs else 0, "tokens_out": phase_status.tokens_out if top_refs else 0}


# ---------------------------------------------------------------------------
# Stateful chain: Visual -> Recipe -> Deep Dive -> Viz planning (MODEL_FLASH_HQ)
# ---------------------------------------------------------------------------

# 체인 스테이지 이름과 레지스트리 role의 번역표.
# "visualization"(파이프라인 내부 명)만 레지스트리 role "viz_planning"과 다르다.
_PHASE_TO_ROLE = {
    "visual": "visual",
    "recipe": "recipe",
    "deep_dive": "deep_dive",
    # Review의 deep_dive 대체 단계라 같은 모델과 effort를 쓴다.
    "review_map": "deep_dive",
    "visualization": "viz_planning",
    "synthesis": "synthesis",
}

# 폭주 반복이 뚫렸을 때의 손해 상한. 스키마 쪽 조치(마지막 속성을 숫자로)가 1차
# 방어고, 이건 그게 뚫려도 비용이 유한하게 끝나도록 하는 2차 방어다.
# 값 근거: 실측 최대 정상 recipe 본문이 12,416자(파라미터 26개 완성)였고, 폭주는
# 모델 상한 65,536까지 갔다. 이 상한은 **thinking 토큰을 포함해서 센다**(문서에 없어
# 실호출로 확인. 상한 2,000 -> tokens_out 1,986, 그중 thinking 1,213). recipe의
# medium thinking이 실측 600~4,000이라 24,000이면 본문에 최소 20,000이 남는다.
# 상한에 걸리면 status가 incomplete로 오고 꼬리가 잘리는데, 그건 이미
# salvage_truncated_json이 값 경계에서 되살린다.
# deep_dive 16,000의 값 근거(2026-08-29 실측, RESEARCH/2026-08-29-provider-chain-token-convergence.md):
# 정상 최대 출력이 8,734(luna xhigh), Gemini 정상은 2,840~6,946이었다. VLA 6편 실측에서
# Gemini deep_dive가 high thinking에서도 4/6 폭주했고, 이 상한이 폭주당 손해를
# $0.26에서 $0.06으로 막는 것을 실증했다.
# 잠금: api/test_recipe_output_bounds.py, api/test_deep_dive_schema.py,
#      services/test_model_pins.py
_STAGE_MAX_OUTPUT_TOKENS = {"recipe": 24_000, "deep_dive": 16_000, "review_map": 16_000}

# _STAGE_THINKING과 _STAGE_MODELS는 model_registry가 대체했다(provider x role).
# 스테이지의 모델/effort는 _stage_choice()로만 구한다 — 두 출처를 두면 provider가
# openai일 때 캐시 키와 실제 호출이 어긋난다.


def _stage_choice(phase: str, provider: str) -> ModelChoice:
    return resolve_model(_PHASE_TO_ROLE[phase], provider)


_VISUAL_SCHEMA = {
    "type": "object",
    "properties": {
        "figure_count": {"type": "integer"},
        "tables_found": {"type": "integer"},
        "equations_found": {"type": "integer"},
        "diagram_types": {"type": "array", "items": {"type": "string"}},
        "quality_summary": {"type": "string"},
        "key_findings_from_visuals": {"type": "array", "items": {"type": "string"}},
    },
    "required": ["quality_summary", "key_findings_from_visuals"],
}

_VISUAL_INSTRUCTION = """이 논문의 그림·표·수식을 검증해줘.

figure_count(그림 수), tables_found(표 수), equations_found(수식 수),
diagram_types(다이어그램 종류: SEM/TEM/spectrum/graph/photograph/schematic 등),
quality_summary(그림 품질 전체 평가, 한국어), key_findings_from_visuals(시각자료에서
읽어낸 핵심 사항 리스트, 한국어)를 채워줘.

규칙:
- key_findings_from_visuals의 각 항목은 근거가 된 그림/표 번호로 시작해(예: "Fig. 3: ...", "Table 2: ...").
- 그림에서 실제로 읽을 수 있는 내용만 관찰로 적어. 수치·글자가 안 읽히면 추측하지 말고 "판독 불가"라고 표시해.
- 본문 주장과 그림 내용이 어긋나는 지점이 보이면 짚어줘.
- 함께 제공되는 figure/table 메타데이터(quality/confidence 등)는 추출 파이프라인 상태 정보일 뿐, 그림 내용의 과학적 타당성 근거가 아니야."""

_RECIPE_SCHEMA = {
    "type": "object",
    "properties": {
        "title": {"type": "string"},
        "objective": {"type": "string"},
        "materials": {"type": "array", "items": {"type": "string"}},
        "equipment": {"type": "array", "items": {"type": "string"}},
        "parameters": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "value": {"type": "string"},
                    "unit": {"type": "string"},
                    "notes": {"type": "string"},
                    "source_tag": {"type": "string", "enum": ["explicit", "inferred"]},
                    # Evidence Anchoring(Phase 1): LLM은 후보만 낸다.
                    # verification_status·matched_quote·bbox는 절대 LLM 출력 필드로 두지 않는다.
                    "evidence_quote": {"type": "string"},
                    # 1-based PDF 페이지. Gemini structured output이 minimum을 일관되게
                    # 지원하지 않아 범위 제약은 스키마가 아니라 검증기가 건다(invalid_page).
                    "evidence_page": {"type": "integer"},
                },
                "required": ["name", "value", "source_tag"],
            },
        },
        "steps": {"type": "array", "items": {"type": "string"}},
        "critical_notes": {"type": "array", "items": {"type": "string"}},
        "expected_results": {"type": "string"},
        "safety_notes": {"type": "string"},
        "confidence": {"type": "number"},
        "missing_info": {"type": "array", "items": {"type": "string"}},
        # 마지막 속성은 자유서술 문자열로 두지 않는다. 구조화 출력은 JSON 문법을
        # 강제하지만 문자열 값 안에서는 어떤 토큰도 합법이라, 모델이 "끝났다"고
        # 판단하고도 종료 토큰을 못 내면 그 안에 갇혀 상한까지 필러를 뱉는다.
        # 여기 있던 score_rationale이 정확히 그 자리였다(3.6·3.7 공통).
        # 잠금: api/test_recipe_output_bounds.py
        "reproducibility_score": {"type": "number"},
    },
    "required": ["title", "objective", "parameters", "steps"],
}

# detailed_analysis("여러 문단" 자유서술)를 경계 있는 구조화 필드로 분해했다.
# DEC-014가 지목한 폭주 유형(긴 자유서술)을 없애면서 문제정의·as-is/to-be·솔루션·
# method·result가 결과 JSON에서 바로 드러나게 한다. 잠금: api/test_deep_dive_schema.py
_DEEP_DIVE_SCHEMA = {
    "type": "object",
    "properties": {
        "problem_definition": {"type": "string"},
        "as_is": {"type": "string"},
        "to_be": {"type": "string"},
        "solution": {"type": "string"},
        "method_summary": {"type": "string"},
        "key_results": {"type": "string"},
        "novelty_assessment": {"type": "string"},
        "comparison_to_prior_work": {"type": "string"},
        # "논문 자체 비교 범위 안의 평가"라는 한정을 본문 문구가 아니라 이 필드가 나른다.
        # 2026-08-29 VLA 실측에서 그 한정 문구를 본문에 "명시해"라고 요구했더니 모델이
        # 그 문구를 무한 반복하며 폭주했다(4/6). 정형 문구는 enum으로 옮기는 것이 원칙.
        "comparison_scope": {"type": "string", "enum": ["in_paper_only"]},
        "strengths": {"type": "array", "items": {"type": "string"}},
        "weaknesses": {"type": "array", "items": {"type": "string"}},
        "suggested_improvements": {"type": "array", "items": {"type": "string"}},
        "follow_up_questions": {"type": "array", "items": {"type": "string"}},
        "section_answers": {"type": "array", "maxItems": 12, "items": _SECTION_ANSWER_SCHEMA},
        "transfer_checks": {"type": "array", "maxItems": 8, "items": _TRANSFER_CHECK_SCHEMA},
        # 마지막 속성을 자유서술 단일 문자열로 두지 않는다(폭주 자리 방지, DEC-014).
        "practical_applications": {"type": "array", "items": {"type": "string"}},
    },
    # as_is·to_be만 required에서 뺀다. 이 둘은 논문에 그 구도가 아예 없을 수 있어
    # (이론·리뷰 논문) 강제하면 모델이 지어낸다. 나머지는 논문 내용을 옮기는 칸이
    # 아니라 모델이 분석해서 쓰는 칸이라 지어내기 위험이 낮다.
    #
    # 아래 5필드는 2026-08-29 실측에서 Gemini가 4/4로 통째 생략했다(폭주 없이
    # 정상 완료한 실행에서도 9/14). Luna는 같은 조건에서 14/14를 냈다. 프롬프트로
    # 요청만 하면 provider별 준수율이 갈리고, required는 양쪽 다 지킨다 —
    # 수렴은 지시문이 아니라 스키마로 만든다(DEC-020).
    # 잠금: api/test_deep_dive_schema.py
    "required": [
        "problem_definition", "solution", "method_summary", "key_results",
        "strengths", "weaknesses", "comparison_scope",
        "novelty_assessment", "comparison_to_prior_work",
        "suggested_improvements", "follow_up_questions", "practical_applications",
        "section_answers", "transfer_checks",
    ],
}

_DEEP_DIVE_INSTRUCTION = """이 논문에 대한 심층 분석을 해줘. 전문적이면서도 이해하기 쉽게,
선배 연구자가 후배에게 설명하듯이 써줘.

규칙:
- 논문 PDF(또는 논문 텍스트)가 최우선 근거야. 앞선 단계(시각·레시피·스크리닝·인용) 결과는
  탐색용 힌트일 뿐이니, 논문에서 직접 확인한 내용만 사실로 서술해.
- 강점·약점에는 근거가 된 논문 위치(섹션/그림/표)를 함께 적어.
- novelty_assessment와 comparison_to_prior_work는 논문이 스스로 제시한 비교 범위 안에서만
  평가하고, 외부 문헌과 대조하지 마. 이 한정은 comparison_scope 필드가 표시하니
  본문에 같은 문구를 반복해 적지 마.
- 논문에 없는 반례, 실험, 선행연구, 수치, 설정, 출처를 만들어내지 마.
- 최상위 서술 필드 중 as_is와 to_be는 해당 구도가 없으면 빈 문자열로 둬.
  나머지 서술 필드는 근거가 얇으면 자료의 한계를 짧게 설명해.
  배열은 근거가 없으면 빈 배열을 허용하되 키를 생략하지 마.
- 전체 요약과 절별 답변에 같은 문장을 반복하지 마. 본문 내부에 제목을 넣지 말고
  빈 줄로 구분한 2~3문장 단위의 짧은 문단으로 설명해. 강조 표시는 아래 기준을
  엄격히 지켜 과도하게 쓰지 마:
  (1) **굵게**: 최초 등장하는 핵심 개념·대표 수치만 문단당 최대 2~3곳(같은 용어 반복 금지).
  (2) ++밑줄++: 주의해야 할 한계·적용 제약·미보고 조건만 섹션당 최대 1곳, 25자 이내(없으면 생략).
  (3) ==강조==: problem_definition·solution·key_results의 핵심 결론·대표 수치만 섹션당 최대 1곳, 30자 이내(그 외 필드·section_answers에는 금지).
  (4) 수식·기호는 $...$ LaTeX로 감싸고, 강조 기호(==, ++) 안에 수식을 넣지 마.
- JSON 객체의 각 키는 한 번만 써. 여러 문단은 같은 문자열 안에서 줄바꿈으로
  연결하고, 문단마다 method_summary나 key_results 같은 키를 다시 쓰지 마.
- 방법의 판단 규칙은 적용 범위와 예외를 함께 설명해. 조건 일부만 떼어 보편 규칙으로
  만들지 마. 실험이나 정의가 없다고 평가하기 전에 본문, 범례, 제공된 부록을 확인해.
  일부 조건의 조합 비교와 정식 상호작용 검정, 전체 조합 검증은 서로 다른 주장이야.
- 출처는 제공 자료에서 직접 확인한 식별자를 그대로 써. 절 번호와 제목의 연결이
  불명확하면 번호를 새로 조합하지 말고 확인된 제목만 써. 본문 그림과 보충 그림의
  접두어를 혼동하지 마. 미제공 보충 그림을 직접 읽은 출처로 쓰지 말고 그 내용을
  설명한 본문 절을 가리켜. source_refs는 핵심 1~2개를 우선하고 절대 4개를 넘기지 마.
  source_refs에는 절 제목과 그림/표만 쓰고, 식 번호나 참고문헌 번호는 설명 본문에 적어.
- 표의 행/열, 곡선 이름, 실험별 장비와 조건의 대응이 불명확하면 판독 한계를 밝혀.
  다른 실험이나 비교 방법의 설정을 이 방법의 설정으로 옮기지 마. 수치, 검색 범위,
  최적성, 미실시/미정의 주장은 해당 원문 문장과 범례에서 확인된 범위만 써.
- 자료에서 보고를 확인하지 못한 것과 실제로 수행하지 않은 것은 달라. 반복 수가
  미보고이면 횟수가 부족하다고 단정하지 마. 짧은 답과 추가 설명의 인과 방향,
  가설과 부호가 일치하는지 확인해. 누락되거나 깨진 수식은 기억으로 복원하지 마.

출력 필드:
- problem_definition: 논문이 풀려는 문제가 무엇이고 왜 중요한지 (2~4문장)
- as_is: 기존 접근이 어디까지 왔고 무엇이 부족한지. 이런 구도가 없는 논문이면 빈 문자열 (2~3문장)
- to_be: 이 논문이 도달하려는 상태나 목표. 구도가 없으면 빈 문자열 (1~2문장)
- solution: 핵심 아이디어와 그 아이디어가 통하는 이유를 인과 순서로 설명 (3~5문장)
- method_summary: 방법의 서술형 요약. 실험 논문은 절차의 흐름, 이론 논문은 유도의 뼈대,
  시뮬레이션 논문은 모델과 설정, 리뷰 논문은 문헌 선정과 분류 기준을 중심으로.
  입력이나 실험 대상, 핵심 처리, 관측 또는 출력을 연결해 (2~3문단, 문단당 2~4문장)
- key_results: 비교 대상, 성립 조건, 수치와 단위, 보고된 불확실성을 함께 설명.
  논문에 적힌 내용만 옮겨 (1~2문단)
- novelty_assessment: 새로움 평가
- comparison_to_prior_work: 기존 연구 대비 비교
- comparison_scope: 항상 "in_paper_only"로 채워(위 두 평가가 논문 자체 비교 범위 기준이라는 표시)
- strengths: 강점 리스트
- weaknesses: 핵심 해석 한계를 우선한 리스트. 각 항목에 원문 위치와 저자 설명인지
  Sasoo의 해석인지 밝혀. 확인되지 않은 조건을 저자가 검증한 사실로 쓰지 마.
- section_answers: 본문의 실제 절 제목과 등장 순서로 최대 12개. 초록, 편집 요약 상자,
  참고문헌은 제외해. 실제 절 수보다 부풀리지 말고 12개를 넘으면 핵심 절을 선별해.
  section_title은 원문 제목을 그대로 써.
  question은 그 절에서 풀어야 하는 질문 한 문장, answer는 직접 답하는 1~2문장,
  explanation은 작동 이유와 증거를 푸는 2~4문장(추가 설명이 필요 없으면 빈 문자열),
  source_refs는 원문 절 제목, 그림 또는 표 번호 1~4개. 페이지 번호는 생성하지 마.
- transfer_checks: 옮겨 쓰기 전 중요한 조건 최대 8개. item은 항목명,
  paper_condition은 원문 조건 1~2문장, condition_basis는 reported(원문에 명시),
  inferred(원문에서 추론), not_reported(제공 자료에서 확인 못함) 중 하나.
  inferred는 도출 이유를 paper_condition에 적어. check_before_transfer는 왜 확인해야
  하는지 포함한 확인 제안 1~2문장. 제안을 저자의 검증 사실이나 적용 가능 판정으로 쓰지 마.
  한 항목에는 같은 근거 성격의 조건만 담아. 명시된 수치와 확인하지 못한 정보를
  한 조건으로 묶어 not_reported로 표시하지 마. 필요하면 별도 항목으로 구분해.
  source_refs는 원문 절 제목, 그림 또는 표 번호 최대 4개로 reported/inferred는 최소 1개.
  받지 않은 보충자료까지 논문 전체에 없다고 단정하지 마. 페이지 번호는 생성하지 마.
- suggested_improvements: 개선 제안 리스트 / follow_up_questions: 후속 질문 리스트 /
  practical_applications: 실용적 응용 리스트

분야별 관점은 연구자 프로필이 아니라 논문의 실제 방법을 기준으로 적용해:
- 바이오: 세포주, 개체 또는 검체와 연구 유형, 처치와 대조, 측정 시점, 측정과 정규화의
  의미를 설명해. 독립 표본과 반복 측정, 효과 크기, 불확실성, 상관과 인과를 구분해.
  모델, 시약, 장비와 분석법 차이가 결론에 미치는 영향을 확인 제안에 담아.
  특정 실험 기법 체크리스트나 반복수 기준을 모든 바이오 논문에 강제하지 마.
- 로보틱스: 로봇 구조와 자유도, 작업, 센서와 구동기, 관측 입력과 행동 출력,
  토크/속도/목표 위치 등의 제어 인터페이스를 설명해. 좌표계, 단위, 주기, 지연,
  보정, 환경 및 동역학 조건은 제공 자료에서 확인한 것만 써.
  성공 정의, 초기 조건, 반복 횟수, 실패 사례와 비교 방법, 하드웨어 및 계산 자원 차이,
  시뮬레이션과 실물 검증의 경계를 확인해. 없는 주기, 질량, 마찰을 기본값으로 채우지 마.
- 임상 연구는 연구 대상, 측정 지표, 연구 설계와 일반화 범위를 설명해.
- 이론과 리뷰에는 실험 조건이나 as-is/to-be를 강요하지 말고, 가정, 문헌 선정 범위,
  적용 가능한 문제 조건을 설명해. 혼합 연구는 필요한 관점만 함께 사용해."""

# Review 논문 전용. deep_dive를 대신한다. 배열 상한과 마지막 숫자 속성은 deep_dive·recipe
# 폭주 대책(DEC-014: 마지막 자유서술 필드가 폭주의 근원)을 그대로 따른다.
_REVIEW_MAP_SCHEMA = {
    "type": "object",
    "properties": {
        "field_overview": {"type": "string"},
        "parts": {
            "type": "array",
            "maxItems": 14,
            "items": {
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "page": {"type": "integer"},
                    "subfield": {"type": "string"},
                    "summary": {"type": "string"},
                    "development": {"type": "string"},
                    "takeaway": {"type": "string"},
                },
                "required": ["title", "subfield", "summary", "development", "takeaway"],
            },
        },
        "future_directions": {
            "type": "array",
            "maxItems": 8,
            "items": {
                "type": "object",
                "properties": {"need": {"type": "string"}, "research": {"type": "string"}},
                "required": ["need", "research"],
            },
        },
        "reading_paths": {
            "type": "array",
            "maxItems": 4,
            "items": {
                "type": "object",
                "properties": {
                    "goal": {"type": "string"},
                    "order": {"type": "array", "maxItems": 14, "items": {"type": "string"}},
                },
                "required": ["goal", "order"],
            },
        },
        "part_count": {"type": "integer"},
    },
    "required": ["field_overview", "parts", "future_directions", "reading_paths", "part_count"],
}

_REVIEW_MAP_INSTRUCTION = """이 논문은 Review 논문이야. 그림을 하나씩 해설하지 말고, 독자가 이 리뷰로
분야 전체의 지도를 얻도록 정리해줘. 선배 연구자가 후배에게 설명하듯 해요체 한국어로 써.

규칙:
- 논문 PDF(또는 논문 텍스트)가 유일한 근거야. 논문에 없는 연구, 수치, 연도, 출처를 만들지 마.
- field_overview: 이 리뷰가 다루는 대분야와 그 범위, 리뷰가 그 분야를 어떤 축으로 나눴는지 2-4문장.
- parts: 논문의 실제 최상위 본문 섹션을 원문 순서대로 하나씩 담아. 서론, 결론, 참고문헌,
  감사의 글은 넣지 마. 하위 섹션은 따로 항목을 만들지 말고 summary 안에서 다뤄.
  - title: 원문 섹션 제목 그대로. page: 섹션이 시작하는 논문 페이지 번호(확실할 때만).
  - subfield: 이 섹션이 대분야 안에서 맡은 세부 분야 이름 한 줄.
  - summary: 섹션이 다루는 내용 요약 2-4문장.
  - development: 이 세부 분야가 어떤 단계를 거쳐 발전했는지, 리뷰가 제시한 흐름대로 2-4문장.
  - takeaway: 독자가 이 섹션에서 꼭 이해하고 가져가야 할 핵심 1-2문장.
- future_directions: 리뷰가 제시한 대분야의 미래 과제. need는 무엇이 부족하거나 필요한지,
  research는 그래서 어떤 연구를 해야 하는지. 리뷰가 말하지 않은 과제는 만들지 마.
- reading_paths: 독자 목적별 읽는 순서 2-4개. 예: 분야 입문, 특정 세부 분야 파악, 최신 동향 파악.
  order에는 parts의 title을 읽을 순서대로 적어.
- part_count: parts 배열의 항목 수.
- JSON 객체의 각 키는 한 번만 써. 같은 문장을 여러 필드에 반복하지 마."""


def _stateless_digest(screening_result_text: str, citation_result_text: str) -> str:
    """스크리닝·인용 결과에서 심층 분석에 필요한 핵심 필드만 뽑아 digest 텍스트를 만든다.

    raw JSON 절단 주입(중간 절단으로 필드 유실 + 오류 전파) 대신 구조화 digest를 쓴다.
    파싱 실패 시 해당 결과는 기존 관례대로 앞부분 절단 텍스트로 폴백한다."""
    parts = []
    if screening_result_text:
        try:
            s = json.loads(_clean_llm_json(screening_result_text))
            if not isinstance(s, dict):
                raise TypeError("digest 입력이 dict가 아님")
            parts.append(
                "[스크리닝] "
                f"도메인={s.get('domain', '?')}, 관련성={s.get('relevance_score', '?')}, "
                f"방법론={s.get('methodology_type', '?')}, 실험여부={s.get('is_experimental', '?')}, "
                f"핵심주제={', '.join(map(str, s.get('key_topics') or [])) or '?'}\n"
                f"요약: {str(s.get('summary') or '')[:500]}"
            )
        except (json.JSONDecodeError, TypeError):
            parts.append(f"[스크리닝 결과]\n{screening_result_text[:1500]}")
    if citation_result_text:
        try:
            c = json.loads(_clean_llm_json(citation_result_text))
            if not isinstance(c, dict):
                raise TypeError("digest 입력이 dict가 아님")
            parts.append(
                "[인용 분석] "
                f"총 참고문헌={c.get('total_references', '?')}, 균형={c.get('citation_balance', '?')}, "
                f"핵심영향={', '.join(map(str, c.get('key_influences') or [])) or '?'}\n"
                f"종합: {str(c.get('summary') or '')[:500]}"
            )
        except (json.JSONDecodeError, TypeError):
            parts.append(f"[인용 분석 결과]\n{citation_result_text[:1500]}")
    return "\n\n".join(parts)


# 기획 프롬프트가 예전부터 나열하던 category 어휘. 스펙 §5.4가 이걸 enum으로 못박는다
# — 자유 문자열로 두면 프론트가 구획을 배정할 때 쓸 수 없는 값이 섞인다.
_DIAGRAM_CATEGORIES = [
    "experimental_protocol", "algorithm_flow", "signal_flow", "system_architecture",
    "component_relationships", "timeline", "comparison", "equipment_appearance",
    "optical_table_layout", "cell_molecule_schematic", "physical_setup",
    "conceptual_illustration",
]

# Keep the count last to avoid a trailing free-text field.
_VIZ_PLAN_SCHEMA = {
    "type": "object",
    "properties": {
        "illustrations": {
            "type": "array", "maxItems": 5,
            "items": {
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "purpose": {"type": "string", "enum": ["structure", "process", "comparison", "additional"]},
                    "description": {"type": "string"},
                    "category": {"type": "string", "enum": _DIAGRAM_CATEGORIES},
                    "importance": {"type": "integer", "minimum": 0, "maximum": 100},
                    "difficulty": {"type": "integer", "minimum": 0, "maximum": 100},
                },
                "required": ["title", "purpose", "description", "category", "importance", "difficulty"],
            },
        },
        "diagrams": {
            "type": "array",
            "maxItems": 3,
            "items": {
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "block": {"type": "string", "enum": ["method", "result"]},
                    "diagram_type": {"type": "string", "enum": ["flowchart", "sequence"]},
                    "description": {"type": "string"},
                    "category": {"type": "string", "enum": _DIAGRAM_CATEGORIES},
                    "importance": {"type": "integer", "minimum": 0, "maximum": 100},
                },
                "required": ["title", "block", "diagram_type", "description", "category", "importance"],
            },
        },
        "interactive_html": {
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "description": {"type": "string"},
                "applicable": {"type": "boolean"},
            },
            "required": ["title", "description", "applicable"],
        },
        "diagram_count": {"type": "integer"},
    },
    "required": ["illustrations", "diagrams", "interactive_html", "diagram_count"],
}

# 스펙 §5.3. 요약 문장 2개, 핵심 수치, 수식 체인, 결과 그림 선택, 핵심 파라미터 선택.
# 모든 객체의 required는 전체 필드다 — 부분 준수는 provider별로 갈린다(DEC-020).
# 마지막 속성은 숫자로 둔다(DEC-014: 마지막 자유서술 필드가 폭주의 자리였다).
# 길이는 스키마가 아니라 _SYNTHESIS_INSTRUCTION이 부탁한다 — Gemini는 maxLength를
# 무시하는 것이 실증됐다(2026-08-29).
_SYNTHESIS_SCHEMA = {
    "type": "object",
    "properties": {
        "problem_sentence": {"type": "string"},
        "method_sentence": {"type": "string"},
        "key_metrics": {
            "type": "array",
            "maxItems": 3,
            "items": {
                "type": "object",
                "properties": {
                    "label": {"type": "string"},
                    "value": {"type": "string"},
                    "unit": {"type": "string"},
                    "evidence": {"type": "string"},
                },
                "required": ["label", "value", "unit", "evidence"],
            },
        },
        "equations": {
            "type": "array",
            "maxItems": 5,
            "items": {
                "type": "object",
                "properties": {
                    "latex": {"type": "string"},
                    "meaning": {"type": "string"},
                    "symbols": {
                        "type": "array",
                        "maxItems": 4,
                        "items": {
                            "type": "object",
                            "properties": {
                                "symbol": {"type": "string"},
                                "meaning": {"type": "string"},
                            },
                            "required": ["symbol", "meaning"],
                        },
                    },
                    "paper_number": {"type": "string"},
                },
                "required": ["latex", "meaning", "symbols", "paper_number"],
            },
        },
        "result_figures": {
            "type": "array",
            "maxItems": 4,
            "items": {
                "type": "object",
                "properties": {
                    "figure_num": {"type": "string"},
                    "interpretation": {"type": "string"},
                },
                "required": ["figure_num", "interpretation"],
            },
        },
        "key_parameters": {
            "type": "array",
            "maxItems": 5,
            "items": {
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"],
            },
        },
        "equation_count": {"type": "integer"},
    },
    "required": [
        "problem_sentence", "method_sentence", "key_metrics", "equations",
        "result_figures", "key_parameters", "equation_count",
    ],
}

def _find_paper_pdf(paper_dir: Path) -> Optional[Path]:
    """실제 업로드된 PDF 파일을 찾는다.

    PDF 파일명은 원본 업로드명(고정 'paper.pdf' 아님)이라 glob으로 탐색한다.
    """
    try:
        pdfs = sorted(paper_dir.glob("*.pdf"))
    except OSError:
        return None
    return pdfs[0] if pdfs else None


_STAGE_OVERLAY_GETTERS = {
    "visual": "get_visual_prompt",
    "recipe": "get_recipe_prompt",
    "deep_dive": "get_deepdive_prompt",
}


def _build_persona_prompt(agent, stage: str | None = None) -> str:
    """스테이지별 페르소나: 말투(personality) + 해당 단계의 도메인 오버레이.

    agents/*.md의 # Visual/# Recipe/# Deep Dive 섹션을 스테이지에 맞춰 주입한다.
    stage가 None이거나 오버레이가 없는 스테이지(visualization 등)는 말투만 쓴다."""
    profile = getattr(agent, "profile", None)
    desc = (getattr(profile, "personality", "") if profile else getattr(agent, "description", "")) or ""
    getter_name = _STAGE_OVERLAY_GETTERS.get(stage or "")
    getter = getattr(agent, getter_name, None) if getter_name else None
    overlay = getter() if callable(getter) else ""
    return "\n\n".join(p.strip() for p in (desc, overlay) if p and p.strip())


# OpenAI 텍스트 체인(doc_text) 주입 상한. Task 0 스파이크 실측: 논문 전체 텍스트를
# 프롬프트에 그대로 실었을 때 관측된 입력 토큰 최대치는 80,882(gpt-5.6-luna 계열
# 기준). 문자:토큰 비율은 언어·인코딩에 따라 흔들릴 수 있어 실측치보다 넉넉한
# 150,000자를 상한으로 둔다 — 대부분의 논문은 절단 없이 통과시키면서, 극단적으로
# 긴 논문에서도 프롬프트가 무한정 커지지 않도록 안전판을 둔다(리뷰 Critical 수정).
_OPENAI_DOC_TEXT_CHAR_LIMIT = 150_000

_OPENAI_VISUAL_IMAGE_LIMIT = 8

# figure_service.py의 단일 그림 이미지 mime 추정과 같은 표 — 그림 추출이 사실상
# PNG만 만들지만(figure_resolver.py) 과거 자산·수동 업로드 대비 나머지도 인식한다.
_IMAGE_MIME_BY_SUFFIX = {
    ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg",
    ".gif": "image/gif", ".webp": "image/webp",
}


async def _load_openai_figure_parts(paper_id: int, paper_dir: Path) -> list[dict]:
    """Load selected images only when the original PDF is unavailable."""
    rows = await fetch_all(
        """
        SELECT file_path FROM figures
        WHERE paper_id = ?
          AND COALESCE(extraction_status, 'resolved') != 'rejected'
          AND file_path IS NOT NULL AND file_path != ''
        ORDER BY id ASC
        LIMIT ?
        """,
        (paper_id, _OPENAI_VISUAL_IMAGE_LIMIT),
    )
    parts: list[dict] = []
    for row in rows:
        file_path = row.get("file_path")
        if not file_path:
            continue
        candidate = Path(file_path)
        resolved = candidate if candidate.is_absolute() else (paper_dir / candidate)
        try:
            image_bytes = resolved.read_bytes()
        except OSError as exc:
            logger.warning(
                "OpenAI visual figure image load failed (paper %s, %s): %s",
                paper_id, resolved, exc,
            )
            continue
        mime_type = _IMAGE_MIME_BY_SUFFIX.get(resolved.suffix.lower(), "image/png")
        parts.append({
            "type": "image",
            "data": base64.b64encode(image_bytes).decode("ascii"),
            "mime_type": mime_type,
        })
    return parts


def _doc_reference_phrase(provider: str, *, pdf_provided: bool = False) -> str:
    """Describe the legacy text fallback or supplied PDF source."""
    if provider == "openai" and not pdf_provided:
        return "위 논문 본문 텍스트(첫 단계에 첨부된 그림 이미지 포함)"
    return "위 논문 PDF"


async def _run_chain_stage(
    *,
    phase: str,
    prompt_chain: str,
    prompt_fallback: str,
    system_instruction: str,
    previous_interaction_id: Optional[str],
    pdf_uri: Optional[str],
    response_schema: dict,
    restart_context: str = "",
    provider: str = "gemini",
    doc_text: str = "",
    openai_pdf_part: dict[str, str] | None = None,
    figure_parts: Optional[list[dict]] = None,
    single_attempt: bool = False,
    max_output_tokens: int | None = None,
) -> dict:
    """Attach source once per provider chain, and restore it after cache-only stages."""
    if pdf_uri and (doc_text or openai_pdf_part):
        raise ValueError("Gemini URI와 OpenAI 입력은 함께 사용할 수 없습니다")
    if openai_pdf_part and (provider != "openai" or doc_text):
        raise ValueError("OpenAI PDF는 OpenAI 공급사의 단독 원문 입력이어야 합니다")
    output_cap = max_output_tokens if max_output_tokens is not None else _STAGE_MAX_OUTPUT_TOKENS.get(phase)
    attempt_options = {"single_attempt": True} if single_attempt and provider == "openai" else {}

    async def _invoke() -> dict:
        if pdf_uri or doc_text or openai_pdf_part:
            if previous_interaction_id is None:
                chain_text = prompt_chain
                if restart_context:
                    chain_text = (
                        f"{prompt_chain}\n\n"
                        f"이전 분석 단계 결과(체인 재시작으로 복원):\n{restart_context}"
                    )
                if openai_pdf_part:
                    contents = [openai_pdf_part, {"type": "text", "text": chain_text}]
                elif pdf_uri:
                    contents = [
                        {"type": "document", "uri": pdf_uri, "mime_type": "application/pdf"},
                        {"type": "text", "text": chain_text},
                    ]
                else:
                    if len(doc_text) >= _OPENAI_DOC_TEXT_CHAR_LIMIT:
                        doc_label = f"[논문 본문({_OPENAI_DOC_TEXT_CHAR_LIMIT:,}자 절단)]"
                    else:
                        doc_label = "[논문 전문]"
                    text_content = f"{doc_label}\n{doc_text}\n\n{chain_text}"
                    if figure_parts:
                        contents = [*figure_parts, {"type": "text", "text": text_content}]
                    else:
                        contents = text_content
            else:
                contents = prompt_chain
            choice = _stage_choice(phase, provider)
            return await call_interaction(
                contents,
                lane="pipeline",
                model=choice.model,
                system_instruction=system_instruction,
                thinking_level=choice.effort,
                previous_interaction_id=previous_interaction_id,
                response_schema=response_schema,
                store=True,
                max_output_tokens=output_cap,
                **attempt_options,
                strict_schema=phase == "deep_dive" and provider == "openai",
            )
        choice = _stage_choice(phase, provider)
        return await call_interaction(
            prompt_fallback,
            lane="pipeline",
            model=choice.model,
            system_instruction=system_instruction,
            thinking_level=choice.effort,
            response_schema=response_schema,
            store=False,
            max_output_tokens=output_cap,
            **attempt_options,
            strict_schema=phase == "deep_dive" and provider == "openai",
        )

    result = await _invoke()
    result["raw_text"] = result.get("text", "")
    usage_missing = result.get("usage_complete") is False or result.get("tokens_in") is None or result.get("tokens_out") is None
    if usage_missing or result.get("incomplete") or result.get("response_status") in {"incomplete", "failed", "cancelled"}:
        result["text"] = json.dumps({"_raw": result["raw_text"], "_parse_error": "응답이 완료되지 않았습니다"})
        return result
    defect = _stage_result_defect(result.get("text") or "")
    if defect and single_attempt:
        result["text"] = json.dumps({"_raw": result["raw_text"], "_parse_error": defect})
        return result
    if defect:
        # 상한에 걸려 꼬리만 잘린 경우가 있다. 앞부분이 온전하면 그걸 쓰고 재시도를
        # 건너뛴다. 같은 요청을 그대로 다시 보내면 같은 자리에서 또 잘리므로
        # (실측 2026-08-16: 65522 토큰 x 2) 재시도는 값만 두 배가 된다.
        salvaged = None if phase == "deep_dive" else salvage_truncated_json(result.get("text") or "", response_schema or {})
        if salvaged is not None:
            logger.warning(
                "chain stage %s %s (tokens_out=%s); 잘린 앞부분을 살려 재시도를 건너뛴다",
                phase, defect, result.get("tokens_out"),
            )
            payload = json.loads(salvaged)
            payload["_partial"] = "잘린 응답에서 복구한 일부 결과입니다."
            result["text"] = json.dumps(payload, ensure_ascii=False)
            return result
        logger.warning(
            "chain stage %s %s (tokens_out=%s); retrying once",
            phase, defect, result.get("tokens_out"),
        )
        retry = await _invoke()
        # 재시도 사용량은 attempt별로 비용을 계산해 합산한다(R7-3) — 토큰을
        # 합쳐 한 번에 계산하면 장문 임계값이 잘못 적용되거나(단가 구간 있는
        # 모델) 이후 tokens_in/out 합산과 겹쳐 비용이 이중 계산된다.
        _combine_retry_usage(result, retry)
        result = retry
        result["raw_text"] = result.get("text", "")
        if result.get("incomplete") or result.get("response_status") in {"incomplete", "failed", "cancelled"}:
            result["text"] = json.dumps({"_raw": result["raw_text"], "_parse_error": "응답이 완료되지 않았습니다"})
            return result
        # 재시도 결과도 검사한다. 파싱 실패는 _raw/_parse_error 경로가 받아 주지만,
        # 파싱은 되면서 값만 오염된 출력은 받아 줄 경로가 없어 그대로 저장됐다.
        # 실측 2026-08-17: DB에 그렇게 저장된 recipe 행이 3개(전부 3.6-flash) 있었고
        # 그중 하나는 화면에 나가는 프로덕션 행이었다.
        retry_defect = _stage_result_defect(result.get("text") or "")
        if retry_defect == "degenerate repetition detected":
            pruned = drop_degenerate_fields(result.get("text") or "", response_schema or {})
            if pruned is not None:
                logger.warning(
                    "chain stage %s 재시도도 %s; 오염 필드를 떨어내고 나머지를 저장한다",
                    phase, retry_defect,
                )
                payload = json.loads(pruned)
                payload["_partial"] = "반복 출력으로 손상된 필드를 제외한 일부 결과입니다."
                result["text"] = json.dumps(payload, ensure_ascii=False)
            else:
                # 오염된 값이 required라 떨어내면 빈 껍데기가 된다. 기존 경로에 맡긴다.
                logger.warning(
                    "chain stage %s 재시도도 %s; 필수 필드가 오염돼 떨어낼 수 없다",
                    phase, retry_defect,
                )
    return result


async def _run_visual(
    paper_id: int,
    visual_input: str,
    folder_name: str,
    status: AnalysisStatus,
    *,
    system_instruction: str = "",
    previous_interaction_id: Optional[str] = None,
    pdf_uri: Optional[str] = None,
    doc_text: str = "",
    openai_pdf_part: dict[str, str] | None = None,
    pdf_sha256: str | None = None,
    figure_parts: Optional[list[dict]] = None,
    provider: str = "gemini",
    single_attempt: bool = False,
    max_output_tokens: int | None = None,
    visual_snapshot: tuple | None = None,
) -> dict:
    """Phase 3: Visual verification - analyze figures, assess quality.

    figure_parts는 OpenAI 체인 첫 호출(이 phase)에서만 쓰인다(스펙 R1) — Gemini는
    PDF에서 직접 그림을 보므로 무시된다. _run_chain_stage로 그대로 전달한다.
    """
    phase_status = PhaseStatus(
        phase=AnalysisPhase.VISUAL,
        status="running",
        started_at=_utcnow_iso(),
    )
    status.phases.append(phase_status)
    status.current_phase = AnalysisPhase.VISUAL
    source_hash = openai_pdf_part["sha256"] if openai_pdf_part else pdf_sha256 if pdf_uri else None
    source_text = doc_text or visual_input
    choice = _stage_choice("visual", provider)
    paper_dir = get_paper_dir(folder_name)
    visual_contract, figures, tables = visual_snapshot or await _load_visual_snapshot(
        paper_id, paper_dir, schedule_refresh=True,
    )
    figure_count = len(figures)
    table_count = len(tables)

    if not openai_pdf_part and (visual_contract["visual_state"] != "ready" or (figure_count == 0 and table_count == 0)):
        if figure_count == 0 and table_count == 0:
            quality_summary = "이 논문에서는 그림과 표를 추출하지 못해 텍스트 분석만으로 진행했어요."
            key_findings = ["시각 asset이 준비되지 않아 텍스트 분석만으로 후속 단계를 진행했습니다."]
        else:
            quality_summary = "시각 artifact가 아직 준비되지 않아 현재 확보된 DB 메타데이터만으로 partial visual result를 저장했습니다."
            key_findings = [
                f"현재 DB 기준 resolved figure {figure_count}개, resolved table {table_count}개가 있습니다.",
            ]
        if visual_contract["visual_error"]:
            key_findings.append(str(visual_contract["visual_error"]))

        partial_result = {
            "figure_count": figure_count,
            "tables_found": table_count,
            "extracted_figure_count": figure_count,
            "extracted_table_count": table_count,
            "source_total_counts_status": "unverified",
            "equations_found": 0,
            "diagram_types": [],
            "quality_summary": quality_summary,
            "key_findings_from_visuals": key_findings,
            "visual_ready": visual_contract["visual_ready"],
            "visual_state": visual_contract["visual_state"],
            "visual_error": visual_contract["visual_error"],
            "artifacts_ready": visual_contract["artifacts_ready"],
            "artifacts_error": visual_contract["artifacts_error"],
            "artifacts_partial": True,
            "_input_coverage": input_coverage(source_text, text_limit=_OPENAI_DOC_TEXT_CHAR_LIMIT),
        }
        result_text = json.dumps(partial_result, ensure_ascii=False)
        partial_hash_source = build_visual_partial_cache_input(
            visual_input=visual_input,
            figure_count=figure_count,
            table_count=table_count,
            visual_state=str(visual_contract["visual_state"]),
            visual_error=visual_contract["visual_error"],
        ) + "\n" + source_signature(source_text)
        cached = await _get_cached_phase_result(
            paper_id, "visual", partial_hash_source, provider=provider, model=choice.model, effort=choice.effort,
            allow_checkpoint=True,
        )
        if cached is None:
            await _insert_analysis_result(
                paper_id,
                "visual",
                result_text,
                "system",
                0,
                0,
                0.0,
                partial_hash_source,
                provider=provider,
                model=choice.model,
                effort=choice.effort,
            )
        else:
            result_text = cached["text"]

        phase_status.status = "completed"
        phase_status.completed_at = _utcnow_iso()
        phase_status.model_used = "system"
        phase_status.tokens_in = 0
        phase_status.tokens_out = 0
        phase_status.cost_usd = 0.0
        status.progress_pct = max(status.progress_pct, 32.0)
        return {"text": result_text, "model": "system", "tokens_in": 0, "tokens_out": 0}

    figure_desc = ""
    if figures or tables:
        figure_desc = f"\n\nExtracted {figure_count} resolved figures and {table_count} resolved tables from the paper."
        for fig in figures:
            figure_desc += (
                f"\n- {fig['figure_num']}: quality={fig['quality']}, "
                f"confidence={fig.get('confidence')}, resolver={fig.get('resolver_version')}"
            )
        for table in tables[:10]:
            figure_desc += (
                f"\n- {table['table_num']}: confidence={table.get('confidence')}, "
                f"method={table.get('parse_method')}, resolver={table.get('resolver_version')}"
            )

    instruction = _VISUAL_INSTRUCTION

    prompt_chain = f"{instruction}\n\n{_doc_reference_phrase(provider, pdf_provided=bool(openai_pdf_part))}를 직접 보고 시각 요소를 분석해줘.{figure_desc}"
    prompt_fallback = f"논문 관련 텍스트:\n{visual_input}\n{figure_desc}\n\n{instruction}"
    cache_key = _phase_cache_key(
        model=choice.model,
        thinking=choice.effort or "",
        system_instruction=system_instruction,
        prompt=prompt_fallback,
        source_signature=source_signature(
            source_text, pdf_sha256=source_hash,
            detail=openai_pdf_part.get("detail", "high") if openai_pdf_part else "high",
        ),
        max_output_tokens=max_output_tokens if max_output_tokens is not None else _STAGE_MAX_OUTPUT_TOKENS.get("visual"),
    )

    cached = await _get_cached_phase_result(
        paper_id, "visual", cache_key, provider=provider, model=choice.model, effort=choice.effort,
    )
    if cached is not None:
        phase_status.status = "completed"
        phase_status.completed_at = _utcnow_iso()
        phase_status.model_used = cached["model"]
        phase_status.tokens_in = cached["tokens_in"]
        phase_status.tokens_out = cached["tokens_out"]
        phase_status.cost_usd = cached["cost_usd"]
        status.progress_pct = max(status.progress_pct, 32.0)
        status.total_cost_usd += cached["cost_usd"] or 0.0
        status.total_tokens_in += cached["tokens_in"]
        status.total_tokens_out += cached["tokens_out"]
        return cached

    result = await _run_chain_stage(
        phase="visual",
        prompt_chain=prompt_chain,
        prompt_fallback=prompt_fallback,
        system_instruction=system_instruction,
        previous_interaction_id=previous_interaction_id,
        pdf_uri=pdf_uri,
        doc_text=doc_text,
        openai_pdf_part=openai_pdf_part,
        figure_parts=figure_parts,
        single_attempt=single_attempt,
        max_output_tokens=max_output_tokens,
        response_schema=_VISUAL_SCHEMA,
        provider=provider,
    )
    cleaned_text = _clean_llm_json(result["text"])

    # Validate JSON before storing
    try:
        parsed = json.loads(cleaned_text)
        if not _is_error_result(cleaned_text):
            parsed["_input_coverage"] = input_coverage(source_text, pdf_sha256=source_hash, text_limit=_OPENAI_DOC_TEXT_CHAR_LIMIT)
        parsed["reported_figure_count"] = parsed.get("figure_count")
        parsed["reported_table_count"] = parsed.get("tables_found")
        parsed["figure_count"] = figure_count
        parsed["tables_found"] = table_count
        parsed["extracted_figure_count"] = figure_count
        parsed["extracted_table_count"] = table_count
        parsed["source_total_counts_status"] = "unverified"
        result["text"] = json.dumps(parsed, ensure_ascii=False)
    except json.JSONDecodeError as exc:
        logger.warning("Phase 2 JSON validation failed: %s", exc)
        result["text"] = json.dumps({"_raw": cleaned_text, "_parse_error": str(exc)})

    cost = _result_cost(result)

    await _insert_analysis_result(
        paper_id,
        "visual",
        result["text"],
        result["model"],
        result["tokens_in"],
        result["tokens_out"],
        cost,
        cache_key,
        interaction_id=result.get("interaction_id"),
        provider=provider,
        model=choice.model,
        effort=choice.effort,
    )

    if _is_error_result(result["text"]):
        phase_status.status = "error"
        phase_status.error_message = "LLM 응답을 구조화하지 못했습니다 (JSON 파싱 실패, 1회 재시도 포함)"
    else:
        phase_status.status = "completed"
    phase_status.completed_at = _utcnow_iso()
    phase_status.model_used = result["model"]
    phase_status.tokens_in = result["tokens_in"]
    phase_status.tokens_out = result["tokens_out"]
    phase_status.cost_usd = cost
    status.progress_pct = max(status.progress_pct, 32.0)
    status.total_cost_usd += cost or 0.0
    status.total_tokens_in += result["tokens_in"] or 0
    status.total_tokens_out += result["tokens_out"] or 0

    return result


async def _run_recipe(
    paper_id: int,
    recipe_input: str,
    status: AnalysisStatus,
    screening_result_text: Optional[str] = None,
    previous_results: Optional[list[str]] = None,
    *,
    system_instruction: str = "",
    previous_interaction_id: Optional[str] = None,
    pdf_uri: Optional[str] = None,
    doc_text: str = "",
    openai_pdf_part: dict[str, str] | None = None,
    pdf_sha256: str | None = None,
    provider: str = "gemini",
    folder_name: str = "",
    single_attempt: bool = False,
    max_output_tokens: int | None = None,
) -> dict:
    """Phase 3: Recipe extraction - extract structured experimental procedure."""
    phase_status = PhaseStatus(
        phase=AnalysisPhase.RECIPE,
        status="running",
        started_at=_utcnow_iso(),
    )
    status.phases.append(phase_status)
    status.current_phase = AnalysisPhase.RECIPE
    source_hash = openai_pdf_part["sha256"] if openai_pdf_part else pdf_sha256 if pdf_uri else None
    source_text = doc_text or recipe_input
    choice = _stage_choice("recipe", provider)

    should_skip, skip_reason = _screening_gate_decision(screening_result_text, phase="recipe")
    if should_skip:
        # skip이면 게이트가 이미 JSON 객체로 파싱한 텍스트다.
        review = skip_reason == "not_applicable_recipe" and _paper_type(
            json.loads(_clean_llm_json(screening_result_text))
        ) == "review"
        return await _store_skipped_phase_result(
            paper_id=paper_id,
            phase="recipe",
            phase_status=phase_status,
            status=status,
            progress_pct=48.0,
            reason=skip_reason,
            title="Recipe",
            message="Review 논문이라 재현 레시피를 만들지 않았습니다." if review else None,
        )

    # --------------- Domain-specific parameter hints ---------------
    domain_hint = ""
    if screening_result_text:
        try:
            screening_data = json.loads(_clean_llm_json(screening_result_text))
            domain = screening_data.get("domain", "")
            if domain in ("optics", "photonics"):
                domain_hint = """
DOMAIN-SPECIFIC PARAMETERS (Optics/Photonics) — extract ALL of these if mentioned:
wavelength (nm), laser_power (W/mW), pulse_duration (fs/ps/ns), repetition_rate (Hz/MHz),
beam_diameter (mm/um), numerical_aperture (NA), focal_length (mm), magnification,
cavity_finesse, cavity_Q_factor, fiber_type (SMF/MMF), coupling_efficiency (%),
beam_quality_M2, polarization, modulation_frequency, detection_method,
signal_to_noise_ratio (dB), dark_count_rate, BER (bit error rate),
turbulence_strength (Cn2), propagation_distance (m/km), aperture_diameter,
pixel_pitch, resolution, phase_mask_levels, diffraction_efficiency"""
            elif domain in ("bio", "biology"):
                domain_hint = """
DOMAIN-SPECIFIC PARAMETERS (Biology/Biomedical) — extract ALL of these if mentioned:
cell_type, passage_number, seeding_density (cells/cm2), culture_medium,
incubation_temperature (C), incubation_duration (h/days), CO2_concentration (%),
assay_type, antibody_primary, antibody_secondary, staining_protocol,
detection_method, sample_size_n, cell_viability (%), drug_concentration,
exposure_time, imaging_modality, magnification, resolution"""
            elif domain in ("ai_ml", "neural", "computer_science"):
                domain_hint = """
DOMAIN-SPECIFIC PARAMETERS (AI/ML) — extract ALL of these if mentioned:
architecture, num_layers, hidden_units, activation_function, optimizer,
learning_rate, batch_size, epochs, training_time, regularization,
dropout_rate, weight_initialization, training_data_size, test_data_split,
loss_function, evaluation_metric, GPU_type, precision (fp16/fp32),
augmentation_method, pretrained_model, fine_tuning_strategy"""
            elif domain in ("ee", "circuit", "electrical"):
                domain_hint = """
DOMAIN-SPECIFIC PARAMETERS (Electrical/Electronics) — extract ALL of these if mentioned:
technology_node (nm), supply_voltage (V), threshold_voltage (V), bias_current (uA/mA),
power_consumption (mW/uW), clock_frequency (Hz/MHz/GHz), gain (dB), bandwidth (Hz),
transistor_count, channel_length/width (nm/um), load_capacitance (fF/pF),
input_impedance (ohm), output_impedance (ohm), noise_figure (dB), SNR/SNDR (dB),
ENOB (bits), sampling_rate (S/s), slew_rate (V/us), phase_margin (deg),
figure_of_merit (FoM), die_area (mm2), efficiency (%)"""
            else:
                domain_hint = """
Look for ALL quantitative parameters: temperatures, pressures, durations, concentrations,
voltages, currents, frequencies, distances, speeds, sizes, ratios, percentages, etc."""
        except (json.JSONDecodeError, TypeError):
            pass

    instruction = f"""이 연구 논문에서 재현 가능한 실험 레시피를 추출해줘.

핵심 지시사항:
1. 재현에 필요한 정량 파라미터를 논문 전체(Methods뿐 아니라 Results·Discussion·그림 캡션·표·부록)에서 빠짐없이 찾아.
2. 각 파라미터마다 name, value, unit, notes(출처 섹션/문맥), source_tag를 포함해.
3. source_tag 규칙:
   - "explicit": 논문에 값이 직접 명시됨.
   - "inferred": 논문에 명시된 다른 값에서 계산·추론 가능 — notes에 근거와 계산을 적어.
4. 개수 목표는 없어. 논문에 실제로 있는 항목만 추출하고, 통상 기본값·상식·장비 기본 설정을 논문 값처럼 보충하지 마.
5. 재현에 필요한데 논문에 없는 항목은 parameters에 넣지 말고 missing_info에 기록해.
6. reproducibility_score는 explicit 핵심 파라미터의 충족도와 missing_info를 근거로 매겨.
7. 각 파라미터마다 그 값의 근거가 되는 논문 원문을 그대로(축자) evidence_quote에 옮겨.
   번역·요약·재작성·말줄임표·떨어져 있는 문장 결합은 금지야. 원문 언어 그대로 써.
8. evidence_quote는 그 파라미터를 뒷받침하는 가장 짧은 연속 스팬 하나로 해(1~2문장, 최대 300자).
   source_tag="explicit"이면 그 value가 인용 안에 실제로 들어 있어야 해.
9. evidence_page는 PDF 파일 기준 1-based 페이지 번호야(표지 포함). 논문에 인쇄된 페이지 번호가 아니야.
   논문 텍스트만 받은 경우에는 "--- Page N ---" 마커의 N을 써.
10. 축자로 옮길 수 없으면 evidence_quote를 빈 문자열로 두고 페이지도 추측하지 마.
    빈 근거가 지어낸 근거보다 나아 — 근거 없음은 화면에 그대로 표시돼.
11. 인용은 논문 PDF(또는 제공된 논문 텍스트)에서만 가져와. 앞선 단계(스크리닝·시각·인용 분석)
    결과는 인용 출처가 아니야.
12. name은 아래 DOMAIN-SPECIFIC PARAMETERS 목록에 있는 항목이면 그 표기를 그대로 쓰고,
    목록에 없으면 축약 없는 소문자 snake_case 전체 명칭으로 써(예: aperture가 아니라
    aperture_diameter). 같은 물리량에 임의의 다른 이름을 만들지 마.
13. 논문 유형에 적용되는 재현 조건을 steps에도 연결해: 전처리/정규화, 입력 분포와 sampling,
    학습 target/loss, 평가식과 단위/Jacobian 보정, solver/허용오차. 적용되지 않는 조건은 강제하지 마.
    원문에 좌표 변환이 있으면 입력 변환과 역변환, 밀도를 평가하는 좌표를 구분해.
    '보정 적용'이라는 지시만 쓰지 말고 원문에 보고된 보정식의 부호, 차원, 상수항을
    평가식에 명시해. 원문에 없는 보정값은 만들지 마.
14. missing_info는 '제공된 원문에서 확인하지 못함'이라고 쓰고 저자의 미보고를 단정하지 마.
    부록과 식의 보고값이 steps 또는 missing_info의 부재 주장과 충돌하지 않는지 확인해.
    seed, 작은 안정화 상수나 장비 설정은 확인한 실제 값만 써. 평가 표본 seed와 학습 seed를 구분해.
{domain_hint}

출력 필드: title(레시피 제목, 한국어), objective(실험 목적), materials(재료 리스트, 규격 포함),
equipment(장비 리스트, 모델번호 포함), parameters(각 항목 name/value/unit/notes/source_tag/evidence_quote/evidence_page),
steps(단계별 상세 설명, 온도·시간·속도 등 포함), critical_notes(재현 중요 참고사항),
expected_results(예상 결과), safety_notes(안전 주의사항), confidence(0.0~1.0),
missing_info(논문에 없어 재현에 걸림돌이 되는 항목), reproducibility_score(0.0~1.0)."""

    prompt_chain = f"{instruction}\n\n{_doc_reference_phrase(provider, pdf_provided=bool(openai_pdf_part))}와 이전 분석을 바탕으로 실험 레시피를 추출해줘."
    prompt_fallback = f"논문 텍스트:\n{recipe_input}\n\n{instruction}"
    cache_key = _phase_cache_key(
        model=choice.model,
        thinking=choice.effort or "",
        system_instruction=system_instruction,
        prompt=prompt_fallback,
        source_signature=source_signature(
            source_text, pdf_sha256=source_hash,
            detail=openai_pdf_part.get("detail", "high") if openai_pdf_part else "high",
        ),
        max_output_tokens=max_output_tokens if max_output_tokens is not None else _STAGE_MAX_OUTPUT_TOKENS.get("recipe"),
    )

    cached = await _get_cached_phase_result(
        paper_id, "recipe", cache_key, provider=provider, model=choice.model, effort=choice.effort,
    )
    if cached is not None:
        # 캐시 히트도 검증을 태운다 — 옛 결과 백필과 검증기 버전업 재검증의 유일한 통로다.
        # completed로 세팅하기 전에 먼저 끝내야 한다 — await 경계 사이에 폴링이
        # completed+evidence=None을 볼 수 있다(리뷰 지적 M-3, 비캐시 경로와 순서를 맞춘다).
        await _ensure_recipe_evidence(
            paper_id=paper_id,
            analysis_result_id=cached.get("result_id"),
            recipe_text=cached["text"],
            folder_name=folder_name,
        )
        phase_status.status = "completed"
        phase_status.completed_at = _utcnow_iso()
        phase_status.model_used = cached["model"]
        phase_status.tokens_in = cached["tokens_in"]
        phase_status.tokens_out = cached["tokens_out"]
        phase_status.cost_usd = cached["cost_usd"]
        status.progress_pct = max(status.progress_pct, 48.0)
        status.total_cost_usd += cached["cost_usd"] or 0.0
        status.total_tokens_in += cached["tokens_in"]
        status.total_tokens_out += cached["tokens_out"]
        return cached

    result = await _run_chain_stage(
        phase="recipe",
        prompt_chain=prompt_chain,
        prompt_fallback=prompt_fallback,
        system_instruction=system_instruction,
        previous_interaction_id=previous_interaction_id,
        pdf_uri=pdf_uri,
        doc_text=doc_text,
        openai_pdf_part=openai_pdf_part,
        single_attempt=single_attempt,
        max_output_tokens=max_output_tokens,
        response_schema=_RECIPE_SCHEMA,
        restart_context=_build_chain_restart_context(previous_results),
        provider=provider,
    )

    cleaned_text = _clean_llm_json(result["text"])

    # Validate JSON before storing
    try:
        payload = json.loads(cleaned_text)
        if not _is_error_result(cleaned_text):
            payload["_input_coverage"] = input_coverage(source_text, pdf_sha256=source_hash, text_limit=_OPENAI_DOC_TEXT_CHAR_LIMIT)
        result["text"] = json.dumps(payload, ensure_ascii=False)
    except json.JSONDecodeError as exc:
        logger.warning("Phase 3 JSON validation failed: %s", exc)
        result["text"] = json.dumps({"_raw": cleaned_text, "_parse_error": str(exc)})

    cost = _result_cost(result)

    result_id = await _insert_analysis_result(
        paper_id,
        "recipe",
        result["text"],
        result["model"],
        result["tokens_in"],
        result["tokens_out"],
        cost,
        cache_key,
        interaction_id=result.get("interaction_id"),
        provider=provider,
        model=choice.model,
        effort=choice.effort,
    )

    # recipe row 저장(lastrowid 확보) 직후, phase completed 노출 전 동기 검증(스펙 §결정 3).
    # 41페이지 논문 실측 ~0.4초의 순수 CPU 작업이라 별도 큐·phase를 만들지 않는다.
    if not _is_error_result(result["text"]):
        await _ensure_recipe_evidence(
            paper_id=paper_id,
            analysis_result_id=result_id,
            recipe_text=result["text"],
            folder_name=folder_name,
        )

    if _is_error_result(result["text"]):
        phase_status.status = "error"
        phase_status.error_message = "LLM 응답을 구조화하지 못했습니다 (JSON 파싱 실패, 1회 재시도 포함)"
    else:
        phase_status.status = "completed"
    phase_status.completed_at = _utcnow_iso()
    phase_status.model_used = result["model"]
    phase_status.tokens_in = result["tokens_in"]
    phase_status.tokens_out = result["tokens_out"]
    phase_status.cost_usd = cost
    status.progress_pct = max(status.progress_pct, 48.0)
    status.total_cost_usd += cost or 0.0
    status.total_tokens_in += result["tokens_in"] or 0
    status.total_tokens_out += result["tokens_out"] or 0

    return result


async def _run_review_map(
    paper_id: int,
    status: AnalysisStatus,
    *,
    system_instruction: str,
    previous_interaction_id: Optional[str],
    pdf_uri: Optional[str],
    doc_text: str,
    source_text: str,
    source_hash: str | None,
    openai_pdf_part: dict[str, str] | None,
    provider: str,
    single_attempt: bool,
) -> None:
    """Review 논문의 deep_dive 대체 단계. 실패해도 분석 전체를 멈추지 않고 오류 행을 남긴다(synthesis와 같은 관례)."""
    choice = _stage_choice("review_map", provider)
    instruction = _REVIEW_MAP_INSTRUCTION
    prompt_chain = f"{instruction}\n\n{_doc_reference_phrase(provider, pdf_provided=bool(openai_pdf_part))}를 바탕으로 리뷰 지도를 만들어줘."
    prompt_fallback = f"논문 텍스트:\n{source_text}\n\n{instruction}"
    cache_key = _phase_cache_key(
        model=choice.model,
        thinking=choice.effort or "",
        system_instruction=system_instruction,
        prompt=prompt_fallback,
        source_signature=source_signature(
            source_text, pdf_sha256=source_hash,
            detail=openai_pdf_part.get("detail", "high") if openai_pdf_part else "high",
        ),
        max_output_tokens=_STAGE_MAX_OUTPUT_TOKENS["review_map"],
    )
    cached = await _get_cached_phase_result(
        paper_id, "review_map", cache_key, provider=provider, model=choice.model, effort=choice.effort,
    )
    if cached is not None:
        status.total_cost_usd += cached["cost_usd"] or 0.0
        status.total_tokens_in += cached["tokens_in"] or 0
        status.total_tokens_out += cached["tokens_out"] or 0
        return

    try:
        result = await _run_chain_stage(
            phase="review_map",
            prompt_chain=prompt_chain,
            prompt_fallback=prompt_fallback,
            system_instruction=system_instruction,
            previous_interaction_id=previous_interaction_id,
            pdf_uri=pdf_uri,
            doc_text=doc_text,
            openai_pdf_part=openai_pdf_part,
            single_attempt=single_attempt,
            max_output_tokens=None,
            response_schema=_REVIEW_MAP_SCHEMA,
            restart_context="",
            provider=provider,
        )
    except Exception as exc:  # noqa: BLE001 - 리뷰 지도 실패가 앞 단계 결과를 지우면 안 된다
        logger.warning("Review map failed for paper %s: %s", paper_id, exc)
        await _insert_analysis_result(
            paper_id, "review_map", json.dumps({"error": f"리뷰 지도를 만들지 못했어요: {type(exc).__name__}"}, ensure_ascii=False),
            choice.model, 0, 0, 0.0, cache_key, provider=provider, model=choice.model, effort=choice.effort,
        )
        return

    cleaned_text = _clean_llm_json(result["text"])
    try:
        if result.get("incomplete") or result.get("response_status") in {"incomplete", "failed", "cancelled"}:
            raise ValueError("리뷰 지도 응답이 출력 상한에 걸렸거나 완료되지 않았습니다")
        payload = parse_summary_json(cleaned_text)
        if not payload.get("parts"):
            raise ValueError("리뷰 지도에 파트가 없습니다")
        payload["_input_coverage"] = input_coverage(source_text, pdf_sha256=source_hash, text_limit=_OPENAI_DOC_TEXT_CHAR_LIMIT)
        result["text"] = json.dumps(payload, ensure_ascii=False)
    except ValueError as exc:
        logger.warning("Review map response validation failed: %s", exc)
        result["text"] = json.dumps({"_raw": result.get("raw_text", cleaned_text), "_parse_error": str(exc)})

    cost = _result_cost(result)
    await _insert_analysis_result(
        paper_id, "review_map", result["text"], result["model"], result["tokens_in"], result["tokens_out"], cost,
        cache_key, interaction_id=result.get("interaction_id"), provider=provider, model=choice.model, effort=choice.effort,
    )
    status.total_cost_usd += cost or 0.0
    status.total_tokens_in += result["tokens_in"] or 0
    status.total_tokens_out += result["tokens_out"] or 0


async def _run_deep_dive(
    paper_id: int,
    deep_dive_input: str,
    previous_results: list[str],
    status: AnalysisStatus,
    screening_result_text: Optional[str] = None,
    citation_result_text: Optional[str] = None,
    *,
    system_instruction: str = "",
    previous_interaction_id: Optional[str] = None,
    pdf_uri: Optional[str] = None,
    doc_text: str = "",
    openai_pdf_part: dict[str, str] | None = None,
    pdf_sha256: str | None = None,
    provider: str = "gemini",
    single_attempt: bool = False,
    max_output_tokens: int | None = None,
) -> dict:
    """Phase 4: Deep dive - comprehensive analysis over the stateful chain."""
    phase_status = PhaseStatus(
        phase=AnalysisPhase.DEEP_DIVE,
        status="running",
        started_at=_utcnow_iso(),
    )
    status.phases.append(phase_status)
    status.current_phase = AnalysisPhase.DEEP_DIVE
    source_hash = openai_pdf_part["sha256"] if openai_pdf_part else pdf_sha256 if pdf_uri else None
    source_text = doc_text or deep_dive_input
    choice = _stage_choice("deep_dive", provider)

    should_skip, skip_reason = _screening_gate_decision(screening_result_text, phase="deep_dive")
    if should_skip:
        skipped = await _store_skipped_phase_result(
            paper_id=paper_id,
            phase="deep_dive",
            phase_status=phase_status,
            status=status,
            progress_pct=64.0,
            reason=skip_reason,
            title="Deep Dive",
        )
        if skip_reason == REVIEW_SKIP_REASON:
            await _run_review_map(
                paper_id,
                status,
                system_instruction=system_instruction,
                previous_interaction_id=previous_interaction_id,
                pdf_uri=pdf_uri,
                doc_text=doc_text,
                source_text=source_text,
                source_hash=source_hash,
                openai_pdf_part=openai_pdf_part,
                provider=provider,
                single_attempt=single_attempt,
            )
        # 반환은 skip 결과 그대로다. 그래야 synthesis·시각화 생략 게이트가 바뀌지 않는다.
        return skipped

    prev_context = "\n\n".join(previous_results[:4]) if previous_results else ""

    instruction = _DEEP_DIVE_INSTRUCTION

    # 스크리닝(r1)·인용(r_cit)은 stateless라 서버측 체인 상태에 없다. 체인 모드에서도
    # 프롬프트가 약속하는 "스크리닝·인용" 컨텍스트를 제공하되, raw JSON 절단 대신
    # 핵심 필드 digest로 주입한다.
    stateless_context = _stateless_digest(screening_result_text or "", citation_result_text or "")

    prompt_chain = (
        f"{instruction}\n\n{_doc_reference_phrase(provider, pdf_provided=bool(openai_pdf_part))}와 앞선 체인 단계(시각·레시피) 결과, 그리고 아래 "
        "스크리닝·인용 분석 digest를 바탕으로 포괄적인 심층 분석을 제공해줘."
    )
    if stateless_context:
        prompt_chain += f"\n\n--- 스크리닝·인용 분석 digest ---\n{stateless_context}"
    prompt_fallback = (
        f"논문 텍스트:\n{deep_dive_input}\n\n"
        f"이전 분석 단계의 결과:\n{prev_context[:4000]}\n\n"
        f"{instruction}\n\n위 정보를 바탕으로 포괄적인 심층 분석을 제공해줘."
    )
    cache_key = _phase_cache_key(
        model=choice.model,
        thinking=choice.effort or "",
        system_instruction=system_instruction,
        prompt=prompt_fallback,
        source_signature=source_signature(
            source_text, pdf_sha256=source_hash,
            detail=openai_pdf_part.get("detail", "high") if openai_pdf_part else "high",
        ),
        max_output_tokens=max_output_tokens if max_output_tokens is not None else _STAGE_MAX_OUTPUT_TOKENS.get("deep_dive"),
    )

    # 체인 재시작 복원용 컨텍스트는 체인 스테이지(시각·레시피)만 담는다. 스크리닝·인용은
    # 위 prompt_chain에 이미 삽입돼 있으므로 중복 방지를 위해 제외한다.
    chain_stage_results = [
        r
        for r in (previous_results or [])
        if r not in (screening_result_text, citation_result_text)
    ]

    cached = await _get_cached_phase_result(
        paper_id, "deep_dive", cache_key, provider=provider, model=choice.model, effort=choice.effort,
    )
    if cached is not None:
        phase_status.status = "completed"
        phase_status.completed_at = _utcnow_iso()
        phase_status.model_used = cached["model"]
        phase_status.tokens_in = cached["tokens_in"]
        phase_status.tokens_out = cached["tokens_out"]
        phase_status.cost_usd = cached["cost_usd"]
        status.progress_pct = max(status.progress_pct, 64.0)
        status.total_cost_usd += cached["cost_usd"] or 0.0
        status.total_tokens_in += cached["tokens_in"]
        status.total_tokens_out += cached["tokens_out"]
        return cached

    result = await _run_chain_stage(
        phase="deep_dive",
        prompt_chain=prompt_chain,
        prompt_fallback=prompt_fallback,
        system_instruction=system_instruction,
        previous_interaction_id=previous_interaction_id,
        pdf_uri=pdf_uri,
        doc_text=doc_text,
        openai_pdf_part=openai_pdf_part,
        single_attempt=single_attempt,
        max_output_tokens=max_output_tokens,
        response_schema=_DEEP_DIVE_SCHEMA,
        restart_context=_build_chain_restart_context(chain_stage_results),
        provider=provider,
    )

    cleaned_text = _clean_llm_json(result["text"])

    try:
        if result.get("incomplete") or result.get("response_status") in {"incomplete", "failed", "cancelled"}:
            raise ValueError("심층 분석 응답이 출력 상한에 걸렸거나 완료되지 않았습니다")
        payload = parse_summary_json(cleaned_text)
        validate_summary_extensions(payload, require=True)
        payload["_input_coverage"] = input_coverage(source_text, pdf_sha256=source_hash, text_limit=_OPENAI_DOC_TEXT_CHAR_LIMIT)
        result["text"] = json.dumps(payload, ensure_ascii=False)
    except ValueError as exc:
        logger.warning("Phase 4 response validation failed: %s", exc)
        result["text"] = json.dumps({"_raw": result.get("raw_text", cleaned_text), "_parse_error": str(exc)})

    cost = _result_cost(result)

    await _insert_analysis_result(
        paper_id,
        "deep_dive",
        result["text"],
        result["model"],
        result["tokens_in"],
        result["tokens_out"],
        cost,
        cache_key,
        interaction_id=result.get("interaction_id"),
        provider=provider,
        model=choice.model,
        effort=choice.effort,
    )

    if _is_error_result(result["text"]):
        phase_status.status = "error"
        phase_status.error_message = "심층 분석 응답 형식을 확인하지 못했어요"
    else:
        phase_status.status = "completed"
    phase_status.completed_at = _utcnow_iso()
    phase_status.model_used = result["model"]
    phase_status.tokens_in = result["tokens_in"]
    phase_status.tokens_out = result["tokens_out"]
    phase_status.cost_usd = cost
    # 64% — visualization step still needs to run after deep_dive
    status.progress_pct = max(status.progress_pct, 64.0)
    status.total_cost_usd += cost or 0.0
    status.total_tokens_in += result["tokens_in"] or 0
    status.total_tokens_out += result["tokens_out"] or 0

    return result


# ---------------------------------------------------------------------------
# Phase 5: Visualization Planning & Generation  (Gemini Pro 3)
# ---------------------------------------------------------------------------

_MERMAID_SYNTAX_RULES = """CRITICAL RULES (Mermaid v10.x compatibility):
1. Start with the diagram type keyword (flowchart TD, flowchart LR, or sequenceDiagram — those are the only supported types).
2. NEVER use --- frontmatter blocks, accTitle/accDescr, or %%{init: ...}%% directives.
3. Use simple alphanumeric node IDs (A, B, step1). NEVER use Korean in node IDs.
4. ALWAYS wrap labels containing special characters in double quotes: A["레이저 소스 (1064nm)"].
5. Special characters that MUST be quoted: parentheses (), colons :, semicolons ;, pipes |, angles <>.
6. For edge labels use: A -->|"label text"| B
7. Keep labels concise (under 30 chars). Use Korean descriptions, keeping core technical terms in their original English spelling.
8. Do NOT use HTML tags except <br/> for line breaks.
9. NEVER use the `A & B --> C` multi-link shorthand — write each edge on its own line.
10. Return ONLY the Mermaid code. No markdown fences, no explanation."""

_MERMAID_STYLE_RULES = """STYLING RULES — make the diagram visually rich and easy to scan (색·모양·화살표로 의미를 구분해):

A. Flowchart (flowchart TD/LR) — ALWAYS apply styling:
   - Give EVERY node a semantic class with :::className, e.g. A["입력 데이터"]:::data
   - Define all classDefs at the END of the diagram. Use this theme-safe palette
     (dark fill + bright stroke + pale text — readable on dark AND light backgrounds):
       classDef data fill:#1e3a5f,stroke:#4a9eff,stroke-width:2px,color:#e8f4ff
       classDef process fill:#3b2a5f,stroke:#a78bfa,stroke-width:2px,color:#f3e8ff
       classDef measure fill:#134e4a,stroke:#2dd4bf,stroke-width:2px,color:#e0fffb
       classDef decision fill:#5f4a1e,stroke:#fbbf24,stroke-width:2px,color:#fff7e0
       classDef result fill:#1e5f3a,stroke:#34d399,stroke-width:2px,color:#e0fff0
       classDef caution fill:#5f1e2a,stroke:#fb7185,stroke-width:2px,color:#ffe8ec
     Only define the classes you actually use. You may add more classes in the
     same format (keep fill dark, color pale).
   - Vary node shapes by meaning: ["단계"] 일반, ("시작/끝"), {"판단"}, [("데이터 저장")], (("핵심 개념")), [["서브루틴"]]
   - Vary arrow styles by meaning:
       ==>   핵심 주 흐름 (굵은 선)
       -->   일반 흐름
       -.->  피드백 / 반복 / 선택적 경로
       --o   참조 / 데이터 연결
       --x   실패 / 배제 경로
       <-->  양방향 상호작용
   - Group related steps with subgraphs (alphanumeric id + quoted title), then style them:
       subgraph SG1["학습 파이프라인"] ... end
       style SG1 fill:transparent,stroke:#8b5cf6,stroke-width:1.5px,stroke-dasharray:5 5
   - Color important arrows with linkStyle (0-based edge index, counted in
     order of appearance from the top). Use bright strokes from the palette:
       linkStyle 0,3 stroke:#4a9eff,stroke-width:2.5px
       linkStyle 1 stroke:#fb7185,stroke-width:2px
     e.g. 주 흐름=파랑, 피드백=보라, 실패 경로=장미. Count indices carefully.

B. sequenceDiagram:
   - Use autonumber and participant aliases: participant A as 레이저 소스
   - Group phases with translucent backgrounds (alpha <= 0.2 so both themes stay readable):
       rect rgba(94, 106, 210, 0.15) ... end
   - Vary arrows: ->> 요청/명령, -->> 응답(점선), -x 실패, -) 비동기
   - Use Note over/left of/right of for annotations.
   - classDef/linkStyle are NOT supported here — do not use them.

EXAMPLE (flowchart pattern to imitate — structure, shapes, arrows, classes):
flowchart TD
    A("논문 입력"):::data ==> B["전처리"]:::process
    B --> C{"품질 충족?"}:::decision
    C -->|"예"| D[["모델 학습"]]:::process
    C -.->|"아니오"| B
    D --o E[("결과 DB")]:::data
    D ==> F["성능 평가"]:::measure
    F --x G["과적합 사례"]:::caution
    F ==> H(("최종 모델")):::result
    subgraph SG1["학습 루프"]
        B
        C
        D
    end
    style SG1 fill:transparent,stroke:#8b5cf6,stroke-width:1.5px,stroke-dasharray:5 5
    classDef data fill:#1e3a5f,stroke:#4a9eff,stroke-width:2px,color:#e8f4ff
    classDef process fill:#3b2a5f,stroke:#a78bfa,stroke-width:2px,color:#f3e8ff
    classDef measure fill:#134e4a,stroke:#2dd4bf,stroke-width:2px,color:#e0fffb
    classDef decision fill:#5f4a1e,stroke:#fbbf24,stroke-width:2px,color:#fff7e0
    classDef result fill:#1e5f3a,stroke:#34d399,stroke-width:2px,color:#e0fff0
    classDef caution fill:#5f1e2a,stroke:#fb7185,stroke-width:2px,color:#ffe8ec"""

_MERMAID_KEYWORDS = (
    "flowchart",
    "graph",
    "sequenceDiagram",
    "mindmap",
    "timeline",
    "classDiagram",
    "stateDiagram",
    "erDiagram",
    "gantt",
    "pie",
    "quadrantChart",
    "journey",
)


# Flowchart edge connectors: -->, ---, -.->, ==>, ===, --o, --x, <-->, ~~~ …
# Greedy quantifiers collapse long forms (---->) into a single match.
_MERMAID_LINK_RE = re.compile(r"<?(?:-{2,}[>ox]?|={2,}[>x]?|-\.+->?|~{3,})")

_MERMAID_NON_EDGE_PREFIXES = (
    "classDef",
    "class ",
    "style ",
    "linkStyle",
    "subgraph",
    "direction",
    "%%",
)


def _filter_out_of_range_linkstyles(code: str) -> str:
    """Drop numbered linkStyle lines whose edge index cannot exist.

    Mermaid hard-fails the whole diagram on an out-of-range linkStyle index,
    so guarding here lets the prompt use per-edge colors freely. Counting is
    done on quote-stripped non-style lines; `&` multi-links make the count
    ambiguous, in which case every numbered linkStyle is dropped.
    """
    lines = code.split("\n")
    first = lines[0].strip() if lines else ""
    if not first.startswith(("flowchart", "graph")):
        return code

    edge_count = 0
    ambiguous = False
    for line in lines:
        stripped = line.strip()
        if stripped.startswith(_MERMAID_NON_EDGE_PREFIXES):
            continue
        unquoted = re.sub(r'"[^"]*"', '""', stripped)
        if "&" in unquoted:
            ambiguous = True
        edge_count += len(_MERMAID_LINK_RE.findall(unquoted))

    kept: list[str] = []
    for line in lines:
        stripped = line.strip()
        if not stripped.startswith("linkStyle"):
            kept.append(line)
            continue
        if stripped.startswith("linkStyle default"):
            kept.append(line)
            continue
        match = re.match(r"linkStyle\s+((?:\d+\s*,\s*)*\d+)\b", stripped)
        if match is None or ambiguous:
            continue
        indices = [int(n) for n in re.findall(r"\d+", match.group(1))]
        if all(i < edge_count for i in indices):
            kept.append(line)
    return "\n".join(kept)


def _sanitize_mermaid_code(raw: str) -> str:
    """Best-effort cleanup of LLM-generated Mermaid code (v10.x compatibility)."""
    code = raw.strip()

    # Strip markdown fences
    if code.startswith("```"):
        code = "\n".join(
            line for line in code.split("\n") if not line.strip().startswith("```")
        ).strip()

    # Strip YAML frontmatter block
    fm_match = re.match(r"^\s*---\s*\n.*?\n\s*---\s*\n?", code, re.DOTALL)
    if fm_match:
        code = code[fm_match.end():]

    # Strip init directives and accessibility lines (not supported / theme conflicts)
    code = re.sub(r"%%\{init:.*?\}%%\s*", "", code, flags=re.DOTALL)
    code = re.sub(r"^\s*accTitle\s*:.*$", "", code, flags=re.MULTILINE)
    code = re.sub(r"^\s*accDescr\s*:.*$", "", code, flags=re.MULTILINE)
    code = code.strip()

    # Drop any prose before the first diagram keyword line
    lines = code.split("\n")
    if lines and not lines[0].strip().startswith(_MERMAID_KEYWORDS):
        for i, line in enumerate(lines):
            if line.strip().startswith(_MERMAID_KEYWORDS):
                code = "\n".join(lines[i:])
                break

    return _filter_out_of_range_linkstyles(code.strip()).strip()


async def _plan_visualizations(
    paper_id: int,
    visualization_input: str,
    previous_results: list[str],
    status: AnalysisStatus,
    *,
    system_instruction: str = "",
    previous_interaction_id: Optional[str] = None,
    pdf_uri: Optional[str] = None,
    doc_text: str = "",
    openai_pdf_part: dict[str, str] | None = None,
    pdf_sha256: str | None = None,
    provider: str = "gemini",
) -> list[dict]:
    """
    Decide which visualizations best help understand the paper's methodology.
    Final stage of the stateful chain. Returns a plan as a list of dicts
    Images for structure/process/comparison, Mermaid interactions, and HTML.
    """
    phase_status = PhaseStatus(
        phase=AnalysisPhase.DEEP_DIVE,  # piggyback on deep_dive phase for status
        status="running",
        started_at=_utcnow_iso(),
    )
    # Don't append a new phase — we update the existing deep_dive phase's progress
    source_hash = openai_pdf_part["sha256"] if openai_pdf_part else pdf_sha256 if pdf_uri else None
    source_text = doc_text or visualization_input
    choice = _stage_choice("visualization", provider)  # role: viz_planning

    prev_context = "\n---\n".join(previous_results[:4])

    instruction = """너는 연구 논문 분석 시스템의 시각화 기획자야. 종합 뷰의 두 구획
(방법 흐름, 결과)에 들어갈 시각화를 기획해.

illustrations는 이미지 모델로 만들 그림이다. 다음 목적별로 1개씩 기획한다:
- purpose="structure": 전체 체계, 구성 요소, 공간 배치 또는 이론의 문제 설정.
- purpose="process": 같은 입력이 3~5단계에서 어떻게 변하는지 패널로 보여준다.
- purpose="comparison": 기존 방식과 제안 방식을 같은 배치로 나란히 비교한다.
  추가된 구성과 원리 차이를 강조하되 원문에 없는 성능 수치나 곡선은 만들지 않는다.
논문에 해당 내용이 없으면 그 목적은 생략한다. 세 목적을 Mermaid로 중복 생성하지 마.
추가 그림은 purpose="additional"로 최대 2개, importance가 60 이상인 경우만 낸다.

diagrams는 역할과 시간 순서 설명을 위한 Mermaid sequence 1개가 기본이다.
여러 주체의 상호작용이 없으면 생략한다. 추가 Mermaid는 flowchart 또는 sequence로
최대 2개, importance가 60 이상일 때만 낸다. block은 method 또는 result다.
각 항목의 title과 description은 한국어다. description에는 필요한 이유와 논문 근거를 쓴다.

importance는 확률이 아니라 이해에 필요한 정도의 0~100 정수 점수다.
핵심 기여 이해 40점, 다른 자료로 설명되지 않는 정보 30점, 원문 근거 30점으로 판단한다.
추가 항목으로 분량을 채우지 마. 기존 그림과 중복되면 점수를 낮춘다.

각 illustrations 항목에 difficulty(0~100 정수)를 별도로 평가한다. 중요도와 혼동하지 마.
여러 패널에서 같은 대상을 유지하는 어려움 40점, 공간 배치와 연결 관계의 복잡성 40점,
레이블과 세부 표현 제약 20점으로 평가한다. 단순 그림은 70점 미만으로 준다.
description에 난도가 높은 이유를 구체적으로 쓴다. 구조/단계/비교의 핵심 그림 중
importance>=60, difficulty>=70인 후보에서 난도가 가장 높은 한 장만 Sunburst로
생성하고 나머지와 추가 그림은 Flare로 생성한다. 높은 점수를 억지로 만들지 마.

interactive_html은 변수와 결과의 관계를 직접 조작할 설명이다. 논문의 식과 계수 또는
실험 데이터가 있어 검증 가능할 때만 applicable=true로 한다. description에 식, 단위,
값 범위, 원문 근거, 검산 가능한 입력과 출력 예를 포함한다. 미확인 계수를 추정하거나
측정되지 않은 성능 곡선을 만드는 것은 금지한다. 해당 근거가 없으면 applicable=false,
title과 description은 빈 문자열로 낸다.
diagram_count는 illustrations와 diagrams, applicable인 HTML의 합이다.

제목·설명·다이어그램 레이블에 이모지를 쓰지 마.
실험 방법을 최대한 이해할 수 있는 시각화를 우선시해."""

    prompt_chain = f"{instruction}\n\n{_doc_reference_phrase(provider, pdf_provided=bool(openai_pdf_part))}와 이전 분석 단계 결과를 바탕으로 시각화 계획을 세워줘."
    prompt_fallback = (
        f"{instruction}\n\n--- 분석 결과 (Phase 1-4) ---\n{prev_context[:9000]}\n\n"
        f"--- 관련 텍스트 요약 ---\n{visualization_input}"
    )
    cache_key = _phase_cache_key(
        model=choice.model,
        thinking=choice.effort or "",
        system_instruction=system_instruction,
        prompt=prompt_fallback,
        source_signature=source_signature(
            source_text, pdf_sha256=source_hash,
            detail=openai_pdf_part.get("detail", "high") if openai_pdf_part else "high",
        ),
        max_output_tokens=_STAGE_MAX_OUTPUT_TOKENS.get("visualization"),
    )

    cached = await _get_cached_phase_result(
        paper_id, "viz_plan", cache_key, provider=provider, model=choice.model, effort=choice.effort,
    )
    if cached is not None:
        try:
            planned = json.loads(cached["text"])["visualizations"]
            if isinstance(planned, list):
                return planned
        except (json.JSONDecodeError, TypeError, KeyError):
            pass  # unreadable cache is a miss, not an empty plan

    result = await _run_chain_stage(
        phase="visualization",
        prompt_chain=prompt_chain,
        prompt_fallback=prompt_fallback,
        system_instruction=system_instruction,
        previous_interaction_id=previous_interaction_id,
        pdf_uri=pdf_uri,
        doc_text=doc_text,
        openai_pdf_part=openai_pdf_part,
        response_schema=_VIZ_PLAN_SCHEMA,
        restart_context=_build_chain_restart_context(previous_results),
        provider=provider,
    )
    cost = _result_cost(result)

    status.total_cost_usd += cost or 0.0
    status.total_tokens_in += result["tokens_in"] or 0
    status.total_tokens_out += result["tokens_out"] or 0

    # Parse the plan. Failure envelopes (incomplete response, usage error) are valid
    # JSON too, so they are rejected first instead of normalizing to an empty plan.
    items: list[dict] = []
    raw = result["text"].strip()
    plan_error = "planner response did not complete" if _is_error_result(raw) else None
    if plan_error is None:
        # Strip markdown fences if present
        if raw.startswith("```"):
            lines = raw.split("\n")
            lines = [l for l in lines if not l.strip().startswith("```")]
            raw = "\n".join(lines).strip()
        try:
            plan_data = json.loads(raw)
        except (json.JSONDecodeError, TypeError):
            plan_error = "invalid visualization plan"
        else:
            plan_error = _viz_plan_shape_error(plan_data)
            if plan_error is None:
                items = _normalize_viz_plan(plan_data)

    # Store the plan in DB
    if plan_error is None:
        result_text = json.dumps({"visualizations": items}, ensure_ascii=False)
    elif _is_error_result(result["text"]):
        result_text = result["text"]
    else:
        result_text = json.dumps({"_raw": raw, "_parse_error": plan_error}, ensure_ascii=False)
    await _insert_analysis_result(
        paper_id,
        "viz_plan",
        result_text,
        result["model"],
        result["tokens_in"],
        result["tokens_out"],
        cost,
        cache_key,
        interaction_id=result.get("interaction_id"),
        provider=provider,
        model=choice.model,
        effort=choice.effort,
    )

    if plan_error is not None:
        raise ValueError(f"Visualization planning returned an invalid plan: {plan_error}")
    return items


class VizGenerationError(ValueError):
    """A visualization request failed; requests keeps what was (maybe) spent."""

    def __init__(self, message: str, requests: list[dict]):
        super().__init__(message)
        self.requests = requests


def _viz_cost_totals(items: list[dict], prior_requests: list[dict]) -> tuple[float, int]:
    """Known USD total and unknown request count of one visualization run.

    prior_requests holds attempts no longer shown by an item (failed tries that were
    retried, replaced regenerations, stale regenerations, Mermaid repairs).
    """
    records = deduplicate_usage_records([record for item in items for record in item_usage_records(item)] + prior_requests)
    known = sum(record["cost_usd"] for record in records if record.get("cost_usd") is not None)
    return float(known), sum(1 for record in records if record.get("cost_usd") is None)


async def _generate_single_mermaid(
    paper_id: int,
    viz_item: dict,
    visualization_input: str,
    previous_results: list[str],
    *,
    provider: str = "gemini",
) -> dict:
    """Generate Mermaid code for one visualization item.

    Returns {"mermaid_code", "cost_usd", "model_used", "requests"}. A failed call
    raises VizGenerationError with an unknown-cost request record.
    """
    title = viz_item.get("title", "Diagram")
    diagram_type = viz_item.get("diagram_type", "flowchart")
    if diagram_type not in _MERMAID_RENDERABLE_TYPES:
        diagram_type = "flowchart"
    description = viz_item.get("description", "")

    prev_context = "\n---\n".join(previous_results[:4])

    prompt = f"""아래 시각화에 맞는 Mermaid {diagram_type} 다이어그램을 생성해줘.

제목: {title}
설명: {description}

{_MERMAID_SYNTAX_RULES}

{_MERMAID_STYLE_RULES}

추가 규칙: 노드와 엣지의 설명은 한국어로 쓰고, 핵심 전문용어는 원문 영어 표기를 유지해.
추가 규칙: 노드·엣지·subgraph 레이블에 이모지를 쓰지 마.
추가 규칙: 실제 신호 전달과 통신 메시지를 구분해. 관측만 하는 장비에 원문에 없는
요청이나 제어 메시지를 추가하지 마. 구조 그림과 HTML에서 설명할 수식과 파라미터를
sequence의 메시지로 나열하지 말고, 주체와 전달 순서에 집중해.

분석 데이터와 논문 텍스트를 소스로 사용해:

--- 분석 데이터 ---
{prev_context[:5000]}

--- 관련 텍스트 요약 ---
{visualization_input}

다이어그램 타입 키워드로 시작하는 유효한 Mermaid 코드만 반환해.
"""

    choice = resolve_model("mermaid", provider)
    try:
        result = await call_interaction(
            prompt, lane="pipeline", model=choice.model, thinking_level=choice.effort, store=False,
        )
    except Exception as exc:
        raise VizGenerationError(str(exc), [usage_record("mermaid", choice.model)]) from exc
    requests = [usage_record("mermaid", choice.model, result)]
    code = _sanitize_mermaid_code(str(result.get("text") or ""))
    if not code:
        raise VizGenerationError("Mermaid generation returned no code", requests)
    return {"mermaid_code": code, "cost_usd": records_cost(requests), "model_used": choice.model, "requests": requests}


async def _generate_single_paperbanana(
    paper_id: int,
    viz_item: dict,
    visualization_input: str,
    folder_name: str,
    recipe_result: str,
    deep_dive_result: str,
    *,
    llm_provider: str = "gemini",
    openai_pdf_part: dict[str, str] | None = None,
) -> dict:
    """
    Generate a PaperBanana illustration for a single visualization item.
    Returns {"image_path": ..., "image_url": ..., "provider": ..., "duration_s": ...,
    "cost_usd": ...} on success, or {"error": ...} on failure.
    """
    import logging as _logging
    _logger = _logging.getLogger(__name__)

    title = viz_item.get("title", "Illustration")
    description = viz_item.get("description", "")
    enriched_item = dict(viz_item)
    source = select_visual_source(viz_item, visualization_input)
    if llm_provider == "openai" and openai_pdf_part:
        source.update(status="provided_pdf", pdf_sha256=openai_pdf_part["sha256"])
        enriched_item["source_pdf_part"] = openai_pdf_part
    if source["status"] in {"missing_table_evidence", "incomplete_evidence", "unverified"}:
        return {"error": f"원문 근거를 확보하지 못했습니다: {source['status']}",
                "requests": [], "source_evidence": source}
    enriched_item["description"] = description
    enriched_item["source_context"] = source["text"]

    from services.viz.figure_gen import generate_illustration
    from api.settings import _get_all_settings

    settings = await _get_all_settings()
    purpose = viz_item.get("diagram_type")
    mixed_image = purpose in {"structure", "process", "comparison", "additional"}
    image_model = current_image_model(viz_item.get("image_model") or MODEL_IMAGE_OPENAI)
    if image_model not in {MODEL_IMAGE_OPENAI, MODEL_IMAGE_SUNBURST}:
        raise ValueError(f"Unsupported image model: {image_model}")
    quality = settings.get("image_quality", "high")
    if mixed_image and image_model == MODEL_IMAGE_OPENAI and purpose in {"structure", "additional"} and quality == "high":
        quality = "medium"
    result = await generate_illustration(
        enriched_item,
        str(get_paper_dir(folder_name)),
        preferred_provider="openai" if mixed_image else llm_provider,
        quality=quality,
        llm_provider=llm_provider,
        image_model=image_model if mixed_image else None,
    )
    if result.path:
        url = f"/static/library/{folder_name}/paperbanana/{Path(result.path).name}"
        _logger.info(
            "figure_gen ok '%s' via %s in %.1fs (USD %s)",
            title, result.provider, result.duration_s, result.cost_usd,
        )
        return {
            "image_path": result.path,
            "image_url": url,
            "provider": result.provider,
            "duration_s": result.duration_s,
            "cost_usd": result.cost_usd,
            "image_quality": quality,
            "image_model": image_model if mixed_image else None,
            "model_used": image_model if mixed_image else resolve_model("image", llm_provider).model,
            "requests": result.requests,
            "source_evidence": source,
            "scientific_validation": "description_role_check_only; image_content_unverified",
        }
    _logger.warning("figure_gen failed for '%s': %s", title, result.error)
    return {"error": result.error or "generation failed", "requests": result.requests, "source_evidence": source}


async def _generate_single_html(viz_item: dict, visualization_input: str, *, provider: str,
                                openai_pdf_part: dict[str, str] | None = None) -> dict:
    """Generate a self-contained parameter explainer for a sandboxed frame."""
    source = select_visual_source(viz_item, visualization_input)
    if provider == "openai" and openai_pdf_part:
        source.update(status="provided_pdf", pdf_sha256=openai_pdf_part["sha256"])
    if source["status"] in {"missing_table_evidence", "incomplete_evidence", "unverified"}:
        raise VizGenerationError(f"HTML 원문 근거를 확보하지 못했습니다: {source['status']}", [])
    prompt = f"""논문 변수와 결과의 관계를 조작하며 확인할 수 있는 작은 HTML 설명을 만들어.
제목: {viz_item.get('title', '')}
기획 및 검산 예: {viz_item.get('description', '')}
원문 근거 (기획과 별개이며 아래 식/값/정의가 우선): {source['text']}
원본 PDF가 제공되면 원본이 기준이야. 추출 텍스트와 페이지 표기는 손실이나 오류가 있을 수 있으므로 표와 식을 원본에서 대조해.

HTML body 조각만 반환해. inline style과 script, SVG, 기본 JavaScript만 사용해.
출력 상한 8,000 tokens에는 reasoning도 포함돼. body 조각은 9,000자 이내를 목표로 간결하게 작성해.
장식, 중복 CSS와 동일한 수식 설명의 반복을 줄여. 입력, 출력, 작은 SVG, 가정/출처와 검산 예는 모두 유지해.
외부 리소스, CDN, 네트워크 요청, iframe, 링크, eval, 저장소, 부모 창 접근은 금지해.
한국어 설명 레이블(핵심 전문용어는 원문 영어 유지), 단위, 범위, 기본값, 적용 가정, 원문 근거와 검산 예를 화면에 표시해.
핵심 조작부, 현재 출력값, 그래프를 위쪽에 간결하게 배치하고 자세한 가정과 근거는
details로 펼치게 해. 좁은 화면에서도 입력을 조작하며 출력값을 확인할 수 있게 해.
변수 사이의 종속관계를 유지해. 종속 변수도 표시값을 갱신하고, 고정 조건과 독립 변수
설정이 충돌하면 안 돼. 기본 조건과 조작 후 조건을 구분해.
슬라이더 또는 숫자 입력을 바꾸면 값과 SVG 그래프가 함께 갱신되어야 해.
입력 범위를 검증하고 NaN, Infinity를 출력하지 마. 반응형, 키보드 접근, 충분한 대비를 지켜.
필수 숫자는 trim()한 빈 문자열/공백을 Number()로 바꾸기 전에 거부해. vector의 빈 성분과 차원 불일치도 거부해.
선택 입력만 data-default에 유효한 기본값을 명시하고 화면에도 정책을 설명해. 숫자 입력은 기본적으로 필수야.
무효 입력에서는 모든 계산 output을 비우고 role="alert"로 오류를 표시하며 이전 그래프도 숨겨.
입력별 출력 반응을 확인해. 의도된 상수 출력이면 입력의 data-check-constant에 수학적 이유를 적어.
독립 변수와 파생 변수, 식을 평가하는 위치를 명시해. 고정 위치 field와 flow map 위의 field를 혼동하지 마.
확률밀도와 좌표를 변환하는 flow map은 다른 대상이야. 원문의 식/정의가 없으면 식을 추측하지 마.
현재 출력값은 각각 <output> 요소에 표시해.
논문의 식이나 제공된 데이터만 사용해. 임의 계수나 실험 성능을 만들지 마.
제공된 검산 예를 JavaScript assert로 확인해. 결과는 설명용 계산이며 실험 재현과 구분해.
"""
    choice = resolve_model("viz_image_plan", provider)
    try:
        result = await call_interaction(
            [openai_pdf_part, {"type": "text", "text": prompt}] if provider == "openai" and openai_pdf_part else prompt,
            lane="pipeline", model=choice.model, thinking_level=choice.effort, store=False,
            max_output_tokens=8000,
        )
    except Exception as exc:
        raise VizGenerationError(str(exc), [usage_record("html", choice.model)]) from exc
    requests = [usage_record("html", choice.model, result)]
    code = str(result.get("text") or "").strip()
    if code.startswith("```"):
        code = "\n".join(code.splitlines()[1:]).removesuffix("```").strip()
    if _is_error_result(code) or result.get("response_status") in {"incomplete", "failed", "cancelled"}:
        raise VizGenerationError("HTML generation did not complete", requests)
    if len(code) > 100000 or "<script" not in code.lower() or not re.search(r"<(input|button|select)\b", code, re.I):
        raise VizGenerationError("HTML explainer has no valid interactive controls", requests)
    return {"html_code": code, "cost_usd": records_cost(requests), "model_used": choice.model, "requests": requests,
            "source_evidence": source, "scientific_validation": "unverified"}


def _viz_item_reusable(item: dict, folder_name: str) -> bool:
    """A stored item that can be served again without a new paid call.

    Images are checked where /static serves them (the paper folder), not at the
    stored absolute path, which goes stale when the library is moved.
    """
    if item.get("status") != "completed" or not isinstance(item.get("id"), int):
        return False
    tool = item.get("tool")
    if tool == "paperbanana":
        name = Path(str(item.get("image_path") or "")).name
        return bool(name) and (get_paper_dir(folder_name) / "paperbanana" / name).is_file()
    if tool == "mermaid":
        return bool(item.get("mermaid_code"))
    if tool == "html":
        check = item.get("execution_check") or {}
        # A timeout can come from a slow device, so only a failed run blocks reuse.
        return bool(item.get("html_code")) and check.get("status") != "failed"
    return False


_VIZ_WRITE_ATTEMPTS = 5


def _item_key(item: dict) -> str:
    return json.dumps(item, sort_keys=True, ensure_ascii=False)


def _merge_records(*groups: list[dict]) -> list[dict]:
    """Merge request records without inventing identities for legacy entries."""
    return deduplicate_usage_records([record for group in groups for record in group])


async def _claim_visualization_row(row_id: int, run_token: str) -> Optional[dict]:
    """Mark a cached row as being updated by this run and return what it holds.

    The claim is a compare-and-swap, so a regeneration saved just before it is part
    of the data the run reuses; afterwards the routes see the new run_token and do
    not write results of the replaced run into it.
    """
    for _ in range(_VIZ_WRITE_ATTEMPTS):
        row = await fetch_one("SELECT result FROM analysis_results WHERE id = ?", (row_id,))
        if row is None:
            return None
        try:
            data = json.loads(row["result"])
        except (TypeError, json.JSONDecodeError):
            return None
        if not isinstance(data, dict):
            return None
        data.update(complete=False, run_token=run_token)
        if await execute_update(
            "UPDATE analysis_results SET result = ? WHERE id = ? AND result = ?",
            (json.dumps(data, ensure_ascii=False), row_id, row["result"]),
        ):
            return data
    raise RuntimeError("visualization row kept changing while the run claimed it")


async def _store_visualization_progress(
    paper_id: int, items: list[dict], cache_input: str, done: bool, *, provider: str = "gemini",
    planned_empty: bool = False, prior_requests: list[dict] | None = None,
    run_token: str | None = None, written: dict[int, str] | None = None,
    planned_items: list[dict] | None = None,
) -> list[dict]:
    """항목이 하나 끝날 때마다 visualization 행을 갱신한다 (중간 사망 시 유실 방지).

    UPDATE 대상 SELECT는 input_hash까지 걸어 같은 실행(run)의 행만 찾는다. paper_id+phase
    최신 1건만 보면, 재분석(다른 input_hash로 재실행)이 이전 실행의 완료된 행을 이어달리기로
    착각하고 덮어써버린다 — 새 실행은 반드시 새 행을 INSERT해야 한다.

    The app can edit the same row while this run is going (regenerate, repair,
    execution checks). The write is a compare-and-swap; for a row of this run
    (same run_token) an item the run has not changed since its last write keeps
    the stored version, an item the run replaces moves the stored version's spend
    into prior_requests, and request records are merged by id. written maps item
    id to what this run last wrote and is updated here. Returns the stored items.

    model_used는 provider에 맞는 레지스트리 모델명이어야 한다 — 이 메타데이터는
    plan(viz_planning role)이 실제로 어떤 모델로 계획됐는지를 남기는 것이지, 개별
    항목(mermaid/paperbanana)의 모델이 아니다.
    """
    input_hash = compute_input_hash(cache_input)
    written = written if written is not None else {}
    model_used = resolve_model("viz_planning", provider).model
    for _ in range(_VIZ_WRITE_ATTEMPTS):
        row = await fetch_one(
            """
            SELECT id, result FROM analysis_results
            WHERE paper_id = ? AND phase = 'visualization' AND input_hash = ?
            ORDER BY id DESC LIMIT 1
            """,
            (paper_id, input_hash),
        )
        merged_items, merged_prior = list(items), list(prior_requests or [])
        if row and run_token is not None:
            try:
                current = json.loads(row["result"])
            except (TypeError, json.JSONDecodeError):
                current = None
            if isinstance(current, dict) and current.get("run_token") not in (None, run_token):
                raise RuntimeError("Visualization run was replaced before checkpoint")
            if isinstance(current, dict) and current.get("run_token") == run_token:
                stored = {it.get("id"): it for it in current.get("items") or [] if isinstance(it, dict)}
                replaced: list[dict] = []
                merged_items = []
                for item in items:
                    other = stored.get(item.get("id"))
                    if other is not None and written.get(item.get("id")) == _item_key(item):
                        merged_items.append(other)  # unchanged by this run: keep app edits
                        continue
                    other_key = _item_key(other) if other is not None else None
                    if other_key not in {None, _item_key(item), written.get(item.get("id"))}:
                        replaced.extend(item_usage_records(other))  # an app edit this run replaces
                    merged_items.append(item)
                merged_prior = _merge_records(current.get("prior_requests") or [], merged_prior, replaced)
        # The cost column holds the known total; unknown requests are counted beside it.
        # Totals are recomputed from the records each time, so checkpoints never add twice.
        total_cost_usd, unknown_count = _viz_cost_totals(merged_items, merged_prior)
        payload = json.dumps(
            {
                "items": sorted(merged_items, key=lambda x: x.get("id", 0)),
                "total_count": len(merged_items),
                "model_used": model_used,
                "planned_at": _utcnow_iso(),
                "complete": done,
                "cost_incomplete": unknown_count > 0,
                "cost_unknown_count": unknown_count,
                "prior_requests": merged_prior,
                "planned_empty": planned_empty,
                "planned_items": planned_items,
                "run_token": run_token,
            },
            ensure_ascii=False,
        )
        if row:
            if not await execute_update(
                "UPDATE analysis_results SET result = ?, input_hash = ?, cost_usd = ? WHERE id = ? AND result = ?",
                (payload, input_hash, total_cost_usd, row["id"], row["result"]),
            ):
                continue
        else:
            await _insert_analysis_result(
                paper_id, "visualization", payload, model_used, 0, 0, total_cost_usd, cache_input,
            )
        for item in items:
            written[item.get("id")] = _item_key(item)
        return sorted(merged_items, key=lambda x: x.get("id", 0))
    raise RuntimeError("visualization row kept changing during a checkpoint")


# ---------------------------------------------------------------------------
# Phase 5: Synthesis (종합 스테이지, 스펙 §5.1~§5.3)
# ---------------------------------------------------------------------------

_SYNTHESIS_INSTRUCTION = """너는 논문 한 편을 한 화면으로 종합하는 정리자야. 아래 필드를
채워. 없는 내용을 지어내지 말고, 논문에서 확인한 것만 써.

- problem_sentence: 이 논문이 푸는 문제 한 문장(80자 안팎, 한국어).
- method_sentence: 그 문제를 푸는 방법 한 문장(80자 안팎, 한국어).
- key_metrics: 이 논문을 대표하는 핵심 수치 최대 3개.
  label은 무엇의 값인지(한국어), value는 숫자 그대로, unit은 단위(무차원이면 "-",
  비워 두지 마), evidence는 그 수치가 적힌 논문 원문 문장 한 개를 그대로 인용해.
  인용에 그 숫자가 실제로 들어 있어야 한다 — 없으면 그 항목은 버려진다.
- equations: 논문의 핵심 수식을 유도 순서로 2~5개. 논문 번호 순서가 아니라
  "무엇에서 무엇이 나오는지" 순서다.
  latex는 KaTeX가 렌더할 수 있는 LaTeX 본문만(달러 기호나 \\begin{equation} 없이),
  meaning은 그 수식이 무슨 뜻인지 한 문장(60자 안팎, 한국어),
  symbols는 그 수식에 나오는 기호와 뜻 최대 4쌍,
  paper_number는 논문에 표기된 수식 번호("3" 같은 문자열)이고 번호가 없으면 빈 문자열.
- result_figures: 결과를 가장 잘 보여주는 그림 2~4개. figure_num은 아래 제공한 그림
  목록에 있는 값을 그대로 써(목록에 없는 번호는 버려진다). interpretation은 그 그림에서
  무엇을 읽어야 하는지 한 문장(60자 안팎, 한국어).
- key_parameters: 아래 제공한 레시피 파라미터 이름 목록에서, 재현 결과가 가장 민감하게
  달라지는 것 최대 5개. name은 목록의 이름을 글자 그대로 쓴다(목록에 없으면 버려진다).
- equation_count: equations의 개수.

이모지를 쓰지 마."""


# 이모지 제거용. 화살표(U+2190~21FF)와 수학 연산자(U+2200~22FF)는 일부러 제외한다 —
# 수식 뜻과 단위 표기에 정상적으로 쓰이는 글자다.
_EMOJI_RE = re.compile("[\U0001F000-\U0001FAFF☀-➿⬀-⯿️⃣]")


def _strip_emoji(value):
    """문자열(과 그 안에 중첩된 리스트·딕트)에서 이모지를 지운다."""
    if isinstance(value, str):
        return _EMOJI_RE.sub("", value).strip()
    if isinstance(value, list):
        return [_strip_emoji(v) for v in value]
    if isinstance(value, dict):
        return {k: _strip_emoji(v) for k, v in value.items()}
    return value


def _norm_compact(value) -> str:
    """공백을 지우고 소문자화한다(이름 대조용)."""
    return re.sub(r"\s+", "", str(value or "")).casefold()


def _norm_figure_num(value) -> str:
    """'Fig. 3', 'Figure 3', ' 3 '을 모두 '3'으로 맞춘다.

    LLM은 그림 목록에 "3"으로 준 값을 "Fig. 3"으로 돌려주는 일이 잦다. 접두사 차이만으로
    유효한 참조를 버리면 결과 구획이 통째로 비어버린다.
    """
    return re.sub(r"^(figure|fig\.?)", "", _norm_compact(value))


def _validate_synthesis(
    data: dict, doc_text: str, figure_nums: list[str], param_names: list[str],
) -> tuple[dict, dict]:
    """종합 결과를 검증해 (정제된 dict, 버린 개수)를 돌려준다. 순수 함수.

    - key_metrics: unit이 비었거나, value의 수치가 evidence 인용에 없거나, evidence의
      수치가 논문 본문에 하나도 없으면 버린다(값 가드 #48의 수치 동치 검사 재사용 —
      리터럴 일치가 아니라 Decimal 동치라 "1,550"과 "1550"이 같은 값으로 잡힌다).
    - result_figures / key_parameters: 제공한 목록에 없는 참조를 버린다.
    - 배열 상한을 자르고 모든 문자열에서 이모지를 지운다.

    버린 개수는 상한 자르기를 세지 않는다 — 게이트 지표(스펙 §8 "핵심 수치 버림 비율")가
    품질 신호여야 하고, 상한 초과는 품질 실패가 아니라 설계된 절단이다.
    """
    dropped = {"key_metrics": 0, "result_figures": 0, "key_parameters": 0}
    out = _strip_emoji(dict(data))

    doc_numbers = set()
    if doc_text:
        doc_numbers = {number for number, _ in _numeric_tokens(normalize_text(doc_text))}
    else:
        logger.info("synthesis.validate 본문 텍스트가 없어 evidence 수치의 본문 대조를 건너뛴다")

    metrics = []
    for metric in out.get("key_metrics") or []:
        if not isinstance(metric, dict) or not str(metric.get("unit") or "").strip():
            dropped["key_metrics"] += 1
            continue
        evidence_numbers = _numeric_tokens(normalize_text(metric.get("evidence") or ""))
        evidence_values = [number for number, _ in evidence_numbers]
        value_numbers = _numeric_tokens(normalize_text(metric.get("value") or ""))
        if any(number not in evidence_values for number, _ in value_numbers):
            dropped["key_metrics"] += 1
            continue
        if doc_numbers and evidence_values and not any(n in doc_numbers for n in evidence_values):
            dropped["key_metrics"] += 1
            continue
        metrics.append(metric)
    out["key_metrics"] = metrics[:3]

    known_figures = {_norm_figure_num(n) for n in figure_nums}
    figures = []
    for ref in out.get("result_figures") or []:
        if not isinstance(ref, dict) or _norm_figure_num(ref.get("figure_num")) not in known_figures:
            dropped["result_figures"] += 1
            continue
        figures.append(ref)
    out["result_figures"] = figures[:4]

    known_params = {_norm_compact(n) for n in param_names}
    params = []
    for param in out.get("key_parameters") or []:
        if not isinstance(param, dict) or _norm_compact(param.get("name")) not in known_params:
            dropped["key_parameters"] += 1
            continue
        params.append(param)
    out["key_parameters"] = params[:5]

    equations = [eq for eq in (out.get("equations") or []) if isinstance(eq, dict)][:5]
    for equation in equations:
        equation["symbols"] = [s for s in (equation.get("symbols") or []) if isinstance(s, dict)][:4]
    out["equations"] = equations

    logger.info(
        "synthesis.dropped key_metrics=%d result_figures=%d key_parameters=%d",
        dropped["key_metrics"], dropped["result_figures"], dropped["key_parameters"],
    )
    return out, dropped


def _recipe_param_names(recipe_result: str) -> list[str]:
    """레시피 결과 JSON에서 parameters[].name 목록만 뽑는다(파싱 실패는 빈 목록)."""
    try:
        parsed = json.loads(_clean_llm_json(recipe_result or ""))
    except (json.JSONDecodeError, TypeError):
        return []
    if not isinstance(parsed, dict):
        return []
    return [
        str(p.get("name") or "")
        for p in parsed.get("parameters") or []
        if isinstance(p, dict) and p.get("name")
    ]


async def _run_synthesis(
    paper_id: int,
    visualization_input: str,
    previous_results: list[str],
    status: AnalysisStatus,
    *,
    recipe_result: str = "",
    body_text: str = "",
    system_instruction: str = "",
    previous_interaction_id: Optional[str] = None,
    pdf_uri: Optional[str] = None,
    doc_text: str = "",
    openai_pdf_part: dict[str, str] | None = None,
    pdf_sha256: str | None = None,
    provider: str = "gemini",
    use_cache: bool = True,
) -> Optional[dict]:
    """Phase 1~4 결과와 그림·레시피 목록을 묶어 종합 결과를 만들고 저장한다.

    _plan_visualizations와 같은 뼈대다(체인 스테이지 + _phase_cache_key + phase 캐시).
    body_text는 evidence의 수치를 대조할 논문 본문이다 — doc_text와 별개 인자인 이유는,
    Gemini 체인에서 doc_text가 항상 빈 문자열이라(PDF 파트로 대신한다) 그걸 검증에 쓰면
    주력 경로에서 검증이 조용히 무력화되기 때문이다.

    실패하면 None을 돌려준다. 다이어그램 생성을 막지 않는 것이 이 스테이지의 계약이다.
    """
    source_hash = openai_pdf_part["sha256"] if openai_pdf_part else pdf_sha256 if pdf_uri else None
    source_text = doc_text or visualization_input
    restart_context = _build_chain_restart_context(previous_results)
    choice = _stage_choice("synthesis", provider)

    figure_rows = await fetch_all(
        "SELECT figure_num, caption FROM figures WHERE paper_id = ? "
        "ORDER BY COALESCE(page_number, 999999), figure_num",
        (paper_id,),
    )
    figure_nums = [str(r["figure_num"] or "") for r in figure_rows if r["figure_num"]]
    figure_list = "\n".join(
        f"- {r['figure_num']}: {str(r['caption'] or '')[:200]}"
        for r in figure_rows if r["figure_num"]
    ) or "- (추출된 그림 없음)"
    param_names = _recipe_param_names(recipe_result)
    param_list = ", ".join(param_names) or "(추출된 파라미터 없음)"

    instruction = (
        f"{_SYNTHESIS_INSTRUCTION}\n\n"
        f"--- 그림 목록(figure_num: 캡션) ---\n{figure_list}\n\n"
        f"--- 레시피 파라미터 이름 ---\n{param_list}"
    )
    prev_context = "\n---\n".join(previous_results[:4])
    prompt_chain = (
        f"{instruction}\n\n{_doc_reference_phrase(provider, pdf_provided=bool(openai_pdf_part))}와 이전 분석 단계 결과를 "
        "바탕으로 종합해줘."
    )
    prompt_fallback = (
        f"{instruction}\n\n--- 분석 결과 (Phase 1-4) ---\n{prev_context[:9000]}\n\n"
        f"--- 관련 텍스트 요약 ---\n{visualization_input}"
    )
    cache_key = _phase_cache_key(
        model=choice.model,
        thinking=choice.effort or "",
        system_instruction=system_instruction,
        prompt=f"{prompt_fallback}\n{restart_context}",
        source_signature=source_signature(
            source_text, pdf_sha256=source_hash,
            detail=openai_pdf_part.get("detail", "high") if openai_pdf_part else "high",
        ),
        max_output_tokens=_STAGE_MAX_OUTPUT_TOKENS.get("synthesis"),
    )

    if use_cache:
        cached = await _get_cached_phase_result(
            paper_id, "synthesis", cache_key,
            provider=provider, model=choice.model, effort=choice.effort,
        )
        if cached is not None:
            try:
                return json.loads(cached["text"])
            except (json.JSONDecodeError, TypeError):
                return None

    result = await _run_chain_stage(
        phase="synthesis",
        prompt_chain=prompt_chain,
        prompt_fallback=prompt_fallback,
        system_instruction=system_instruction,
        previous_interaction_id=previous_interaction_id,
        pdf_uri=pdf_uri,
        doc_text=doc_text,
        openai_pdf_part=openai_pdf_part,
        response_schema=_SYNTHESIS_SCHEMA,
        restart_context=restart_context,
        provider=provider,
    )
    cost = _result_cost(result)
    status.total_cost_usd += cost or 0.0
    status.total_tokens_in += result["tokens_in"] or 0
    status.total_tokens_out += result["tokens_out"] or 0

    if _is_error_result(result["text"]):
        await _insert_analysis_result(
            paper_id, "synthesis", result["text"], result["model"],
            result.get("tokens_in"), result.get("tokens_out"), cost, cache_key,
            interaction_id=result.get("interaction_id"), provider=provider,
            model=choice.model, effort=choice.effort,
        )
        return None

    try:
        parsed = json.loads(_clean_llm_json(result["text"]))
        if not isinstance(parsed, dict):
            raise TypeError("synthesis 결과가 dict가 아님")
    except (json.JSONDecodeError, TypeError) as err:
        logger.warning("synthesis parse failed for paper %d: %s", paper_id, err)
        await _insert_analysis_result(
            paper_id, "synthesis", json.dumps({"_raw": result["text"], "_parse_error": str(err)}),
            result["model"], result.get("tokens_in"), result.get("tokens_out"), cost, cache_key,
            interaction_id=result.get("interaction_id"), provider=provider,
            model=choice.model, effort=choice.effort,
        )
        return None

    validated, dropped = _validate_synthesis(parsed, body_text, figure_nums, param_names)
    validated["dropped"] = dropped

    await _insert_analysis_result(
        paper_id,
        "synthesis",
        json.dumps(validated, ensure_ascii=False),
        result["model"],
        result["tokens_in"],
        result["tokens_out"],
        cost,
        cache_key,
        interaction_id=result.get("interaction_id"),
        provider=provider,
        model=choice.model,
        effort=choice.effort,
    )
    return validated


async def _run_visualizations(
    paper_id: int,
    visualization_input: str,
    folder_name: str,
    previous_results: list[str],
    recipe_result: str,
    deep_dive_result: str,
    status: AnalysisStatus,
    *,
    body_text: str = "",
    system_instruction: str = "",
    previous_interaction_id: Optional[str] = None,
    pdf_uri: Optional[str] = None,
    doc_text: str = "",
    openai_pdf_part: dict[str, str] | None = None,
    pdf_sha256: str | None = None,
    provider: str = "gemini",
) -> list[dict]:
    """Share the same analysis context while synthesis and visualization run."""
    cancel_event = _cancel_events.get(paper_id) or asyncio.Event()
    if cancel_event.is_set():
        return []

    async def synthesize():
        try:
            await _run_synthesis(
                paper_id, visualization_input, previous_results, status,
                recipe_result=recipe_result, body_text=body_text,
                system_instruction=system_instruction,
                previous_interaction_id=previous_interaction_id,
                pdf_uri=pdf_uri, doc_text=doc_text, openai_pdf_part=openai_pdf_part,
                pdf_sha256=pdf_sha256, provider=provider,
            )
        except Exception as exc:
            # Synthesis failure must not cancel paid visualization work.
            logger.warning("synthesis stage failed for paper %d: %s", paper_id, exc)
            await _insert_analysis_result(
                paper_id, "synthesis", json.dumps({"error": f"종합 단계 실패: {exc}"}, ensure_ascii=False),
                "system", None, None, None, visualization_input,
            )

    _, items = await _run_parallel(
        synthesize(),
        _run_visualization_items(
            paper_id, visualization_input, folder_name, previous_results,
            recipe_result, deep_dive_result, status,
            system_instruction=system_instruction,
            previous_interaction_id=previous_interaction_id,
            pdf_uri=pdf_uri, doc_text=doc_text, openai_pdf_part=openai_pdf_part,
            pdf_sha256=pdf_sha256, provider=provider, cancel_event=cancel_event,
            source_text=body_text or doc_text or visualization_input,
        ),
        cancel_event=cancel_event,
    )
    return items


async def _run_visualization_items(
    paper_id: int,
    visualization_input: str,
    folder_name: str,
    previous_results: list[str],
    recipe_result: str,
    deep_dive_result: str,
    status: AnalysisStatus,
    *,
    system_instruction: str,
    previous_interaction_id: Optional[str],
    pdf_uri: Optional[str],
    doc_text: str,
    openai_pdf_part: dict[str, str] | None,
    pdf_sha256: str | None,
    provider: str,
    cancel_event: asyncio.Event,
    source_text: str = "",
) -> list[dict]:
    """Generate independent item types and serialize their checkpoints."""

    _image_settings = await _get_all_settings()
    visualization_cache_input = _visualization_cache_input(
        visualization_input=visualization_input,
        previous_results=previous_results,
        recipe_result=recipe_result,
        deep_dive_result=deep_dive_result,
        image_provider="openai",
        image_quality=_image_settings.get("image_quality", "high"),
        analysis_provider=provider,
        source_text=source_text or doc_text or visualization_input,
        source_pdf_sha256=openai_pdf_part.get("sha256") if openai_pdf_part else None,
    )
    # A cached run is returned only when every item really succeeded. Otherwise its
    # successful items are reused by id and only failed, missing or unfinished items
    # are generated again (paid results are not replayed).
    cached = await _get_cached_phase_result(paper_id, "visualization", visualization_cache_input, allow_checkpoint=True)
    reusable: dict[int, dict] = {}
    cached_items: list[dict] = []
    prior_requests: list[dict] = []
    run_token = uuid.uuid4().hex
    if cached is not None:
        try:
            cached_data = json.loads(cached["text"])
            cached_items = [it for it in cached_data.get("items") or [] if isinstance(it, dict)]
        except (json.JSONDecodeError, TypeError, AttributeError):
            cached_data, cached_items = {}, []
        reusable = {it["id"]: it for it in cached_items if _viz_item_reusable(it, folder_name)}
        # `complete` was introduced with per-item checkpointing (f577fe2): a mid-run
        # crash can leave behind a partial checkpoint row (complete=False) that shares
        # the same input_hash as a full run. Rows written before checkpointing existed
        # have no `complete` field at all, but every one of them was a final save, so
        # default to True for those and only reject an explicit complete=False.
        # An empty run counts only with the planned_empty marker: v1.2.0 saved planning
        # failures as complete runs with no items.
        finished = cached_data.get("complete", True) is not False
        if finished and not visualization_plan_matches(cached_data):
            raise ValueError("저장된 시각화가 계획과 다릅니다. 기존 결과를 보존합니다.")
        cache_check = check_stage_output(
            "visualization", {"result": cached["text"]},
            item_available=lambda item: _viz_item_reusable(item, folder_name),
            allow_legacy_plan_reuse=True,
        )
        if finished and cache_check["status"] == "completed":
            status.progress_pct = max(status.progress_pct, 98.0)
            return cached_items
        # Re-read under a claim: app edits saved before it are reused, later ones are merged.
        claimed = await _claim_visualization_row(cached["result_id"], run_token) if cached.get("result_id") else None
        if claimed is not None:
            cached_data = claimed
            cached_items = [it for it in claimed.get("items") or [] if isinstance(it, dict)]
            reusable = {it["id"]: it for it in cached_items if _viz_item_reusable(it, folder_name)}
        # Spend of the attempts this run replaces stays in the run total.
        prior_requests = list(cached_data.get("prior_requests") or [])
        prior_requests += [r for it in cached_items if it.get("id") not in reusable for r in item_usage_records(it)]

    if cancel_event.is_set():
        return cached_items

    # Step 1: Plan (final stage of the stateful chain), then the paid-generation gate
    viz_plan = _gate_viz_items(await _plan_visualizations(
        paper_id,
        visualization_input,
        previous_results,
        status,
        system_instruction=system_instruction,
        previous_interaction_id=previous_interaction_id,
        pdf_uri=pdf_uri,
        doc_text=doc_text,
        openai_pdf_part=openai_pdf_part,
        pdf_sha256=pdf_sha256,
        provider=provider,
    ))
    if cancel_event.is_set():
        return cached_items

    # Successful items of the cached run that the plan still contains are served
    # again; the others were paid for, so their records join prior_requests now.
    reuse = {
        idx + 1: reusable[idx + 1] for idx, item in enumerate(viz_plan)
        if idx + 1 in reusable
        and all(reusable[idx + 1].get(key) == item.get(key) for key in ("tool", "title", "diagram_type"))
    }
    prior_requests += [r for vid, it in reusable.items() if vid not in reuse for r in item_usage_records(it)]
    written: dict[int, str] = {}

    async def checkpoint(done_items: list[dict], *, done: bool = False) -> list[dict]:
        # Reused items not reached yet are written too, so a crash keeps them.
        finished = {it.get("id") for it in done_items}
        pending = [it for vid, it in reuse.items() if vid not in finished]
        return await _store_visualization_progress(
            paper_id, done_items + pending, visualization_cache_input, done=done, provider=provider,
            planned_empty=not viz_plan, prior_requests=prior_requests, run_token=run_token, written=written,
            planned_items=[{"id": idx + 1, "tool": item.get("tool", "mermaid")} for idx, item in enumerate(viz_plan)],
        )

    # Persist the approved plan before starting any generation request.
    expected_tools = {idx + 1: item.get("tool", "mermaid") for idx, item in enumerate(viz_plan)}
    await checkpoint([item for item in cached_items if expected_tools.get(item.get("id")) == item.get("tool")])

    # Step 2: The collector below is the only checkpoint writer.
    async def generate_one(idx: int, item: dict) -> dict:
        previous = reuse.get(idx + 1)
        if previous is not None:
            return previous
        tool = item.get("tool", "mermaid")
        result_item = {
            "id": idx + 1,
            "title": item.get("title", f"Visualization {idx + 1}"),
            "tool": tool,
            # 종합 뷰가 이 값으로 구획을 배정한다(스펙 §2). 기존 논문의 저장 행에는
            # 없으므로 프론트가 category로 배정하는 폴백을 따로 갖는다.
            "block": item.get("block", ""),
            "diagram_type": item.get("diagram_type", "flowchart"),
            "description": item.get("description", ""),
            "category": item.get("category", ""),
            "importance": item.get("importance"),
            "difficulty": item.get("difficulty"),
            "image_model": item.get("image_model"),
            "status": "generating",
        }
        try:
            if tool == "mermaid":
                result_item.update(await _generate_single_mermaid(
                    paper_id,
                    item,
                    visualization_input,
                    previous_results,
                    provider=provider,
                ))
                result_item["status"] = "completed"
            elif tool == "paperbanana":
                pb_result = await _generate_single_paperbanana(
                    paper_id,
                    {**item, "id": idx + 1},
                    source_text or doc_text or visualization_input,
                    folder_name,
                    recipe_result,
                    deep_dive_result,
                    llm_provider=provider,
                    **({"openai_pdf_part": openai_pdf_part} if openai_pdf_part else {}),
                )
                result_item["image_url"] = pb_result.get("image_url")
                result_item["image_path"] = pb_result.get("image_path")
                result_item["requests"] = pb_result.get("requests") or []
                result_item["source_evidence"] = pb_result.get("source_evidence")
                result_item["scientific_validation"] = pb_result.get("scientific_validation", "unverified")
                if pb_result.get("image_path"):
                    result_item["status"] = "completed"
                    if pb_result.get("provider"):
                        result_item["provider"] = pb_result["provider"]
                    if pb_result.get("duration_s") is not None:
                        result_item["duration_s"] = pb_result["duration_s"]
                    result_item["cost_usd"] = pb_result.get("cost_usd")
                    result_item["image_quality"] = pb_result.get("image_quality")
                    result_item["model_used"] = pb_result.get("model_used")
                else:
                    result_item["status"] = "error"
                    result_item["error_message"] = pb_result.get("error", "generation failed")
            elif tool == "html":
                result_item.update(await _generate_single_html(item, source_text or doc_text or visualization_input, provider=provider,
                                  **({"openai_pdf_part": openai_pdf_part} if openai_pdf_part else {})))
                result_item["status"] = "completed"
            else:
                result_item["status"] = "error"
                result_item["error_message"] = f"Unknown tool: {tool}"
        except VizGenerationError as e:
            result_item.update(status="error", error_message=str(e), requests=e.requests)
        except Exception as e:
            result_item["status"] = "error"
            result_item["error_message"] = str(e)
        return result_item

    parallel_items = [(i, item) for i, item in enumerate(viz_plan) if item.get("tool") != "paperbanana"]
    paperbanana_items = [(i, item) for i, item in enumerate(viz_plan) if item.get("tool") == "paperbanana"]
    accumulated: list[dict] = []
    finished: asyncio.Queue = asyncio.Queue()
    stopped = asyncio.Event()

    async def produce(items, *, images=False):
        try:
            for index, (item_index, item) in enumerate(items):
                if cancel_event.is_set() or stopped.is_set():
                    break
                result = await generate_one(item_index, item)
                finished.put_nowait(result)
                if images and index < len(items) - 1 and result is not reuse.get(item_index + 1):
                    # Preserve the image request gap while allowing prompt cancellation.
                    try:
                        await asyncio.wait_for(cancel_event.wait(), timeout=2.0)
                    except TimeoutError:
                        pass
        except BaseException as exc:
            stopped.set()
            finished.put_nowait(exc)
        finally:
            finished.put_nowait(None)

    producers = [asyncio.create_task(produce([item])) for item in parallel_items]
    if paperbanana_items:
        producers.append(asyncio.create_task(produce(paperbanana_items, images=True)))
    remaining = len(producers)
    failure: BaseException | None = None
    try:
        while remaining:
            result = await finished.get()
            if result is None:
                remaining -= 1
            elif isinstance(result, BaseException):
                failure = failure or result
            else:
                accumulated.append(result)
                try:
                    await checkpoint(accumulated)
                except Exception as exc:
                    # Retain already issued sibling results even if one save fails.
                    failure = failure or exc
                    stopped.set()
    finally:
        stopped.set()
        for producer in producers:
            producer.cancel()
        await asyncio.gather(*producers, return_exceptions=True)

    stored = await checkpoint(
        sorted(accumulated, key=lambda item: item["id"]),
        done=failure is None and not cancel_event.is_set(),
    )
    if failure is not None:
        raise failure
    status.progress_pct = max(status.progress_pct, 98.0)
    return stored


# ---------------------------------------------------------------------------
# Background analysis pipeline
# ---------------------------------------------------------------------------

async def run_full_analysis(paper_id: int, *, single_attempt: bool = False) -> None:
    """
    Execute the complete 4-phase analysis pipeline in background.
    Updates paper status and in-memory tracking as it progresses.
    """
    status = AnalysisStatus(
        paper_id=paper_id,
        overall_status="running",
        phases=[],
        progress_pct=0.0,
    )

    async with _analyses_lock:
        _running_analyses[paper_id] = status

    # Create cancellation event
    cancel_event = asyncio.Event()
    _cancel_events[paper_id] = cancel_event

    try:
        # Mark paper as analyzing
        await execute_update(
            "UPDATE papers SET status = ? WHERE id = ?",
            ("analyzing", paper_id),
        )

        # Load paper text
        paper = await fetch_one("SELECT * FROM papers WHERE id = ?", (paper_id,))
        if paper is None:
            raise ValueError(f"Paper {paper_id} not found")

        # 이 실행 전체에 걸쳐 provider를 한 번만 결정한다 — 분석 도중 설정 화면에서
        # provider를 바꿔도 이미 진행 중인 실행은 처음 값으로 일관되게 끝까지 간다.
        provider = await active_provider()

        folder_name = paper["folder_name"]
        paper_dir = get_paper_dir(folder_name)

        document_context = await run_pipeline_blocking(load_or_build_document_context, paper_dir)
        phase_inputs = document_context.get("phase_inputs", {})
        sections = document_context.get("sections", {})
        # 스크리닝 전용 5,000자 절단본 — screening 호출에만 쓴다.
        paper_text = str(phase_inputs.get("screening", ""))
        # 비절단 원문 — OpenAI 체인의 doc_text 주입은 이 값을 쓴다(리뷰 Critical 수정:
        # paper_text의 5,000자 절단본을 그대로 재사용하면 recipe(기존 폴백 14,000자) 등
        # 후속 스테이지가 구조적으로 열화된다). document_context가 이미 메모리에 올려둔
        # 값을 노출한 것뿐이라 새 파일 IO는 없다.
        full_text = str(document_context.get("full_text", ""))
        try:
            await schedule_paper_artifacts_refresh(paper_id, paper_dir)
        except Exception as exc:
            logger.warning("Background visual refresh scheduling failed for paper %s: %s", paper_id, exc)

        # Check for cancellation
        if cancel_event.is_set():
            status.overall_status = "cancelled"
            await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
            return

        # Phase 1: Screening
        r1 = await _run_screening(
            paper_id,
            paper_text,
            status,
            provider=provider,
            single_attempt=single_attempt,
        )

        # Check for cancellation
        if cancel_event.is_set():
            status.overall_status = "cancelled"
            await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
            return

        # --- 본 분석 체인 준비 (스크리닝 결과 기반 도메인/페르소나 자동 선택) ---
        import json as _json
        from api.analysis_context import build_chain_system_instruction, build_reader_profile_block
        from services.llm.interactions_client import upload_pdf_for_paper
        from services.agents import get_agent_for_domain
        from api.settings import get_raw_settings, parse_research_areas

        try:
            screening_data = _json.loads(_clean_llm_json(r1.get("text") or "{}"))
        except (_json.JSONDecodeError, TypeError):
            screening_data = {}
        domain = screening_data.get("domain") or paper.get("domain") or "general"
        agent = get_agent_for_domain(domain)
        await execute_update(
            "UPDATE papers SET domain = ?, agent_used = ? WHERE id = ?",
            (domain, agent.name, paper_id),
        )

        try:
            settings_raw = await get_raw_settings()
        except Exception as exc:
            logger.warning("Settings load failed for paper %s, using defaults: %s", paper_id, exc)
            settings_raw = {}
        try:
            focus = _json.loads(paper["analysis_focus"]) if paper.get("analysis_focus") else None
        except (_json.JSONDecodeError, TypeError):
            focus = None
        level_key = paper.get("explanation_level") or settings_raw.get("default_explanation_level", "masters")
        # 오버라이드 없이 프로필 기본값으로 분석한 논문도, 실제 적용된 설명 수준을
        # 논문에 남겨 라이브러리에서 진실되게 표시되도록 한다.
        if not paper.get("explanation_level"):
            await execute_update(
                "UPDATE papers SET explanation_level = ? WHERE id = ?",
                (level_key, paper_id),
            )
        _areas = parse_research_areas(settings_raw.get("research_areas") or "[]")

        reader_profile = build_reader_profile_block(
            _areas,
            settings_raw.get("field_expertise") or "major",
            settings_raw.get("reading_experience") or "regular",
            settings_raw.get("research_role") or "grad_student",
            level_key=level_key,
        )

        def _stage_system_instruction(stage: Optional[str]) -> str:
            return build_chain_system_instruction(
                persona_prompt="" if stage == "deep_dive" else _build_persona_prompt(agent, stage),
                research_context=settings_raw.get("research_context", ""),
                focus=focus,
                level_key=level_key,
                reader_profile=reader_profile,
            )

        visual_system_instruction = _stage_system_instruction("visual")
        recipe_system_instruction = _stage_system_instruction("recipe")
        deep_dive_system_instruction = _stage_system_instruction("deep_dive")
        viz_system_instruction = _stage_system_instruction(None)

        chain_prev_id: Optional[str] = None
        pdf_uri: Optional[str] = None
        doc_text = ""
        openai_pdf_part: dict[str, str] | None = None
        pdf_sha256: str | None = None
        figure_parts: list[dict] = []
        pdf_file = _find_paper_pdf(paper_dir)
        if provider == "gemini" and pdf_file is not None:
            try:
                pdf_uri = await upload_pdf_for_paper(paper_id, str(pdf_file))
                pdf_sha256 = hashlib.sha256(Path(pdf_file).read_bytes()).hexdigest()
            except Exception as exc:
                logger.warning("PDF preparation failed for paper %s: %s", paper_id, exc)
        elif provider == "openai":
            if pdf_file is not None:
                try:
                    openai_pdf_part = await run_pipeline_blocking(load_pdf_part, Path(pdf_file))
                except (OSError, ValueError) as exc:
                    logger.warning("PDF preparation failed for paper %s: %s", paper_id, exc)
            if openai_pdf_part is None:
                doc_text = full_text[:_OPENAI_DOC_TEXT_CHAR_LIMIT]
                figure_parts = await _load_openai_figure_parts(paper_id, paper_dir)

        # Phase 2: Citation Analysis (after screening, before visual)
        # TODO(parser-hybrid): visual 단계가 gemini로 승격되면 sections/references는 gemini 텍스트라
        # 저자명·grant번호가 산발 변조될 수 있다. 축자 검증용 ODL 원문은
        # services.odl_parser.get_odl_reference_text(paper_dir)로 얻어(승격 시 존재) 참조 파싱
        # 교차검증에 쓸 수 있다. 현재는 analyze_citations 로컬 파서 의미가 바뀌고 오프라인 검증이
        # 불가해 배선하지 않는다 — 인용 정확도 개선 작업 시 여기서 물린다.
        paper_authors = paper.get("authors", "") or ""

        async def citation():
            return await _run_named_phase(AnalysisPhase.CITATION, status, _run_citation(
                paper_id, sections=sections,
                citation_body=str(phase_inputs.get("citation_body", "")),
                citation_references=str(phase_inputs.get("citation_references", "")),
                paper_authors=paper_authors, status=status, provider=provider,
            ))

        async def visual(snapshot=None):
            return await _run_named_phase(AnalysisPhase.VISUAL, status, _run_visual(
                paper_id, str(phase_inputs.get("visual", "")), folder_name, status,
                system_instruction=visual_system_instruction,
                previous_interaction_id=chain_prev_id, pdf_uri=pdf_uri, doc_text=doc_text,
                openai_pdf_part=openai_pdf_part, pdf_sha256=pdf_sha256,
                single_attempt=single_attempt, figure_parts=figure_parts, provider=provider,
                visual_snapshot=snapshot,
            ))

        snapshot = await _load_visual_snapshot(paper_id, paper_dir, schedule_refresh=False)
        if cancel_event.is_set():
            status.overall_status = "cancelled"
            await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
            return
        if snapshot[0]["visual_state"] == "ready" and not is_artifact_refresh_running(paper_id):
            r_cit, r2 = await _run_parallel(citation(), visual(snapshot), cancel_event=cancel_event)
        else:
            # Keep the original wait when extraction can still change visual input.
            r_cit = await citation()
            if cancel_event.is_set():
                status.overall_status = "cancelled"
                await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
                return
            r2 = await visual()
        if pdf_uri or doc_text or openai_pdf_part:
            chain_prev_id = r2.get("interaction_id")

        # Check for cancellation
        if cancel_event.is_set():
            status.overall_status = "cancelled"
            await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
            return

        # Collect only successful results for downstream use
        previous = []
        if r1.get("text") and not _is_error_result(r1["text"]):
            previous.append(r1["text"])
        if r_cit.get("text") and not _is_error_result(r_cit["text"]):
            previous.append(r_cit["text"])
        if r2.get("text") and not _is_error_result(r2["text"]):
            previous.append(r2["text"])

        # Phase 4: Recipe Extraction (체인 2번째 스테이지)
        r3 = await _run_recipe(
            paper_id,
            str(phase_inputs.get("recipe", "")),
            status,
            screening_result_text=r1.get("text", ""),
            previous_results=previous,
            system_instruction=recipe_system_instruction,
            previous_interaction_id=chain_prev_id,
            pdf_uri=pdf_uri,
            doc_text=doc_text,
            openai_pdf_part=openai_pdf_part,
            pdf_sha256=pdf_sha256,
            single_attempt=single_attempt,
            provider=provider,
            folder_name=folder_name,
        )
        if pdf_uri or doc_text or openai_pdf_part:
            chain_prev_id = r3.get("interaction_id")

        # Check for cancellation
        if cancel_event.is_set():
            status.overall_status = "cancelled"
            await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
            return

        if r3.get("text") and not _is_error_result(r3["text"]):
            previous.append(r3["text"])

        # Phase 4: Deep Dive (체인 3번째 스테이지)
        dd_provider = await provider_for_role("deep_dive")
        dd_chained = dd_provider == provider
        dd_pdf = openai_pdf_part if dd_chained else None
        dd_uri = pdf_uri if dd_chained else None
        dd_hash = pdf_sha256 if dd_chained else None
        dd_text = doc_text if dd_chained else ""
        if not dd_chained and pdf_file is not None:
            try:
                if dd_provider == "openai":
                    dd_pdf = await run_pipeline_blocking(load_pdf_part, Path(pdf_file))
                else:
                    dd_uri = await upload_pdf_for_paper(paper_id, str(pdf_file))
                    dd_hash = hashlib.sha256(Path(pdf_file).read_bytes()).hexdigest()
            except (OSError, ValueError) as exc:
                logger.warning("Deep-dive PDF preparation failed for paper %s: %s", paper_id, exc)
        if not dd_chained and not (dd_pdf or dd_uri):
            dd_text = full_text[:_OPENAI_DOC_TEXT_CHAR_LIMIT]
        r4 = await _run_deep_dive(
            paper_id,
            str(phase_inputs.get("deep_dive", "")),
            previous,
            status,
            screening_result_text=r1.get("text", ""),
            citation_result_text=r_cit.get("text", ""),
            system_instruction=deep_dive_system_instruction,
            previous_interaction_id=chain_prev_id if dd_chained else None,
            pdf_uri=dd_uri,
            doc_text=dd_text,
            openai_pdf_part=dd_pdf,
            pdf_sha256=dd_hash,
            single_attempt=single_attempt,
            provider=dd_provider,
        )
        # provider가 갈렸으면 r4의 interaction_id는 다른 서버의 것이라 이어 쓸 수 없다.
        # visualization은 레시피까지의 체인을 그대로 잇는다.
        if dd_chained and (pdf_uri or doc_text or openai_pdf_part):
            chain_prev_id = r4.get("interaction_id")

        # Check for cancellation
        if cancel_event.is_set():
            status.overall_status = "cancelled"
            await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
            return

        if r4.get("text") and not _is_error_result(r4["text"]):
            previous.append(r4["text"])

        # Phase 6: Visualization Planning & Generation (Gemini Pro 3)
        # Gemini Pro 3 decides up to 10 visualizations, each Mermaid or PaperBanana
        all_results = []
        if r1.get("text") and not _is_error_result(r1["text"]):
            all_results.append(r1["text"])
        if r_cit.get("text") and not _is_error_result(r_cit["text"]):
            all_results.append(r_cit["text"])
        if r2.get("text") and not _is_error_result(r2["text"]):
            all_results.append(r2["text"])
        if r3.get("text") and not _is_error_result(r3["text"]):
            all_results.append(r3["text"])
        if r4.get("text") and not _is_error_result(r4["text"]):
            all_results.append(r4["text"])

        # Review는 recipe를 돌렸더라도 그림 중심 synthesis·시각화를 만들지 않는다.
        if not (_result_was_skipped(r3) and _result_was_skipped(r4)) and _skip_reason(r4) != REVIEW_SKIP_REASON:
            try:
                await _run_visualizations(
                    paper_id,
                    str(phase_inputs.get("visualization", "")),
                    folder_name,
                    all_results,
                    r3.get("text", ""),
                    r4.get("text", ""),
                    status,
                    body_text=full_text,
                    system_instruction=viz_system_instruction,
                    previous_interaction_id=chain_prev_id,
                    pdf_uri=pdf_uri,
                    doc_text=doc_text,
                    openai_pdf_part=openai_pdf_part,
                    pdf_sha256=pdf_sha256,
                    provider=provider,
                )
            except Exception as viz_err:
                # Keep successful checkpoints, but do not report full completion.
                import logging
                logging.getLogger(__name__).warning(
                    "Visualization generation failed for paper %d: %s", paper_id, viz_err
                )
                status.overall_status = "error"

        # Check for cancellation one last time
        if cancel_event.is_set():
            status.overall_status = "cancelled"
            await execute_update("UPDATE papers SET status = ? WHERE id = ?", ("cancelled", paper_id))
            return

        # Execution and API reads share the same saved-output completion contract.
        rows = await get_latest_completed_phase_rows(paper_id)
        checks = _completion_checks(rows, folder_name)
        for phase in status.phases:
            check = next(item for item in checks if item["stage"] == phase.phase.value)
            phase.status = check["status"] if check["status"] in SETTLED else "error"
            phase.error_message = check["reason"] if check["status"] != "completed" else None
        complete = status.overall_status != "error" and all(check["status"] in SETTLED for check in checks)
        status.completion_checks = [StageCompletion(**check) for check in checks]
        status.progress_pct = completion_progress(checks)
        if not complete:
            status.progress_pct = min(status.progress_pct, 99.0)
        await execute_update(
            "UPDATE papers SET status = ?, analyzed_at = ? WHERE id = ?",
            ("completed" if complete else "error", _utcnow_iso(), paper_id),
        )
        status.overall_status = "completed" if complete else "error"

    except Exception as e:
        # Mark as error
        error_msg = f"{type(e).__name__}: {str(e)}"
        await execute_update(
            "UPDATE papers SET status = ? WHERE id = ?",
            ("error", paper_id),
        )
        status.overall_status = "error"

        # A completed sibling must not inherit another phase's error.
        for phase in status.phases:
            if phase.status == "running":
                phase.status = "error"
                phase.error_message = error_msg

        # Store error as analysis result for debugging
        await execute_insert(
            """
            INSERT INTO analysis_results (paper_id, phase, result, model_used, input_hash)
            VALUES (?, ?, ?, ?, ?)
            """,
            (
                paper_id,
                "error",
                json.dumps({"error": error_msg, "traceback": traceback.format_exc()}),
                "system",
                compute_input_hash(error_msg),
            ),
        )

    finally:
        # Clean up cancellation event
        _cancel_events.pop(paper_id, None)
        # Schedule cleanup of stale analyses after 1 hour
        async def _cleanup_stale():
            await asyncio.sleep(3600)  # 1 hour
            async with _analyses_lock:
                if paper_id in _running_analyses:
                    status = _running_analyses[paper_id]
                    if status.overall_status != "running":
                        del _running_analyses[paper_id]
        asyncio.create_task(_cleanup_stale())
