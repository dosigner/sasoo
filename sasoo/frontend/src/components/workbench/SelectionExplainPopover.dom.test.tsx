// @vitest-environment jsdom
import { act, createRef } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TerminologyContext } from '@/lib/readingGuideContext';
import type { TerminologyEntry } from '@/lib/readingGuide';
import SelectionExplainPopover, {
  computePopoverPosition,
  findSelectedGlossaryEntry,
} from './SelectionExplainPopover';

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
  rect?: DOMRect | null;
  containerBounds?: DOMRect;
  tooLong?: boolean;
  terms?: TerminologyEntry[];
  onExplain?: () => void;
  onSearch?: (term: string, page: number) => void;
  onDismiss?: () => void;
}) {
  container = document.createElement('div');
  if (props.containerBounds) {
    vi.spyOn(container, 'getBoundingClientRect').mockReturnValue(props.containerBounds);
  }
  document.body.appendChild(container);
  root = createRoot(container);
  const ref = createRef<HTMLDivElement>();
  (ref as { current: HTMLDivElement | null }).current = container;
  act(() => {
    root!.render(
      <TerminologyContext.Provider value={props.terms ?? SAMPLE_TERMS}>
        <SelectionExplainPopover
          selection={{
            text: props.text,
            page: props.page ?? 4,
            rect: props.rect === undefined ? new DOMRect(100, 100, 80, 20) : props.rect,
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
    expect(askBtn.className).toContain('accent-solid-fg');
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

  it('closes popover cleanly on Escape key press', () => {
    const onDismiss = vi.fn();
    renderPopover({
      text: 'multimodal policy head',
      page: 5,
      onDismiss,
    });

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    });
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('preserves liquid-glass-pill class and replaces arbitrary font sizes with semantic tokens', () => {
    const host = renderPopover({
      text: 'ACoT',
      page: 2,
      onSearch: vi.fn(),
      onDismiss: vi.fn(),
    });

    const popover = host.querySelector<HTMLElement>('[data-selection-popover="true"]');
    expect(popover).not.toBeNull();
    expect(popover?.className).toContain('liquid-glass-pill');
    expect(host.innerHTML).not.toMatch(/text-\[\d+px\]/);
    expect(host.innerHTML).toContain('text-2xs');
    expect(host.innerHTML).toContain('text-xs');
    expect(host.innerHTML).toContain('text-sm');
  });

  it('anchors above or flips below selection rect and clamps inside container bounds', () => {
    const containerRect = { left: 100, top: 40, width: 520, height: 640 };

    // Plenty of room above -> place above without covering selection
    const above = computePopoverPosition(
      { left: 300, top: 340, width: 120, height: 20 },
      containerRect,
      { width: 320, height: 90 },
    );
    expect(above).toEqual({
      mode: 'anchored',
      left: 100,
      top: 200,
      placement: 'above',
    });

    // Near top toolbar -> flip below selection so text isn't covered
    const below = computePopoverPosition(
      { left: 110, top: 110, width: 80, height: 18 },
      containerRect,
      { width: 320, height: 90 },
    );
    expect(below).toEqual({
      mode: 'anchored',
      left: 12,
      top: 98,
      placement: 'below',
    });

    // Near right edge -> clamp horizontally inside container
    const rightClamped = computePopoverPosition(
      { left: 580, top: 340, width: 30, height: 18 },
      containerRect,
      { width: 320, height: 90 },
    );
    expect(rightClamped.mode).toBe('anchored');
    if (rightClamped.mode === 'anchored') {
      expect(rightClamped.left).toBe(520 - 320 - 12);
    }

    // Missing or container-fallback rect -> graceful fallback above bottom safe margin
    expect(computePopoverPosition(null, containerRect, { width: 320, height: 90 })).toEqual({
      mode: 'fallback',
      bottom: 60,
    });
    expect(computePopoverPosition(containerRect, containerRect, { width: 320, height: 90 })).toEqual({
      mode: 'fallback',
      bottom: 60,
    });
  });

  it('renders anchored inline coordinates when container and selection rects are measurable', () => {
    const host = renderPopover({
      text: 'multimodal policy head',
      page: 5,
      containerBounds: new DOMRect(0, 0, 560, 680),
      rect: new DOMRect(200, 320, 120, 20),
    });

    const popover = host.querySelector<HTMLElement>('[data-selection-popover="true"]');
    expect(popover?.getAttribute('data-popover-placement')).toBe('above');
    expect(popover?.style.top).not.toBe('');
    expect(popover?.style.left).not.toBe('');
  });
});
