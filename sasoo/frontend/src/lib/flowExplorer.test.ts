import { describe, expect, it } from 'vitest';
import { computeBoardLayout, routeFlowEdges, type RectBox } from './flowExplorerLayout';
import { exportFlowExplorerHtml } from './flowExplorerExport';
import { renderFlowRichText } from './flowMath';
import { SAMPLE_FLOW_MATCHING_SPEC } from './flowExplorerSample';

function intersects(a: RectBox, b: RectBox): boolean {
  return (
    a.x < b.x + b.w - 1 &&
    b.x < a.x + a.w - 1 &&
    a.y < b.y + b.h - 1 &&
    b.y < a.y + a.h - 1
  );
}

describe('FlowExplorer sample spec & layout engine', () => {
  it('maintains referential integrity across all boards, details, and cross-links', () => {
    const spec = SAMPLE_FLOW_MATCHING_SPEC;
    expect(spec.boards[spec.rootBoardId]).toBeDefined();
    if (spec.foundationsBoardId) {
      expect(spec.boards[spec.foundationsBoardId]).toBeDefined();
    }

    for (const [boardId, board] of Object.entries(spec.boards)) {
      expect(board.id).toBe(boardId);
      if (board.parentId) {
        expect(spec.boards[board.parentId]).toBeDefined();
      }
      const nodeIds = new Set(board.nodes.map((n) => n.id));
      for (const node of board.nodes) {
        if (node.targetBoardId) {
          expect(spec.boards[node.targetBoardId]).toBeDefined();
        } else {
          expect(spec.details[node.id]).toBeDefined();
        }
      }
      for (const edge of board.edges) {
        expect(nodeIds.has(edge.from)).toBe(true);
        expect(nodeIds.has(edge.to)).toBe(true);
      }
    }

    for (const [detailId, detail] of Object.entries(spec.details)) {
      expect(detail.id).toBe(detailId);
      expect(spec.boards[detail.parentBoardId]).toBeDefined();
      for (const pre of detail.prerequisites ?? []) {
        expect(spec.details[pre] ?? spec.boards[pre]).toBeDefined();
      }
      for (const used of detail.usedIn ?? []) {
        expect(spec.details[used] ?? spec.boards[used]).toBeDefined();
      }
    }
  });

  it('produces non-overlapping nodes, sections, and notes on every board', () => {
    for (const board of Object.values(SAMPLE_FLOW_MATCHING_SPEC.boards)) {
      const layout = computeBoardLayout(board);
      expect(layout.width).toBeGreaterThan(400);
      expect(layout.height).toBeGreaterThan(300);

      for (let i = 0; i < layout.nodes.length; i++) {
        for (let j = i + 1; j < layout.nodes.length; j++) {
          expect(
            intersects(layout.nodes[i].rect, layout.nodes[j].rect),
            `node overlap on ${board.id}: ${layout.nodes[i].node.id} vs ${layout.nodes[j].node.id}`,
          ).toBe(false);
        }
      }

      for (let i = 0; i < layout.sections.length; i++) {
        for (let j = i + 1; j < layout.sections.length; j++) {
          expect(
            intersects(layout.sections[i].rect, layout.sections[j].rect),
            `section overlap on ${board.id}: ${layout.sections[i].id} vs ${layout.sections[j].id}`,
          ).toBe(false);
        }
      }

      const allNotes = [...layout.traceNotes, ...layout.notes];
      for (let i = 0; i < allNotes.length; i++) {
        for (let j = i + 1; j < allNotes.length; j++) {
          expect(
            intersects(allNotes[i].rect, allNotes[j].rect),
            `note overlap on ${board.id}: ${allNotes[i].note.id} vs ${allNotes[j].note.id}`,
          ).toBe(false);
        }
      }

      const boxes: Record<string, RectBox> = {};
      for (const pn of layout.nodes) boxes[pn.node.id] = pn.rect;
      const routed = routeFlowEdges(board.edges, boxes);
      expect(routed).toHaveLength(board.edges.length);
      for (const edge of routed) {
        expect(edge.path.startsWith('M')).toBe(true);
        expect(edge.path).not.toContain('NaN');
        expect(edge.path).not.toContain('Infinity');
      }
    }
  });

  it('exports a self-contained offline HTML file with strict CSP, native MathML, and valid JS', () => {
    const hostileSpec = structuredClone(SAMPLE_FLOW_MATCHING_SPEC);
    hostileSpec.paperTitle = 'Paper </script><script>alert(1)</script>';
    const html = exportFlowExplorerHtml(hostileSpec);

    expect(html).toContain('<!doctype html>');
    expect(html).toContain("default-src 'none'");
    // No external network resource URLs (XML MathML namespace xmlns="http://www.w3.org/1998/Math/MathML" is not a fetch)
    expect(html).not.toMatch(/(?:src|href)\s*=\s*["']?\s*https?:\/\/|url\s*\(\s*["']?\s*https?:\/\//i);
    expect(html).not.toContain('</script><script>alert(1)');
    expect(html).not.toContain('<script>alert(1)');
    // Pre-rendered native MathML is embedded in exported spec payload
    expect(html).toContain('math xmlns');

    // Verify the standalone runtime JS parses cleanly
    const scriptMatches = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)];
    expect(scriptMatches.length).toBe(1);
    const runtimeJs = scriptMatches[0][1];
    expect(() => new Function(runtimeJs)).not.toThrow();
  });

  it('renders inline LaTeX to KaTeX HTML and MathML while escaping non-math text', () => {
    const katexOut = renderFlowRichText('식 $u_t = \\frac{\\sigma\'_t}{\\sigma_t}$ <b>unsafe</b>', 'katex');
    expect(katexOut).toContain('class="katex"');
    expect(katexOut).toContain('&lt;b&gt;unsafe&lt;/b&gt;');
    expect(katexOut).not.toContain('<b>unsafe</b>');

    const mathmlOut = renderFlowRichText('$x_0 \\sim \\mathcal{N}(0, I)$', 'mathml');
    expect(mathmlOut).toContain('<math');
    expect(mathmlOut).not.toContain('$x_0');
  });
});
