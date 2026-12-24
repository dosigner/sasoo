/**
 * Trust-boundary Mermaid IR parser — TypeScript port of
 * cathrynlavery/diagram-design/scripts/mermaid_extract.py.
 *
 * Parses bounded text into a clean semantic intermediate representation (IR)
 * without executing Mermaid, JavaScript, or external URLs.
 * Source styling (`classDef`, `style`, `linkStyle`, `%%{init}%%`, frontmatter)
 * is discarded; only semantic node hints (`:::result` / `:::data` etc.) are kept.
 */

export type DiagramGrammar =
  | 'flowchart'
  | 'sequenceDiagram'
  | 'stateDiagram-v2'
  | 'erDiagram';

export type FlowDirection = 'TD' | 'TB' | 'LR' | 'RL' | 'BT';

export interface IrNode {
  id: string;
  label: string;
  shape: string;
  semanticHint: string | null;
  parent: string | null;
  depth: number;
  container: boolean;
  children: string[];
  fields: string[];
  inDegree: number;
  outDegree: number;
}

export interface IrEdge {
  id: string;
  source: string;
  target: string;
  label: string;
  style: 'solid' | 'dashed' | 'thick' | 'invisible';
  arrowhead: 'arrow' | 'cross' | 'circle' | 'async' | 'none' | 'cardinality';
  bidirectional: boolean;
  undirected: boolean;
  order: number;
  activateTarget?: boolean;
  deactivateSource?: boolean;
}

export interface IrSequenceFragment {
  kind: 'alt' | 'opt' | 'loop' | 'par' | 'critical' | 'break' | 'rect';
  label: string;
  depth: number;
  startEdgeIndex: number;
  endEdgeIndex: number;
  /** Dividers for `else` / `and` / `option` regions, keyed by edge index where the new region begins. */
  regions: Array<{ edgeIndex: number; label: string }>;
}

export interface IrSequenceNote {
  placement: 'over' | 'left' | 'right';
  actors: string[];
  text: string;
  afterEdgeIndex: number;
}

export interface IrDiagram {
  kind: DiagramGrammar;
  direction: FlowDirection;
  nodes: IrNode[];
  edges: IrEdge[];
  fragments: IrSequenceFragment[];
  sequenceNotes: IrSequenceNote[];
  notes: string[];
  autonumber: boolean;
  autonumberStart: number;
  autonumberStep: number;
  discarded: {
    styleDirectives: number;
    clickHandlers: number;
    configDirectives: number;
  };
}

export type ParseMermaidResult =
  | { ok: true; diagram: IrDiagram }
  | { ok: false; error: string };

const MAX_NODES = 200;
const MAX_EDGES = 400;

const SHAPE_FOR_DELIMITERS: Array<[string, string, string]> = [
  ['(((', ')))', 'circle'],
  ['((', '))', 'circle'],
  ['([', '])', 'stadium'],
  ['{{', '}}', 'hexagon'],
  ['[(', ')]', 'cylinder'],
  ['[[', ']]', 'subroutine'],
  ['[/', '/]', 'parallelogram'],
  ['[\\', '\\]', 'parallelogram'],
  ['[/', '\\]', 'trapezoid'],
  ['[\\', '/]', 'trapezoid'],
  ['[', ']', 'rect'],
  ['(', ')', 'round'],
  ['{', '}', 'rhombus'],
  ['>', ']', 'asymmetric'],
];

const EXPANDED_SHAPE_FAMILIES: Record<string, string> = {
  rect: 'rect',
  rectangle: 'rect',
  proc: 'rect',
  process: 'rect',
  rounded: 'round',
  event: 'round',
  stadium: 'stadium',
  pill: 'stadium',
  terminal: 'stadium',
  circle: 'circle',
  circ: 'circle',
  'sm-circ': 'circle',
  'small-circle': 'circle',
  start: 'circle',
  'dbl-circ': 'circle',
  'double-circle': 'circle',
  'fr-circ': 'circle',
  'framed-circle': 'circle',
  stop: 'circle',
  cyl: 'cylinder',
  cylinder: 'cylinder',
  database: 'cylinder',
  db: 'cylinder',
  'h-cyl': 'cylinder',
  'lin-cyl': 'cylinder',
  diam: 'rhombus',
  decision: 'rhombus',
  diamond: 'rhombus',
  question: 'rhombus',
  hex: 'hexagon',
  hexagon: 'hexagon',
  prepare: 'hexagon',
  'fr-rect': 'subroutine',
  subproc: 'subroutine',
  subprocess: 'subroutine',
  subroutine: 'subroutine',
  'lean-r': 'parallelogram',
  'lean-l': 'parallelogram',
  'in-out': 'parallelogram',
  'out-in': 'parallelogram',
  'trap-t': 'trapezoid',
  'trap-b': 'trapezoid',
  trapezoid: 'trapezoid',
  manual: 'trapezoid',
};

const NAMED_HTML_ENTITIES: Record<string, string> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
  rarr: '→',
  larr: '←',
  harr: '↔',
  times: '×',
  le: '≤',
  ge: '≥',
  ne: '≠',
  plusmn: '±',
  middot: '·',
  mdash: '—',
  ndash: '–',
  copy: '©',
};

