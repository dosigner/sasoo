/**
 * Editorial Flowchart / Architecture / State Machine / ER SVG renderer
 * implementing cathrynlavery/diagram-design v2.6:
 * - Strict 4px structural grid
 * - Zero shadows, 1px hairline borders, rx=6 nodes / rx=8 zones / rx=2 tags
 * - Max 1–2 focal (accent) nodes per diagram
 * - Arrows painted before boxes; orthogonal rounded elbows (r=8) only — zero diagonals
 * - Shared-edge port fanning (>=12px separation), outer loop lanes, obstacle clearance
 * - Opaque paper-fill label masks with 6–10px visible gap from connector strokes
 * - Korean/CJK per-character width budget + automatic register switch
 * - Accessible SVG contract (<title> first, <desc>, role="img", aria-labelledby)
 */

import type { IrDiagram, IrEdge, IrNode } from './mermaidIr';
import {
  ceil4,
  containsCjkOrHangul,
  EDITORIAL_FONTS,
  escapeXml,
  measureTextWidth,
  slugifyId,
  snap4,
  wrapLabelLines,
  type EditorialPalette,
} from './tokens';

export interface RenderedSvg {
  svg: string;
  width: number;
  height: number;
  eyebrow: string;
  nodeCount: number;
  edgeCount: number;
  focalCount: number;
}

type NodeRole =
  | 'focal'
  | 'process'
  | 'decision'
  | 'store'
  | 'input'
  | 'optional'
  | 'state'
  | 'start-dot'
  | 'end-dot'
  | 'entity';

