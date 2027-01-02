import { describe, expect, it } from 'vitest';
import type { Recipe } from './api';
import { exportFlowExplorerHtml } from './flowExplorerExport';
import { computeBoardLayout, routeFlowEdges, type RectBox } from './flowExplorerLayout';
import type { FlowBoard } from './flowExplorerTypes';
import { recipeFlowSpec } from './recipeFlow';

const node = (step: number, group = '', extra: object = {}) => ({
  step, title: `단계 이름 ${step}`, group, inputs: [], outputs: [], parameters: [],
  source_tag: 'explicit', evidence_quote: `quote ${step}`, evidence_page: step, evidence_status: 'verified', ...extra,
});
const edge = (from: number, to: number, label = '', kind = 'flow') => ({ from, to, label, kind });
const recipe = (count: number, nodes: object[], edges: object[], extra: object = {}): Recipe => ({
  paper_id: 1, model_used: null, created_at: null,
  recipe: {
    objective: '목표', parameters: [], flow: { nodes, edges }, ...extra,
    steps: Array.from({ length: count }, (_, i) => `${i + 1}. ${i + 1}번째 단계에서 하는 일을 적은 문장`),
  },
});

/** Sample every path and report the cards that it passes through. */
function crossed(board: FlowBoard): string[] {
  const layout = computeBoardLayout(board);
  const boxes: Record<string, RectBox> = Object.fromEntries(layout.nodes.map((n) => [n.node.id, n.rect]));
  return routeFlowEdges(board.edges, boxes).flatMap(({ edge: e, path }) => {
    const points = [...path.matchAll(/(-?[\d.]+),(-?[\d.]+)/g)].map((m) => [Number(m[1]), Number(m[2])]);
    return points.slice(1).flatMap((q, i) => {
      const p = points[i];
      return Object.entries(boxes)
        .filter(([, b]) =>
          Math.max(p[0], q[0]) > b.x + 1 && Math.min(p[0], q[0]) < b.x + b.w - 1 &&
          Math.max(p[1], q[1]) > b.y + 1 && Math.min(p[1], q[1]) < b.y + b.h - 1)
        .map(([id]) => `${e.from}>${e.to} crosses ${id}`);
    });
  });
}

describe('recipeFlowSpec', () => {
  it('needs saved relations', () => {
    expect(recipeFlowSpec(null)).toBeNull();
    expect(recipeFlowSpec(recipe(2, [], []))).toBeNull();
    expect(recipeFlowSpec(recipe(2, [], [edge(1, 9), edge(1, 1)]))).toBeNull();
  });

  it('puts grouped steps in their own map and keeps every relation', () => {
    const spec = recipeFlowSpec(recipe(6, [
      node(1, '데이터'), node(2, '데이터'), node(3, '학습'), node(4, '학습'), node(5, '평가'),
    ], [
      edge(1, 2), edge(2, 3, '학습 80%'), edge(2, 5, '시험 20%'), edge(3, 4), edge(4, 3, '', 'feedback'), edge(4, 5, '모델'),
    ]))!;
    const root = spec.boards.root;
    // A group with one step and a step without a record stay on the first map.
    expect(root.nodes.map((n) => n.id)).toEqual(['group-0', 'group-1', 'step-5', 'step-6']);
    expect(root.edges.map((e) => [e.from, e.to, e.label])).toEqual([
      ['group-0', 'group-1', '학습 80%'], ['group-0', 'step-5', '시험 20%'], ['group-1', 'step-5', '모델'],
    ]);
    expect(root.nodes.map((n) => n.layer)).toEqual([0, 1, 2, 3]);
    expect(spec.boards['group-1'].edges).toMatchObject([
      { from: 'step-3', to: 'step-4', feedback: false }, { from: 'step-4', to: 'step-3', feedback: true, detour: 0 },
    ]);
    expect(spec.boards['group-1'].notes?.[0].bullets).toHaveLength(2);
    expect(spec.details['step-5'].compareTable?.rows.map((r) => r[2])).toEqual(['시험 20%', '모델']);
    expect(spec.details['step-6']).toMatchObject({ status: 'missing', statusLabel: '근거 없음', refs: [] });
  });

  it('links only a page whose quote was found there', () => {
    const spec = recipeFlowSpec(recipe(4, [
      node(1), node(2, '', { evidence_status: 'page_mismatch' }), node(3, '', { evidence_status: 'unverified' }),
      node(4, '', { evidence_status: 'inferred', parameters: ['lr'] }),
    ], [edge(1, 2)], { parameters: [{ name: 'lr', value: '0.1', unit: '', source_tag: 'inferred' }] }))!;
    expect([1, 2, 3, 4].map((s) => spec.details[`step-${s}`].refs[0].page)).toEqual([1, undefined, undefined, undefined]);
    expect([1, 2, 3, 4].map((s) => spec.details[`step-${s}`].status)).toEqual(['reported', 'derived', 'missing', 'inferred']);
    expect(spec.details['step-4'].rows).toEqual([{ label: 'lr', value: '0.1 (추론값)' }]);
  });

  it('draws no line through a card, also with cycles, skips and crossings', () => {
    let seed = 7;
    const random = (n: number) => (seed = (seed * 48271) % 2147483647) % n;
    for (let round = 0; round < 200; round++) {
      const count = 2 + random(18);
      const top = Math.min(count, 16);
      const nodes = Array.from({ length: top }, (_, i) => node(i + 1, ['', 'A', 'B', 'C'][random(4)]));
      const edges = Array.from({ length: 1 + random(24) }, () =>
        edge(1 + random(top), 1 + random(top), random(2) ? '전달' : '', random(5) ? 'flow' : 'feedback'));
      const spec = recipeFlowSpec(recipe(count, nodes, edges));
      if (!spec) continue;
      expect(Object.keys(spec.details)).toHaveLength(top);
      for (const board of Object.values(spec.boards)) {
        expect(crossed(board), `round ${round}`).toEqual([]);
        for (const n of board.nodes) expect(spec.boards[n.targetBoardId ?? ''] ?? spec.details[n.id]).toBeDefined();
      }
    }
  });

  it('exports an offline file that holds the same map', () => {
    const html = exportFlowExplorerHtml(recipeFlowSpec(recipe(3, [], [edge(1, 2), edge(3, 1, '', 'feedback')]))!);
    expect(html).not.toMatch(/https?:\/\//i);
    expect(html).toContain('"detour":0');
  });
});
