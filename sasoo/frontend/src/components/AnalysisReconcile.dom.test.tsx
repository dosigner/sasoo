// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { AnalysisStatus } from '@/lib/api';
import AnalysisPanel from './AnalysisPanel';

vi.mock('@/components/Markdown', () => ({ Markdown: ({ children }: { children: string }) => <p>{children}</p> }));
vi.mock('./FigureGallery', () => ({ default: () => null }));
vi.mock('./TableGallery', () => ({ default: () => null }));
vi.mock('./RecipeCard', () => ({ default: () => null }));
vi.mock('./ExperimentPlanTab', () => ({ default: () => null }));
vi.mock('./ReadingGuideTab', () => ({ default: () => null }));
vi.mock('./ReviewMapView', () => ({ default: () => null }));
vi.mock('./TerminologyTab', () => ({ default: () => null }));
vi.mock('./DeepDiveSummary', () => ({ DeepDiveSummary: () => null }));
vi.mock('./ReportExport', () => ({ default: () => null }));
vi.mock('./synthesis/SynthesisView', () => ({ SynthesisView: () => null }));
vi.mock('./Toast', () => ({ useToast: () => ({ toast: { info: vi.fn(), error: vi.fn(), warning: vi.fn() } }) }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  document.body.innerHTML = '';
});

it.each(['needs_reconciliation', 'recovery_pending'] as const)(
  'renders reconcile button and calls onReconcile after confirmation for %s',
  async (runtimeState) => {
    const onReconcile = vi.fn(async () => {});
    const status: AnalysisStatus = {
      paper_id: 1,
      execution_id: 'exec-stuck-1',
      runtime_state: runtimeState,
      overall_status: 'unknown',
      phases: [],
      current_phase: null,
      progress_pct: 0,
      total_cost_usd: null,
      total_tokens_in: null,
      total_tokens_out: null,
      usage_unknown: true,
    };

    const container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <AnalysisPanel
          status={status}
          results={null}
          figures={null}
          tables={null}
          recipe={null}
          mermaid={null}
          visualizations={null}
          isRunning={false}
          paperId="1"
          onReconcile={onReconcile}
        />,
      );
    });

    const trigger = container.querySelector('[data-reconcile-trigger]') as HTMLButtonElement | null;
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain('미확인 상태 정리');

    await act(async () => {
      trigger?.click();
    });

    const confirm = document.body.querySelector('[data-reconcile-confirm]') as HTMLButtonElement | null;
    expect(confirm).not.toBeNull();
    expect(document.body.textContent).toContain('비용이 이미 청구되었을 수 있으며');

    await act(async () => {
      confirm?.click();
    });
    expect(onReconcile).toHaveBeenCalledWith('exec-stuck-1');
  },
);
