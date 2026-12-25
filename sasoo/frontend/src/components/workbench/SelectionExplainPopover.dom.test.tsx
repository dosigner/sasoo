// @vitest-environment jsdom
import { act, createRef } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TerminologyContext } from '@/lib/readingGuideContext';
import type { TerminologyEntry } from '@/lib/readingGuide';
import SelectionExplainPopover, { findSelectedGlossaryEntry } from './SelectionExplainPopover';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const SAMPLE_TERMS: TerminologyEntry[] = [
  {
    term: 'Action Chain-of-Thought (ACoT)',
    korean: '행동 연쇄 추론',
    definition: '언어나 이미지 대신 로봇 행동 공간에서 중간 추론을 수행하는 패러다임이에요.',
    scope: 'paper',
    page: 2,
  },
  {
    term: 'Explicit Action Reasoner (EAR)',
    korean: '명시적 행동 추론기',
    definition: '거친 참조 행동 궤적을 생성하는 모듈이에요.',
    scope: 'paper',
    page: 3,
  },
];

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

function renderPopover(props: {
  text: string;
  page?: number;
  tooLong?: boolean;
  terms?: TerminologyEntry[];
  onExplain?: () => void;
  onSearch?: (term: string, page: number) => void;
  onDismiss?: () => void;
}) {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  const ref = createRef<HTMLDivElement>();
  act(() => {
    root!.render(
      <TerminologyContext.Provider value={props.terms ?? SAMPLE_TERMS}>
        <SelectionExplainPopover
          selection={{
            text: props.text,
            page: props.page ?? 4,
            rect: new DOMRect(100, 100, 80, 20),
          }}
          containerRef={ref}
          onExplain={props.onExplain ?? vi.fn()}
          onSearch={props.onSearch}
          onDismiss={props.onDismiss}
          tooLong={props.tooLong ?? false}
        />
      </TerminologyContext.Provider>,
    );
  });
  return container;
}

describe('SelectionExplainPopover & double-click glossary lookup', () => {
  it('matches acronyms, full terms, and punctuated words from paper terminology', () => {
    expect(findSelectedGlossaryEntry('ACoT,', SAMPLE_TERMS)?.korean).toBe('행동 연쇄 추론');
    expect(findSelectedGlossaryEntry('(EAR)', SAMPLE_TERMS)?.term).toContain('Explicit Action Reasoner');
    expect(findSelectedGlossaryEntry('unknown-word', SAMPLE_TERMS)).toBeNull();
  });

  it('shows instant glossary definition card on double-clicked paper term without API call', () => {
    const onExplain = vi.fn();
    const onSearch = vi.fn();
    const onDismiss = vi.fn();
    const host = renderPopover({
      text: 'ACoT:',
      page: 4,
      onExplain,
      onSearch,
      onDismiss,
    });

    expect(host.textContent).toContain('용어 사전');
    expect(host.textContent).toContain('행동 연쇄 추론');
    expect(host.textContent).toContain('로봇 행동 공간에서 중간 추론');
    expect(host.textContent).toContain('첫 등장 p.2');

    const findBtn = [...host.querySelectorAll('button')].find((b) => b.textContent?.includes('본문에서 찾기'))!;
    act(() => findBtn.click());
    expect(onSearch).toHaveBeenCalledWith('ACoT', 4);
    expect(onDismiss).toHaveBeenCalledTimes(1);

    const askBtn = [...host.querySelectorAll('button')].find((b) => b.textContent?.includes('사수에게 더 묻기'))!;
    act(() => askBtn.click());
    expect(onExplain).toHaveBeenCalledTimes(1);

    const closeBtn = host.querySelector<HTMLButtonElement>('[aria-label="선택 카드 닫기"]')!;
    act(() => closeBtn.click());
    expect(onDismiss).toHaveBeenCalledTimes(2);
  });

  it('renders compact action bar for non-glossary selection and hides explain when too long', () => {
    const onExplain = vi.fn();
    const onSearch = vi.fn();
    const host = renderPopover({
      text: 'multimodal policy head',
      page: 5,
      onExplain,
      onSearch,
    });

    expect(host.textContent).not.toContain('용어 사전');
    expect(host.textContent).toContain('multimodal policy head');
    expect(host.textContent).toContain('이 부분 설명');

    const tooLongHost = renderPopover({
      text: 'x'.repeat(2100),
      page: 5,
      tooLong: true,
      onExplain,
      onSearch,
    });
    expect(tooLongHost.textContent).not.toContain('이 부분 설명');
    expect(tooLongHost.textContent).not.toContain('찾기');
  });
});
