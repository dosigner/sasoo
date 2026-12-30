// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { AnalysisResults, AnalysisStatus } from '@/lib/api';
import AnalysisRuntimeDetails from './AnalysisRuntimeDetails';

vi.mock('./Markdown', () => ({ Markdown: ({ children }: { children: string }) => <p>{children}</p> }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
afterEach(() => { act(() => root?.unmount()); document.body.innerHTML = ''; });
const status: AnalysisStatus = {
  paper_id: 1, runtime_state: 'failed', overall_status: 'error', phases: [], current_phase: null,
  progress_pct: 0, total_cost_usd: null, total_tokens_in: null, total_tokens_out: null, usage_unknown: true,
};
const results: AnalysisResults = {
  paper_id: 1, status, screening: null, citation: null, visual: null, recipe: null, deep_dive: null,
  previous_results: { screening: { summary: '보존한 이전 요약' }, visualization: null },
};
async function render(s: AnalysisStatus) {
  const container = document.createElement('div'); document.body.append(container); root = createRoot(container);
  await act(async () => root?.render(<AnalysisRuntimeDetails status={s} results={results} />));
  return container;
}
it('shows localized unknown usage and labels saved prior results separately', async () => {
  const view = await render(status);
  const usage = view.querySelector('[aria-label="분석 사용량"]');
  expect(usage?.textContent).toContain('비용: 미확인');
  expect(usage?.className).toContain('tabular-nums');
  expect(view.textContent).not.toContain('$0.0000');
  expect(view.textContent).toContain('이전 성공 결과 (1)');
  expect(view.textContent).toContain('스크리닝: 이전 결과');
  expect(view.textContent).toContain('보존한 이전 요약');
});
it('keeps a confirmed zero distinct from unknown', async () => {
  const view = await render({ ...status, usage_unknown: false, total_cost_usd: 0, total_tokens_in: 0, total_tokens_out: 0 });
  expect(view.querySelector('[aria-label="분석 사용량"]')?.textContent).toBe('비용: $0.0000 / 입력 토큰: 0 / 출력 토큰: 0');
});
it('does not trust zero totals while the execution needs reconciliation', async () => {
  const view = await render({ ...status, runtime_state: 'needs_reconciliation', usage_unknown: false, total_cost_usd: 0, total_tokens_in: 0, total_tokens_out: 0 });
  expect(view.querySelector('[aria-label="분석 사용량"]')?.textContent).toContain('비용: 미확인');
});