export function cleanMermaidLabel(value: string): string {
  let text = value.trim();
  if (
    text.length >= 2 &&
    text[0] === text[text.length - 1] &&
    (text[0] === '"' || text[0] === "'" || text[0] === '`')
  ) {
    text = text.slice(1, -1);
  }
  if (text.startsWith('`') && text.endsWith('`') && text.length >= 2) {
    text = text.slice(1, -1);
  }
  text = text.replace(/<br\s*\/?>/gi, '\n');
  text = text.replace(/<[^>]+>/g, '');
  text = text.replace(/\*\*(.*?)\*\*/g, '$1');
  text = text.replace(/__(.*?)__/g, '$1');
  text = text.replace(/\\"/g, '"').replace(/\\'/g, "'");
  text = text.replace(/(?<!&)#([0-9]+|[A-Za-z][A-Za-z0-9]*);/g, (whole, entity: string) => {
    if (/^\d+$/.test(entity)) {
      const cp = Number(entity);
      if (cp > 0 && cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff)) {
        return String.fromCodePoint(cp);
      }
      return whole;
    }
    return NAMED_HTML_ENTITIES[entity] ?? whole;
  });
  text = text.replace(/&([a-zA-Z]+|#\d+|#x[0-9a-fA-F]+);/g, (whole, entity: string) => {
    if (entity.startsWith('#x') || entity.startsWith('#X')) {
      const cp = Number.parseInt(entity.slice(2), 16);
      return Number.isFinite(cp) && cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : whole;
    }
    if (entity.startsWith('#')) {
      const cp = Number.parseInt(entity.slice(1), 10);
      return Number.isFinite(cp) && cp > 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : whole;
    }
    return NAMED_HTML_ENTITIES[entity] ?? whole;
  });
  return text
    .split('\n')
    .map((line) => line.trim())
    .join('\n')
    .trim();
}

export function stripMermaidFences(raw: string): string {
  let cleaned = raw.trim().replace(/^\uFEFF/, '');
  if (cleaned.startsWith('```mermaid')) {
    cleaned = cleaned.slice('```mermaid'.length).trim();
  } else if (cleaned.startsWith('```')) {
    const nl = cleaned.indexOf('\n');
    cleaned = nl >= 0 ? cleaned.slice(nl + 1).trim() : '';
  }
  if (cleaned.endsWith('```')) {
    cleaned = cleaned.slice(0, -3).trim();
  }
  return cleaned;
}

/**
 * Detect & safely sanitize direct diagram-design `<svg>` or single-file HTML+SVG markup.
 * Returns null if the input is Mermaid code rather than SVG/HTML.
 */
