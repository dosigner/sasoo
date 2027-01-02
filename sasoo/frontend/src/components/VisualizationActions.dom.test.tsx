// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { VisualizationItem, VisualizationPlan } from '@/lib/api';

const api = vi.hoisted(() => ({
  regenerateVisualization: vi.fn(),
  reportHtmlCheck: vi.fn(),
  repairMermaid: vi.fn(),
}));
vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<object>()), ...api }));

const { useVisualizationActions } = await import('./VisualizationGallery');

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

const item = (title: string): VisualizationItem => ({
  id: 1, title, tool: 'html', diagram_type: 'interactive', description: '', category: '',
  mermaid_code: null, image_url: null, image_path: null, html_code: title, status: 'completed',
  error_message: null, block: null,
});
const plan = (runId: number, title: string, runToken: string | null = null): VisualizationPlan => ({
  paper_id: 7, items: [item(title)], total_count: 1, model_used: 'm', planned_at: null, run_id: runId,
  run_token: runToken,
});

let actions: ReturnType<typeof useVisualizationActions>;
function Probe({ visualizations, interactive }: { visualizations: VisualizationPlan; interactive: boolean }) {
  actions = useVisualizationActions(visualizations, interactive ? 'interactive' : 'legacy');
  const shown = visualizations.items.map((it) => actions.itemOverrides[it.id] ?? it);
  return <p data-title>{shown[0].title}</p>;
}

function render(p: VisualizationPlan, interactive = false) {
  const container = document.createElement('div');
  root ??= createRoot(container);
  act(() => root!.render(<Probe visualizations={p} interactive={interactive} />));
  return container;
}

it('shows the new run after regenerate then reanalysis of the same paper', async () => {
  api.regenerateVisualization.mockResolvedValue(item('regenerated old plan'));
  const container = render(plan(10, 'old plan'));

  await act(() => actions.handleRegenerate(7, 1));
  expect(container.textContent).toBe('regenerated old plan');
  expect(api.regenerateVisualization).toHaveBeenCalledWith(7, 1, 10, null);

  render(plan(11, 'new backend plan'));
  expect(container.textContent).toBe('new backend plan');
});

it('drops a regeneration that finishes after a new run arrived', async () => {
  let finish: (value: VisualizationItem) => void = () => {};
  api.regenerateVisualization.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
  const container = render(plan(10, 'old plan'));

  let pending: Promise<void> = Promise.resolve();
  act(() => { pending = actions.handleRegenerate(7, 1); });
  expect(actions.regeneratingIds[1]).toBe(true);
  render(plan(11, 'new backend plan'));
  expect(actions.regeneratingIds[1]).toBeFalsy();
  await act(async () => { finish(item('late old result')); await pending; });

  expect(container.textContent).toBe('new backend plan');
  expect(actions.regenerateErrors[1]).toBeFalsy();
});

it('treats a reanalysis that reuses the same row as a new run', async () => {
  api.regenerateVisualization.mockResolvedValue(item('regenerated old plan'));
  const container = render(plan(10, 'old plan', 'token-a'));
  await act(() => actions.handleRegenerate(7, 1));
  expect(api.regenerateVisualization).toHaveBeenCalledWith(7, 1, 10, 'token-a');
  expect(container.textContent).toBe('regenerated old plan');

  render(plan(10, 'reanalysed plan', 'token-b'));
  expect(container.textContent).toBe('reanalysed plan');
});


it('reports a Rust HTML check once using the execution token and the exact content digest', async () => {
  const p = { ...plan(1, 'abc', 'run'), run_id: null, can_edit_html: true };
  render(p, true);
  const check = { status: 'passed' as const, issues: [], probed: 1 };
  await actions.handleHtmlCheck(7, p.items[0], check);
  await actions.handleHtmlCheck(7, p.items[0], check);
  expect(api.reportHtmlCheck).toHaveBeenCalledTimes(1);
  expect(api.reportHtmlCheck).toHaveBeenCalledWith(7, 1, {
    run_id: null, run_token: 'run', status: 'passed', issues: [],
    html_sha256: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
  });
});

