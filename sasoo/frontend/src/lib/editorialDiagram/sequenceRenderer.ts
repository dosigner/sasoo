/**
 * Editorial Sequence Diagram SVG renderer implementing
 * cathrynlavery/diagram-design/references/type-sequence.md:
 * - Actors in a horizontal row on a 4px grid
 * - Dashed vertical lifelines drawn behind everything
 * - Activation bars (w=8 hairline rects) on active intervals
 * - Combined fragment frames (ALT / OPT / LOOP / PAR / CRITICAL / RECT)
 * - Sync (solid+filled), Return (dashed+filled), Async (dashed+open), Headline (accent)
 * - Self-message rounded U-loops, autonumber badges, italic editorial notes
 * - Horizontal bottom legend strip & accessible <title>/<desc> contract
 */

import type { IrDiagram, IrSequenceFragment } from './mermaidIr';
import type { RenderedSvg } from './flowchartRenderer';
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

interface ActorLayout {
  id: string;
  label: string;
  lines: string[];
  isFocal: boolean;
  cx: number;
  x: number;
  y: number;
  w: number;
  h: number;
}

export function renderSequenceSvg(
  diagram: IrDiagram,
  palette: EditorialPalette,
  options: { title?: string; description?: string; idPrefix?: string } = {},
): RenderedSvg {
  const actorsRaw = diagram.nodes.filter((n) => !n.container);
  const edges = diagram.edges;

  // Pick at most 1 focal actor (the central coordinator with highest message degree)
  let focalActorId: string | null = null;
  if (actorsRaw.length >= 3) {
    const top = [...actorsRaw].sort(
      (a, b) => b.inDegree + b.outDegree - (a.inDegree + a.outDegree) || a.id.localeCompare(b.id),
    )[0];
    if (top && top.inDegree + top.outDegree > 0) focalActorId = top.id;
  }

  // Size actor header boxes on 4px grid
  const actorBoxes: ActorLayout[] = actorsRaw.map((node) => {
    const lines = wrapLabelLines(node.label, 140, 12, 'sans', 2);
    const widest = lines.reduce(
      (max, line) => Math.max(max, measureTextWidth(line, 12, 'sans')),
      0,
    );
    const w = ceil4(Math.max(116, Math.min(180, widest + 28)));
    const h = ceil4(Math.max(48, lines.length * 16 + 24));
    return {
      id: node.id,
      label: node.label,
      lines,
      isFocal: node.id === focalActorId,
      cx: 0,
      x: 0,
      y: 36,
      w,
      h,
    };
  });

  const actorIndex = new Map<string, number>();
  actorBoxes.forEach((a, idx) => actorIndex.set(a.id, idx));

  // Compute adaptive column gaps so adjacent message labels fit cleanly without hitting lifelines
  const colGaps: number[] = Array.from(
    { length: Math.max(0, actorBoxes.length - 1) },
    () => 180,
  );
  for (const edge of edges) {
    const si = actorIndex.get(edge.source);
    const ti = actorIndex.get(edge.target);
    if (si === undefined || ti === undefined) continue;
    const isKo = containsCjkOrHangul(edge.label);
    const fs = isKo ? 11 : 9;
    const labelW = measureTextWidth(edge.label.slice(0, 34), fs, isKo ? 'sans' : 'mono');
    if (si === ti) {
      // Reserve space right of this lifeline so a self-message label never crosses the next lifeline
      if (si < colGaps.length) {
        colGaps[si] = Math.max(colGaps[si], ceil4(Math.min(296, 56 + labelW + 24)));
      }
      continue;
    }
    const lo = Math.min(si, ti);
    const hi = Math.max(si, ti);
    const span = hi - lo;
    const neededPerCol = ceil4(Math.min(264, Math.max(176, (labelW + 48) / span)));
    for (let c = lo; c < hi; c += 1) {
      colGaps[c] = Math.max(colGaps[c], neededPerCol);
    }
  }

  // Position actors horizontally on 4px grid
  const headerH = Math.max(48, ...actorBoxes.map((a) => a.h));
  let curCx = ceil4(48 + (actorBoxes[0]?.w ?? 120) / 2);
  actorBoxes.forEach((a, idx) => {
    a.h = headerH;
    a.cx = snap4(curCx);
    a.x = snap4(a.cx - a.w / 2);
    if (idx < actorBoxes.length - 1) {
      const minNoOverlap = Math.ceil((a.w + actorBoxes[idx + 1].w) / 2) + 32;
      curCx += ceil4(Math.max(colGaps[idx], minNoOverlap));
    }
  });

  const actorById = new Map(actorBoxes.map((a) => [a.id, a]));

  // Assign Y coordinates to every message row on 4px grid (accounting for fragments & notes)
  const fragStartsAt = new Map<number, IrSequenceFragment[]>();
  const regionDividersAt = new Map<number, Array<{ frag: IrSequenceFragment; label: string }>>();
  for (const frag of diagram.fragments) {
    if (frag.startEdgeIndex >= edges.length) continue;
    const list = fragStartsAt.get(frag.startEdgeIndex) ?? [];
    list.push(frag);
    fragStartsAt.set(frag.startEdgeIndex, list);
    for (const reg of frag.regions) {
      const rlist = regionDividersAt.get(reg.edgeIndex) ?? [];
      rlist.push({ frag, label: reg.label });
      regionDividersAt.set(reg.edgeIndex, rlist);
    }
  }

  const notesAt = new Map<number, typeof diagram.sequenceNotes>();
  for (const note of diagram.sequenceNotes) {
    const list = notesAt.get(note.afterEdgeIndex) ?? [];
    list.push(note);
    notesAt.set(note.afterEdgeIndex, list);
  }

  const lifelineTop = snap4(36 + headerH);
  let curY = snap4(lifelineTop + 44);
  const edgeYs: number[] = [];
  const fragmentTopY = new Map<IrSequenceFragment, number>();
  const dividerYs: Array<{ frag: IrSequenceFragment; y: number; label: string }> = [];
  const noteLayouts: Array<{ x: number; y: number; w: number; h: number; lines: string[] }> = [];

  const placeNotes = (afterIdx: number) => {
    const notes = notesAt.get(afterIdx) ?? [];
    for (const note of notes) {
      const lines = wrapLabelLines(note.text, 220, 11, 'sans', 3);
      const widest = lines.reduce(
        (m, l) => Math.max(m, measureTextWidth(l, 11, 'sans')),
        0,
      );
      const nw = ceil4(Math.max(120, Math.min(248, widest + 24)));
      const nh = ceil4(lines.length * 16 + 16);
      const involved = note.actors
        .map((id) => actorById.get(id))
        .filter((a): a is ActorLayout => Boolean(a));
      let nx = 48;
      if (involved.length > 0) {
        const minCx = Math.min(...involved.map((a) => a.cx));
        const maxCx = Math.max(...involved.map((a) => a.cx));
        if (note.placement === 'left') nx = snap4(minCx - nw - 16);
        else if (note.placement === 'right') nx = snap4(maxCx + 16);
        else nx = snap4((minCx + maxCx) / 2 - nw / 2);
      }
      noteLayouts.push({ x: Math.max(24, nx), y: curY, w: nw, h: nh, lines });
      curY += ceil4(nh + 24);
    }
  };

  placeNotes(0);

  for (let i = 0; i < edges.length; i += 1) {
    const startingFrags = fragStartsAt.get(i) ?? [];
    if (startingFrags.length > 0) {
      for (const frag of startingFrags) {
        fragmentTopY.set(frag, curY - 12);
        curY += frag.kind === 'rect' ? 16 : 36;
      }
    }
    const divs = regionDividersAt.get(i) ?? [];
    if (divs.length > 0) {
      for (const div of divs) {
        dividerYs.push({ frag: div.frag, y: curY - 12, label: div.label });
        curY += 28;
      }
    }

    edgeYs.push(curY);
    const isSelf = edges[i].source === edges[i].target;
    curY += isSelf ? 64 : 52;

    placeNotes(i + 1);
  }

  const lifelineBottom = ceil4(Math.max(curY + 12, lifelineTop + 120));
  const legendTop = ceil4(lifelineBottom + 28);

  // Pick 1 headline accent message (last return or first thick/primary success message)
  let headlineEdgeIdx = -1;
  for (let i = edges.length - 1; i >= 0; i -= 1) {
    if (edges[i].style === 'dashed' && edges[i].arrowhead === 'arrow') {
      headlineEdgeIdx = i;
      break;
    }
  }
  if (headlineEdgeIdx === -1 && edges.length > 0) {
    headlineEdgeIdx = edges.length - 1;
  }

  // Compute canvas width considering rightmost actor, self-loops, and notes
  const rightmostActorEdge = actorBoxes.length
    ? actorBoxes[actorBoxes.length - 1].x + actorBoxes[actorBoxes.length - 1].w
    : 320;
  let maxSelfRight = rightmostActorEdge;
  edges.forEach((edge) => {
    if (edge.source === edge.target) {
      const actor = actorById.get(edge.source);
      if (actor) {
        const isKo = containsCjkOrHangul(edge.label);
        const lw = measureTextWidth(edge.label.slice(0, 28), isKo ? 11 : 9, isKo ? 'sans' : 'mono');
        maxSelfRight = Math.max(maxSelfRight, actor.cx + 44 + lw + 24);
      }
    }
  });
  const maxNoteRight = noteLayouts.reduce((m, n) => Math.max(m, n.x + n.w), 0);
  const viewW = ceil4(Math.max(680, rightmostActorEdge + 48, maxSelfRight + 24, maxNoteRight + 32));
  const viewH = ceil4(legendTop + 56);

  const prefix = slugifyId(options.idPrefix || options.title || 'sequence', 'sequence');
  const titleId = `${prefix}-title`;
  const descId = `${prefix}-desc`;
  const titleText = options.title?.trim() || 'Sequence diagram';
  const descText =
    options.description?.trim() ||
    `Sequence interaction across ${actorBoxes.length} participants and ${edges.length} messages.`;

  const mArrow = `${prefix}-arrow`;
  const mAccent = `${prefix}-arrow-accent`;
  const mLink = `${prefix}-arrow-link`;
  const mOpen = `${prefix}-arrow-open`;
  const mCross = `${prefix}-arrow-cross`;

  const parts: string[] = [];
  parts.push(
    `<svg viewBox="0 0 ${viewW} ${viewH}" width="${viewW}" height="${viewH}" xmlns="http://www.w3.org/2000/svg" role="img" aria-labelledby="${titleId} ${descId}">`,
  );
  parts.push(`  <title id="${titleId}">${escapeXml(titleText.slice(0, 60))}</title>`);
  parts.push(`  <desc id="${descId}">${escapeXml(descText.slice(0, 220))}</desc>`);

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
    `    <marker id="${mOpen}" markerWidth="8" markerHeight="6" refX="7" refY="3" orient="auto"><polyline points="0 0, 8 3, 0 6" fill="none" stroke="${palette.muted}" stroke-width="1.2"/></marker>`,
  );
  parts.push(
    `    <marker id="${mCross}" markerWidth="8" markerHeight="8" refX="4" refY="4" orient="auto"><path d="M 1.5,1.5 L 6.5,6.5 M 6.5,1.5 L 1.5,6.5" stroke="${palette.muted}" stroke-width="1.2" fill="none"/></marker>`,
  );
  parts.push('  </defs>');

  // 1. Clean paper background
  parts.push(`  <rect width="${viewW}" height="${viewH}" fill="${palette.paper}"/>`);

  // 2. Combined fragment frames (painted behind lifelines; guard labels painted after lifelines so they mask lifelines cleanly)
  const fragBounds = new Map<IrSequenceFragment, { x: number; w: number }>();
  const guardLabelParts: string[] = [];
  for (const frag of diagram.fragments) {
    if (frag.startEdgeIndex >= edges.length) continue;
    const endIdx = Math.min(edges.length - 1, Math.max(frag.startEdgeIndex, frag.endEdgeIndex));
    const involvedIds = new Set<string>();
    for (let idx = frag.startEdgeIndex; idx <= endIdx; idx += 1) {
      involvedIds.add(edges[idx].source);
      involvedIds.add(edges[idx].target);
    }
    const cxs = [...involvedIds]
      .map((id) => actorById.get(id)?.cx)
      .filter((v): v is number => v !== undefined);
    if (cxs.length === 0) continue;

    const fx = snap4(Math.max(20, Math.min(...cxs) - 36 - frag.depth * 8));
    const fr = ceil4(Math.min(viewW - 20, Math.max(...cxs) + 36 + frag.depth * 8));
    const fw = Math.max(96, fr - fx);
    const fy = snap4(fragmentTopY.get(frag) ?? (edgeYs[frag.startEdgeIndex] - 28));
    const fBottom = ceil4(edgeYs[endIdx] + (edges[endIdx].source === edges[endIdx].target ? 44 : 24));
    const fh = Math.max(48, fBottom - fy);
    fragBounds.set(frag, { x: fx, w: fw });

    parts.push(
      `  <rect x="${fx}" y="${fy}" width="${fw}" height="${fh}" rx="4" fill="${palette.fragmentFill}" stroke="${palette.fragmentStroke}" stroke-width="1"/>`,
    );

    if (frag.kind !== 'rect') {
      const op = frag.kind.toUpperCase();
      const tabW = ceil4(measureTextWidth(op, 8, 'mono') + 16);
      parts.push(
        `  <rect x="${fx}" y="${fy}" width="${tabW}" height="16" rx="2" fill="${palette.paper}" stroke="${palette.fragmentStroke}" stroke-width="1"/>`,
      );
      parts.push(
        `  <text x="${fx + tabW / 2}" y="${fy + 11}" fill="${palette.muted}" font-size="8" font-weight="500" font-family="${escapeXml(EDITORIAL_FONTS.mono)}" text-anchor="middle" letter-spacing="0.12em">${op}</text>`,
      );
      if (frag.label) {
        const isKo = containsCjkOrHangul(frag.label);
        const guardText = `[${frag.label}]`;
        const gw = ceil4(measureTextWidth(guardText, isKo ? 11 : 8, isKo ? 'sans' : 'mono') + 10);
        const gh = isKo ? 16 : 12;
        const gx = snap4(fx + tabW + 6);
        const gy = snap4(fy + 1);
        guardLabelParts.push(
          `  <rect x="${gx}" y="${gy}" width="${gw}" height="${gh}" rx="2" fill="${palette.paper}"/>`,
        );
        guardLabelParts.push(
          `  <text x="${gx + 4}" y="${gy + (isKo ? 12 : 9)}" fill="${palette.soft}" font-size="${isKo ? 11 : 8}" font-family="${escapeXml(isKo ? EDITORIAL_FONTS.sans : EDITORIAL_FONTS.mono)}">${escapeXml(guardText)}</text>`,
        );
      }
    }
  }

  for (const div of dividerYs) {
    const b = fragBounds.get(div.frag);
    if (!b) continue;
    parts.push(
      `  <line x1="${b.x + 8}" y1="${div.y}" x2="${b.x + b.w - 8}" y2="${div.y}" stroke="${palette.fragmentStroke}" stroke-width="1" stroke-dasharray="4,3"/>`,
    );
    if (div.label) {
      const isKo = containsCjkOrHangul(div.label);
      const guardText = `[${div.label}]`;
      const gw = ceil4(measureTextWidth(guardText, isKo ? 11 : 8, isKo ? 'sans' : 'mono') + 10);
      const gh = isKo ? 16 : 12;
      const gx = snap4(b.x + 10);
      const gy = snap4(div.y + 4);
      guardLabelParts.push(
        `  <rect x="${gx}" y="${gy}" width="${gw}" height="${gh}" rx="2" fill="${palette.paper}"/>`,
      );
      guardLabelParts.push(
        `  <text x="${gx + 4}" y="${gy + (isKo ? 12 : 9)}" fill="${palette.soft}" font-size="${isKo ? 11 : 8}" font-family="${escapeXml(isKo ? EDITORIAL_FONTS.sans : EDITORIAL_FONTS.mono)}">${escapeXml(guardText)}</text>`,
      );
    }
  }

  // 3. Lifelines (dashed vertical hairlines)
  for (const actor of actorBoxes) {
    parts.push(
      `  <line x1="${actor.cx}" y1="${lifelineTop}" x2="${actor.cx}" y2="${lifelineBottom}" stroke="${palette.lifelineStroke}" stroke-width="1" stroke-dasharray="3,3"/>`,
    );
  }
  parts.push(...guardLabelParts);

  // 4. Activation bars on actors that receive calls and return later
  const activeStart = new Map<string, number>();
  const activationBars: Array<{ actorId: string; y1: number; y2: number }> = [];
  edges.forEach((edge, idx) => {
    const y = edgeYs[idx];
    if (edge.activateTarget || (edge.style === 'solid' && edge.source !== edge.target && !activeStart.has(edge.target))) {
      activeStart.set(edge.target, y);
    }
    if (edge.deactivateSource || (edge.style === 'dashed' && activeStart.has(edge.source))) {
      const startY = activeStart.get(edge.source);
      if (startY !== undefined && y > startY) {
        activationBars.push({ actorId: edge.source, y1: startY, y2: y });
        activeStart.delete(edge.source);
      }
    }
  });
  for (const bar of activationBars) {
    const actor = actorById.get(bar.actorId);
    if (!actor) continue;
    parts.push(
      `  <rect x="${actor.cx - 4}" y="${bar.y1}" width="8" height="${Math.max(16, bar.y2 - bar.y1)}" fill="${palette.activationFill}" stroke="${palette.muted}" stroke-width="0.8"/>`,
    );
  }

  // 5. Message arrows + masked labels above strokes
  let hasReturn = false;
  let hasAsync = false;
  let hasHeadline = false;

  edges.forEach((edge, idx) => {
    const src = actorById.get(edge.source);
    const dst = actorById.get(edge.target);
    if (!src || !dst) return;
    const y = edgeYs[idx];

    const isAsync = edge.arrowhead === 'async';
    const isCross = edge.arrowhead === 'cross';
    const isReturn = edge.style === 'dashed' && !isAsync && !isCross;
    const isHeadline = idx === headlineEdgeIdx && !isCross;
    const isFirstExternal = idx === 0 && !isHeadline && edge.style === 'solid';

    if (isReturn) hasReturn = true;
    if (isAsync) hasAsync = true;
    if (isHeadline) hasHeadline = true;

    const stroke = isHeadline ? palette.accent : isFirstExternal ? palette.link : palette.muted;
    const sw = isHeadline ? '1.4' : '1.2';
    const dash = edge.style === 'dashed' || isAsync ? ' stroke-dasharray="5,4"' : '';

    let markerEnd = '';
    if (edge.arrowhead !== 'none') {
      if (isAsync) markerEnd = ` marker-end="url(#${mOpen})"`;
      else if (isCross) markerEnd = ` marker-end="url(#${mCross})"`;
      else {
        const ref = isHeadline ? mAccent : isFirstExternal ? mLink : mArrow;
        markerEnd = ` marker-end="url(#${ref})"`;
      }
    }
    const markerStart = edge.bidirectional
      ? ` marker-start="url(#${isHeadline ? mAccent : mArrow})"`
      : '';

    const stepNum = diagram.autonumber
      ? `${diagram.autonumberStart + idx * diagram.autonumberStep}. `
      : '';
    const fullLabel = `${stepNum}${edge.label}`.trim();
    const displayLabel = fullLabel.length > 38 ? `${fullLabel.slice(0, 37)}…` : fullLabel;
    const isKo = containsCjkOrHangul(displayLabel);
    const fs = isKo ? 11 : 9;
    const fam = isKo ? EDITORIAL_FONTS.sans : EDITORIAL_FONTS.mono;

    if (src.id === dst.id) {
      // Self-message rounded U-loop (r=8)
      const x0 = src.cx + 4;
      const lx = snap4(src.cx + 40);
      const y2 = snap4(y + 28);
      parts.push(
        `  <path d="M ${x0},${y} H ${lx - 8} Q ${lx},${y} ${lx},${y + 8} V ${y2 - 8} Q ${lx},${y2} ${lx - 8},${y2} H ${x0}" fill="none" stroke="${stroke}" stroke-width="${sw}"${dash}${markerEnd}/>`,
      );
      if (displayLabel) {
        const mw = ceil4(measureTextWidth(displayLabel, fs, isKo ? 'sans' : 'mono') + 10);
        const mh = isKo ? 16 : 14;
        const tx = lx + 8;
        const ty = snap4(y + 14 - mh / 2);
        parts.push(`  <rect x="${tx}" y="${ty}" width="${mw}" height="${mh}" rx="2" fill="${palette.paper}"/>`);
        parts.push(
          `  <text x="${tx + 5}" y="${ty + (isKo ? 12 : 10)}" fill="${isHeadline ? palette.accent : palette.soft}" font-size="${fs}" font-weight="${isKo ? 500 : 400}" font-family="${escapeXml(fam)}">${escapeXml(displayLabel)}</text>`,
        );
      }
      return;
    }

    const goingRight = dst.cx > src.cx;
    const x1 = goingRight ? src.cx + 4 : src.cx - 4;
    const x2 = goingRight ? dst.cx - 4 : dst.cx + 4;

    parts.push(
      `  <line x1="${x1}" y1="${y}" x2="${x2}" y2="${y}" stroke="${stroke}" stroke-width="${sw}"${dash}${markerStart}${markerEnd}/>`,
    );

    if (displayLabel) {
      const mw = ceil4(measureTextWidth(displayLabel, fs, isKo ? 'sans' : 'mono') + 12);
      const mh = isKo ? 16 : 14;
      const midX = snap4((x1 + x2) / 2);
      const rectX = Math.max(12, Math.min(viewW - mw - 12, snap4(midX - mw / 2)));
      // Mandatory 6–10px visible gap above arrow line
      const rectY = snap4(y - mh - 8);
      parts.push(
        `  <rect x="${rectX}" y="${rectY}" width="${mw}" height="${mh}" rx="2" fill="${palette.paper}"/>`,
      );
      parts.push(
        `  <text x="${rectX + mw / 2}" y="${rectY + (isKo ? 12 : 10)}" fill="${isHeadline ? palette.accent : palette.soft}" font-size="${fs}" font-weight="${isKo ? 500 : 400}" font-family="${escapeXml(fam)}" text-anchor="middle">${escapeXml(displayLabel)}</text>`,
      );
    }
  });

  // 6. Sequence editorial notes
  for (const note of noteLayouts) {
    parts.push(
      `  <rect x="${note.x}" y="${note.y}" width="${note.w}" height="${note.h}" rx="4" fill="${palette.paper}"/>`,
    );
    parts.push(
      `  <rect x="${note.x}" y="${note.y}" width="${note.w}" height="${note.h}" rx="4" fill="${palette.cardFill}" stroke="${palette.ruleSolid}" stroke-width="0.9"/>`,
    );
    const startY = note.y + 18;
    note.lines.forEach((line, i) => {
      parts.push(
        `  <text x="${note.x + note.w / 2}" y="${startY + i * 16}" fill="${palette.muted}" font-size="11" font-style="italic" font-family="${escapeXml(EDITORIAL_FONTS.sans)}" text-anchor="middle">${escapeXml(line)}</text>`,
      );
    });
  }

  // 7. Actor header boxes (painted last over lifelines)
  for (const a of actorBoxes) {
    const fill = a.isFocal ? palette.accentTint : palette.cardFill;
    const stroke = a.isFocal ? palette.accent : palette.ink;
    parts.push(`  <rect x="${a.x}" y="${a.y}" width="${a.w}" height="${a.h}" rx="6" fill="${palette.paper}"/>`);
    parts.push(
      `  <rect x="${a.x}" y="${a.y}" width="${a.w}" height="${a.h}" rx="6" fill="${fill}" stroke="${stroke}" stroke-width="1"/>`,
    );
    const firstBaseline = a.y + a.h / 2 - ((a.lines.length - 1) * 16) / 2 + 4;
    a.lines.forEach((line, idx) => {
      parts.push(
        `  <text x="${a.cx}" y="${firstBaseline + idx * 16}" fill="${palette.ink}" font-size="12" font-weight="600" font-family="${escapeXml(EDITORIAL_FONTS.sans)}" text-anchor="middle">${escapeXml(line)}</text>`,
      );
    });
  }

  // 8. Horizontal bottom legend strip
  parts.push(
    `  <line x1="36" y1="${legendTop}" x2="${viewW - 36}" y2="${legendTop}" stroke="${palette.rule}" stroke-width="0.8"/>`,
  );
  const legendY = legendTop + 26;
  parts.push(
    `  <text x="36" y="${legendY}" fill="${palette.muted}" font-size="8" font-weight="500" font-family="${escapeXml(EDITORIAL_FONTS.mono)}" letter-spacing="0.14em">LEGEND</text>`,
  );

  const legendItems: Array<{ label: string; stroke: string; dash?: string; marker: string }> = [
    { label: 'CALL', stroke: palette.muted, marker: mArrow },
  ];
  if (hasReturn) {
    legendItems.push({ label: 'RETURN', stroke: palette.muted, dash: '4,3', marker: mArrow });
  }
  if (hasAsync) {
    legendItems.push({ label: 'ASYNC', stroke: palette.muted, dash: '4,3', marker: mOpen });
  }
  if (hasHeadline) {
    legendItems.push({ label: 'KEY PATH', stroke: palette.accent, marker: mAccent });
  }

  let lx = 112;
  for (const item of legendItems) {
    if (lx > viewW - 112) break;
    parts.push(
      `  <line x1="${lx}" y1="${legendY - 3}" x2="${lx + 22}" y2="${legendY - 3}" stroke="${item.stroke}" stroke-width="1.2"${item.dash ? ` stroke-dasharray="${item.dash}"` : ''} marker-end="url(#${item.marker})"/>`,
    );
    parts.push(
      `  <text x="${lx + 30}" y="${legendY}" fill="${palette.muted}" font-size="8" font-family="${escapeXml(EDITORIAL_FONTS.mono)}" letter-spacing="0.08em">${item.label}</text>`,
    );
    lx += ceil4(30 + measureTextWidth(item.label, 8, 'mono') + 24);
  }

  parts.push('</svg>');

  return {
    svg: parts.join('\n'),
    width: viewW,
    height: viewH,
    eyebrow: 'Sequence · Editorial Diagram',
    nodeCount: actorBoxes.length,
    edgeCount: edges.length,
    focalCount: focalActorId ? 1 : 0,
  };
}
