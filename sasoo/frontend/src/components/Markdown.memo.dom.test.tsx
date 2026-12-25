// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { normalizeMathDelimiters } from '@/lib/mathDelimiters';
import { TerminologyContext } from '@/lib/readingGuideContext';
import { Markdown } from './Markdown';
import { TooltipProvider } from './ui/Tooltip';

vi.mock('@/lib/mathDelimiters', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/mathDelimiters')>();
  return { ...actual, normalizeMathDelimiters: vi.fn(actual.normalizeMathDelimiters) };
});

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.mocked(normalizeMathDelimiters).mockClear();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe('Markdown updates', () => {
  it('reuses unchanged content when the surrounding panel changes', () => {
    const source = '내용이 **유지되는** 분석 결과';
    const render = (collapsed: boolean) => act(() => root.render(
      <div data-pdf-collapsed={collapsed}><Markdown>{source}</Markdown></div>,
    ));

    render(false);
    expect(vi.mocked(normalizeMathDelimiters)).toHaveBeenCalledTimes(1);
    render(true);
    expect(container.firstElementChild?.getAttribute('data-pdf-collapsed')).toBe('true');
    expect(container.querySelector('strong')?.textContent).toBe('유지되는');
    expect(vi.mocked(normalizeMathDelimiters)).toHaveBeenCalledTimes(1);
  });

  it('renders new streamed text and uses the latest citation handler', () => {
    const firstClick = vi.fn();
    const nextClick = vi.fn();
    const firstCitations = { onClick: firstClick };
    const nextCitations = { onClick: nextClick };
    const render = (source: string, citations: typeof firstCitations) => act(() => root.render(
      <Markdown codeTools citations={citations}>{source}</Markdown>,
    ));

    render('진행 중 **결과', firstCitations);
    expect(container.textContent).toBe('진행 중 **결과');
    render('진행 중 **결과** (Fig. 2)', firstCitations);
    expect(container.querySelector('strong')?.textContent).toBe('결과');
    act(() => container.querySelector<HTMLButtonElement>('.citation-chip')?.click());
    expect(firstClick).toHaveBeenCalledWith({ type: 'figure', n: 2 });

    render('진행 중 **결과** (Fig. 2)', nextCitations);
    act(() => container.querySelector<HTMLButtonElement>('.citation-chip')?.click());
    expect(nextClick).toHaveBeenCalledWith({ type: 'figure', n: 2 });
    expect(firstClick).toHaveBeenCalledTimes(1);

    const filteredCitations = { onClick: nextClick, isAllowed: () => false };
    render('진행 중 **결과** (Fig. 2)', filteredCitations);
    expect(container.querySelector('.citation-chip')).toBeNull();
    expect(container.textContent).toBe('진행 중 결과 (Fig. 2)');
  });

  it('updates rendering options without changing the source text', () => {
    const source = '## Methods\n\n```python\nx = 1\n```';
    const render = (reading: boolean) => act(() => root.render(
      <Markdown headingAnchors={reading} codeTools={reading}>{source}</Markdown>,
    ));

    render(false);
    expect(container.querySelector('h2')?.id).toBe('');
    expect(container.querySelector('.reading-code-block')).toBeNull();
    render(true);
    expect(container.querySelector('h2')?.id).toBe('methods');
    expect(container.querySelector('.reading-code-block')).not.toBeNull();
  });

  it('updates inline terminology when the context changes', () => {
    const source = 'overfitting을 확인한다.';
    const entries = [{ term: 'overfitting', korean: '과적합', definition: '학습 데이터에 지나치게 맞춰진 상태', scope: 'field' as const, page: null }];
    const render = (terms: typeof entries) => act(() => root.render(
      <TooltipProvider><TerminologyContext.Provider value={terms}>
        <Markdown>{source}</Markdown>
      </TerminologyContext.Provider></TooltipProvider>,
    ));

    render([]);
    expect(container.querySelector('[data-terminology]')).toBeNull();
    render(entries);
    expect(container.querySelector('[data-terminology]')?.textContent).toBe('overfitting');
    expect(container.textContent).toBe(source);
    render([]);
    expect(container.querySelector('[data-terminology]')).toBeNull();
  });
});