it('requires the matching Rust role and consent before calling paid visualization endpoints', async () => {
  const diagram = { ...item('A'), tool: 'mermaid' as const, mermaid_code: 'A' };
  const p = { ...plan(1, 'A', 'run'), run_id: null, items: [diagram], can_generate_image: true };
  const confirm = vi.fn().mockReturnValue(false);
  vi.stubGlobal('confirm', confirm);
  render(p, true);
  expect(actions.canRegenerate(diagram)).toBe(false);
  expect(actions.canRegenerate({ ...diagram, tool: 'paperbanana' })).toBe(true);
  await actions.handleRegenerate(7, 1);
  expect(confirm).not.toHaveBeenCalled();
  render({ ...p, can_regenerate: true }, true);
  await actions.handleRegenerate(7, 1);
  await actions.makeRepairHandler(7, 1)('A', 'bad');
  expect(api.regenerateVisualization).not.toHaveBeenCalled();
  expect(api.repairMermaid).not.toHaveBeenCalled();
  confirm.mockReturnValue(true);
  api.regenerateVisualization.mockResolvedValue(diagram);
  api.repairMermaid.mockResolvedValue({ mermaid_code: 'B' });
  await act(() => actions.handleRegenerate(7, 1));
  await act(async () => { await actions.makeRepairHandler(7, 1)('A', 'bad', 'A\n'); });
  expect(api.regenerateVisualization).toHaveBeenCalledWith(7, 1, null, 'run');
  expect(api.repairMermaid).toHaveBeenCalledWith(7, expect.objectContaining({ run_token: 'run', viz_id: 1, mermaid_code: 'A\n' }));
  expect(actions.itemOverrides[1].mermaid_code).toBe('B');
});

it('offers PaperBanana only to an approved image role and refreshes after one confirmed request', async () => {
  const { SynthesisView } = await import('./synthesis/SynthesisView');
  const confirm = vi.fn().mockReturnValue(false);
  const fetch = vi.fn().mockResolvedValue({ ok: true, status: 200, json: async () => ({ id: 2, tool: 'paperbanana' }) });
  vi.stubGlobal('fetch', fetch);
  vi.stubGlobal('confirm', confirm);
  const refresh = vi.fn().mockResolvedValue(undefined);
  const container = document.createElement('div');
  root = createRoot(container);
  const show = (enabled: boolean, keyMissing = false) => act(() => root!.render(
    <SynthesisView paperId={7} synthesis={null} legacyMermaid={null} recipe={null} figures={[]} deepDive={null}
      generationSupported={false} interactiveSupported analysisRunning={false}
      visualizations={{ ...plan(1, 'A', 'run'), items: [], can_generate_image: enabled, image_key_missing: keyMissing }}
      onOpenFigure={vi.fn()} onOpenRecipe={vi.fn()} onRefreshSynthesis={refresh} />,
  ));
  show(false);
  expect(container.textContent).not.toContain('PaperBanana');
  expect(container.textContent).not.toContain('OpenAI 또는 Google API 키');
  show(false, true);
  expect(container.textContent).not.toContain('PaperBanana');
  expect(container.textContent).toContain('OpenAI 또는 Google API 키를 등록해야 도해를 생성할 수 있어요.');
  show(true);
  const button = Array.from(container.querySelectorAll('button')).find((b) => b.textContent?.includes('PaperBanana'))!;
  await act(async () => button.click());
  expect(fetch).not.toHaveBeenCalled();
  confirm.mockReturnValue(true);
  await act(async () => button.click());
  expect(fetch).toHaveBeenCalledTimes(1);
  expect(fetch.mock.calls[0][0]).toBe('/api/analysis/7/paperbanana');
  expect(JSON.parse(fetch.mock.calls[0][1].body)).toMatchObject({ run_token: 'run', language: 'ko' });
  expect(refresh).toHaveBeenCalledTimes(1);
});

it('omits the 결과 section when there are no matched result figures or result diagrams, and shows it when matched', async () => {
  const { SynthesisView } = await import('./synthesis/SynthesisView');
  const container = document.createElement('div');
  root = createRoot(container);
  const synthesis = {
    paper_id: 7,
    problem_sentence: '문제 문장',
    method_sentence: '방법 문장',
    key_metrics: [],
    equations: [],
    result_figures: [],
    key_parameters: [],
    equation_count: 0,
    dropped: {},
    model_used: null,
    cost_usd: null,
    created_at: null,
  };
  await act(async () => root!.render(
    <SynthesisView
      paperId={7}
      synthesis={synthesis}
      visualizations={{ ...plan(1, 'A', 'run'), items: [] }}
      legacyMermaid={null}
      deepDive={null}
      figures={[]}
      recipe={null}
      analysisRunning={false}
      onOpenFigure={vi.fn()}
      onOpenRecipe={vi.fn()}
    />,
  ));
  expect([...container.querySelectorAll('h3')].map((h) => h.textContent)).not.toContain('결과');

  await act(async () => root!.render(
    <SynthesisView
      paperId={7}
      synthesis={{ ...synthesis, result_figures: [{ figure_num: 'Fig. 1', interpretation: '핵심 결과' }] }}
      visualizations={{ ...plan(1, 'A', 'run'), items: [] }}
      legacyMermaid={null}
      deepDive={null}
      figures={[{ id: 1, paper_id: 7, figure_num: 'Fig. 1', caption: 'Cap', file_path: 'figures/fig1.png', page_number: 1, quality: 'high', ai_analysis: null, detailed_explanation: null }]}
      recipe={null}
      analysisRunning={false}
      onOpenFigure={vi.fn()}
      onOpenRecipe={vi.fn()}
    />,
  ));
  expect([...container.querySelectorAll('h3')].map((h) => h.textContent)).toContain('결과');
});
