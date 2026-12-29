// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type { AnalysisStatus } from '@/lib/api';
import { S } from '@/lib/strings';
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
      const snapshot = { ...status(state), execution_id: 'fixture-run',
        analysis_core_status: state === 'completed' ? 'completed' : 'incomplete' };
      const payload = url.endsWith('/status') ? snapshot : {
        paper_id: 1, status: snapshot, screening: { summary: 'old top-level result' },
        current_results: {
          screening: { summary: 'current checkpoint' }, recipe: { title: 'current recipe' },
          deep_dive: null, citation: null, visual: null,
          visualization: { total_count: 1, items: [{ id: 1, tool: 'mermaid', title: 'current flowchart' }] },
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
    expect(observed?.visualizations).toBeNull();
    state = terminal;
    await act(async () => { await vi.advanceTimersByTimeAsync(2100); });
    expect(observed?.isRunning).toBe(false);
    if (terminal === 'completed') {
      expect(observed?.visualizations?.run_token).toBe('fixture-run');
      expect(observed?.visualizations?.items[0].title).toBe('current flowchart');
    } else {
      expect(observed?.visualizations).toBeNull();
    }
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

it('does not restart an unresolved Rust execution or cancel without its execution ID', async () => {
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
  await expect(controls?.handleCancelAnalysis()).rejects.toThrow('취소할 실행 ID를 확인할 수 없어요');
});

it('sends the observed Rust execution ID and waits for terminal status', async () => {
  const executionId = '8920e243-103d-4d66-96e2-98012aae20b5';
  const send = vi.fn(async (_url: string, _init: RequestInit) => ({
    ok: true, status: 200, json: async () => ({ paper_id: 1, execution_id: executionId, runtime_state: 'cancelling', cancel_requested: true }),
  }));
  vi.stubGlobal('fetch', send);
  let current = { ...status('running'), execution_id: executionId };
  let controls: ReturnType<typeof useWorkbenchAnalysisControls> | undefined;
  function Probe() {
    controls = useWorkbenchAnalysisControls({ paperId: '1', paper: {
      id: 1, title: 'synthetic', status: 'analyzing', authors: null, year: null, journal: null, doi: null,
      domain: 'optics', agent_used: 'synthetic', folder_name: 'one', tags: null, analyzed_at: null,
      notes: null, created_at: null, text_ready: true, visual_ready: false, visual_state: 'partial',
      visual_error: null, artifacts_ready: false,
    }, status: current, isRunning: true, startAnalysis: async () => false });
    return null;
  }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  await act(async () => { await controls?.handleCancelAnalysis(); });
  expect(send).toHaveBeenCalledWith('/api/analysis/1/cancel', expect.objectContaining({
    method: 'POST', body: JSON.stringify({ execution_id: executionId }),
  }));
  expect(controls?.cancelPending).toBe(true);
  expect(controls?.terminalState).toBeNull();
  current = { ...current, runtime_state: 'cancelled' };
  await act(async () => root?.render(<Probe />));
  expect(controls?.cancelPending).toBe(false);
});

it('does not return to Cancelling when the HTTP response arrives after terminal polling', async () => {
  const executionId = '8920e243-103d-4d66-96e2-98012aae20b5';
  let resolveResponse!: (value: { ok: boolean; status: number; json: () => Promise<unknown> }) => void;
  vi.stubGlobal('fetch', vi.fn(() => new Promise((resolve) => { resolveResponse = resolve; })));
  let current = { ...status('running'), execution_id: executionId };
  let controls: ReturnType<typeof useWorkbenchAnalysisControls> | undefined;
  function Probe() {
    controls = useWorkbenchAnalysisControls({ paperId: '1', paper: {
      id: 1, title: 'synthetic', status: 'analyzing', authors: null, year: null, journal: null, doi: null,
      domain: 'optics', agent_used: 'synthetic', folder_name: 'one', tags: null, analyzed_at: null,
      notes: null, created_at: null, text_ready: true, visual_ready: false, visual_state: 'partial',
      visual_error: null, artifacts_ready: false,
    }, status: current, isRunning: true, startAnalysis: async () => false });
    return null;
  }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  let cancel!: Promise<void>;
  await act(async () => { cancel = controls!.handleCancelAnalysis(); await Promise.resolve(); });
  expect(controls?.cancelPending).toBe(true);
  current = { ...current, runtime_state: 'cancelled' };
  await act(async () => root?.render(<Probe />));
  expect(controls?.cancelPending).toBe(false);
  await act(async () => {
    resolveResponse({ ok: true, status: 200, json: async () => ({ runtime_state: 'cancelling' }) });
    await cancel;
  });
  expect(controls?.cancelPending).toBe(false);
});

it('retries only the selected failed stage and keeps the original diagram token', async () => {
  const requests: RequestInit[] = [];
  const observedId = '8920e243-103d-4d66-96e2-98012aae20b5';
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit) => {
    const snapshot = { ...status('partial'), execution_id: requests.length ? 'retry-run' : observedId,
      retryable_stage: requests.length ? null : 'recipe', visualization_execution_id: 'saved-diagram-run' };
    if (url.endsWith('/run')) requests.push(init);
    const payload = url.endsWith('/results') ? {
      paper_id: 1, status: snapshot, current_results: {
        visualization: { total_count: 1, items: [{ id: 1, tool: 'mermaid', title: 'preserved' }] },
      },
    } : snapshot;
    return { ok: true, status: 200, json: async () => payload };
  }));
  let analysis!: ReturnType<typeof useAnalysis>;
  function Probe() { analysis = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(await analysis.retryStage('screening')).toBe(false);
  await act(async () => { expect(await analysis.retryStage('recipe')).toBe(true); });
  expect(requests).toHaveLength(1);
  expect(JSON.parse(requests[0].body as string)).toEqual({ stage: 'recipe', execution_id: observedId });
  expect(analysis.visualizations?.run_token).toBe('saved-diagram-run');
  expect(analysis.status?.execution_id).toBe('retry-run');
});

