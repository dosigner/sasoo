/**
 * Unified cathrynlavery/diagram-design editorial SVG renderer & single-file HTML exporter.
 *
 * Accepts either:
 * 1. Mermaid source (`flowchart`/`graph`, `sequenceDiagram`, `stateDiagram-v2`, `erDiagram`)
 *    → extracts semantic IR, discards Mermaid styling, redraws on a 4px editorial grid.
 * 2. Direct editorial `<svg>` or single-file HTML+SVG markup → sanitizes and renders natively.
 */

import { renderFlowchartSvg, type RenderedSvg } from './flowchartRenderer';
import { extractDirectEditorialSvg, parseMermaidToIr, type DiagramGrammar } from './mermaidIr';
import { renderSequenceSvg } from './sequenceRenderer';
import {
  EDITORIAL_FONTS,
  escapeXml,
  resolvePalette,
  type EditorialMode,
  type EditorialPalette,
  type EditorialSkinId,
} from './tokens';

export {
  EDITORIAL_FONTS,
  EDITORIAL_PALETTES,
  resolvePalette,
  type EditorialMode,
  type EditorialPalette,
  type EditorialSkinId,
  type EditorialThemeKey,
} from './tokens';
export {
  cleanMermaidLabel,
  extractDirectEditorialSvg,
  parseMermaidToIr,
  stripMermaidFences,
  type DiagramGrammar,
  type IrDiagram,
  type IrEdge,
  type IrNode,
} from './mermaidIr';

export interface EditorialRenderOptions {
  skin?: EditorialSkinId;
  mode?: EditorialMode;
  title?: string;
  description?: string;
  idPrefix?: string;
}

export type EditorialRenderOutcome =
  | {
      svg: string;
      width: number;
      height: number;
      eyebrow: string;
      kind: DiagramGrammar | 'editorial-svg';
      palette: EditorialPalette;
      degraded: boolean;
      discardedStyling: boolean;
      nodeCount: number;
      edgeCount: number;
      focalCount: number;
    }
  | {
      error: string;
    };

function inferSvgDimensions(svg: string): { width: number; height: number } {
  const vb = svg.match(/viewBox\s*=\s*["']\s*[-0-9.]+\s+[-0-9.]+\s+([0-9.]+)\s+([0-9.]+)\s*["']/i);
  if (vb) {
    return {
      width: Math.max(320, Math.round(Number(vb[1]))),
      height: Math.max(180, Math.round(Number(vb[2]))),
    };
  }
  const w = svg.match(/\bwidth\s*=\s*["']\s*([0-9.]+)/i);
  const h = svg.match(/\bheight\s*=\s*["']\s*([0-9.]+)/i);
  return {
    width: w ? Math.max(320, Math.round(Number(w[1]))) : 960,
    height: h ? Math.max(180, Math.round(Number(h[1]))) : 560,
  };
}

export function renderEditorialDiagram(
  source: string,
  options: EditorialRenderOptions = {},
): EditorialRenderOutcome {
  const skin = options.skin ?? 'sasoo';
  const mode = options.mode ?? 'light';
  const palette = resolvePalette(skin, mode);

  const direct = extractDirectEditorialSvg(source);
  if (direct) {
    const dims = inferSvgDimensions(direct.svg);
    return {
      svg: direct.svg,
      width: dims.width,
      height: dims.height,
      eyebrow: 'Editorial Diagram · SVG',
      kind: 'editorial-svg',
      palette,
      degraded: false,
      discardedStyling: false,
      nodeCount: 0,
      edgeCount: 0,
      focalCount: 0,
    };
  }

  const parsed = parseMermaidToIr(source);
  if (!parsed.ok) {
    return { error: parsed.error };
  }

  const { diagram } = parsed;
  const rendered: RenderedSvg =
    diagram.kind === 'sequenceDiagram'
      ? renderSequenceSvg(diagram, palette, options)
      : renderFlowchartSvg(diagram, palette, options);

  return {
    svg: rendered.svg,
    width: rendered.width,
    height: rendered.height,
    eyebrow: rendered.eyebrow,
    kind: diagram.kind,
    palette,
    degraded: false,
    discardedStyling: diagram.discarded.styleDirectives > 0,
    nodeCount: rendered.nodeCount,
    edgeCount: rendered.edgeCount,
    focalCount: rendered.focalCount,
  };
}

/**
 * Wrap an editorial SVG in a complete offline-safe single-file HTML document
 * following cathrynlavery/diagram-design/assets/template.html.
 * Zero external requests, zero JavaScript, print-ready.
 */
export function buildStandaloneEditorialHtml(params: {
  svg: string;
  title: string;
  eyebrow?: string;
  description?: string;
  palette: EditorialPalette;
  minWidth?: number;
}): string {
  const { svg, title, eyebrow = 'Editorial Diagram · Sasoo', description, palette, minWidth = 720 } =
    params;
  const safeTitle = escapeXml(title || 'Diagram');
  const safeEyebrow = escapeXml(eyebrow);
  const safeDesc = description?.trim() ? `<p class="lead">${escapeXml(description.trim())}</p>` : '';

  return `<!DOCTYPE html>
<html lang="ko">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>${safeTitle}</title>
  <style>
    *, *::before, *::after { box-sizing: border-box; margin: 0; padding: 0; }
    :root {
      --paper: ${palette.paper};
      --ink: ${palette.ink};
      --muted: ${palette.muted};
      --accent: ${palette.accent};
      --rule: ${palette.rule};
      --font-serif: ${EDITORIAL_FONTS.serif};
      --font-sans: ${EDITORIAL_FONTS.sans};
      --font-mono: ${EDITORIAL_FONTS.mono};
    }
    body {
      min-height: 100vh;
      display: flex;
      align-items: center;
      justify-content: center;
      padding: 48px 32px;
      background: var(--paper);
      color: var(--ink);
      font-family: var(--font-sans);
    }
    .frame { width: 100%; max-width: 1200px; min-width: 0; }
    .eyebrow {
      font-family: var(--font-mono);
      font-size: 10px;
      font-weight: 500;
      letter-spacing: 0.16em;
      text-transform: uppercase;
      color: var(--muted);
      margin-bottom: 8px;
    }
    h1 {
      font-family: var(--font-serif);
      font-size: clamp(1.5rem, 2.2vw + 0.75rem, 2rem);
      font-weight: 400;
      letter-spacing: -0.02em;
      line-height: 1.15;
      color: var(--ink);
      margin-bottom: 12px;
    }
    .lead {
      font-size: 13px;
      line-height: 1.6;
      color: var(--muted);
      margin-bottom: 24px;
      max-width: 72ch;
    }
    .diagram-container { width: 100%; overflow-x: auto; }
    .diagram-container svg { display: block; width: 100%; height: auto; min-width: ${Math.max(480, minWidth)}px; }
    @media print {
      body { padding: 16px; min-height: auto; }
      .diagram-container { overflow-x: visible; }
      .diagram-container svg { min-width: 0; }
    }
  </style>
</head>
<body>
  <main class="frame">
    <p class="eyebrow">${safeEyebrow}</p>
    <h1>${safeTitle}</h1>
    ${safeDesc}
    <div class="diagram-container">
      ${svg}
    </div>
  </main>
</body>
</html>`;
}
