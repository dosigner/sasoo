import type {
  FlowAnchorSide,
  FlowBoard,
  FlowEdge,
  FlowNode,
  FlowNote,
  FlowRegionTone,
} from './flowExplorerTypes';

export interface RectBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface PositionedNode {
  node: FlowNode;
  rect: RectBox;
  index: number;
}

export interface PositionedSection {
  id: string;
  title: string;
  region: FlowRegionTone;
  dashed: boolean;
  rect: RectBox;
}

export interface PositionedNote {
  note: FlowNote;
  rect: RectBox;
}

export interface BoardLayout {
  headerRect: RectBox;
  startCardRect?: RectBox;
  sections: PositionedSection[];
  nodes: PositionedNode[];
  traceSectionRect?: RectBox;
  traceNotes: PositionedNote[];
  traceConnectors: Array<{ x1: number; y1: number; x2: number; y2: number }>;
  notes: PositionedNote[];
  width: number;
  height: number;
}

export interface RoutedEdge {
  edge: FlowEdge;
  path: string;
  labelPos?: { x: number; y: number };
  durationSec: number;
}

const ROOT_CARD_W = 316;
const ROOT_CARD_GAP = 152;
const ROOT_START_Y = 176;
const SUB_NODE_W = 264;
const SUB_NODE_GAP_X = 118;
const SUB_NODE_GAP_Y = 44;
const SECTION_PAD_X = 24;
const SECTION_PAD_TOP = 24;
const SECTION_PAD_BOTTOM = 24;
const SECTION_GAP_X = 64;
const SECTION_GAP_Y = 104;
const LAYER_W = 340;
const LAYER_GAP_X = 56;
const LAYER_GAP_Y = 76;
const DETOUR_GAP = 28;
const DETOUR_STEP = 18;

/** Approximate visible length of text containing inline LaTeX commands. */
function visibleTextLen(text: string): number {
  if (!text) return 0;
  return text
    .replace(/\\(?:mathcal|mathrm|operatorname|text|mathbf|mathbb|left|right|big|Big)\b/g, '')
    .replace(/\\(?:frac|dfrac)/g, ' ')
    .replace(/\\[a-zA-Z]+/g, 'x')
    .replace(/[$^{}\\_]/g, '')
    .length;
}

function estimateLines(text: string, charsPerLine: number): number {
  if (!text) return 0;
  return Math.max(1, Math.ceil(visibleTextLen(text) / Math.max(8, charsPerLine)));
}

/** Deterministic conservative height estimator so cards never overlap vertically. */
export function estimateNodeHeight(node: FlowNode, isRoot: boolean, width: number): number {
  const charsPerLine = Math.max(14, Math.floor((width - 36) / 10.5));
  if (isRoot) {
    const titleLines = estimateLines(node.title, Math.floor(charsPerLine * 0.78));
    const summaryLines = estimateLines(node.summary, charsPerLine);
    const hasStatus = node.status !== 'reported' ? 30 : 0;
    const hasSchematic = node.schematic ? 124 : 0;
    return 44 + titleLines * 32 + hasSchematic + summaryLines * 24 + hasStatus;
  }
  const titleLines = estimateLines(node.title, Math.floor(charsPerLine * 0.85));
  const subLines = node.subtitle ? estimateLines(node.subtitle, Math.floor(charsPerLine * 0.95)) : 0;
  const summaryLines = estimateLines(node.summary, charsPerLine);
  const badgeH = node.badge ? 30 : 0;
  const statusH = node.status !== 'reported' ? 30 : 0;
  return 40 + titleLines * 26 + subLines * 24 + summaryLines * 22 + badgeH + statusH;
}

