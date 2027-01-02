// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type { Recipe, SynthesisResult, VisualizationPlan } from '@/lib/api';
import { SynthesisView } from './SynthesisView';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
window.matchMedia = vi.fn().mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() });
afterEach(() => { document.body.innerHTML = ''; });

const synthesis = { equations: [], key_metrics: [], key_parameters: [], result_figures: [] } as unknown as SynthesisResult;
const plan = {
  paper_id: 1, total_count: 1,
  items: [{ id: 3, title: '방법 단계 탐색기', tool: 'html', model_used: 'system', category: 'methodology', block: 'method',
    diagram_type: 'steps', html_code: '<!doctype html><p>steps</p>', status: 'completed' }],
} as unknown as VisualizationPlan;
const flow = {
  nodes: [{ step: 1, title: '나누기', group: '', inputs: ['자료'], outputs: [], source_tag: 'explicit',
    evidence_quote: 'We split the data.', evidence_page: 4, evidence_status: 'verified' }],
  edges: [{ from: 1, to: 2, label: '80%', kind: 'flow' }],
};

async function render(recipe: Record<string, unknown>) {
  const host = document.body.appendChild(document.createElement('div'));
  const jump = vi.fn();
  await act(async () => {
    createRoot(host).render(
      <SynthesisView paperId={1} synthesis={synthesis} visualizations={plan} legacyMermaid={null} deepDive={null}
        figures={[]} recipe={{ paper_id: 1, recipe, model_used: null, created_at: null } as Recipe}
        analysisRunning={false} onOpenFigure={vi.fn()} onOpenRecipe={vi.fn()} onJumpToPage={jump} />,
    );
  });
  return { host, jump };
}

it('shows the map for saved relations and opens the quoted page', async () => {
  const { host, jump } = await render({ title: '방법', steps: ['Split', 'Train'], flow });
  await vi.waitFor(() => expect(host.querySelector('[data-fe-node="step-1"]')).not.toBeNull());
  expect(host.querySelector('iframe')).toBeNull();
  await act(async () => host.querySelector<HTMLButtonElement>('[data-fe-node="step-1"]')!.click());
  expect(host.textContent).toContain('We split the data.');
  await act(async () => host.querySelector<HTMLButtonElement>('.fe-page-btn')!.click());
  expect(jump).toHaveBeenCalledWith(4);
});

it('keeps the step explorer for a recipe without relations', async () => {
  const { host } = await render({ title: '방법', steps: ['Split', 'Train'] });
  expect(host.querySelector('.fe-root')).toBeNull();
  expect(host.querySelector('iframe')).not.toBeNull();
});
