import { useMemo } from 'react';
import 'katex/dist/katex.min.css';
import { renderFlowRichText } from '@/lib/flowMath';

/**
 * Renders plain Korean/English text containing inline `$...$` or display `$$...$$`
 * LaTeX using KaTeX. Non-math text is escaped before insertion.
 */
export function FlowText({
  text,
  className,
}: {
  text: string;
  className?: string;
}) {
  const html = useMemo(() => renderFlowRichText(text, 'katex'), [text]);
  return <span className={className} dangerouslySetInnerHTML={{ __html: html }} />;
}