function estimateNoteHeight(note: FlowNote, width: number): number {
  const charsPerLine = Math.max(18, Math.floor((width - 36) / 9.8));
  const bodyLines = estimateLines(note.body, charsPerLine);
  const highlightH = note.highlight ? 44 : 0;
  const bulletLines = (note.bullets ?? []).reduce(
    (sum, line) => sum + estimateLines(line, charsPerLine - 3),
    0,
  );
  return 54 + highlightH + bodyLines * 23 + bulletLines * 23 + (note.bullets?.length ? 8 : 0);
}

/** Line count with Hangul and CJK at full width. */
function wrappedLines(text: string, fontPx: number, width: number): number {
  const units = [...text.replace(/\\[a-zA-Z]+/g, 'x').replace(/[$^{}\\_]/g, '')].reduce((sum, ch) => sum + (ch.charCodeAt(0) > 0x2e80 ? 1 : 0.58), 0);
  // Words do not break, so a line is never completely full.
  return text ? Math.ceil((units * fontPx) / (width * 0.88)) : 0;
}

/** Top-down rows for a board whose nodes carry a layer. Cards in one row share a height. */
function computeLayeredLayout(board: FlowBoard): BoardLayout {
  const big = board.kind === 'root';
  const rows: FlowNode[][] = [];
  for (const node of [...board.nodes].sort((a, b) => (a.order ?? 0) - (b.order ?? 0))) {
    (rows[node.layer ?? 0] ??= []).push(node);
  }
  const filled = rows.filter(Boolean);
  const rowWidth = (row: FlowNode[]) => row.length * (LAYER_W + LAYER_GAP_X) - LAYER_GAP_X;
  const contentW = Math.max(720, ...filled.map(rowWidth));

  const headerH =
    wrappedLines(board.title, 36, contentW) * 44 + wrappedLines(board.subtitle, 18, contentW) * 27 + 6;
  const center = new Map<string, number>();
  const nodes: PositionedNode[] = [];
  let y = headerH + 44;
  for (const row of filled) {
    // Put each card under the cards that feed it.
    const pull = new Map(row.map((node) => {
      const sources = board.edges
        .filter((e) => e.to === node.id && e.detour === undefined && center.has(e.from))
        .map((e) => center.get(e.from)!);
      return [node.id, sources.length ? sources.reduce((a, b) => a + b, 0) / sources.length : contentW / 2];
    }));
    row.sort((a, b) => pull.get(a.id)! - pull.get(b.id)! || (a.order ?? 0) - (b.order ?? 0));
    const inner = LAYER_W - 36;
    const h = Math.max(...row.map((node) =>
      32
        + wrappedLines(node.title, big ? 24 : 19, inner - 24) * (big ? 31 : 25) + 5
        + wrappedLines(node.summary, big ? 16.5 : 15, inner) * (big ? 25 : 22) + 5
        + (node.badge || node.statusLabel || node.status !== 'reported' ? 30 : 0)));
    let x = (contentW - rowWidth(row)) / 2;
    for (const node of row) {
      center.set(node.id, x + LAYER_W / 2);
      nodes.push({ node, index: nodes.length, rect: { x, y, w: LAYER_W, h } });
      x += LAYER_W + LAYER_GAP_X;
    }
    y += h + LAYER_GAP_Y;
  }
  y -= LAYER_GAP_Y;

  const notes = (board.notes ?? []).map((note) => {
    const h = 64
      + wrappedLines(note.body, 14.5, contentW - 36) * 23
      + (note.bullets ?? []).reduce((sum, line) => sum + wrappedLines(line, 14.5, contentW - 56) * 23, 0);
    const rect = { x: 0, y: y + 40, w: contentW, h };
    y += 40 + h;
    return { note, rect };
  });
  const detours = board.edges.filter((e) => e.detour !== undefined);
  // The lane labels are centered on their line, so leave half of one outside.
  const laneW = detours.length
    ? DETOUR_GAP + DETOUR_STEP * detours.length + (detours.some((e) => e.label) ? 110 : 0)
    : 0;
  return {
    headerRect: { x: 0, y: 0, w: contentW, h: headerH },
    sections: [],
    nodes,
    traceNotes: [],
    traceConnectors: [],
    notes,
    width: contentW + laneW,
    height: y + 24,
  };
}

