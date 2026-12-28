import type { HastNode } from './rehypeHeadingIds';

export interface EmphasisLimits {
  readonly maxMarksPerSection?: number;
  readonly maxMarkChars?: number;
  readonly allowedMarkHeadings?: readonly string[];
  readonly maxUnderlinesPerSection?: number;
  readonly maxUnderlineChars?: number;
  readonly maxStrongPerBlock?: number;
  readonly dedupeStrongPerSection?: boolean;
}

export const SUMMARY_EMPHASIS_LIMITS: EmphasisLimits = {
  allowedMarkHeadings: ['문제', '해결 원리', '결과'],
  maxMarksPerSection: 1,
  maxMarkChars: 32,
  maxUnderlinesPerSection: 1,
  maxUnderlineChars: 30,
  maxStrongPerBlock: 3,
  dedupeStrongPerSection: true,
};

export const SECONDARY_EMPHASIS_LIMITS: EmphasisLimits = {
  maxMarksPerSection: 0,
  maxMarkChars: 32,
  maxUnderlinesPerSection: 1,
  maxUnderlineChars: 30,
  maxStrongPerBlock: 2,
  dedupeStrongPerSection: true,
};

const SKIP = new Set(['a', 'button', 'code', 'pre', 'math', 'svg', 'script', 'style', 'mark', 'u']);
const HEADINGS = new Set(['h1', 'h2', 'h3']);
const BLOCKS = new Set(['p', 'li', 'blockquote', 'td']);
const WORD_OR_PLUS = /[A-Za-z0-9_+]/;
const ASCII_WORD = /[A-Za-z0-9_]/;

interface SectionState {
  heading: string;
  marksUsed: number;
  underlinesUsed: number;
  boldSeen: Set<string>;
}

type DelimKind = 'mark' | 'underline';

type Token =
  | { kind: 'text'; value: string }
  | { kind: 'newline'; value: string }
  | { kind: 'node'; node: HastNode }
  | { kind: 'delim'; delimKind: DelimKind; raw: '==' | '++'; canOpen: boolean; canClose: boolean };

function classList(node: HastNode): string {
  const raw = node.properties?.className;
  return Array.isArray(raw) ? raw.join(' ') : String(raw ?? '');
}

function isSkippedElement(node: HastNode): boolean {
  if (node.type !== 'element') return false;
  return SKIP.has(node.tagName ?? '') || /katex|math-inline|math-display/.test(classList(node));
}

function visibleText(node: HastNode): string {
  if (node.type === 'text') return node.value ?? '';
  if (node.type !== 'element') return '';
  if (/\bkatex-mathml\b/.test(classList(node))) return '';
  return (node.children ?? []).map(visibleText).join('');
}

function isWhitespace(ch: string | undefined): boolean {
  return ch === undefined || /\s/.test(ch);
}

function appendText(nodes: HastNode[], value: string) {
  if (!value) return;
  const last = nodes[nodes.length - 1];
  if (last && last.type === 'text') {
    last.value = (last.value ?? '') + value;
  } else {
    nodes.push({ type: 'text', value });
  }
}

