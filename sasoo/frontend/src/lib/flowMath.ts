import katex from 'katex';

export type FlowMathOutput = 'katex' | 'mathml';

function escapeHtml(text: string): string {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
}

function renderTexSegment(tex: string, displayMode: boolean, mode: FlowMathOutput): string {
  const trimmed = tex.trim();
  if (!trimmed) return '';
  try {
    const html = katex.renderToString(trimmed, {
      displayMode,
      output: mode === 'mathml' ? 'mathml' : 'htmlAndMathml',
      throwOnError: false,
      strict: 'ignore',
    });
    return displayMode
      ? `<span class="fe-math-block">${html}</span>`
      : `<span class="fe-math">${html}</span>`;
  } catch {
    return `<code class="fe-math-fallback">${escapeHtml(trimmed)}</code>`;
  }
}

/**
 * Convert plain text with inline `$...$` or display `$$...$$` LaTeX expressions
 * into safe HTML (plain segments are HTML-escaped; math is rendered via KaTeX).
 *
 * - `mode: 'katex'` -> HTML+MathML for Sasoo's React UI (styled by katex.min.css)
 * - `mode: 'mathml'` -> pure native `<math>` MathML for zero-dependency offline HTML export
 */
export function renderFlowRichText(
  text: string,
  mode: FlowMathOutput = 'katex',
): string {
  if (!text) return '';
  // Match $$...$$ or inline $...$ (non-greedy, no leading/trailing space right inside single $, ignores escaped \$)
  const pattern = /(\$\$[\s\S]+?\$\$|(?<!\\)\$(?!\s)(?:\\.|[^$\\])+(?<!\s)\$)/g;
  let result = '';
  let lastIndex = 0;

  for (const match of text.matchAll(pattern)) {
    const idx = match.index ?? 0;
    if (idx > lastIndex) {
      result += escapeHtml(text.slice(lastIndex, idx)).replaceAll('\\$', '$');
    }
    const token = match[0];
    if (token.startsWith('$$') && token.endsWith('$$')) {
      result += renderTexSegment(token.slice(2, -2), true, mode);
    } else {
      result += renderTexSegment(token.slice(1, -1), false, mode);
    }
    lastIndex = idx + token.length;
  }

  if (lastIndex < text.length) {
    result += escapeHtml(text.slice(lastIndex)).replaceAll('\\$', '$');
  }
  return result;
}