it('loads saved Rust edits only for the active visualization run and falls back to Mermaid for an empty plan', async () => {
  const snapshot = { ...status('completed'), execution_id: 'current', interactive_supported: true,
    analysis_core_status: 'completed', visualization_execution_id: 'source-run' };
  const flowchart = { id: 1, tool: 'mermaid', title: 'snapshot' };
  const saved = { paper_id: 1, run_token: 'stale', items: [{ ...flowchart, title: 'edited' }] };
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const payload = url.endsWith('/status') ? snapshot
      : url.endsWith('/visualizations') ? saved
      : url.endsWith('/mermaid') ? { paper_id: 1, run_token: 'source-run', mermaid_code: 'flowchart TD' }
      : { paper_id: 1, status: snapshot, current_results: { visualization: { items: [flowchart] } } };
    return { ok: true, status: 200, json: async () => payload };
  }));
  let analysis!: ReturnType<typeof useAnalysis>;
  function Probe() { analysis = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(analysis.visualizations?.items[0].title).toBe('snapshot');
  saved.run_token = 'source-run';
  await act(() => analysis.refreshSynthesis());
  expect(analysis.visualizations?.items[0].title).toBe('edited');
  saved.items = [];
  await act(() => analysis.refreshSynthesis());
  expect(analysis.mermaid?.mermaid_code).toBe('flowchart TD');
});

it('preserves pending status and reports approval error when /run returns 402', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  const pending: AnalysisStatus = {
    ...status('pending'),
    execution_id: null,
    overall_status: 'pending',
    progress_pct: 0,
    phases: status('pending').phases.map((phase) => ({ ...phase, status: 'pending' })),
  };
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (url.endsWith('/run') && init?.method === 'POST') {
      return {
        ok: false,
        status: 402,
        json: async () => ({ detail: 'No offline provider cassette is available for this PDF' }),
      };
    }
    const payload = url.endsWith('/status') ? pending : { paper_id: 1, status: pending, current_results: {} };
    return { ok: true, status: 200, json: async () => payload };
  }));
  let analysis!: ReturnType<typeof useAnalysis>;
  function Probe() { analysis = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(analysis.status?.runtime_state).toBe('pending');
  expect(analysis.statusLoadFailed).toBe(false);

  let started = true;
  await act(async () => { started = await analysis.startAnalysis(); });
  expect(started).toBe(false);
  expect(analysis.status?.runtime_state).toBe('pending');
  expect(analysis.statusLoadFailed).toBe(false);
  expect(analysis.isRunning).toBe(false);
  expect(analysis.error).toBe(S.error.analysisApprovalRequired);
  expect(analysis.getLastStartError()).toBe(S.error.analysisApprovalRequired);
  warn.mockRestore();
});

