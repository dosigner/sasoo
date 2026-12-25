import type { HastNode } from './rehypeHeadingIds';

const SKIP = new Set(['a', 'button', 'code', 'pre', 'math', 'svg', 'script', 'style', 'mark', 'u']);
const INLINE_EMPHASIS =
  /==([^=\r\n](?:[^=\r\n]|=(?!=))*?)==|(?<![A-Za-z0-9_+])\+\+(?!\+)([^+\s\r\n](?:[^+\r\n]*?[^+\s\r\n])?)\+\+(?!\+)/g;

export function rehypeHighlightMark() {
  return (tree: HastNode) => {
    const walk = (node: HastNode) => {
      const rawClasses = node.properties?.className;
      const classes = Array.isArray(rawClasses) ? rawClasses.join(' ') : String(rawClasses ?? '');
      if (SKIP.has(node.tagName ?? '') || /katex|math-inline|math-display/.test(classes) || !node.children) {
        return;
      }
      node.children = node.children.flatMap((child) => {
        if (child.type !== 'text' || !child.value) {
          walk(child);
          return [child];
        }
        const text = child.value;
        INLINE_EMPHASIS.lastIndex = 0;
        const nodes: HastNode[] = [];
        let cursor = 0;
        let match: RegExpExecArray | null;
        while ((match = INLINE_EMPHASIS.exec(text)) !== null) {
          if (match.index > cursor) {
            nodes.push({ type: 'text', value: text.slice(cursor, match.index) });
          }
          if (match[1] !== undefined) {
            nodes.push({
              type: 'element',
              tagName: 'mark',
              properties: { className: ['reading-mark'] },
              children: [{ type: 'text', value: match[1] }],
            });
          } else if (match[2] !== undefined) {
            nodes.push({
              type: 'element',
              tagName: 'u',
              properties: { className: ['reading-underline'] },
              children: [{ type: 'text', value: match[2] }],
            });
          }
          cursor = match.index + match[0].length;
        }
        if (cursor === 0) return [child];
        if (cursor < text.length) {
          nodes.push({ type: 'text', value: text.slice(cursor) });
        }
        return nodes;
      });
    };
    walk(tree);
  };
}