function tokenizeChildren(children: HastNode[]): Token[] {
  const tokens: Token[] = [];

  for (let childIndex = 0; childIndex < children.length; childIndex += 1) {
    const child = children[childIndex];
    if (child.type !== 'text' || !child.value) {
      tokens.push({ kind: 'node', node: child });
      continue;
    }

    const text = child.value;
    const prevNode = childIndex > 0 ? children[childIndex - 1] : undefined;
    const nextNode = childIndex + 1 < children.length ? children[childIndex + 1] : undefined;
    const prevNodeText = prevNode ? visibleText(prevNode) : '';
    const nextNodeText = nextNode ? visibleText(nextNode) : '';
    const prevNodeChar = prevNode ? (prevNodeText.slice(-1) || '\u200B') : undefined;
    const nextNodeChar = nextNode ? (nextNodeText[0] || '\u200B') : undefined;

    let buf = '';
    const flush = () => {
      if (buf) {
        tokens.push({ kind: 'text', value: buf });
        buf = '';
      }
    };

    for (let i = 0; i < text.length; i += 1) {
      const ch = text[i];
      if (ch === '\r' || ch === '\n') {
        flush();
        tokens.push({ kind: 'newline', value: ch });
        continue;
      }

      if ((ch === '=' && text[i + 1] === '=') || (ch === '+' && text[i + 1] === '+')) {
        const prevChar = i > 0 ? text[i - 1] : prevNodeChar;
        const nextChar = i + 2 < text.length ? text[i + 2] : nextNodeChar;

        if (ch === '=') {
          if (prevChar === '=' || nextChar === '=') {
            buf += ch;
            continue;
          }
          const canOpen = !(prevChar && ASCII_WORD.test(prevChar)) && !isWhitespace(nextChar);
          const canClose = !isWhitespace(prevChar) && !(nextChar && ASCII_WORD.test(nextChar));
          if (!canOpen && !canClose) {
            buf += '==';
            i += 1;
            continue;
          }
          flush();
          tokens.push({
            kind: 'delim',
            delimKind: 'mark',
            raw: '==',
            canOpen,
            canClose,
          });
          i += 1;
          continue;
        }

        if (prevChar === '+' || nextChar === '+') {
          buf += ch;
          continue;
        }
        const canOpen = !(prevChar && WORD_OR_PLUS.test(prevChar)) && !isWhitespace(nextChar);
        const canClose = !isWhitespace(prevChar) && !(nextChar && ASCII_WORD.test(nextChar));
        if (!canOpen && !canClose) {
          buf += '++';
          i += 1;
          continue;
        }
        flush();
        tokens.push({
          kind: 'delim',
          delimKind: 'underline',
          raw: '++',
          canOpen,
          canClose,
        });
        i += 1;
        continue;
      }

      buf += ch;
    }
    flush();
  }

  return tokens;
}

function tokensToNodes(tokens: Token[]): HastNode[] {
  const out: HastNode[] = [];
  for (const tok of tokens) {
    if (tok.kind === 'node') out.push(tok.node);
    else if (tok.kind === 'text' || tok.kind === 'newline') appendText(out, tok.value);
    else appendText(out, tok.raw);
  }
  return out;
}

function pairInlineChildren(
  children: HastNode[],
  section: SectionState,
  limits: EmphasisLimits | undefined,
): HastNode[] {
  const tokens = tokenizeChildren(children);
  if (!tokens.some((tok) => tok.kind === 'delim')) {
    return children;
  }

  const out: HastNode[] = [];
  let i = 0;

  while (i < tokens.length) {
    const tok = tokens[i];
    if (tok.kind !== 'delim' || !tok.canOpen) {
      if (tok.kind === 'node') out.push(tok.node);
      else if (tok.kind === 'text' || tok.kind === 'newline') appendText(out, tok.value);
      else appendText(out, tok.raw);
      i += 1;
      continue;
    }

    let closeIndex = -1;
    let hasContent = false;
    for (let j = i + 1; j < tokens.length; j += 1) {
      const candidate = tokens[j];
      if (candidate.kind === 'newline') break;
      if (candidate.kind === 'delim' && candidate.delimKind === tok.delimKind) {
        if (candidate.canClose && hasContent) {
          closeIndex = j;
        }
        break;
      }
      hasContent = true;
    }

    if (closeIndex === -1) {
      appendText(out, tok.raw);
      i += 1;
      continue;
    }

    const innerNodes = tokensToNodes(tokens.slice(i + 1, closeIndex));
    const innerLen = innerNodes.map(visibleText).join('').trim().length;

    if (tok.delimKind === 'mark') {
      const headingAllowed =
        limits?.allowedMarkHeadings === undefined
        || limits.allowedMarkHeadings.includes(section.heading);
      const countAllowed =
        limits?.maxMarksPerSection === undefined
        || section.marksUsed < limits.maxMarksPerSection;
      const lenAllowed =
        limits?.maxMarkChars === undefined
        || innerLen <= limits.maxMarkChars;

      if (headingAllowed && countAllowed && lenAllowed) {
        section.marksUsed += 1;
        out.push({
          type: 'element',
          tagName: 'mark',
          properties: { className: ['reading-mark'] },
          children: innerNodes,
        });
      } else {
        for (const node of innerNodes) {
          if (node.type === 'text') appendText(out, node.value ?? '');
          else out.push(node);
        }
      }
    } else {
      const countAllowed =
        limits?.maxUnderlinesPerSection === undefined
        || section.underlinesUsed < limits.maxUnderlinesPerSection;
      const lenAllowed =
        limits?.maxUnderlineChars === undefined
        || innerLen <= limits.maxUnderlineChars;

      if (countAllowed && lenAllowed) {
        section.underlinesUsed += 1;
        out.push({
          type: 'element',
          tagName: 'u',
          properties: { className: ['reading-underline'] },
          children: innerNodes,
        });
      } else {
        for (const node of innerNodes) {
          if (node.type === 'text') appendText(out, node.value ?? '');
          else out.push(node);
        }
      }
    }

    i = closeIndex + 1;
  }

  return out;
}