/**
 * Compute deterministic non-overlapping canvas geometry for any FlowBoard.
 * No pixel coordinates need to be authored by an LLM.
 */
export function computeBoardLayout(board: FlowBoard): BoardLayout {
  if (board.nodes.length > 0 && board.nodes.every((n) => n.layer !== undefined)) {
    return computeLayeredLayout(board);
  }
  const isRoot = board.kind === 'root';
  const nodes: PositionedNode[] = [];
  const sections: PositionedSection[] = [];
  const traceNotes: PositionedNote[] = [];
  const traceConnectors: BoardLayout['traceConnectors'] = [];
  const notes: PositionedNote[] = [];

  const headerRect: RectBox = { x: 0, y: 0, w: board.startCard ? 1040 : 1220, h: 118 };
  let startCardRect: RectBox | undefined;

  if (isRoot) {
    const ordered = [...board.nodes].sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
    const cardHeights = ordered.map((n) =>
      estimateNodeHeight(n, true, n.width ?? ROOT_CARD_W),
    );
    const uniformH = Math.max(296, ...cardHeights);
    let cursorX = 0;

    ordered.forEach((node, index) => {
      const w = node.width ?? ROOT_CARD_W;
      nodes.push({
        node,
        index,
        rect: { x: cursorX, y: ROOT_START_Y, w, h: uniformH },
      });
      cursorX += w + ROOT_CARD_GAP;
    });

    const rowWidth = Math.max(1180, cursorX - ROOT_CARD_GAP);

    if (board.startCard) {
      const scW = 392;
      const scX = Math.max(headerRect.w + 36, rowWidth - scW);
      startCardRect = { x: scX, y: -4, w: scW, h: 112 };
    }

    let bottomY = ROOT_START_Y + uniformH + 102;

    let traceSectionRect: RectBox | undefined;
    if (board.traceNotes && board.traceNotes.length > 0) {
      const count = board.traceNotes.length;
      const alignToRoot = count === nodes.length;
      const headerBandH = 48;
      const innerPadBottom = 20;

      const slotBoxes = alignToRoot
        ? nodes.map((pn) => ({ x: pn.rect.x, w: pn.rect.w }))
        : (() => {
            const gap = 36;
            const noteW = Math.max(240, Math.floor((rowWidth - gap * (count - 1)) / count));
            return board.traceNotes!.map((_, idx) => ({ x: idx * (noteW + gap), w: noteW }));
          })();

      const maxTraceH = Math.max(
        148,
        ...board.traceNotes.map((n, idx) => estimateNoteHeight(n, slotBoxes[idx].w)),
      );

      traceSectionRect = {
        x: -22,
        y: bottomY,
        w: rowWidth + 44,
        h: headerBandH + maxTraceH + innerPadBottom,
      };

      const cardY = bottomY + headerBandH;
      board.traceNotes.forEach((note, idx) => {
        const slot = slotBoxes[idx];
        traceNotes.push({
          note,
          rect: {
            x: slot.x,
            y: cardY,
            w: slot.w,
            h: maxTraceH,
          },
        });
        if (idx > 0) {
          const prevSlot = slotBoxes[idx - 1];
          const midY = cardY + maxTraceH / 2;
          traceConnectors.push({
            x1: prevSlot.x + prevSlot.w + 18,
            y1: midY,
            x2: slot.x - 18,
            y2: midY,
          });
        }
      });
      bottomY += traceSectionRect.h + 24;
    }

    if (board.notes && board.notes.length > 0) {
      const cols = Math.min(2, board.notes.length);
      const gap = 24;
      const noteW = Math.floor((rowWidth - gap * (cols - 1)) / cols);
      let rowY = bottomY;
      for (let i = 0; i < board.notes.length; i += cols) {
        const slice = board.notes.slice(i, i + cols);
        const rowH = Math.max(52, ...slice.map((n) => Math.min(72, estimateNoteHeight(n, noteW) - 24)));
        slice.forEach((note, colIdx) => {
          notes.push({
            note,
            rect: { x: colIdx * (noteW + gap), y: rowY, w: noteW, h: rowH },
          });
        });
        rowY += rowH + 20;
      }
      bottomY = rowY;
    }

    const totalW = Math.max(
      rowWidth + 48,
      startCardRect ? startCardRect.x + startCardRect.w + 24 : 0,
    );
    return {
      headerRect,
      startCardRect,
      sections,
      nodes,
      traceSectionRect,
      traceNotes,
      traceConnectors,
      notes,
      width: totalW,
      height: bottomY + 18,
    };
  }

  // Subflow & Foundations boards: group nodes by section, arrange sections by (band, column)
  const nodesBySection = new Map<string, FlowNode[]>();
  const orphanNodes: FlowNode[] = [];
  for (const node of board.nodes) {
    if (node.sectionId) {
      const list = nodesBySection.get(node.sectionId) ?? [];
      list.push(node);
      nodesBySection.set(node.sectionId, list);
    } else {
      orphanNodes.push(node);
    }
  }

  const sectionSpecs = [...board.sections].sort(
    (a, b) => a.band - b.band || a.column - b.column,
  );

  // Measure each section's internal box before placing bands
  interface MeasuredSection {
    spec: (typeof sectionSpecs)[number];
    w: number;
    h: number;
    localNodes: Array<{ node: FlowNode; rx: number; ry: number; w: number; h: number }>;
  }

  const measuredSections: MeasuredSection[] = sectionSpecs.map((spec) => {
    const members = [...(nodesBySection.get(spec.id) ?? [])].sort(
      (a, b) => (a.order ?? 0) - (b.order ?? 0),
    );
    const mode = spec.layout ?? (board.kind === 'foundations' ? 'column' : 'row');
    const localNodes: MeasuredSection['localNodes'] = [];

    if (mode === 'column') {
      let curY = SECTION_PAD_TOP;
      let maxW = SUB_NODE_W;
      for (const node of members) {
        const w = node.width ?? SUB_NODE_W;
        const h = estimateNodeHeight(node, false, w);
        localNodes.push({ node, rx: SECTION_PAD_X, ry: curY, w, h });
        curY += h + SUB_NODE_GAP_Y;
        maxW = Math.max(maxW, w);
      }
      const h = Math.max(
        180,
        (members.length > 0 ? curY - SUB_NODE_GAP_Y : SECTION_PAD_TOP) + SECTION_PAD_BOTTOM,
      );
      return { spec, w: maxW + SECTION_PAD_X * 2, h, localNodes };
    }

    if (mode === 'grid') {
      const cols = Math.max(1, spec.gridColumns ?? 2);
      const cellW = Math.max(SUB_NODE_W, ...members.map((m) => m.width ?? SUB_NODE_W));
      let curY = SECTION_PAD_TOP;
      for (let i = 0; i < members.length; i += cols) {
        const rowSlice = members.slice(i, i + cols);
        const rowH = Math.max(
          132,
          ...rowSlice.map((m) => estimateNodeHeight(m, false, m.width ?? cellW)),
        );
        rowSlice.forEach((node, cIdx) => {
          localNodes.push({
            node,
            rx: SECTION_PAD_X + cIdx * (cellW + SUB_NODE_GAP_X),
            ry: curY,
            w: node.width ?? cellW,
            h: rowH,
          });
        });
        curY += rowH + SUB_NODE_GAP_Y;
      }
      const usedCols = Math.min(cols, Math.max(1, members.length));
      const w = SECTION_PAD_X * 2 + usedCols * cellW + Math.max(0, usedCols - 1) * SUB_NODE_GAP_X;
      const h = Math.max(
        180,
        (members.length > 0 ? curY - SUB_NODE_GAP_Y : SECTION_PAD_TOP) + SECTION_PAD_BOTTOM,
      );
      return { spec, w, h, localNodes };
    }

    // Default: 'row'
    let curX = SECTION_PAD_X;
    const heights = members.map((m) => estimateNodeHeight(m, false, m.width ?? SUB_NODE_W));
    const uniformH = Math.max(136, ...heights);
    for (const node of members) {
      const w = node.width ?? SUB_NODE_W;
      localNodes.push({ node, rx: curX, ry: SECTION_PAD_TOP, w, h: uniformH });
      curX += w + SUB_NODE_GAP_X;
    }
    const w = Math.max(
      SUB_NODE_W + SECTION_PAD_X * 2,
      (members.length > 0 ? curX - SUB_NODE_GAP_X : SECTION_PAD_X) + SECTION_PAD_X,
    );
    const h = SECTION_PAD_TOP + uniformH + SECTION_PAD_BOTTOM;
    return { spec, w, h, localNodes };
  });

  // Place bands top-to-bottom
  const bands = new Map<number, MeasuredSection[]>();
  for (const ms of measuredSections) {
    const list = bands.get(ms.spec.band) ?? [];
    list.push(ms);
    bands.set(ms.spec.band, list);
  }
  const sortedBandKeys = [...bands.keys()].sort((a, b) => a - b);

  let cursorY = 196;
  let globalNodeIdx = 0;
  let maxRight = headerRect.w;

  for (const bandKey of sortedBandKeys) {
    const rowSections = bands.get(bandKey) ?? [];
    let cursorX = 0;
    const bandMaxH = Math.max(160, ...rowSections.map((s) => s.h));

    for (const ms of rowSections) {
      sections.push({
        id: ms.spec.id,
        title: ms.spec.title,
        region: ms.spec.region ?? board.region,
        dashed: !!ms.spec.dashed,
        rect: { x: cursorX, y: cursorY, w: ms.w, h: bandMaxH },
      });
      for (const ln of ms.localNodes) {
        nodes.push({
          node: ln.node,
          index: globalNodeIdx++,
          rect: {
            x: cursorX + ln.rx,
            y: cursorY + ln.ry,
            w: ln.w,
            h: ln.h,
          },
        });
      }
      cursorX += ms.w + SECTION_GAP_X;
    }
    maxRight = Math.max(maxRight, cursorX - SECTION_GAP_X);
    cursorY += bandMaxH + SECTION_GAP_Y;
  }

  // Place any ungrouped orphan nodes neatly in a row below
  if (orphanNodes.length > 0) {
    let curX = 0;
    const maxH = Math.max(
      136,
      ...orphanNodes.map((n) => estimateNodeHeight(n, false, n.width ?? SUB_NODE_W)),
    );
    for (const node of orphanNodes) {
      const w = node.width ?? SUB_NODE_W;
      nodes.push({
        node,
        index: globalNodeIdx++,
        rect: { x: curX, y: cursorY, w, h: maxH },
      });
      curX += w + SUB_NODE_GAP_X;
    }
    maxRight = Math.max(maxRight, curX - SUB_NODE_GAP_X);
    cursorY += maxH + 56;
  }

  // Bottom notes strip
  if (board.notes && board.notes.length > 0) {
    const cols = Math.min(2, board.notes.length);
    const gap = 32;
    const usableW = Math.max(880, maxRight);
    const noteW = Math.floor((usableW - gap * (cols - 1)) / cols);
    let rowY = cursorY;
    for (let i = 0; i < board.notes.length; i += cols) {
      const slice = board.notes.slice(i, i + cols);
      const rowH = Math.max(104, ...slice.map((n) => estimateNoteHeight(n, noteW)));
      slice.forEach((note, cIdx) => {
        notes.push({
          note,
          rect: { x: cIdx * (noteW + gap), y: rowY, w: noteW, h: rowH },
        });
      });
      rowY += rowH + 28;
    }
    cursorY = rowY;
  }

  if (board.startCard) {
    const scW = 370;
    startCardRect = {
      x: Math.max(headerRect.w + 24, maxRight - scW),
      y: -4,
      w: scW,
      h: 108,
    };
    maxRight = Math.max(maxRight, startCardRect.x + startCardRect.w);
  }

  return {
    headerRect,
    startCardRect,
    sections,
    nodes,
    traceNotes,
    traceConnectors,
    notes,
    width: Math.max(maxRight + 32, 960),
    height: Math.max(cursorY + 32, 480),
  };
}