interface LayoutNode {
  node: IrNode;
  role: NodeRole;
  rank: number;
  order: number;
  lines: string[];
  tag: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

interface ZoneBox {
  id: string;
  label: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

type Side = 'top' | 'bottom' | 'left' | 'right';

interface Point {
  x: number;
  y: number;
}

interface RoutedEdge {
  edge: IrEdge;
  points: Point[];
  isAccent: boolean;
  isLink: boolean;
  isDashed: boolean;
  isBackEdge: boolean;
  label: string;
}

function classifyNodes(diagram: IrDiagram): Map<string, NodeRole> {
  const roles = new Map<string, NodeRole>();
  const leaves = diagram.nodes.filter((n) => !n.container);

  // Pick at most 1–2 focal nodes based on semantic hints, thick arrows, or central hub.
  const focalCap = leaves.length >= 6 ? 2 : leaves.length >= 3 ? 1 : 0;
  const thickTargets = new Set(
    diagram.edges.filter((e) => e.style === 'thick').map((e) => e.target),
  );
  const scoredFocal = leaves
    .filter((n) => n.shape !== 'start' && n.shape !== 'end' && n.shape !== 'rhombus')
    .map((n) => {
      let score = 0;
      const hint = (n.semanticHint ?? '').toLowerCase();
      if (hint === 'result' || hint === 'focal' || hint === 'highlight') score += 60;
      if (n.shape === 'circle' && diagram.kind === 'flowchart') score += 45;
      if (thickTargets.has(n.id)) score += 25;
      if (n.inDegree > 0 && n.outDegree === 0 && leaves.length >= 3) score += 20;
      score += (n.inDegree + n.outDegree) * 6;
      return { id: n.id, score };
    })
    .filter((c) => c.score > 10)
    .sort((a, b) => b.score - a.score || a.id.localeCompare(b.id));

  const focalIds = new Set(scoredFocal.slice(0, focalCap).map((c) => c.id));

  const dashedOnlyIncoming = new Set<string>();
  for (const n of leaves) {
    const incoming = diagram.edges.filter((e) => e.target === n.id);
    if (
      incoming.length > 0 &&
      incoming.every((e) => e.style === 'dashed' || e.arrowhead === 'cross')
    ) {
      dashedOnlyIncoming.add(n.id);
    }
  }

  for (const n of leaves) {
    const hint = (n.semanticHint ?? '').toLowerCase();
    if (diagram.kind === 'erDiagram') {
      roles.set(n.id, focalIds.has(n.id) ? 'focal' : 'entity');
      continue;
    }
    if (n.shape === 'start') {
      roles.set(n.id, 'start-dot');
      continue;
    }
    if (n.shape === 'end') {
      roles.set(n.id, 'end-dot');
      continue;
    }
    if (n.shape === 'rhombus' || n.shape === 'choice' || hint === 'decision') {
      roles.set(n.id, 'decision');
      continue;
    }
    if (n.shape === 'cylinder') {
      roles.set(n.id, 'store');
      continue;
    }
    if (focalIds.has(n.id)) {
      roles.set(n.id, 'focal');
      continue;
    }
    if (hint === 'caution' || hint === 'optional' || dashedOnlyIncoming.has(n.id)) {
      roles.set(n.id, 'optional');
      continue;
    }
    if (
      n.shape === 'stadium' ||
      n.shape === 'round' ||
      hint === 'input' ||
      (hint === 'data' && n.inDegree === 0) ||
      (n.inDegree === 0 && n.outDegree > 0 && diagram.kind === 'flowchart')
    ) {
      roles.set(n.id, 'input');
      continue;
    }
    if (hint === 'data' || hint === 'store' || hint === 'measure') {
      roles.set(n.id, 'store');
      continue;
    }
    roles.set(n.id, diagram.kind === 'stateDiagram-v2' ? 'state' : 'process');
  }
  return roles;
}

function tagForRole(role: NodeRole, shape: string): string {
  switch (role) {
    case 'focal':
      return 'CORE';
    case 'store':
      return 'DATA';
    case 'input':
      return 'INPUT';
    case 'optional':
      return 'ALT';
    case 'state':
      return 'STATE';
    case 'entity':
      return 'ENTITY';
    case 'process':
      return shape === 'subroutine' ? 'MODULE' : 'STEP';
    default:
      return '';
  }
}

function measureNode(node: IrNode, role: NodeRole): { w: number; h: number; lines: string[]; tag: string } {
  if (role === 'start-dot' || role === 'end-dot') {
    return { w: 24, h: 24, lines: [], tag: '' };
  }

  if (role === 'entity' || (node.shape === 'table' && node.fields.length > 0)) {
    const titleW = measureTextWidth(node.label, 12, 'sans');
    const maxFieldW = node.fields.reduce(
      (max, f) => Math.max(max, measureTextWidth(f, 10, 'mono')),
      0,
    );
    const w = ceil4(Math.max(168, Math.min(280, Math.max(titleW + 32, maxFieldW + 32))));
    const headerH = 44;
    const bodyH = node.fields.length > 0 ? node.fields.length * 18 + 16 : 12;
    return {
      w,
      h: ceil4(headerH + bodyH),
      lines: [node.label],
      tag: role === 'focal' ? 'ROOT' : 'ENTITY',
    };
  }

  const fontSize = 12;
  const maxTextW = role === 'decision' ? 128 : 176;
  const lines = wrapLabelLines(node.label, maxTextW, fontSize, 'sans', 3);
  const widestLine = lines.reduce(
    (max, line) => Math.max(max, measureTextWidth(line, fontSize, 'sans')),
    0,
  );

  if (role === 'decision') {
    // True diamond needs extra room so text sits cleanly inside the slanted edges.
    const w = ceil4(Math.max(144, Math.min(224, widestLine * 1.48 + 44)));
    const h = ceil4(Math.max(80, lines.length * 16 + 48));
    return { w, h, lines, tag: '' };
  }

  const tag = tagForRole(role, node.shape);
  const w = ceil4(Math.max(136, Math.min(228, widestLine + 32)));
  const topSpace = tag ? 24 : 12;
  const h = ceil4(Math.max(56, topSpace + lines.length * 16 + 16));
  return { w, h, lines, tag };
}

/** Detect DFS back-edges to keep DAG ranking cycle-free. */
function findBackEdges(leafIds: string[], edges: IrEdge[]): Set<string> {
  const leafSet = new Set(leafIds);
  const adj = new Map<string, IrEdge[]>();
  for (const id of leafIds) adj.set(id, []);
  for (const e of edges) {
    if (leafSet.has(e.source) && leafSet.has(e.target)) {
      adj.get(e.source)!.push(e);
    }
  }

  const state = new Map<string, 0 | 1 | 2>(); // 0=unvisited, 1=stack, 2=done
  const back = new Set<string>();

  const dfs = (u: string) => {
    state.set(u, 1);
    for (const e of adj.get(u) ?? []) {
      if (e.source === e.target) {
        back.add(e.id);
        continue;
      }
      const st = state.get(e.target) ?? 0;
      if (st === 1) {
        back.add(e.id);
      } else if (st === 0) {
        dfs(e.target);
      }
    }
    state.set(u, 2);
  };

  // Start DFS from natural entry nodes first
  const inDeg = new Map<string, number>();
  for (const id of leafIds) inDeg.set(id, 0);
  for (const e of edges) {
    if (leafSet.has(e.source) && leafSet.has(e.target) && e.source !== e.target) {
      inDeg.set(e.target, (inDeg.get(e.target) ?? 0) + 1);
    }
  }
  const ordered = [...leafIds].sort((a, b) => (inDeg.get(a) ?? 0) - (inDeg.get(b) ?? 0));
  for (const id of ordered) {
    if ((state.get(id) ?? 0) === 0) dfs(id);
  }
  return back;
}

function assignRanksAndOrder(
  leaves: IrNode[],
  edges: IrEdge[],
  backEdges: Set<string>,
): { rankMap: Map<string, number>; layers: IrNode[][] } {
  const leafSet = new Set(leaves.map((n) => n.id));
  const forwardEdges = edges.filter(
    (e) =>
      !backEdges.has(e.id) &&
      e.source !== e.target &&
      leafSet.has(e.source) &&
      leafSet.has(e.target),
  );

  // Longest-path rank assignment on DAG
  const rankMap = new Map<string, number>();
  const inDeg = new Map<string, number>();
  const outAdj = new Map<string, string[]>();
  const inAdj = new Map<string, string[]>();
  for (const n of leaves) {
    rankMap.set(n.id, 0);
    inDeg.set(n.id, 0);
    outAdj.set(n.id, []);
    inAdj.set(n.id, []);
  }
  for (const e of forwardEdges) {
    outAdj.get(e.source)!.push(e.target);
    inAdj.get(e.target)!.push(e.source);
    inDeg.set(e.target, (inDeg.get(e.target) ?? 0) + 1);
  }

  const queue: string[] = leaves.filter((n) => (inDeg.get(n.id) ?? 0) === 0).map((n) => n.id);
  const visited = new Set<string>();
  while (queue.length > 0) {
    const u = queue.shift()!;
    visited.add(u);
    const r = rankMap.get(u) ?? 0;
    for (const v of outAdj.get(u) ?? []) {
      if ((rankMap.get(v) ?? 0) < r + 1) {
        rankMap.set(v, r + 1);
      }
      const nextDeg = (inDeg.get(v) ?? 1) - 1;
      inDeg.set(v, nextDeg);
      if (nextDeg === 0) queue.push(v);
    }
  }
  for (const n of leaves) {
    if (!visited.has(n.id)) rankMap.set(n.id, 0);
  }

  const maxRank = Math.max(0, ...rankMap.values());
  const layers: IrNode[][] = Array.from({ length: maxRank + 1 }, () => []);
  for (const n of leaves) {
    layers[rankMap.get(n.id) ?? 0].push(n);
  }

  // Barycenter sweeps to reduce crossings and group same-parent siblings
  const indexInLayer = () => {
    const pos = new Map<string, number>();
    for (const layer of layers) {
      layer.forEach((n, idx) => pos.set(n.id, idx));
    }
    return pos;
  };

  for (let pass = 0; pass < 4; pass += 1) {
    // Downward sweep
    for (let r = 1; r < layers.length; r += 1) {
      const pos = indexInLayer();
      layers[r].sort((a, b) => {
        const score = (n: IrNode) => {
          const parents = inAdj.get(n.id) ?? [];
          if (parents.length === 0) return pos.get(n.id) ?? 0;
          return parents.reduce((sum, p) => sum + (pos.get(p) ?? 0), 0) / parents.length;
        };
        return score(a) - score(b);
      });
    }
    // Upward sweep
    for (let r = layers.length - 2; r >= 0; r -= 1) {
      const pos = indexInLayer();
      layers[r].sort((a, b) => {
        const score = (n: IrNode) => {
          const children = outAdj.get(n.id) ?? [];
          if (children.length === 0) return pos.get(n.id) ?? 0;
          return children.reduce((sum, c) => sum + (pos.get(c) ?? 0), 0) / children.length;
        };
        return score(a) - score(b);
      });
    }
  }

  return { rankMap, layers };
}

/** Build a strictly orthogonal SVG path with r=8 (or tight-fit) rounded corners. */
function buildOrthogonalPath(rawPoints: Point[]): string {
  // Collapse redundant collinear or duplicate consecutive points
  const pts: Point[] = [];
  for (const p of rawPoints) {
    const snapped = { x: snap4(p.x), y: snap4(p.y) };
    if (pts.length > 0) {
      const prev = pts[pts.length - 1];
      if (prev.x === snapped.x && prev.y === snapped.y) continue;
    }
    pts.push(snapped);
  }

  // Remove collinear intermediate vertices
  const clean: Point[] = [];
  for (let i = 0; i < pts.length; i += 1) {
    const prev = clean[clean.length - 1];
    const curr = pts[i];
    const next = pts[i + 1];
    if (
      prev &&
      next &&
      ((prev.x === curr.x && curr.x === next.x) || (prev.y === curr.y && curr.y === next.y))
    ) {
      continue;
    }
    clean.push(curr);
  }

  if (clean.length < 2) return '';
  if (clean.length === 2) {
    return `M ${clean[0].x},${clean[0].y} L ${clean[1].x},${clean[1].y}`;
  }

  const cmds: string[] = [`M ${clean[0].x},${clean[0].y}`];
  for (let i = 1; i < clean.length - 1; i += 1) {
    const prev = clean[i - 1];
    const curr = clean[i];
    const next = clean[i + 1];

    const dx1 = curr.x - prev.x;
    const dy1 = curr.y - prev.y;
    const dx2 = next.x - curr.x;
    const dy2 = next.y - curr.y;

    const len1 = Math.abs(dx1) + Math.abs(dy1);
    const len2 = Math.abs(dx2) + Math.abs(dy2);
    const r = Math.min(8, Math.floor(len1 / 2), Math.floor(len2 / 2));

    if (r < 2) {
      cmds.push(`L ${curr.x},${curr.y}`);
      continue;
    }

    const ux1 = Math.sign(dx1);
    const uy1 = Math.sign(dy1);
    const ux2 = Math.sign(dx2);
    const uy2 = Math.sign(dy2);

    const beforeX = curr.x - ux1 * r;
    const beforeY = curr.y - uy1 * r;
    const afterX = curr.x + ux2 * r;
    const afterY = curr.y + uy2 * r;

    cmds.push(`L ${beforeX},${beforeY}`);
    cmds.push(`Q ${curr.x},${curr.y} ${afterX},${afterY}`);
  }
  const last = clean[clean.length - 1];
  cmds.push(`L ${last.x},${last.y}`);
  return cmds.join(' ');
}

function rectIntersectsSegment(
  a: Point,
  b: Point,
  rect: { x: number; y: number; w: number; h: number },
  pad = 4,
): boolean {
  const rx1 = rect.x - pad;
  const ry1 = rect.y - pad;
  const rx2 = rect.x + rect.w + pad;
  const ry2 = rect.y + rect.h + pad;

  if (a.x === b.x) {
    const x = a.x;
    const yMin = Math.min(a.y, b.y);
    const yMax = Math.max(a.y, b.y);
    return x > rx1 && x < rx2 && yMax > ry1 && yMin < ry2;
  }
  if (a.y === b.y) {
    const y = a.y;
    const xMin = Math.min(a.x, b.x);
    const xMax = Math.max(a.x, b.x);
    return y > ry1 && y < ry2 && xMax > rx1 && xMin < rx2;
  }
  return false;
}

function rectsOverlap(
  a: { x: number; y: number; w: number; h: number },
  b: { x: number; y: number; w: number; h: number },
  pad = 2,
): boolean {
  return (
    a.x < b.x + b.w + pad &&
    a.x + a.w + pad > b.x &&
    a.y < b.y + b.h + pad &&
    a.y + a.h + pad > b.y
  );
}

function portCoord(
  node: LayoutNode,
  side: Side,
  slotIndex: number,
  slotCount: number,
): Point {
  // Decision diamonds attach cleanly at their 4 cardinal vertices.
  if (node.role === 'decision' || node.role === 'start-dot' || node.role === 'end-dot') {
    const cx = snap4(node.x + node.w / 2);
    const cy = snap4(node.y + node.h / 2);
    if (side === 'top') return { x: cx, y: node.y };
    if (side === 'bottom') return { x: cx, y: node.y + node.h };
    if (side === 'left') return { x: node.x, y: cy };
    return { x: node.x + node.w, y: cy };
  }

  const ratio = (slotIndex + 1) / (slotCount + 1);
  if (side === 'top' || side === 'bottom') {
    const inset = Math.min(16, Math.floor(node.w / 4));
    const usable = Math.max(0, node.w - inset * 2);
    const x = snap4(node.x + inset + usable * ratio);
    return { x, y: side === 'top' ? node.y : node.y + node.h };
  }
  const inset = Math.min(12, Math.floor(node.h / 4));
  const usable = Math.max(0, node.h - inset * 2);
  const y = snap4(node.y + inset + usable * ratio);
  return { x: side === 'left' ? node.x : node.x + node.w, y };
}

export function renderFlowchartSvg(
  diagram: IrDiagram,
  palette: EditorialPalette,
  options: { title?: string; description?: string; idPrefix?: string } = {},
): RenderedSvg {
  const isHorizontal = diagram.direction === 'LR' || diagram.direction === 'RL';
  const isReversed = diagram.direction === 'BT' || diagram.direction === 'RL';

  const leaves = diagram.nodes.filter((n) => !n.container);
  const containers = diagram.nodes.filter((n) => n.container && n.children.length > 0);
  const roleMap = classifyNodes(diagram);
  const backEdges = findBackEdges(
    leaves.map((n) => n.id),
    diagram.edges,
  );

  const { rankMap, layers: rawLayers } = assignRanksAndOrder(leaves, diagram.edges, backEdges);
  const layers = isReversed ? [...rawLayers].reverse() : rawLayers;
  if (isReversed) {
    const maxR = layers.length - 1;
    for (const [id, r] of rankMap) rankMap.set(id, maxR - r);
  }

  // Measure every node on 4px grid
  const layoutNodes = new Map<string, LayoutNode>();
  layers.forEach((layer, rIdx) => {
    layer.forEach((node, oIdx) => {
      const role = roleMap.get(node.id) ?? 'process';
      const measured = measureNode(node, role);
      layoutNodes.set(node.id, {
        node,
        role,
        rank: rIdx,
        order: oIdx,
        lines: measured.lines,
        tag: measured.tag,
        x: 0,
        y: 0,
        w: measured.w,
        h: measured.h,
      });
    });
  });

  // Compute coordinates on strict 4px grid
  const marginLeft = 48;
  const marginTop = 48;
  const layerGap = isHorizontal ? 88 : 68;
  const siblingGap = isHorizontal ? 44 : 48;

  const layerSpans = layers.map((layer) => {
    const items = layer.map((n) => layoutNodes.get(n.id)!);
    const totalCross =
      items.reduce((sum, it) => sum + (isHorizontal ? it.h : it.w), 0) +
      Math.max(0, items.length - 1) * siblingGap;
    const maxMain = items.reduce((max, it) => Math.max(max, isHorizontal ? it.w : it.h), 56);
    return { totalCross, maxMain };
  });

  const maxCross = Math.max(240, ...layerSpans.map((s) => s.totalCross));

  let mainCursor = isHorizontal ? marginLeft : marginTop;
  layers.forEach((layer, rIdx) => {
    const { totalCross, maxMain } = layerSpans[rIdx];
    const items = layer.map((n) => layoutNodes.get(n.id)!);
    let crossCursor = snap4((isHorizontal ? marginTop : marginLeft) + (maxCross - totalCross) / 2);

    for (const it of items) {
      if (isHorizontal) {
        it.x = snap4(mainCursor + (maxMain - it.w) / 2);
        it.y = snap4(crossCursor);
        crossCursor += it.h + siblingGap;
      } else {
        it.x = snap4(crossCursor);
        it.y = snap4(mainCursor + (maxMain - it.h) / 2);
        crossCursor += it.w + siblingGap;
      }
    }
    mainCursor += maxMain + layerGap;
  });

  // Compute subgraph / composite zone bounding boxes
  const zones: ZoneBox[] = [];
  for (const container of containers) {
    const descendants = leaves
      .filter((n) => {
        let cur = n.parent;
        while (cur) {
          if (cur === container.id) return true;
          const parentNode = diagram.nodes.find((d) => d.id === cur);
          cur = parentNode?.parent ?? null;
        }
        return false;
      })
      .map((n) => layoutNodes.get(n.id)!)
      .filter(Boolean);
    if (descendants.length === 0) continue;

    const minX = Math.min(...descendants.map((d) => d.x));
    const minY = Math.min(...descendants.map((d) => d.y));
    const maxX = Math.max(...descendants.map((d) => d.x + d.w));
    const maxY = Math.max(...descendants.map((d) => d.y + d.h));
    zones.push({
      id: container.id,
      label: container.label,
      x: snap4(minX - 20),
      y: snap4(minY - 36),
      w: ceil4(maxX - minX + 40),
      h: ceil4(maxY - minY + 56),
    });
  }

  // Shift whole diagram right/down if any zone pushed into margins
  const allLeft = Math.min(
    ...[...layoutNodes.values()].map((n) => n.x),
    ...zones.map((z) => z.x),
  );
  const allTop = Math.min(
    ...[...layoutNodes.values()].map((n) => n.y),
    ...zones.map((z) => z.y),
  );
  const shiftX = allLeft < 36 ? ceil4(36 - allLeft) : 0;
  const shiftY = allTop < 36 ? ceil4(36 - allTop) : 0;
  if (shiftX || shiftY) {
    for (const n of layoutNodes.values()) {
      n.x += shiftX;
      n.y += shiftY;
    }
    for (const z of zones) {
      z.x += shiftX;
      z.y += shiftY;
    }
  }

  const contentRight = Math.max(
    ...[...layoutNodes.values()].map((n) => n.x + n.w),
    ...zones.map((z) => z.x + z.w),
  );
  const contentBottom = Math.max(
    ...[...layoutNodes.values()].map((n) => n.y + n.h),
    ...zones.map((z) => z.y + z.h),
  );

  // Determine edge attachment sides & fan ports per (node, side)
  const validEdges = diagram.edges.filter(
    (e) => layoutNodes.has(e.source) && layoutNodes.has(e.target),
  );

  interface EdgePlan {
    edge: IrEdge;
    src: LayoutNode;
    dst: LayoutNode;
    srcSide: Side;
    dstSide: Side;
    isBack: boolean;
    isSelf: boolean;
  }

  const edgePlans: EdgePlan[] = validEdges.map((edge) => {
    const src = layoutNodes.get(edge.source)!;
    const dst = layoutNodes.get(edge.target)!;
    const isSelf = src.node.id === dst.node.id;
    const isBack = !isSelf && (backEdges.has(edge.id) || dst.rank < src.rank);

    let srcSide: Side;
    let dstSide: Side;

    if (isSelf) {
      srcSide = 'right';
      dstSide = 'top';
    } else if (isBack) {
      if (isHorizontal) {
        srcSide = 'bottom';
        dstSide = 'bottom';
      } else {
        srcSide = 'right';
        dstSide = 'right';
      }
    } else if (src.rank === dst.rank) {
      if (isHorizontal) {
        srcSide = src.y < dst.y ? 'bottom' : 'top';
        dstSide = src.y < dst.y ? 'top' : 'bottom';
      } else {
        srcSide = src.x < dst.x ? 'right' : 'left';
        dstSide = src.x < dst.x ? 'left' : 'right';
      }
    } else if (isHorizontal) {
      srcSide = 'right';
      dstSide = 'left';
    } else {
      srcSide = 'bottom';
      dstSide = 'top';
    }

    return { edge, src, dst, srcSide, dstSide, isBack, isSelf };
  });

  // Group ports on each (nodeId, side) and sort by opposite-end coordinate to minimize crossings
  const sideBuckets = new Map<string, Array<{ edgeId: string; isSource: boolean; sortKey: number }>>();
  const addBucket = (nodeId: string, side: Side, edgeId: string, isSource: boolean, sortKey: number) => {
    const key = `${nodeId}:${side}`;
    const list = sideBuckets.get(key) ?? [];
    list.push({ edgeId, isSource, sortKey });
    sideBuckets.set(key, list);
  };

  for (const plan of edgePlans) {
    const srcCx = plan.src.x + plan.src.w / 2;
    const srcCy = plan.src.y + plan.src.h / 2;
    const dstCx = plan.dst.x + plan.dst.w / 2;
    const dstCy = plan.dst.y + plan.dst.h / 2;
    const srcKey = plan.srcSide === 'top' || plan.srcSide === 'bottom' ? dstCx : dstCy;
    const dstKey = plan.dstSide === 'top' || plan.dstSide === 'bottom' ? srcCx : srcCy;
    addBucket(plan.src.node.id, plan.srcSide, plan.edge.id, true, srcKey);
    addBucket(plan.dst.node.id, plan.dstSide, plan.edge.id, false, dstKey);
  }
  for (const list of sideBuckets.values()) {
    list.sort((a, b) => a.sortKey - b.sortKey);
  }

  const getPort = (node: LayoutNode, side: Side, edgeId: string, isSource: boolean): Point => {
    const key = `${node.node.id}:${side}`;
    const list = sideBuckets.get(key) ?? [];
    const idx = Math.max(
      0,
      list.findIndex((item) => item.edgeId === edgeId && item.isSource === isSource),
    );
    return portCoord(node, side, idx, Math.max(1, list.length));
  };

  // Pick at most 2 headline accent edges (thick edges or edges entering a focal node)
  let accentEdgesRemaining = 2;
  let outerRightLane = ceil4(contentRight + 28);
  let outerBottomLane = ceil4(contentBottom + 28);
  const allBoxes = [...layoutNodes.values()];
  const routedEdges: RoutedEdge[] = [];

  for (const plan of edgePlans) {
    const p1 = getPort(plan.src, plan.srcSide, plan.edge.id, true);
    const p2 = getPort(plan.dst, plan.dstSide, plan.edge.id, false);
    const isDashed = plan.edge.style === 'dashed' || plan.edge.arrowhead === 'cross';
    const isLink = plan.edge.arrowhead === 'circle';
    let isAccent = false;
    if (
      accentEdgesRemaining > 0 &&
      !isDashed &&
      !plan.isBack &&
      (plan.edge.style === 'thick' || plan.dst.role === 'focal')
    ) {
      isAccent = true;
      accentEdgesRemaining -= 1;
    }

    let points: Point[];

    if (plan.isSelf) {
      const loopX = ceil4(plan.src.x + plan.src.w + 28);
      const loopY = snap4(plan.src.y - 20);
      outerRightLane = Math.max(outerRightLane, loopX + 20);
      points = [
        p1,
        { x: loopX, y: p1.y },
        { x: loopX, y: loopY },
        { x: p2.x, y: loopY },
        p2,
      ];
    } else if (plan.isBack) {
      if (isHorizontal) {
        const laneY = outerBottomLane;
        outerBottomLane += 24;
        points = [p1, { x: p1.x, y: laneY }, { x: p2.x, y: laneY }, p2];
      } else {
        const laneX = outerRightLane;
        outerRightLane += 24;
        points = [p1, { x: laneX, y: p1.y }, { x: laneX, y: p2.y }, p2];
      }
    } else if (plan.src.rank === plan.dst.rank) {
      if (p1.x === p2.x || p1.y === p2.y) {
        points = [p1, p2];
      } else if (isHorizontal) {
        const midY = snap4((p1.y + p2.y) / 2);
        points = [p1, { x: p1.x, y: midY }, { x: p2.x, y: midY }, p2];
      } else {
        const midX = snap4((p1.x + p2.x) / 2);
        points = [p1, { x: midX, y: p1.y }, { x: midX, y: p2.y }, p2];
      }
    } else if (isHorizontal) {
      if (p1.y === p2.y) {
        // Check if an intervening box sits on the direct horizontal segment
        const blocked = allBoxes.some(
          (b) =>
            b.node.id !== plan.src.node.id &&
            b.node.id !== plan.dst.node.id &&
            rectIntersectsSegment(p1, p2, b, 4),
        );
        if (!blocked) {
          points = [p1, p2];
        } else {
          const laneY = outerBottomLane;
          outerBottomLane += 20;
          const xOut = snap4(p1.x + 16);
          const xIn = snap4(p2.x - 16);
          points = [
            p1,
            { x: xOut, y: p1.y },
            { x: xOut, y: laneY },
            { x: xIn, y: laneY },
            { x: xIn, y: p2.y },
            p2,
          ];
        }
      } else {
        const span = Math.abs(plan.dst.rank - plan.src.rank);
        const midX = snap4((p1.x + p2.x) / 2);
        const cand = [p1, { x: midX, y: p1.y }, { x: midX, y: p2.y }, p2];
        const blocked =
          span > 1 &&
          allBoxes.some(
            (b) =>
              b.node.id !== plan.src.node.id &&
              b.node.id !== plan.dst.node.id &&
              (rectIntersectsSegment(cand[0], cand[1], b, 4) ||
                rectIntersectsSegment(cand[1], cand[2], b, 4) ||
                rectIntersectsSegment(cand[2], cand[3], b, 4)),
          );
        if (blocked) {
          const laneY = outerBottomLane;
          outerBottomLane += 20;
          const xOut = snap4(p1.x + 16);
          const xIn = snap4(p2.x - 16);
          points = [
            p1,
            { x: xOut, y: p1.y },
            { x: xOut, y: laneY },
            { x: xIn, y: laneY },
            { x: xIn, y: p2.y },
            p2,
          ];
        } else {
          points = cand;
        }
      }
    } else {
      // Top-down vertical flow
      if (p1.x === p2.x) {
        const blocked = allBoxes.some(
          (b) =>
            b.node.id !== plan.src.node.id &&
            b.node.id !== plan.dst.node.id &&
            rectIntersectsSegment(p1, p2, b, 4),
        );
        if (!blocked) {
          points = [p1, p2];
        } else {
          const laneX = outerRightLane;
          outerRightLane += 20;
          const yOut = snap4(p1.y + 16);
          const yIn = snap4(p2.y - 16);
          points = [
            p1,
            { x: p1.x, y: yOut },
            { x: laneX, y: yOut },
            { x: laneX, y: yIn },
            { x: p2.x, y: yIn },
            p2,
          ];
        }
      } else {
        const span = Math.abs(plan.dst.rank - plan.src.rank);
        const midY = snap4((p1.y + p2.y) / 2);
        const cand = [p1, { x: p1.x, y: midY }, { x: p2.x, y: midY }, p2];
        const blocked =
          span > 1 &&
          allBoxes.some(
            (b) =>
              b.node.id !== plan.src.node.id &&
              b.node.id !== plan.dst.node.id &&
              (rectIntersectsSegment(cand[0], cand[1], b, 4) ||
                rectIntersectsSegment(cand[1], cand[2], b, 4) ||
                rectIntersectsSegment(cand[2], cand[3], b, 4)),
          );
        if (blocked) {
          const laneX = outerRightLane;
          outerRightLane += 20;
          const yOut = snap4(p1.y + 16);
          const yIn = snap4(p2.y - 16);
          points = [
            p1,
            { x: p1.x, y: yOut },
            { x: laneX, y: yOut },
            { x: laneX, y: yIn },
            { x: p2.x, y: yIn },
            p2,
          ];
        } else {
          points = cand;
        }
      }
    }

    routedEdges.push({
      edge: plan.edge,
      points,
      isAccent,
      isLink,
      isDashed,
      isBackEdge: plan.isBack,
      label: plan.edge.label,
    });
  }

  // Final canvas bounds (4px grid) + horizontal centering + bottom legend strip (~60px)
  const minRouteX = Math.min(
    ...[...layoutNodes.values()].map((n) => n.x),
    ...zones.map((z) => z.x),
    ...routedEdges.flatMap((r) => r.points.map((p) => p.x)),
  );
  const maxRouteX = Math.max(contentRight, ...routedEdges.flatMap((r) => r.points.map((p) => p.x)));
  const maxRouteY = Math.max(contentBottom, ...routedEdges.flatMap((r) => r.points.map((p) => p.y)));
  const legendTop = ceil4(maxRouteY + 40);
  const contentWidth = maxRouteX - minRouteX;
  const viewW = ceil4(Math.max(640, contentWidth + 112));
  const viewH = ceil4(legendTop + 56);

  // Center the composition horizontally inside viewW (snapped to 4px grid)
  const desiredLeft = snap4((viewW - contentWidth) / 2);
  const centerDx = snap4(desiredLeft - minRouteX);
  if (centerDx !== 0) {
    for (const n of layoutNodes.values()) n.x += centerDx;
    for (const z of zones) z.x += centerDx;
    for (const r of routedEdges) {
      for (const p of r.points) p.x += centerDx;
    }
  }

  const prefix = slugifyId(options.idPrefix || options.title || diagram.kind, 'diagram');
  const titleId = `${prefix}-title`;
  const descId = `${prefix}-desc`;
  const titleText =
    options.title?.trim() ||
    (diagram.kind === 'stateDiagram-v2'
      ? 'State transition diagram'
      : diagram.kind === 'erDiagram'
        ? 'Entity relationship diagram'
        : 'Process flow diagram');
  const descText =
    options.description?.trim() ||
    `${leaves.length} nodes and ${routedEdges.length} connections rendered in editorial schematic layout.`;

  const parts: string[] = [];
  parts.push(
    `<svg viewBox="0 0 ${viewW} ${viewH}" width="${viewW}" height="${viewH}" xmlns="http://www.w3.org/2000/svg" role="img" aria-labelledby="${titleId} ${descId}">`,
  );
  // Accessible SVG contract (§12): <title> is first child, before <defs>.
  parts.push(`  <title id="${titleId}">${escapeXml(titleText.slice(0, 60))}</title>`);
  parts.push(`  <desc id="${descId}">${escapeXml(descText.slice(0, 220))}</desc>`);

  // Defs: arrow markers (unique IDs prefixed per SVG so inline SVGs never collide)
  const mArrow = `${prefix}-arrow`;
  const mAccent = `${prefix}-arrow-accent`;
  const mLink = `${prefix}-arrow-link`;
  const mCircle = `${prefix}-dot`;
  const mCross = `${prefix}-cross`;

  parts.push('  <defs>');
  parts.push(
    `    <marker id="${mArrow}" markerWidth="8" markerHeight="6" refX="7" refY="3" orient="auto"><polygon points="0 0, 8 3, 0 6" fill="${palette.muted}"/></marker>`,
  );
  parts.push(
    `    <marker id="${mAccent}" markerWidth="8" markerHeight="6" refX="7" refY="3" orient="auto"><polygon points="0 0, 8 3, 0 6" fill="${palette.accent}"/></marker>`,
  );
  parts.push(
    `    <marker id="${mLink}" markerWidth="8" markerHeight="6" refX="7" refY="3" orient="auto"><polygon points="0 0, 8 3, 0 6" fill="${palette.link}"/></marker>`,
  );
  parts.push(
    `    <marker id="${mCircle}" markerWidth="8" markerHeight="8" refX="4" refY="4" orient="auto"><circle cx="4" cy="4" r="3" fill="${palette.paper}" stroke="${palette.link}" stroke-width="1.2"/></marker>`,
  );
  parts.push(
    `    <marker id="${mCross}" markerWidth="8" markerHeight="8" refX="8" refY="4" orient="auto"><path d="M 1.5,1.5 L 6.5,6.5 M 6.5,1.5 L 1.5,6.5" stroke="${palette.muted}" stroke-width="1.2" fill="none"/></marker>`,
  );
  parts.push('  </defs>');

  // 1. Clean paper background (no dot clutter inside product cards)
  parts.push(`  <rect width="${viewW}" height="${viewH}" fill="${palette.paper}"/>`);

  // 2. Zones / subgraphs (painted before arrows & nodes)
  for (const z of zones) {
    parts.push(
      `  <rect x="${z.x}" y="${z.y}" width="${z.w}" height="${z.h}" rx="8" fill="${palette.zoneFill}" stroke="${palette.zoneStroke}" stroke-width="0.8"/>`,
    );
    const isKo = containsCjkOrHangul(z.label);
    const labelText = isKo ? z.label : z.label.toUpperCase();
    const fs = isKo ? 11 : 8;
    const fam = isKo ? EDITORIAL_FONTS.sans : EDITORIAL_FONTS.mono;
    const lw = ceil4(measureTextWidth(labelText, fs, isKo ? 'sans' : 'mono') + 12);
    const lh = isKo ? 16 : 12;
    const lx = snap4(z.x + 12);
    const ly = snap4(z.y + 8);
    parts.push(`  <rect x="${lx}" y="${ly}" width="${lw}" height="${lh}" rx="2" fill="${palette.paper}"/>`);
    parts.push(
      `  <text x="${lx + 6}" y="${ly + (isKo ? 12 : 9)}" fill="${palette.soft}" font-size="${fs}" font-weight="500" font-family="${escapeXml(fam)}"${isKo ? '' : ' letter-spacing="0.12em"'}>${escapeXml(labelText)}</text>`,
    );
  }

  // 3. Connectors (painted BEFORE nodes so lines sit cleanly behind boxes)
  for (const r of routedEdges) {
    const d = buildOrthogonalPath(r.points);
    if (!d) continue;
    const stroke = r.isAccent ? palette.accent : r.isLink ? palette.link : palette.muted;
    const sw = r.isAccent ? '1.4' : r.isDashed ? '1' : '1.2';
    const dash = r.isDashed ? ' stroke-dasharray="5,4"' : '';
    let markerEnd = '';
    if (!r.edge.undirected) {
      if (r.edge.arrowhead === 'cross') markerEnd = ` marker-end="url(#${mCross})"`;
      else if (r.edge.arrowhead === 'circle') markerEnd = ` marker-end="url(#${mCircle})"`;
      else if (r.edge.arrowhead === 'arrow') {
        const ref = r.isAccent ? mAccent : r.isLink ? mLink : mArrow;
        markerEnd = ` marker-end="url(#${ref})"`;
      }
    }
    const markerStart = r.edge.bidirectional
      ? ` marker-start="url(#${r.isAccent ? mAccent : mArrow})"`
      : '';
    parts.push(
      `  <path d="${d}" fill="none" stroke="${stroke}" stroke-width="${sw}"${dash}${markerStart}${markerEnd}/>`,
    );
  }

  // 4. Arrow labels with opaque paper mask + 6–10px stroke gap, kept clear of all nodes
  const placedLabels: Array<{ x: number; y: number; w: number; h: number }> = [];
  for (const r of routedEdges) {
    const rawLabel = r.label.replace(/\n/g, ' ').trim();
    if (!rawLabel) continue;
    const labelText = rawLabel.length > 22 ? `${rawLabel.slice(0, 21)}…` : rawLabel;
    const isKo = containsCjkOrHangul(labelText);
    const display = isKo ? labelText : labelText.toUpperCase();
    const fs = isKo ? 11 : 8;
    const fam = isKo ? EDITORIAL_FONTS.sans : EDITORIAL_FONTS.mono;
    const mw = ceil4(measureTextWidth(display, fs, isKo ? 'sans' : 'mono') + 10);
    const mh = isKo ? 16 : 12;

    // Pick longest segment in open canvas
    let bestSegIdx = 0;
    let bestLen = -1;
    for (let i = 0; i < r.points.length - 1; i += 1) {
      const segLen =
        Math.abs(r.points[i + 1].x - r.points[i].x) +
        Math.abs(r.points[i + 1].y - r.points[i].y);
      if (segLen > bestLen) {
        bestLen = segLen;
        bestSegIdx = i;
      }
    }
    const a = r.points[bestSegIdx];
    const b = r.points[bestSegIdx + 1];
    const isHorizSeg = a.y === b.y;
    const midX = snap4((a.x + b.x) / 2);
    const midY = snap4((a.y + b.y) / 2);

    // Mandatory 6–10px gap from connector stroke (never sitting on top of the line)
    const candidates = isHorizSeg
      ? [
          { x: snap4(midX - mw / 2), y: snap4(midY - mh - 8) },
          { x: snap4(midX - mw / 2), y: snap4(midY + 8) },
        ]
      : [
          { x: snap4(midX + 8), y: snap4(midY - mh / 2) },
          { x: snap4(midX - mw - 8), y: snap4(midY - mh / 2) },
        ];

    let chosen = candidates[0];
    for (const c of candidates) {
      const box = { x: c.x, y: c.y, w: mw, h: mh };
      const hitsNode = allBoxes.some((n) => rectsOverlap(box, n, 2));
      const hitsLabel = placedLabels.some((l) => rectsOverlap(box, l, 2));
      if (!hitsNode && !hitsLabel) {
        chosen = c;
        break;
      }
    }
    // Clamp inside viewBox
    chosen = {
      x: Math.max(8, Math.min(viewW - mw - 8, chosen.x)),
      y: Math.max(8, Math.min(legendTop - mh - 8, chosen.y)),
    };
    placedLabels.push({ x: chosen.x, y: chosen.y, w: mw, h: mh });

    const labelColor = r.isAccent ? palette.accent : palette.soft;
    parts.push(
      `  <rect x="${chosen.x}" y="${chosen.y}" width="${mw}" height="${mh}" rx="2" fill="${palette.paper}"/>`,
    );
    parts.push(
      `  <text x="${chosen.x + mw / 2}" y="${chosen.y + (isKo ? 12 : 9)}" fill="${labelColor}" font-size="${fs}" font-weight="${isKo ? 500 : 400}" font-family="${escapeXml(fam)}" text-anchor="middle"${isKo ? '' : ' letter-spacing="0.06em"'}>${escapeXml(display)}</text>`,
    );
  }

  // 5. Nodes (drawn AFTER connectors & labels so masks never bleed over nodes)
  const usedRoles = new Set<NodeRole>();
  for (const item of allBoxes) {
    usedRoles.add(item.role);
    const { x, y, w, h, role, lines, tag } = item;
    const cx = x + w / 2;
    const cy = y + h / 2;

    if (role === 'start-dot') {
      parts.push(`  <circle cx="${cx}" cy="${cy}" r="6" fill="${palette.ink}"/>`);
      continue;
    }
    if (role === 'end-dot') {
      parts.push(
        `  <circle cx="${cx}" cy="${cy}" r="8" fill="${palette.paper}" stroke="${palette.ink}" stroke-width="1.2"/>`,
      );
      parts.push(`  <circle cx="${cx}" cy="${cy}" r="5" fill="${palette.ink}"/>`);
      continue;
    }

    if (role === 'decision') {
      const pts = `${cx},${y} ${x + w},${cy} ${cx},${y + h} ${x},${cy}`;
      parts.push(`  <polygon points="${pts}" fill="${palette.paper}"/>`);
      parts.push(
        `  <polygon points="${pts}" fill="${palette.cardFill}" stroke="${palette.ink}" stroke-width="1"/>`,
      );
      const startY = cy - ((lines.length - 1) * 16) / 2 + 4;
      lines.forEach((line, idx) => {
        parts.push(
          `  <text x="${cx}" y="${startY + idx * 16}" fill="${palette.ink}" font-size="12" font-weight="600" font-family="${escapeXml(EDITORIAL_FONTS.sans)}" text-anchor="middle">${escapeXml(line)}</text>`,
        );
      });
      continue;
    }

    if (role === 'entity' || (item.node.shape === 'table' && item.node.fields.length > 0)) {
      const isFocal = role === 'focal';
      const stroke = isFocal ? palette.accent : palette.ink;
      const headerFill = isFocal ? palette.accentTint : palette.storeFill;
      parts.push(`  <rect x="${x}" y="${y}" width="${w}" height="${h}" rx="6" fill="${palette.paper}"/>`);
      parts.push(
        `  <rect x="${x}" y="${y}" width="${w}" height="${h}" rx="6" fill="${palette.cardFill}" stroke="${stroke}" stroke-width="1"/>`,
      );
      parts.push(`  <rect x="${x}" y="${y}" width="${w}" height="44" rx="6" fill="${headerFill}"/>`);
      parts.push(
        `  <line x1="${x}" y1="${y + 44}" x2="${x + w}" y2="${y + 44}" stroke="${palette.rule}" stroke-width="1"/>`,
      );
      parts.push(
        `  <text x="${x + 12}" y="${y + 16}" fill="${isFocal ? palette.accent : palette.soft}" font-size="7" font-weight="500" font-family="${escapeXml(EDITORIAL_FONTS.mono)}" letter-spacing="0.14em">${escapeXml(tag || 'ENTITY')}</text>`,
      );
      parts.push(
        `  <text x="${x + 12}" y="${y + 34}" fill="${palette.ink}" font-size="12" font-weight="600" font-family="${escapeXml(EDITORIAL_FONTS.sans)}">${escapeXml(item.node.label)}</text>`,
      );
      item.node.fields.forEach((field, idx) => {
        const formatted = field
          .replace(/\bPK\b/g, '#')
          .replace(/\bFK\b/g, '→');
        parts.push(
          `  <text x="${x + 12}" y="${y + 62 + idx * 18}" fill="${palette.muted}" font-size="10" font-family="${escapeXml(EDITORIAL_FONTS.mono)}">${escapeXml(formatted)}</text>`,
        );
      });
      continue;
    }

    // Standard editorial rectangular / oval / rounded node box
    let fill = palette.cardFill;
    let stroke = palette.ink;
    let strokeDash = '';
    let rx = role === 'state' ? 8 : 6;
    let tagStroke = palette.ruleSolid;
    let tagColor = palette.soft;

    if (role === 'focal') {
      fill = palette.accentTint;
      stroke = palette.accent;
      tagStroke = palette.accentBorderSoft;
      tagColor = palette.accent;
    } else if (role === 'store') {
      fill = palette.storeFill;
      stroke = palette.muted;
    } else if (role === 'input') {
      fill = palette.inputFill;
      stroke = palette.soft;
      rx = item.node.shape === 'stadium' || item.node.shape === 'round' ? 10 : 6;
    } else if (role === 'optional') {
      fill = palette.optionalFill;
      stroke = palette.optionalStroke;
      strokeDash = ' stroke-dasharray="4,3"';
    }

    // 1. Opaque paper mask rect
    parts.push(`  <rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${rx}" fill="${palette.paper}"/>`);
    // 2. Styled box (hairline 1px border, zero shadow)
    parts.push(
      `  <rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${rx}" fill="${fill}" stroke="${stroke}" stroke-width="1"${strokeDash}/>`,
    );
    // 3. Optional rectangular type tag (rx=2, never a pill)
    if (tag) {
      const tw = ceil4(measureTextWidth(tag, 7, 'mono') + 10);
      parts.push(
        `  <rect x="${x + 8}" y="${y + 6}" width="${tw}" height="12" rx="2" fill="none" stroke="${tagStroke}" stroke-width="0.8"/>`,
      );
      parts.push(
        `  <text x="${x + 8 + tw / 2}" y="${y + 14.5}" fill="${tagColor}" font-size="7" font-weight="500" font-family="${escapeXml(EDITORIAL_FONTS.mono)}" text-anchor="middle" letter-spacing="0.08em">${escapeXml(tag)}</text>`,
      );
    }
    // 4. Node name (Geist / Pretendard sans 12px 600)
    const contentTop = tag ? y + 24 : y + 8;
    const contentH = h - (tag ? 28 : 16);
    const firstBaseline = contentTop + contentH / 2 - ((lines.length - 1) * 16) / 2 + 4;
    lines.forEach((line, idx) => {
      parts.push(
        `  <text x="${cx}" y="${firstBaseline + idx * 16}" fill="${palette.ink}" font-size="12" font-weight="600" font-family="${escapeXml(EDITORIAL_FONTS.sans)}" text-anchor="middle">${escapeXml(line)}</text>`,
      );
    });
  }

  // 6. Horizontal bottom legend strip (covers only roles actually rendered)
  parts.push(
    `  <line x1="36" y1="${legendTop}" x2="${viewW - 36}" y2="${legendTop}" stroke="${palette.rule}" stroke-width="0.8"/>`,
  );
  const legendY = legendTop + 26;
  parts.push(
    `  <text x="36" y="${legendY}" fill="${palette.muted}" font-size="8" font-weight="500" font-family="${escapeXml(EDITORIAL_FONTS.mono)}" letter-spacing="0.14em">LEGEND</text>`,
  );

  const legendEntries: Array<{ key: string; label: string; kind: 'box' | 'diamond' | 'dash' }> = [];
  if (usedRoles.has('focal')) legendEntries.push({ key: 'focal', label: 'CORE', kind: 'box' });
  if (usedRoles.has('input')) legendEntries.push({ key: 'input', label: 'INPUT', kind: 'box' });
  if (usedRoles.has('process')) legendEntries.push({ key: 'process', label: 'STEP', kind: 'box' });
  if (usedRoles.has('decision')) legendEntries.push({ key: 'decision', label: 'DECISION', kind: 'diamond' });
  if (usedRoles.has('store')) legendEntries.push({ key: 'store', label: 'DATA', kind: 'box' });
  if (usedRoles.has('state')) legendEntries.push({ key: 'state', label: 'STATE', kind: 'box' });
  if (usedRoles.has('entity')) legendEntries.push({ key: 'entity', label: 'ENTITY', kind: 'box' });
  if (usedRoles.has('optional') || routedEdges.some((e) => e.isDashed)) {
    legendEntries.push({ key: 'optional', label: 'ASYNC / ALT', kind: 'dash' });
  }

  let lx = 112;
  for (const entry of legendEntries) {
    if (lx > viewW - 112) break;
    if (entry.kind === 'diamond') {
      const cy = legendY - 3;
      parts.push(
        `  <polygon points="${lx + 6},${cy - 6} ${lx + 12},${cy} ${lx + 6},${cy + 6} ${lx},${cy}" fill="${palette.cardFill}" stroke="${palette.ink}" stroke-width="0.9"/>`,
      );
    } else if (entry.kind === 'dash') {
      parts.push(
        `  <line x1="${lx}" y1="${legendY - 3}" x2="${lx + 16}" y2="${legendY - 3}" stroke="${palette.muted}" stroke-width="1" stroke-dasharray="4,3"/>`,
      );
    } else {
      const fill =
        entry.key === 'focal'
          ? palette.accentTint
          : entry.key === 'store'
            ? palette.storeFill
            : entry.key === 'input'
              ? palette.inputFill
              : palette.cardFill;
      const stroke =
        entry.key === 'focal'
          ? palette.accent
          : entry.key === 'store'
            ? palette.muted
            : entry.key === 'input'
              ? palette.soft
              : palette.ink;
      parts.push(
        `  <rect x="${lx}" y="${legendY - 9}" width="16" height="12" rx="2" fill="${fill}" stroke="${stroke}" stroke-width="0.9"/>`,
      );
    }
    parts.push(
      `  <text x="${lx + 24}" y="${legendY}" fill="${palette.muted}" font-size="8" font-family="${escapeXml(EDITORIAL_FONTS.mono)}" letter-spacing="0.08em">${entry.label}</text>`,
    );
    lx += ceil4(24 + measureTextWidth(entry.label, 8, 'mono') + 24);
  }

  parts.push('</svg>');

  const eyebrow =
    diagram.kind === 'stateDiagram-v2'
      ? 'State Machine · Editorial Diagram'
      : diagram.kind === 'erDiagram'
        ? 'ER / Data Model · Editorial Diagram'
        : usedRoles.has('decision')
          ? 'Flowchart · Editorial Diagram'
          : 'Architecture · Editorial Diagram';

  return {
    svg: parts.join('\n'),
    width: viewW,
    height: viewH,
    eyebrow,
    nodeCount: leaves.length,
    edgeCount: routedEdges.length,
    focalCount: [...usedRoles].includes('focal')
      ? allBoxes.filter((b) => b.role === 'focal').length
      : 0,
  };
}
