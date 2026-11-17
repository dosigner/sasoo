// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type { AnalysisStatus } from '@/lib/api';
import { useAnalysis } from './useAnalysis';
import { useWorkbenchAnalysisControls } from './useWorkbenchAnalysisControls';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
afterEach(() => { act(() => root?.unmount()); root = null; vi.useRealTimers(); vi.unstubAllGlobals(); });
const status = (state: string): AnalysisStatus => ({
  paper_id: 1, runtime_state: state, overall_status: state === 'running' ? 'running' : 'partial',
  progress_pct: 75, current_phase: null, total_cost_usd: null, total_tokens_in: null, total_tokens_out: null,
  phases: ['screening', 'recipe', 'deep_dive'].map((phase) => ({
    phase: phase as 'screening' | 'recipe' | 'deep_dive', status: 'completed',
    started_at: null, completed_at: null, model_used: 'synthetic', tokens_in: null, tokens_out: null,
    cost_usd: null, error_message: null,
  })),
});

it.each(['completed', 'partial', 'failed', 'cancelled', 'recovery_pending', 'needs_reconciliation'])(
  'loads current inline results and stops polling at %s', async (terminal) => {
    vi.useFakeTimers();
    let state = 'running';
    const requests: string[] = [];
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      requests.push(url);
      if (!['/api/analysis/1/status', '/api/analysis/1/results'].includes(url)) throw new Error(`Unexpected API: ${url}`);
      const payload = url.endsWith('/status') ? status(state) : {
        paper_id: 1, status: status(state), screening: { summary: 'old top-level result' },
        current_results: {
          screening: { summary: 'current checkpoint' }, recipe: { title: 'current recipe' },
          deep_dive: null, citation: null, visual: null,
          synthesis: { problem_sentence: 'current synthesis', method_sentence: 'method', key_metrics: [],
            equations: [], result_figures: [], key_parameters: [], equation_count: 0, dropped: {} },
        },
        previous_results: { screening: { summary: 'previous success' } },
      };
      return { ok: true, status: 200, json: async () => payload };
    }));
    let observed: ReturnType<typeof useAnalysis> | undefined;
    function Probe() { observed = useAnalysis('1'); return null; }
    root = createRoot(document.createElement('div'));
    await act(async () => root?.render(<Probe />));
    expect(observed?.isPolling).toBe(true);
    expect(observed?.results?.screening?.summary).toBe('current checkpoint');
    expect(observed?.results?.previous_results?.screening?.summary).toBe('previous success');
    expect(observed?.recipe?.recipe.title).toBe('current recipe');
    expect(observed?.synthesis?.problem_sentence).toBe('current synthesis');
    expect(observed?.synthesis?.cost_usd).toBeNull();
    state = terminal;
    await act(async () => { await vi.advanceTimersByTimeAsync(2100); });
    expect(observed?.isRunning).toBe(false);
    expect(observed?.isPolling).toBe(false);
    const count = requests.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(6000); });
    expect(requests).toHaveLength(count);
    if (['recovery_pending', 'needs_reconciliation'].includes(terminal)) {
      await act(async () => { expect(await observed?.startAnalysis()).toBe(false); });
      expect(requests).toHaveLength(count);
    }
  },
);

it('does not offer a restart or an unsupported cancel for an unresolved Rust execution', async () => {
  const start = vi.fn(async () => true);
  let controls: ReturnType<typeof useWorkbenchAnalysisControls> | undefined;
  function Probe() {
    controls = useWorkbenchAnalysisControls({ paperId: '1', paper: {
      id: 1, title: 'synthetic', status: 'completed', authors: null, year: null, journal: null, doi: null,
      domain: 'optics', agent_used: 'synthetic', folder_name: 'one', tags: null, analyzed_at: null,
      notes: null, created_at: null, text_ready: true, visual_ready: false, visual_state: 'partial',
      visual_error: null, artifacts_ready: false,
    }, status: status('needs_reconciliation'), isRunning: false, startAnalysis: start });
    return null;
  }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(controls?.canStartAnalysis).toBe(false);
  expect(await controls?.handleStartAnalysis()).toBe(false);
  expect(start).not.toHaveBeenCalled();
  await expect(controls?.handleCancelAnalysis()).rejects.toThrow('취소 요청을 지원하지');
});