export function extractDirectEditorialSvg(raw: string): { svg: string; title?: string } | null {
  const trimmed = raw.trim().replace(/^\uFEFF/, '');
  if (!/^<(?:!doctype\s+html|html|svg)\b/i.test(trimmed)) return null;

  const svgMatch = trimmed.match(/<svg\b[\s\S]*?<\/svg>/i);
  if (!svgMatch) return null;

  let svg = svgMatch[0];
  // Defense-in-depth sanitization: drop executable/embedded elements and event handlers.
  svg = svg
    .replace(/<script\b[\s\S]*?<\/script>/gi, '')
    .replace(/<foreignObject\b[\s\S]*?<\/foreignObject>/gi, '')
    .replace(/\son[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)/gi, '')
    .replace(/(?:href|xlink:href)\s*=\s*(?:"\s*javascript:[^"]*"|'\s*javascript:[^']*')/gi, '');

  const h1Match = trimmed.match(/<h1[^>]*>([\s\S]*?)<\/h1>/i);
  const titleMatch = svg.match(/<title[^>]*>([\s\S]*?)<\/title>/i);
  const title = cleanMermaidLabel(h1Match?.[1] ?? titleMatch?.[1] ?? '') || undefined;
  return { svg, title };
}

function topLevelMask(text: string): string {
  const output = [...text];
  const stack: string[] = [];
  let quote: string | null = null;
  let escaped = false;
  const pairs: Record<string, string> = { ']': '[', ')': '(', '}': '{' };

  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (quote !== null) {
      output[i] = ' ';
      if (escaped) {
        escaped = false;
      } else if (ch === '\\') {
        escaped = true;
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quote = ch;
      output[i] = ' ';
      continue;
    }
    if (ch === '[' || ch === '(' || ch === '{') {
      stack.push(ch);
      output[i] = ' ';
      continue;
    }
    if (ch === ']' || ch === ')' || ch === '}') {
      if (stack.length && stack[stack.length - 1] === pairs[ch]) {
        stack.pop();
      }
      output[i] = ' ';
      continue;
    }
    if (stack.length) {
      output[i] = ' ';
    }
  }
  return output.join('');
}

function splitTopLevel(text: string, delimiter: string): string[] {
  const mask = topLevelMask(text);
  const parts: string[] = [];
  let start = 0;
  for (let i = 0; i < mask.length; i += 1) {
    if (mask[i] === delimiter) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(text.slice(start));
  return parts;
}

function statementComplete(text: string): boolean {
  const stack: string[] = [];
  let quote: string | null = null;
  let escaped = false;
  const pairs: Record<string, string> = { ']': '[', ')': '(', '}': '{' };
  for (const ch of text) {
    if (quote !== null) {
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quote = ch;
    } else if (ch === '[' || ch === '(' || ch === '{') {
      stack.push(ch);
    } else if (ch === ']' || ch === ')' || ch === '}') {
      if (stack.length && stack[stack.length - 1] === pairs[ch]) stack.pop();
    }
  }
  return quote === null && stack.length === 0;
}

function extractClassSuffix(text: string): { rest: string; hint: string | null } {
  const mask = topLevelMask(text);
  const idx = mask.indexOf(':::');
  if (idx === -1) return { rest: text, hint: null };
  let end = idx + 3;
  while (end < text.length && /[A-Za-z0-9_-]/.test(text[end])) {
    end += 1;
  }
  const hint = text.slice(idx + 3, end) || null;
  return { rest: (text.slice(0, idx) + text.slice(end)).trim(), hint };
}

function parseExpandedAttributes(text: string): { label: string; shape: string } | null {
  if (!text.startsWith('@{') || !text.endsWith('}')) return null;
  const values: Record<string, string> = {};
  for (const rawAttr of splitTopLevel(text.slice(2, -1), ',')) {
    const colon = rawAttr.indexOf(':');
    if (colon === -1) continue;
    const key = rawAttr.slice(0, colon).trim().toLowerCase();
    if (!/^[a-z][a-z0-9_-]*$/.test(key)) continue;
    values[key] = cleanMermaidLabel(rawAttr.slice(colon + 1));
  }
  let shapeName = (values.shape ?? '').toLowerCase();
  if (!shapeName) {
    if ('img' in values) shapeName = 'image';
    else if ('icon' in values) shapeName = 'icon';
    else if (!('shape' in values)) return { label: values.label ?? '', shape: '' };
    else shapeName = 'rect';
  }
  const shape = EXPANDED_SHAPE_FAMILIES[shapeName] ?? shapeName;
  return { label: values.label ?? '', shape };
}

function parseNodeExpression(
  expression: string,
): { id: string; label: string; shape: string; hint: string | null } | null {
  const { rest: stripped, hint } = extractClassSuffix(expression.trim().replace(/;+$/, '').trim());
  if (!stripped) return null;
  const idMatch = stripped.match(/^([\p{L}\p{N}_.:-]+)/u);
  if (!idMatch) return null;
  const id = idMatch[1];
  const rest = stripped.slice(idMatch[0].length).trim();
  if (!rest) return { id, label: id, shape: '', hint };

  const expanded = parseExpandedAttributes(rest);
  if (expanded) {
    return { id, label: expanded.label || id, shape: expanded.shape, hint };
  }

  for (const [open, close, shape] of SHAPE_FOR_DELIMITERS) {
    if (rest.startsWith(open) && rest.endsWith(close)) {
      const inner = rest.slice(open.length, rest.length - close.length);
      return { id, label: cleanMermaidLabel(inner) || id, shape, hint };
    }
  }
  return null;
}

interface ParsedOperator {
  start: number;
  end: number;
  label: string;
  style: IrEdge['style'];
  arrowhead: IrEdge['arrowhead'];
  bidirectional: boolean;
  undirected: boolean;
}

function classifyOperator(token: string): Omit<ParsedOperator, 'start' | 'end' | 'label'> {
  if (token.startsWith('~')) {
    return { style: 'invisible', arrowhead: 'none', bidirectional: false, undirected: true };
  }
  const style: IrEdge['style'] = token.includes('.')
    ? 'dashed'
    : token.includes('=')
      ? 'thick'
      : 'solid';
  const arrowhead: IrEdge['arrowhead'] = token.endsWith('x')
    ? 'cross'
    : token.endsWith('o')
      ? 'circle'
      : 'arrow';
  const undirected = !token.includes('>') && !token.endsWith('x') && !token.endsWith('o');
  const bidirectional =
    (token.startsWith('<') && token.endsWith('>')) ||
    ((token.startsWith('x') || token.startsWith('o')) &&
      (token.endsWith('x') || token.endsWith('o')));
  return { style, arrowhead, bidirectional, undirected };
}

function findEdgeOperators(text: string): ParsedOperator[] {
  const mask = topLevelMask(text);
  const operators: ParsedOperator[] = [];
  const occupied: Array<[number, number]> = [];

  const textEdgeRe =
    /(<--|==<|<==|(?<![\w.:-])[xo](?:--|==)|--|==)(?:\s(.+?)\s|(?![-=.\s])([^\s|<>]+?))(-{2,}>|--[xo]|=+>|={2,}|-{3,})/g;
  const dottedEdgeRe =
    /(<-\.|(?<![\w.:-])[xo]-\.|-\.)(?:\s(.+?)\s|(?![-=.\s])([^\n|<>]+?))(\.-+[>xo]|\.-+)/g;
  const trailingOpRe =
    /(?:\.-+[>xo]|\.-+|-{2,}>|--[xo]|=+>|={2,}|-{3,}|~{3,})(?:\|[^|\n]*\|)?\s*$/;

  for (const re of [textEdgeRe, dottedEdgeRe]) {
    let m: RegExpExecArray | null;
    while ((m = re.exec(mask)) !== null) {
      let opening = m[1];
      let start = m.index;
      if (opening.startsWith('x') || opening.startsWith('o')) {
        const prefix = mask.slice(0, start);
        if (!prefix.trim() || trailingOpRe.test(prefix)) {
          start += 1;
          opening = opening.slice(1);
        }
      }
      const closing = m[4];
      const end = m.index + m[0].length;
      const openEnd = start + opening.length;
      const closeStart = end - closing.length;
      const label = cleanMermaidLabel(text.slice(openEnd, closeStart));
      operators.push({
        start,
        end,
        label,
        ...classifyOperator(opening + closing),
      });
      occupied.push([start, end]);
    }
  }

  const plainRe =
    /[xo][-=.]+[xo]|<[-=.]+>|-+\.+-+>|=+>|-+(?:>|x|o)|-+\.+-+|={3,}|-{3,}|~{3,}/g;
  let m: RegExpExecArray | null;
  while ((m = plainRe.exec(mask)) !== null) {
    const start = m.index;
    if (occupied.some(([s, e]) => start >= s && start < e)) continue;
    const token = m[0];
    let end = start + token.length;
    let label = '';
    let pipePos = end;
    while (pipePos < text.length && (text[pipePos] === ' ' || text[pipePos] === '\t')) {
      pipePos += 1;
    }
    if (pipePos < text.length && text[pipePos] === '|') {
      const closePipe = text.indexOf('|', pipePos + 1);
      if (closePipe !== -1) {
        label = cleanMermaidLabel(text.slice(pipePos + 1, closePipe));
        end = closePipe + 1;
      }
    }
    operators.push({
      start,
      end,
      label,
      ...classifyOperator(token),
    });
    occupied.push([start, end]);
  }

  return operators.sort((a, b) => a.start - b.start);
}

class IrBuilder {
  diagram: IrDiagram;
  nodeMap = new Map<string, IrNode>();

  constructor(kind: DiagramGrammar, direction: FlowDirection, configDirectives: number) {
    this.diagram = {
      kind,
      direction,
      nodes: [],
      edges: [],
      fragments: [],
      sequenceNotes: [],
      notes: [],
      autonumber: false,
      autonumberStart: 1,
      autonumberStep: 1,
      discarded: {
        styleDirectives: 0,
        clickHandlers: 0,
        configDirectives,
      },
    };
  }

  addNode(
    id: string,
    label = '',
    shape = '',
    parent: string | null = null,
    container = false,
    semanticHint: string | null = null,
  ): IrNode {
    const existing = this.nodeMap.get(id);
    if (existing) {
      if (label && (label !== id || existing.label === existing.id)) {
        existing.label = label;
      }
      if (shape) existing.shape = shape;
      if (semanticHint && !existing.semanticHint) existing.semanticHint = semanticHint;
      if (parent !== null && existing.parent === null && parent !== id) {
        existing.parent = parent;
        existing.depth = this.depthFor(parent);
        this.attach(parent, id);
      }
      existing.container = existing.container || container;
      return existing;
    }
    if (this.diagram.nodes.length >= MAX_NODES) {
      throw new Error(`node limit exceeded (max ${MAX_NODES})`);
    }
    const node: IrNode = {
      id,
      label: label || id,
      shape: shape || 'rect',
      semanticHint,
      parent,
      depth: this.depthFor(parent),
      container,
      children: [],
      fields: [],
      inDegree: 0,
      outDegree: 0,
    };
    this.diagram.nodes.push(node);
    this.nodeMap.set(id, node);
    if (parent !== null && parent !== id) {
      this.attach(parent, id);
    }
    return node;
  }

  private depthFor(parent: string | null): number {
    if (!parent) return 0;
    const p = this.nodeMap.get(parent);
    return p ? p.depth + 1 : 1;
  }

  private attach(parentId: string, childId: string): void {
    const parent = this.nodeMap.get(parentId);
    if (parent && !parent.children.includes(childId)) {
      parent.children.push(childId);
      parent.container = true;
    }
  }

  addEdge(
    source: string,
    target: string,
    label = '',
    style: IrEdge['style'] = 'solid',
    arrowhead: IrEdge['arrowhead'] = 'arrow',
    bidirectional = false,
    undirected = false,
    extra?: { activateTarget?: boolean; deactivateSource?: boolean },
  ): IrEdge {
    if (this.diagram.edges.length >= MAX_EDGES) {
      throw new Error(`edge limit exceeded (max ${MAX_EDGES})`);
    }
    const edge: IrEdge = {
      id: `e${this.diagram.edges.length + 1}`,
      source,
      target,
      label,
      style,
      arrowhead,
      bidirectional,
      undirected,
      order: this.diagram.edges.length + 1,
      ...extra,
    };
    this.diagram.edges.push(edge);
    return edge;
  }

  discardNonSemantic(text: string): boolean {
    const lowered = text.toLowerCase();
    if (
      lowered.startsWith('style ') ||
      lowered.startsWith('classdef ') ||
      lowered.startsWith('class ') ||
      lowered.startsWith('linkstyle ')
    ) {
      // Capture `class A,B result` semantic hints before discarding visual styling.
      const classMatch = text.match(/^class\s+([^\s]+)\s+([A-Za-z0-9_-]+)\s*$/i);
      if (classMatch) {
        for (const id of classMatch[1].split(',').map((s) => s.trim())) {
          const existing = this.nodeMap.get(id);
          if (existing && !existing.semanticHint) {
            existing.semanticHint = classMatch[2].toLowerCase();
          }
        }
      }
      this.diagram.discarded.styleDirectives += 1;
      return true;
    }
    if (lowered.startsWith('click ')) {
      this.diagram.discarded.clickHandlers += 1;
      return true;
    }
    return false;
  }

  finalizeDegrees(): void {
    for (const edge of this.diagram.edges) {
      const s = this.nodeMap.get(edge.source);
      const t = this.nodeMap.get(edge.target);
      if (s) s.outDegree += 1;
      if (t) t.inDegree += 1;
      if (edge.bidirectional) {
        if (s) s.inDegree += 1;
        if (t) t.outDegree += 1;
      }
    }
  }
}

function prepareLines(source: string): { lines: Array<[number, string]>; configDirectives: number } {
  const rawLines = source.split(/\r?\n/);
  let frontmatterEnd = -1;
  const firstNonEmpty = rawLines.findIndex((l) => l.trim().length > 0);
  if (firstNonEmpty >= 0 && rawLines[firstNonEmpty].trim() === '---') {
    const limit = Math.min(rawLines.length, firstNonEmpty + 41);
    for (let i = firstNonEmpty + 1; i < limit; i += 1) {
      if (rawLines[i].trim() === '---') {
        frontmatterEnd = i;
        break;
      }
    }
  }

  let configDirectives = frontmatterEnd >= 0 ? 1 : 0;
  let inDirective = false;
  const prepared: Array<[number, string]> = [];

  for (let i = 0; i < rawLines.length; i += 1) {
    const lineNum = i + 1;
    const raw = rawLines[i];
    const stripped = raw.trim();
    if (i <= frontmatterEnd) {
      prepared.push([lineNum, '']);
      continue;
    }
    if (inDirective) {
      if (stripped.includes('}%%')) inDirective = false;
      prepared.push([lineNum, '']);
      continue;
    }
    if (stripped.startsWith('%%{')) {
      configDirectives += 1;
      if (!stripped.includes('}%%')) inDirective = true;
      prepared.push([lineNum, '']);
      continue;
    }
    if (
      stripped.startsWith('%%') ||
      /^accTitle\s*:/i.test(stripped) ||
      /^accDescr\s*:/i.test(stripped)
    ) {
      prepared.push([lineNum, '']);
      continue;
    }
    prepared.push([lineNum, raw.trimEnd()]);
  }
  return { lines: prepared, configDirectives };
}

function logicalStatements(lines: Array<[number, string]>): Array<[number, string]> {
  const logical: Array<[number, string]> = [];
  let pending: string[] = [];
  let startLine = 0;

  for (const [lineNum, raw] of lines) {
    if (pending.length === 0 && !raw.trim()) continue;
    if (pending.length === 0) startLine = lineNum;
    pending.push(raw);
    const combined = pending.join('\n');
    const stmts = splitTopLevel(combined, ';');
    const complete = statementComplete(combined);
    const ready = complete ? stmts : stmts.slice(0, -1);
    for (const stmt of ready) {
      logical.push([startLine, stmt]);
    }
    if (complete) {
      pending = [];
    } else {
      pending = [stmts[stmts.length - 1]];
    }
  }
  if (pending.length > 0) {
    // Recover gracefully on slightly unterminated lines when possible
    logical.push([startLine, pending.join('\n')]);
  }
  return logical;
}

function parseFlowchart(
  builder: IrBuilder,
  lines: Array<[number, string]>,
  headerPos: number,
): void {
  const containers: string[] = [];
  const edgeIds = new Set<string>();

  for (const [lineNum, raw] of logicalStatements(lines.slice(headerPos + 1))) {
    let text = raw.trim();
    if (!text) continue;
    const lowered = text.toLowerCase();
    if (builder.discardNonSemantic(text)) continue;

    const edgeAttrMatch = text.match(/^([A-Za-z_][\w-]*)@\{/);
    if (edgeAttrMatch && edgeIds.has(edgeAttrMatch[1])) continue;

    if (lowered.startsWith('direction ')) {
      if (containers.length === 0) {
        const dir = text.split(/\s+/)[1]?.toUpperCase();
        if (dir === 'TD' || dir === 'TB' || dir === 'LR' || dir === 'RL' || dir === 'BT') {
          builder.diagram.direction = dir;
        }
      }
      continue;
    }

    if (lowered.startsWith('subgraph ')) {
      const spec = text.slice('subgraph '.length).trim();
      const parsed = parseNodeExpression(spec);
      let id: string;
      let label: string;
      if (parsed && parsed.label !== parsed.id) {
        id = parsed.id;
        label = parsed.label;
      } else if (parsed && /^[\p{L}\p{N}_.:-]+$/u.test(spec)) {
        id = parsed.id;
        label = parsed.label;
      } else {
        const idx = builder.diagram.nodes.filter((n) => n.container).length + 1;
        id = `subgraph-${idx}`;
        label = cleanMermaidLabel(spec) || `Group ${idx}`;
      }
      const parent = containers.length ? containers[containers.length - 1] : null;
      builder.addNode(id, label, 'container', parent, true);
      containers.push(id);
      continue;
    }

    if (lowered === 'end') {
      if (containers.length) containers.pop();
      continue;
    }

    // Strip Mermaid v11.6+ edge IDs (`A e1@--> B`)
    const maskForIds = topLevelMask(text);
    const opStarts = new Set(findEdgeOperators(text).map((o) => o.start));
    const edgeIdRe = /(?<![\w.:@-])([A-Za-z_][\w-]*)@/g;
    let m: RegExpExecArray | null;
    const pieces: string[] = [];
    let cursor = 0;
    while ((m = edgeIdRe.exec(maskForIds)) !== null) {
      if (opStarts.has(m.index + m[0].length)) {
        pieces.push(text.slice(cursor, m.index));
        cursor = m.index + m[0].length;
        edgeIds.add(m[1]);
      }
    }
    if (pieces.length > 0) {
      pieces.push(text.slice(cursor));
      text = pieces.join('');
    }

    const operators = findEdgeOperators(text);
    const parent = containers.length ? containers[containers.length - 1] : null;

    if (operators.length > 0) {
      const segments: string[] = [];
      let segStart = 0;
      for (const op of operators) {
        segments.push(text.slice(segStart, op.start));
        segStart = op.end;
      }
      segments.push(text.slice(segStart));

      const groups = segments.map((seg) => {
        const ids: string[] = [];
        for (const piece of splitTopLevel(seg.trim(), '&')) {
          const parsed = parseNodeExpression(piece);
          if (!parsed) return null;
          builder.addNode(
            parsed.id,
            parsed.label,
            parsed.shape,
            parent,
            false,
            parsed.hint?.toLowerCase() ?? null,
          );
          ids.push(parsed.id);
        }
        return ids.length ? ids : null;
      });

      if (groups.some((g) => g === null)) {
        throw new Error(`malformed edge at line ${lineNum}`);
      }

      for (let i = 0; i < operators.length; i += 1) {
        const op = operators[i];
        if (op.style === 'invisible') continue;
        for (const src of groups[i]!) {
          for (const dst of groups[i + 1]!) {
            builder.addEdge(
              src,
              dst,
              op.label,
              op.style,
              op.arrowhead,
              op.bidirectional,
              op.undirected,
            );
          }
        }
      }
      continue;
    }

    const parsed = parseNodeExpression(text);
    if (parsed) {
      builder.addNode(
        parsed.id,
        parsed.label,
        parsed.shape,
        parent,
        false,
        parsed.hint?.toLowerCase() ?? null,
      );
    }
  }
}

function parseSequence(
  builder: IrBuilder,
  lines: Array<[number, string]>,
  headerPos: number,
): void {
  const fragmentStack: IrSequenceFragment[] = [];
  const participantRe =
    /^(?:create\s+)?(participant|actor)\s+(?:"([^"]+)"|'([^']+)'|([\p{L}\p{N}_.:-]+))(?:\s+as\s+(.+))?$/iu;
  const messageRe =
    /^([\p{L}\p{N}_.:-]+?(?: [\p{L}\p{N}_.:-]+)*?)(?:\(\))?\s*(<<--?>>|--?>>|--?>|--?\)|--?x)\s*([+-])?\s*(?:\(\))?([\p{L}\p{N}_.:-]+?(?: [\p{L}\p{N}_.:-]+)*?)\s*:\s*(.*)$/u;
  const noteRe = /^note\s+(over|left of|right of)\s+([^:]+):\s*(.*)$/i;

  for (const [, raw] of lines.slice(headerPos + 1)) {
    const text = raw.trim();
    if (!text) continue;
    const lowered = text.toLowerCase();
    if (builder.discardNonSemantic(text)) continue;

    const pMatch = text.match(participantRe);
    if (pMatch) {
      const kind = pMatch[1].toLowerCase();
      const quoted = pMatch[2] || pMatch[3];
      const bare = pMatch[4];
      const alias = pMatch[5];
      const id = quoted ? (alias?.trim() || quoted) : bare;
      const label = quoted ? quoted : (alias?.trim() || bare);
      builder.addNode(id, cleanMermaidLabel(label), kind === 'actor' ? 'actor' : 'lifeline');
      continue;
    }

    const rectMatch = text.match(/^rect\s+(.*)$/i);
    if (rectMatch && !messageRe.test(text)) {
      const frag: IrSequenceFragment = {
        kind: 'rect',
        label: '',
        depth: fragmentStack.length,
        startEdgeIndex: builder.diagram.edges.length,
        endEdgeIndex: builder.diagram.edges.length,
        regions: [],
      };
      builder.diagram.fragments.push(frag);
      fragmentStack.push(frag);
      continue;
    }

    const fragMatch = text.match(/^(alt|opt|loop|par|critical|break)\b\s*(.*)$/i);
    if (fragMatch) {
      const frag: IrSequenceFragment = {
        kind: fragMatch[1].toLowerCase() as IrSequenceFragment['kind'],
        label: cleanMermaidLabel(fragMatch[2]),
        depth: fragmentStack.length,
        startEdgeIndex: builder.diagram.edges.length,
        endEdgeIndex: builder.diagram.edges.length,
        regions: [],
      };
      builder.diagram.fragments.push(frag);
      fragmentStack.push(frag);
      continue;
    }

    const regionMatch = text.match(/^(else|and|option)\b\s*(.*)$/i);
    if (regionMatch && fragmentStack.length > 0) {
      const top = fragmentStack[fragmentStack.length - 1];
      top.regions.push({
        edgeIndex: builder.diagram.edges.length,
        label: cleanMermaidLabel(regionMatch[2]),
      });
      continue;
    }

    if (lowered === 'end') {
      const closed = fragmentStack.pop();
      if (closed) {
        closed.endEdgeIndex = Math.max(closed.startEdgeIndex, builder.diagram.edges.length - 1);
      }
      continue;
    }

    if (lowered.startsWith('activate ') || lowered.startsWith('deactivate ')) {
      continue;
    }

    const autoMatch = text.match(/^autonumber(?:\s+(off)|\s+(\d+)(?:\s+(\d+))?)?$/i);
    if (autoMatch) {
      if (autoMatch[1]) {
        builder.diagram.autonumber = false;
      } else {
        builder.diagram.autonumber = true;
        builder.diagram.autonumberStart = Number(autoMatch[2] ?? 1);
        builder.diagram.autonumberStep = Number(autoMatch[3] ?? 1);
      }
      continue;
    }

    const nMatch = text.match(noteRe);
    if (nMatch) {
      const placementRaw = nMatch[1].toLowerCase();
      const placement: IrSequenceNote['placement'] =
        placementRaw === 'over' ? 'over' : placementRaw.startsWith('left') ? 'left' : 'right';
      const actors = nMatch[2]
        .split(',')
        .map((a) => a.trim())
        .filter(Boolean);
      for (const a of actors) {
        if (!builder.nodeMap.has(a)) builder.addNode(a, a, 'lifeline');
      }
      builder.diagram.sequenceNotes.push({
        placement,
        actors,
        text: cleanMermaidLabel(nMatch[3]),
        afterEdgeIndex: builder.diagram.edges.length,
      });
      continue;
    }

    const mMatch = text.match(messageRe);
    if (mMatch) {
      const [, source, token, activation, target, label] = mMatch;
      for (const ep of [source, target]) {
        if (!builder.nodeMap.has(ep)) builder.addNode(ep, ep, 'lifeline');
      }
      const arrowhead: IrEdge['arrowhead'] = token.endsWith('x')
        ? 'cross'
        : token.endsWith(')')
          ? 'async'
          : token.endsWith('>>')
            ? 'arrow'
            : 'none';
      const style: IrEdge['style'] =
        token.startsWith('--') || token.startsWith('<<--') ? 'dashed' : 'solid';
      builder.addEdge(
        source,
        target,
        cleanMermaidLabel(label),
        style,
        arrowhead,
        token.startsWith('<<'),
        arrowhead === 'none',
        {
          activateTarget: activation === '+',
          deactivateSource: activation === '-',
        },
      );
    }
  }

  // Close any unclosed fragments cleanly
  while (fragmentStack.length > 0) {
    const unclosed = fragmentStack.pop()!;
    unclosed.endEdgeIndex = Math.max(unclosed.startEdgeIndex, builder.diagram.edges.length - 1);
  }
}

function parseStateEndpoint(
  builder: IrBuilder,
  token: string,
  role: 'source' | 'target',
  parent: string | null,
): string | null {
  const { rest, hint } = extractClassSuffix(token.trim());
  if (rest === '[*]') {
    const prefix = role === 'source' ? 'start' : 'end';
    const count = builder.diagram.nodes.filter((n) => n.id.startsWith(`__${prefix}`)).length;
    const id = `__${prefix}_${count + 1}`;
    builder.addNode(id, `[${prefix}]`, prefix, parent);
    return id;
  }
  const parsed = parseNodeExpression(rest);
  if (!parsed) return null;
  const existing = builder.nodeMap.get(parsed.id);
  const shape = !parsed.shape
    ? (existing?.shape ?? 'state')
    : parsed.shape === 'rect'
      ? 'state'
      : parsed.shape;
  builder.addNode(parsed.id, parsed.label, shape, parent, false, hint?.toLowerCase() ?? null);
  return parsed.id;
}

function parseState(
  builder: IrBuilder,
  lines: Array<[number, string]>,
  headerPos: number,
): void {
  const containers: string[] = [];
  let inMultilineNote = false;

  for (const [, raw] of lines.slice(headerPos + 1)) {
    const text = raw.trim();
    if (!text) continue;
    if (inMultilineNote) {
      if (/^end\s+note$/i.test(text)) inMultilineNote = false;
      continue;
    }
    const noteMatch = text.match(/^note\s+(?:left|right)\s+of\s+[^\s:]+(?:\s*:\s*(.*))?$/i);
    if (noteMatch) {
      if (noteMatch[1] === undefined) inMultilineNote = true;
      else builder.diagram.notes.push(cleanMermaidLabel(noteMatch[1]));
      continue;
    }
    if (builder.discardNonSemantic(text)) continue;
    if (text === '}') {
      if (containers.length) containers.pop();
      continue;
    }
    const parent = containers.length ? containers[containers.length - 1] : null;
    const dirMatch = text.match(/^direction\s+(TD|TB|LR|RL|BT)$/i);
    if (dirMatch && !parent) {
      builder.diagram.direction = dirMatch[1].toUpperCase() as FlowDirection;
      continue;
    }
    const compMatch = text.match(/^state\s+([\p{L}\p{N}_.:-]+)\s*\{$/iu);
    if (compMatch) {
      builder.addNode(compMatch[1], compMatch[1], 'container', parent, true);
      containers.push(compMatch[1]);
      continue;
    }
    const aliasMatch = text.match(/^state\s+"(.*?)"\s+as\s+([\p{L}\p{N}_.:-]+)\s*(\{)?$/iu);
    if (aliasMatch) {
      const opening = Boolean(aliasMatch[3]);
      builder.addNode(
        aliasMatch[2],
        cleanMermaidLabel(aliasMatch[1]),
        opening ? 'container' : 'state',
        parent,
        opening,
      );
      if (opening) containers.push(aliasMatch[2]);
      continue;
    }
    const stereoMatch = text.match(/^state\s+([\p{L}\p{N}_.:-]+)\s+<<(fork|join|choice)>>$/iu);
    if (stereoMatch) {
      builder.addNode(stereoMatch[1], stereoMatch[1], stereoMatch[2].toLowerCase(), parent);
      continue;
    }
    if (text.includes('-->')) {
      const idx = text.indexOf('-->');
      const srcRaw = text.slice(0, idx);
      let dstRaw = text.slice(idx + 3);
      let label = '';
      const sepMatch = dstRaw.match(/(?<!:):(?!:)/);
      if (sepMatch && sepMatch.index !== undefined) {
        label = dstRaw.slice(sepMatch.index + 1);
        dstRaw = dstRaw.slice(0, sepMatch.index);
      }
      const src = parseStateEndpoint(builder, srcRaw, 'source', parent);
      const dst = parseStateEndpoint(builder, dstRaw, 'target', parent);
      if (src && dst) {
        builder.addEdge(src, dst, cleanMermaidLabel(label));
      }
      continue;
    }
    const descMatch = text.match(/^([\p{L}\p{N}_.-]+)\s*:\s*(.+)$/u);
    if (descMatch) {
      const id = descMatch[1];
      const desc = cleanMermaidLabel(descMatch[2]);
      const existing = builder.nodeMap.get(id);
      const label = existing && existing.label !== id ? `${existing.label}\n${desc}` : desc;
      builder.addNode(id, label, 'state', parent);
      continue;
    }
    const plainMatch = text.match(/^state\s+([\p{L}\p{N}_.:-]+)$/iu);
    if (plainMatch) {
      builder.addNode(plainMatch[1], plainMatch[1], 'state', parent);
    }
  }
}

function parseEr(
  builder: IrBuilder,
  lines: Array<[number, string]>,
  headerPos: number,
): void {
  let current: IrNode | null = null;
  const relRe =
    /^([\p{L}_][\p{L}\p{N}_.-]*)\s+(\S*(?:--|\.\.)\S*)\s+([\p{L}_][\p{L}\p{N}_.-]*)\s*(?::\s*(.*))?$/u;

  for (const [, raw] of lines.slice(headerPos + 1)) {
    const text = raw.trim();
    if (!text) continue;
    if (builder.discardNonSemantic(text)) continue;
    if (text === '}') {
      current = null;
      continue;
    }
    const dirMatch = text.match(/^direction\s+(TD|TB|LR|RL|BT)$/i);
    if (dirMatch && !current) {
      builder.diagram.direction = dirMatch[1].toUpperCase() as FlowDirection;
      continue;
    }
    const entityMatch = text.match(/^([\p{L}_][\p{L}\p{N}_.-]*)\s*\{$/u);
    if (entityMatch) {
      current = builder.addNode(entityMatch[1], entityMatch[1], 'table');
      continue;
    }
    if (current) {
      current.fields.push(cleanMermaidLabel(text));
      continue;
    }
    const edgeMatch = text.match(relRe);
    if (edgeMatch) {
      const [, src, card, dst, relLabel] = edgeMatch;
      builder.addNode(src, src, 'table');
      builder.addNode(dst, dst, 'table');
      const sep = card.includes('--') ? '--' : '..';
      const [left, right] = card.split(sep);
      const labelParts = [`${left.trim()} ${sep} ${right.trim()}`];
      if (relLabel?.trim()) labelParts.push(cleanMermaidLabel(relLabel));
      builder.addEdge(
        src,
        dst,
        labelParts.join(' · '),
        sep === '..' ? 'dashed' : 'solid',
        'cardinality',
        false,
        true,
      );
      continue;
    }
    if (/^[\p{L}_][\p{L}\p{N}_.-]*$/u.test(text)) {
      builder.addNode(text, text, 'table');
    }
  }
}

export function parseMermaidToIr(raw: string): ParseMermaidResult {
  const cleaned = stripMermaidFences(raw);
  if (!cleaned) {
    return { ok: false, error: 'Empty diagram code' };
  }

  const { lines, configDirectives } = prepareLines(cleaned);
  let kind: DiagramGrammar | null = null;
  let direction: FlowDirection = 'TD';
  let headerPos = -1;

  for (let i = 0; i < lines.length; i += 1) {
    const text = lines[i][1].trim();
    if (!text) continue;

    const flowMatch = text.match(/^(?:flowchart|graph)(?:\s+(TD|TB|LR|RL|BT))?\b/i);
    if (flowMatch) {
      kind = 'flowchart';
      direction = ((flowMatch[1] ?? 'TD').toUpperCase() as FlowDirection);
      headerPos = i;
      break;
    }
    if (/^sequenceDiagram\b/i.test(text)) {
      kind = 'sequenceDiagram';
      direction = 'LR';
      headerPos = i;
      break;
    }
    if (/^stateDiagram(?:-v2)?\b/i.test(text)) {
      kind = 'stateDiagram-v2';
      direction = 'TD';
      headerPos = i;
      break;
    }
    if (/^erDiagram\b/i.test(text)) {
      kind = 'erDiagram';
      direction = 'TD';
      headerPos = i;
      break;
    }
    const token = text.split(/\s+/)[0];
    return { ok: false, error: `Unsupported diagram kind: ${token}` };
  }

  if (!kind || headerPos < 0) {
    return { ok: false, error: 'Not a supported Mermaid diagram' };
  }

  // Handle inline `flowchart TD; A-->B;`
  if (kind === 'flowchart') {
    const [lineNum, header] = lines[headerPos];
    const m = header.match(/^\s*(?:flowchart|graph)(?:\s+(?:TD|TB|LR|RL|BT))?\b/i);
    const tail = m ? header.slice(m[0].length).trimStart() : '';
    if (tail.startsWith(';')) {
      lines[headerPos] = [lineNum, header.slice(0, m![0].length)];
      lines.splice(headerPos + 1, 0, [lineNum, tail.slice(1)]);
    }
  }

  try {
    const builder = new IrBuilder(kind, direction, configDirectives);
    if (kind === 'flowchart') parseFlowchart(builder, lines, headerPos);
    else if (kind === 'sequenceDiagram') parseSequence(builder, lines, headerPos);
    else if (kind === 'stateDiagram-v2') parseState(builder, lines, headerPos);
    else parseEr(builder, lines, headerPos);

    builder.finalizeDegrees();
    if (builder.diagram.nodes.length === 0) {
      return { ok: false, error: 'Diagram contains no nodes' };
    }
    return { ok: true, diagram: builder.diagram };
  } catch (err) {
    return {
      ok: false,
      error: err instanceof Error ? err.message : 'Failed to parse Mermaid diagram',
    };
  }
}
