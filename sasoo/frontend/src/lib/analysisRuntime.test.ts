import { describe, expect, it } from 'vitest';
import type { AnalysisStatus } from './api';
import { analysisIsActive, analysisNeedsReconciliation, effectivePaperStatus, runtimeStatusCopy } from './analysisRuntime';
import { buildWorkbenchStatusSummary } from './workbenchSummaries';

const status = (state: string, overall = 'unknown'): AnalysisStatus => ({
  paper_id: 1, runtime_state: state, overall_status: overall, phases: [],
  current_phase: null, progress_pct: 0, total_cost_usd: null,
  total_tokens_in: null, total_tokens_out: null, usage_unknown: true,
});

describe('Rust execution state', () => {
  it.each([
    ['partial', 'partial', '부분 완료'], ['failed', 'error', '분석 실패'],
    ['cancelled', 'cancelled', '취소됨'], ['recovery_pending', 'unknown', '복구 필요'],
    ['needs_reconciliation', 'unknown', '상태 확인 필요'],
    ['future-state', 'unknown', '상태 미확인'], ['completed', 'partial', '부분 완료'],
  ])('keeps %s distinct from success', (state, overall, label) => {
    const s = status(state, overall);
    expect(runtimeStatusCopy(s)?.label).toBe(label);
    expect(analysisIsActive(s)).toBe(false);
    const summary = buildWorkbenchStatusSummary({ status: s, figures: [], tables: [], recipe: null, visualizations: null });
    expect(summary.displayStatusLabel).toBe(label);
    expect(summary.statusTone).not.toBe('success');
  });

  it.each(['queued', 'claimed', 'running', 'cancelling'])('polls active state %s', (state) => {
    expect(analysisIsActive(status(state))).toBe(true);
    expect(analysisNeedsReconciliation(status(state))).toBe(false);
  });

  it.each(['recovery_pending', 'needs_reconciliation', 'future-state'])('blocks retry for %s', (state) => {
    expect(analysisNeedsReconciliation(status(state))).toBe(true);
  });

  it('distinguishes a completed single stage from a completed analysis', () => {
    const scoped: AnalysisStatus = { ...status('partial', 'partial'), retry_stage: 'synthesis',
      completion_checks: [{ stage: 'synthesis', status: 'completed', label: '종합', reason: '', required: [], result_id: null }] };
    expect(runtimeStatusCopy(scoped)?.label).toBe('단계 완료');
    expect(runtimeStatusCopy({ ...scoped, runtime_state: 'failed' })?.label).toBe('분석 실패');
  });

  it('preserves legacy running behavior', () => {
    const { runtime_state: _, ...legacy } = status('running', 'running');
    expect(analysisIsActive(legacy)).toBe(true);
    expect(runtimeStatusCopy(legacy)).toBeNull();
  });

  it('maps completed runtime executions with non-completed paper status to partial', () => {
    expect(effectivePaperStatus({ status: 'error', runtime_state: 'completed' })).toBe('partial');
    expect(effectivePaperStatus({ status: 'error', runtime_state: 'failed' })).toBe('error');
    expect(effectivePaperStatus({ status: 'completed', runtime_state: 'completed' })).toBe('completed');
    expect(effectivePaperStatus({ status: 'error' })).toBe('error');
  });
});
