import { describe, expect, it } from 'vitest';
import type { AnalysisStatus } from './api';
import { analysisIsActive, analysisNeedsReconciliation, runtimeStatusCopy } from './analysisRuntime';
import { buildWorkbenchStatusSummary } from './workbenchSummaries';

const status = (state: string, overall = 'unknown'): AnalysisStatus => ({
  paper_id: 1, runtime_state: state, overall_status: overall, phases: [],
  current_phase: null, progress_pct: 0, total_cost_usd: null,
  total_tokens_in: null, total_tokens_out: null, usage_unknown: true,
});

describe('Rust execution state', () => {
  it.each([
    ['partial', 'partial', 'Partial'], ['failed', 'error', 'Failed'],
    ['cancelled', 'cancelled', 'Cancelled'], ['recovery_pending', 'unknown', 'Recovery pending'],
    ['needs_reconciliation', 'unknown', 'Reconciliation required'],
    ['future-state', 'unknown', 'Unknown'], ['completed', 'partial', 'Partial'],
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

  it('preserves legacy running behavior', () => {
    const { runtime_state: _, ...legacy } = status('running', 'running');
    expect(analysisIsActive(legacy)).toBe(true);
    expect(runtimeStatusCopy(legacy)).toBeNull();
  });
});