function anchorPoint(box: RectBox, side: FlowAnchorSide): [number, number] {
  switch (side) {
    case 'r':
      return [box.x + box.w, box.y + box.h / 2];
    case 'l':
      return [box.x, box.y + box.h / 2];
    case 't':
      return [box.x + box.w / 2, box.y];
    case 'b':
      return [box.x + box.w / 2, box.y + box.h];
  }
}

function isHorizontal(side: FlowAnchorSide): boolean {
  return side === 'l' || side === 'r';
}

function inferSides(a: RectBox, b: RectBox, feedback?: boolean): [FlowAnchorSide, FlowAnchorSide] {
  if (feedback) return ['b', 'b'];
  const acx = a.x + a.w / 2;
  const acy = a.y + a.h / 2;
  const bcx = b.x + b.w / 2;
  const bcy = b.y + b.h / 2;
  const dx = bcx - acx;
  const dy = bcy - acy;

  // Same horizontal band -> left/right
  if (Math.abs(dy) < Math.min(a.h, b.h) * 0.65) {
    return dx >= 0 ? ['r', 'l'] : ['l', 'r'];
  }
  // Mostly vertical stack -> bottom/top
  if (Math.abs(dx) < Math.max(a.w, b.w) * 0.75) {
    return dy >= 0 ? ['b', 't'] : ['t', 'b'];
  }
  // Cross-band diagonal: exit toward the target vertically or horizontally cleanly
  if (dy > 0) return ['b', 't'];
  return dx >= 0 ? ['r', 'l'] : ['l', 'r'];
}

