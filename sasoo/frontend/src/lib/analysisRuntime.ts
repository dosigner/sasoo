import type { AnalysisStatus, Paper, PaperStatus } from './api';

const ACTIVE = new Set(['queued', 'claimed', 'running', 'cancelling']);
const TERMINAL = new Set(['completed', 'partial', 'failed', 'error', 'cancelled']);

export function analysisIsActive(status: AnalysisStatus): boolean {
  return status.runtime_state !== undefined
    ? ACTIVE.has(status.runtime_state)
    : status.overall_status === 'running' || status.overall_status === 'analyzing';
}

/** The server reports a stage without a saved result as 'missing', even if the run did not reach it. */
export function markUnreachedStages(status: AnalysisStatus): AnalysisStatus {
  const unreached = status.overall_status === 'cancelled'
    ? 'cancelled'
    : status.overall_status === 'pending' || analysisIsActive(status) || analysisNeedsReconciliation(status)
      ? 'pending' : null;
  if (!unreached) return status;
  return {
    ...status,
    phases: status.phases.map((phase) =>
      phase.status === 'pending' ? { ...phase, status: unreached } : phase),
    completion_checks: status.completion_checks?.map((check) =>
      check.status === 'missing' ? { ...check, status: unreached } : check),
  };
}

export function analysisNeedsReconciliation(status: AnalysisStatus): boolean {
  return status.runtime_state !== undefined
    && !ACTIVE.has(status.runtime_state)
    && !TERMINAL.has(status.runtime_state)
    && status.runtime_state !== 'pending';
}

export function effectivePaperStatus(paper: Pick<Paper, 'status' | 'runtime_state'>): PaperStatus {
  if (paper.runtime_state === 'completed' && paper.status !== 'completed') {
    return 'partial';
  }
  return paper.status;
}

export function runtimeStatusCopy(status: AnalysisStatus | null): {
  label: string; description: string; tone: 'accent' | 'success' | 'danger';
} | null {
  if (status?.runtime_state === undefined) return null;
  const state = status.runtime_state;
  if (state === 'needs_reconciliation') return {
    label: '상태 확인 필요', tone: 'danger',
    description: '중단된 분석의 응답을 확인하지 못했어요. 미확인 상태 정리를 눌러 예약 금액을 추정 비용에 반영하고 잠금을 해제하면 다시 분석할 수 있어요.',
  };
  if (state === 'recovery_pending') return {
    label: '복구 필요', tone: 'danger',
    description: '저장 또는 실행 상태의 복구가 필요해요. 미확인 상태 정리를 눌러 잠금을 해제한 뒤 다시 시도해 주세요.',
  };
  if (state === 'failed' || state === 'error') return {
    label: '분석 실패', tone: 'danger', description: '이번 실행이 실패했어요. 이전에 저장한 결과는 별도로 확인할 수 있어요.',
  };
  if (state === 'cancelled') return {
    label: '취소됨', tone: 'danger', description: '이번 실행이 취소됐어요. 이전 결과를 이번 실행의 결과로 표시하지 않아요.',
  };
  if (state === 'partial' && status.retry_stage) {
    const stage = status.completion_checks?.find((check) => check.stage === status.retry_stage);
    if (stage?.status === 'completed') return {
      label: '단계 완료', tone: 'success',
      description: `${stage.label} 단계만 다시 실행했어요. 나머지 결과는 이전 실행에서 가져왔어요.`,
    };
  }
  if (state === 'partial' || (state === 'completed' && status.overall_status !== 'completed')) return {
    label: '부분 완료', tone: 'accent', description: status.analysis_core_status === 'completed'
      ? '핵심 분석은 완료됐어요. 지원하지 않는 단계가 있어 전체 분석은 부분 완료 상태예요.'
      : '이번 실행의 결과가 일부만 준비됐어요. 단계별 결과를 확인해 주세요.',
  };
  if (state === 'completed') return { label: '분석 완료', tone: 'success', description: '요청한 분석 결과가 준비됐어요.' };
  if (state === 'pending') return { label: '분석 전', tone: 'accent', description: '분석을 시작하면 단계별 결과를 확인할 수 있어요.' };
  if (ACTIVE.has(state)) return {
    label: state === 'cancelling' ? '취소 중' : state === 'queued' ? '대기 중' : '분석 중', tone: 'accent',
    description: '이번 실행을 처리하고 있어요. 준비된 결과부터 확인할 수 있어요.',
  };
  return { label: '상태 미확인', tone: 'danger', description: '실행 상태를 확인할 수 없어요. 상태 확인 전에는 재분석을 시작하지 않아요.' };
}