function newSection(heading: string): SectionState {
  return { heading, marksUsed: 0, underlinesUsed: 0, boldSeen: new Set() };
}

function applyStrongLimits(
  node: HastNode,
  section: SectionState,
  limits: EmphasisLimits,
  blockState: { strongCount: number } | null,
): HastNode[] {
  if (node.type !== 'element') return [node];
  if (node.tagName && HEADINGS.has(node.tagName)) {
    return [node];
  }

  const nextBlock =
    node.tagName && BLOCKS.has(node.tagName) ? { strongCount: 0 } : blockState;

  if (node.children && !isSkippedElement(node)) {
    node.children = node.children.flatMap((child) =>
      applyStrongLimits(child, section, limits, nextBlock),
    );
  }

  if (node.tagName === 'strong') {
    const key = visibleText(node).trim().toLowerCase();
    const isDuplicate = Boolean(limits.dedupeStrongPerSection && key && section.boldSeen.has(key));
    const overBlockCap = Boolean(
      nextBlock
      && limits.maxStrongPerBlock !== undefined
      && nextBlock.strongCount >= limits.maxStrongPerBlock,
    );

    if (isDuplicate || overBlockCap) {
      return node.children ?? [];
    }

    if (nextBlock) nextBlock.strongCount += 1;
    if (key) section.boldSeen.add(key);
  }

  return [node];
}

export function rehypeHighlightMark(limits?: EmphasisLimits) {
  return (tree: HastNode) => {
    let section = newSection('');

    const walkMarks = (node: HastNode) => {
      if (isSkippedElement(node) || !node.children) return;
      if (node.type === 'element' && node.tagName && HEADINGS.has(node.tagName)) {
        section = newSection(visibleText(node).trim());
        return;
      }

      node.children = pairInlineChildren(node.children, section, limits);
      for (const child of node.children) {
        if (child.type === 'element' && !isSkippedElement(child)) {
          walkMarks(child);
        }
      }
    };

    walkMarks(tree);

    if (limits?.maxStrongPerBlock !== undefined || limits?.dedupeStrongPerSection) {
      let strongSection = newSection('');
      const walkStrong = (node: HastNode) => {
        if (!node.children) return;
        node.children = node.children.flatMap((child) => {
          if (child.type === 'element' && child.tagName && HEADINGS.has(child.tagName)) {
            strongSection = newSection(visibleText(child).trim());
            return [child];
          }
          if (child.type === 'element' && child.tagName && BLOCKS.has(child.tagName)) {
            return applyStrongLimits(child, strongSection, limits, null);
          }
          if (child.type === 'element' && !isSkippedElement(child)) {
            walkStrong(child);
          }
          return [child];
        });
      };
      walkStrong(tree);
    }
  };
}