it('preserves completed results, recipe, synthesis, and visualizations when re-analyze /run returns 402', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  const completed: AnalysisStatus = {
    ...status('completed'),
    execution_id: 'fixture-run',
    overall_status: 'completed',
    analysis_core_status: 'completed',
    progress_pct: 100,
  };
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (url.endsWith('/run') && init?.method === 'POST') {
      return {
        ok: false,
        status: 402,
        json: async () => ({ detail: 'Budget blocked' }),
      };
    }
    const payload = url.endsWith('/status') ? completed : {
      paper_id: 1,
      status: completed,
      current_results: {
        screening: { summary: 'current checkpoint' },
        recipe: { title: 'current recipe' },
        deep_dive: null,
        citation: null,
        visual: null,
        visualization: { total_count: 1, items: [{ id: 1, tool: 'mermaid', title: 'current flowchart' }] },
        synthesis: {
          problem_sentence: 'current synthesis',
          method_sentence: 'method',
          key_metrics: [],
          equations: [],
          result_figures: [],
          key_parameters: [],
          equation_count: 0,
          dropped: {},
        },
      },
    };
    return { ok: true, status: 200, json: async () => payload };
  }));
  let analysis!: ReturnType<typeof useAnalysis>;
  function Probe() { analysis = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(analysis.results?.screening?.summary).toBe('current checkpoint');
  expect(analysis.recipe?.recipe.title).toBe('current recipe');
  expect(analysis.synthesis?.problem_sentence).toBe('current synthesis');
  expect(analysis.visualizations?.items[0].title).toBe('current flowchart');

  let started = true;
  await act(async () => { started = await analysis.startAnalysis(); });
  expect(started).toBe(false);
  expect(analysis.status?.runtime_state).toBe('completed');
  expect(analysis.statusLoadFailed).toBe(false);
  expect(analysis.isRunning).toBe(false);
  expect(analysis.results?.screening?.summary).toBe('current checkpoint');
  expect(analysis.recipe?.recipe.title).toBe('current recipe');
  expect(analysis.synthesis?.problem_sentence).toBe('current synthesis');
  expect(analysis.visualizations?.items[0].title).toBe('current flowchart');
  expect(analysis.error).toBe(S.error.analysisApprovalRequired);
  expect(analysis.getLastStartError()).toBe(S.error.analysisApprovalRequired);
  warn.mockRestore();
});

it('keeps statusLoadFailed false and surfaces server detail when /run returns 400 on a 404 paper', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (url.endsWith('/run') && init?.method === 'POST') {
      return {
        ok: false,
        status: 400,
        json: async () => ({ detail: 'Credential unavailable' }),
      };
    }
    return {
      ok: false,
      status: 404,
      json: async () => ({ detail: 'No analysis found' }),
    };
  }));
  let analysis!: ReturnType<typeof useAnalysis>;
  function Probe() { analysis = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(analysis.status).toBeNull();
  expect(analysis.statusLoadFailed).toBe(false);

  let started = true;
  await act(async () => { started = await analysis.startAnalysis(); });
  expect(started).toBe(false);
  expect(analysis.status).toBeNull();
  expect(analysis.statusLoadFailed).toBe(false);
  expect(analysis.isRunning).toBe(false);
  expect(analysis.error).toBe('Credential unavailable');
  expect(analysis.getLastStartError()).toBe('Credential unavailable');
  warn.mockRestore();
});

it('sets statusLoadFailed on 503 status error and clears it after refresh succeeds', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  let failStatus = true;
  const pending: AnalysisStatus = {
    ...status('pending'),
    execution_id: null,
    overall_status: 'pending',
    progress_pct: 0,
  };
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    if (url.endsWith('/status') && failStatus) {
      return {
        ok: false,
        status: 503,
        json: async () => ({ detail: 'Storage busy' }),
      };
    }
    const payload = url.endsWith('/status') ? pending : { paper_id: 1, status: pending, current_results: {} };
    return { ok: true, status: 200, json: async () => payload };
  }));
  let analysis!: ReturnType<typeof useAnalysis>;
  function Probe() { analysis = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(analysis.status).toBeNull();
  expect(analysis.statusLoadFailed).toBe(true);
  expect(analysis.error).toBe(S.error.loadAnalysisFailed);

  failStatus = false;
  await act(async () => { await analysis.refresh(); });
  expect(analysis.status?.runtime_state).toBe('pending');
  expect(analysis.statusLoadFailed).toBe(false);
  expect(analysis.error).toBeNull();
  warn.mockRestore();
});

it('keeps error null when core analysis completed and only visualization is missing', async () => {
  const snapshot: AnalysisStatus = {
    ...status('completed'),
    execution_id: 'fixture-run',
    overall_status: 'error',
    analysis_core_status: 'completed',
    progress_pct: 100,
    completion_checks: [
      {
        stage: 'screening',
        label: 'Screening',
        status: 'completed',
        reason: 'ok',
        required: [],
        result_id: 1,
      },
      {
        stage: 'visualization',
        label: 'Visualization',
        status: 'missing',
        reason: '저장된 산출물이 없습니다.',
        required: [],
        result_id: null,
      },
    ],
  };
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const payload = url.endsWith('/status') ? snapshot : { paper_id: 1, status: snapshot, current_results: {} };
    return { ok: true, status: 200, json: async () => payload };
  }));
  let observed: ReturnType<typeof useAnalysis> | undefined;
  function Probe() { observed = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  await act(async () => { await observed?.refresh(); });
  expect(observed?.status?.overall_status).toBe('error');
  expect(observed?.error).toBeNull();
});