/**
 * Route orthogonal rounded-corner SVG paths between measured node rectangles.
 * Mirrors the clean aesthetic of a3_motion_control_explorer's `wires()`.
 */
export function routeFlowEdges(
  edges: FlowEdge[],
  boxes: Record<string, RectBox>,
): RoutedEdge[] {
  const result: RoutedEdge[] = [];
  const right = Math.max(0, ...Object.values(boxes).map((b) => b.x + b.w));

  for (const edge of edges) {
    const boxA = boxes[edge.from];
    const boxB = boxes[edge.to];
    if (!boxA || !boxB) continue;

    const [inferredA, inferredB] = inferSides(boxA, boxB, edge.feedback);
    const sa = edge.fromSide ?? inferredA;
    const sb = edge.toSide ?? inferredB;

    const p: [number, number] = [...anchorPoint(boxA, sa)];
    const q: [number, number] = [...anchorPoint(boxB, sb)];

    if (isHorizontal(sa) && isHorizontal(sb) && sa !== sb && Math.abs(p[1] - q[1]) < 28) {
      const y = (p[1] + q[1]) / 2;
      p[1] = y;
      q[1] = y;
    }

    let pts: Array<[number, number]>;
    if (edge.detour !== undefined) {
      const x = right + DETOUR_GAP + DETOUR_STEP * edge.detour;
      const shift = 5 * (edge.detour % 4);
      const out = p[1] + 13 + shift;
      const back = q[1] - 15 - shift;
      pts = [p, [p[0], out], [x, out], [x, back], [q[0], back], q];
    } else if (sa === sb) {
      const off = edge.offset ?? (edge.feedback ? 48 : 38);
      if (isHorizontal(sa)) {
        const x = sa === 'r' ? Math.max(p[0], q[0]) + off : Math.min(p[0], q[0]) - off;
        pts = [p, [x, p[1]], [x, q[1]], q];
      } else {
        const y = sa === 'b' ? Math.max(p[1], q[1]) + off : Math.min(p[1], q[1]) - off;
        pts = [p, [p[0], y], [q[0], y], q];
      }
    } else if (isHorizontal(sa) && isHorizontal(sb)) {
      const midX = (p[0] + q[0]) / 2;
      pts = [p, [midX, p[1]], [midX, q[1]], q];
    } else if (!isHorizontal(sa) && !isHorizontal(sb)) {
      const midY = (p[1] + q[1]) / 2 + (edge.lane ?? 0);
      pts = [p, [p[0], midY], [q[0], midY], q];
    } else {
      pts = [p, isHorizontal(sa) ? [q[0], p[1]] : [p[0], q[1]], q];
    }

    if (
      edge.detour === undefined &&
      ((Math.abs(p[0] - q[0]) < 1 && !isHorizontal(sa) && sa !== sb) ||
        (Math.abs(p[1] - q[1]) < 1 && isHorizontal(sa) && sa !== sb))
    ) {
      pts = [p, q];
    }

    const dedup: Array<[number, number]> = [];
    for (const pt of pts) {
      const prev = dedup[dedup.length - 1];
      if (!prev || Math.hypot(pt[0] - prev[0], pt[1] - prev[1]) > 1) {
        dedup.push(pt);
      }
    }
    if (dedup.length < 2) continue;

    let d = `M${dedup[0][0].toFixed(1)},${dedup[0][1].toFixed(1)}`;
    for (let i = 1; i < dedup.length - 1; i++) {
      const A = dedup[i - 1];
      const B = dedup[i];
      const C = dedup[i + 1];
      const l1 = Math.hypot(B[0] - A[0], B[1] - A[1]);
      const l2 = Math.hypot(C[0] - B[0], C[1] - B[1]);
      const r = Math.min(16, l1 / 2, l2 / 2);
      const p1x = B[0] + ((A[0] - B[0]) * r) / l1;
      const p1y = B[1] + ((A[1] - B[1]) * r) / l1;
      const p2x = B[0] + ((C[0] - B[0]) * r) / l2;
      const p2y = B[1] + ((C[1] - B[1]) * r) / l2;
      d += `L${p1x.toFixed(1)},${p1y.toFixed(1)}Q${B[0].toFixed(1)},${B[1].toFixed(1)} ${p2x.toFixed(1)},${p2y.toFixed(1)}`;
    }
    const last = dedup[dedup.length - 1];
    d += `L${last[0].toFixed(1)},${last[1].toFixed(1)}`;

    let labelPos: { x: number; y: number } | undefined;
    if (edge.label) {
      let bestLen = -1;
      let bestIdx = 1;
      for (let i = 1; i < dedup.length; i++) {
        const len = Math.hypot(
          dedup[i][0] - dedup[i - 1][0],
          dedup[i][1] - dedup[i - 1][1],
        );
        if (len > bestLen) {
          bestLen = len;
          bestIdx = i;
        }
      }
      const isVerticalCross =
        Math.abs(dedup[bestIdx][0] - dedup[bestIdx - 1][0]) < 2 &&
        dedup[bestIdx][1] - dedup[bestIdx - 1][1] > 70;
      const t = edge.labelAt ?? (isVerticalCross ? 0.34 : 0.5);
      const A = dedup[bestIdx - 1];
      const B = dedup[bestIdx];
      labelPos = {
        x: A[0] + (B[0] - A[0]) * t,
        y: A[1] + (B[1] - A[1]) * t,
      };
    }

    result.push({
      edge,
      path: d,
      labelPos,
      durationSec: edge.feedback || edge.offset || edge.detour !== undefined ? 4.4 : 2.6,
    });
  }

  return result;
}