it('still surfaces the exact error message for a failed phase or incomplete core check', async () => {
  let snapshot: AnalysisStatus = {
    ...status('failed'),
    execution_id: 'fixture-run',
    overall_status: 'error',
    analysis_core_status: 'completed',
    progress_pct: 60,
    phases: status('failed').phases.map((phase) =>
      phase.phase === 'deep_dive'
        ? { ...phase, status: 'error', error_message: '심층 분석 단계 오류' }
        : phase,
    ),
    completion_checks: [
      {
        stage: 'visualization',
        label: 'Visualization',
        status: 'missing',
        reason: '저장된 산출물이 없습니다.',
        required: [],
        result_id: null,
      },
    ],
  };
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const payload = url.endsWith('/status') ? snapshot : { paper_id: 1, status: snapshot, current_results: {} };
    return { ok: true, status: 200, json: async () => payload };
  }));
  let observed: ReturnType<typeof useAnalysis> | undefined;
  function Probe() { observed = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  await act(async () => { await observed?.refresh(); });
  expect(observed?.error).toBe('심층 분석 단계 오류');

  snapshot = {
    ...status('partial'),
    execution_id: 'fixture-run',
    overall_status: 'error',
    analysis_core_status: 'incomplete',
    progress_pct: 80,
    completion_checks: [
      {
        stage: 'synthesis',
        label: 'Synthesis',
        status: 'missing',
        reason: '핵심 요약 산출물이 없습니다.',
        required: [],
        result_id: null,
      },
    ],
  };
  await act(async () => { await observed?.refresh(); });
  expect(observed?.error).toBe('핵심 요약 산출물이 없습니다.');
});

it('loads legacy Python visualizations read-only before any Rust execution', async () => {
  const legacyStatus: AnalysisStatus = {
    ...status('pending'),
    validation_state: 'legacy_unverified',
    execution_id: undefined,
  };
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    if (url.endsWith('/status')) {
      return { ok: true, status: 200, json: async () => legacyStatus };
    }
    if (url.endsWith('/results')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          paper_id: 1,
          status: legacyStatus,
          current_results: {
            visualization: { total_count: 1, items: [{ id: 1, tool: 'mermaid', title: 'legacy diagram' }] },
          },
        }),
      };
    }
    if (url.endsWith('/visualizations')) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          paper_id: 1,
          total_count: 1,
          items: [{ id: 1, tool: 'mermaid', title: 'legacy diagram', mermaid_code: 'graph TD; A-->B;' }],
          model_used: 'legacy',
          planned_at: null,
          can_edit_html: false,
          can_regenerate: false,
          can_generate_image: false,
        }),
      };
    }
    throw new Error(`Unexpected API: ${url}`);
  }));
  let observed: ReturnType<typeof useAnalysis> | undefined;
  function Probe() { observed = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(observed?.visualizations?.items[0].title).toBe('legacy diagram');
  expect(observed?.visualizations?.can_edit_html).toBe(false);
});

it('reads saved figures and tables again after a new Rust run finishes', async () => {
  vi.useFakeTimers();
  let execution = 'first-run';
  let state = 'completed';
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const snapshot = { ...status(state), execution_id: execution, saved_visuals_supported: true };
    const assets = { total: 0, visual_state: 'partial', visual_error: null, artifacts_ready: false };
    const payload = url.endsWith('/status') ? snapshot
      : url.endsWith('/figures') ? { ...assets, figures: [], visual_error: execution }
      : url.endsWith('/tables') ? { ...assets, tables: [], visual_error: execution }
      : url.endsWith('/run') ? { paper_id: 1 }
      : { paper_id: 1, status: snapshot, current_results: {} };
    return { ok: true, status: 200, json: async () => payload };
  }));
  let observed: ReturnType<typeof useAnalysis> | undefined;
  function Probe() { observed = useAnalysis('1'); return null; }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(observed?.figures?.visual_error).toBe('first-run');

  execution = 'second-run';
  state = 'running';
  await act(async () => { await observed?.startAnalysis(); });
  state = 'completed';
  await act(async () => { await vi.advanceTimersByTimeAsync(2100); });
  expect(observed?.figures?.visual_error).toBe('second-run');
  expect(observed?.tables?.visual_error).toBe('second-run');
});
