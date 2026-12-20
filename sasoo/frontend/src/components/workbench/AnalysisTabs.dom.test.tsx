// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import AnalysisTabs, { type AnalysisTabItem } from './AnalysisTabs';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const SAMPLE_TABS: ReadonlyArray<AnalysisTabItem<string>> = [
  { key: 'summary', label: '요약' },
  { key: 'synthesis', label: '종합' },
  { key: 'guide', label: '읽기 안내' },
  { key: 'terminology', label: '용어 사전' },
  { key: 'figures', label: '그림' },
  { key: 'tables', label: '표' },
  { key: 'recipe', label: '레시피' },
];

const TAB_WIDTHS = [60, 60, 88, 88, 60, 50, 74]; // total 480px

let root: Root | null = null;
let container: HTMLDivElement | null = null;
let resizeCallbacks: Array<() => void> = [];
let disconnectSpy = vi.fn();

class MockResizeObserver {
  private readonly callback: ResizeObserverCallback;

  constructor(callback: ResizeObserverCallback) {
    this.callback = callback;
    resizeCallbacks.push(() => this.callback([], this as unknown as ResizeObserver));
  }

  observe() {}
  unobserve() {}
  disconnect() {
    disconnectSpy();
  }
}

function mockListGeometry(list: HTMLDivElement, clientWidth: number, scrollWidth = 480) {
  Object.defineProperty(list, 'clientWidth', { configurable: true, value: clientWidth });
  Object.defineProperty(list, 'scrollWidth', { configurable: true, value: scrollWidth });
  let left = 0;
  const buttons = [...list.querySelectorAll<HTMLButtonElement>(':scope > button')];
  buttons.forEach((button, index) => {
    const width = TAB_WIDTHS[index] ?? 70;
    Object.defineProperty(button, 'offsetLeft', { configurable: true, value: left });
    Object.defineProperty(button, 'offsetWidth', { configurable: true, value: width });
    left += width;
  });
}

async function mountTabs(
  activeKey: string,
  onSelect: (key: string) => void = vi.fn(),
  tabs: ReadonlyArray<AnalysisTabItem<string>> = SAMPLE_TABS,
) {
  if (!container) {
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
  }
  await act(async () => {
    root!.render(<AnalysisTabs tabs={tabs} activeKey={activeKey} onSelect={onSelect} />);
  });
  return container;
}

beforeEach(() => {
  resizeCallbacks = [];
  disconnectSpy = vi.fn();
  vi.stubGlobal('ResizeObserver', MockResizeObserver);
  vi.stubGlobal('matchMedia', vi.fn().mockReturnValue({ matches: false }));
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe('AnalysisTabs', () => {
  it('renders native buttons with aria-pressed and hides overflow controls when all tabs fit', async () => {
    const onSelect = vi.fn();
    const host = await mountTabs('summary', onSelect);
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    mockListGeometry(list, 500, 480);
    act(() => resizeCallbacks.forEach((cb) => cb()));

    const buttons = [...list.querySelectorAll<HTMLButtonElement>(':scope > button')];
    expect(buttons.map((b) => b.textContent)).toEqual(SAMPLE_TABS.map((t) => t.label));
    expect(buttons[0].getAttribute('aria-pressed')).toBe('true');
    expect(buttons[1].getAttribute('aria-pressed')).toBe('false');
    expect(host.querySelector('[data-tabs-scroll="prev"]')).toBeNull();
    expect(host.querySelector('[data-tabs-scroll="next"]')).toBeNull();

    act(() => buttons[4].click());
    expect(onSelect).toHaveBeenCalledWith('figures');
  });

  it('shows edge scroll buttons only on overflowing sides and keeps them out of Tab order', async () => {
    const host = await mountTabs('summary');
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    const scrollToSpy = vi.fn(function (this: HTMLDivElement, options: ScrollToOptions) {
      if (typeof options.left === 'number') this.scrollLeft = options.left;
    });
    Object.defineProperty(list, 'scrollTo', { configurable: true, value: scrollToSpy });
    mockListGeometry(list, 300, 480);

    act(() => resizeCallbacks.forEach((cb) => cb()));
    expect(host.querySelector('[data-tabs-scroll="prev"]')).toBeNull();
    const nextBtn = host.querySelector<HTMLButtonElement>('[data-tabs-scroll="next"]');
    expect(nextBtn).not.toBeNull();
    expect(nextBtn?.tabIndex).toBe(-1);

    // Click next arrow -> scrolls to the right end (480 - 300 = 180)
    act(() => {
      nextBtn?.click();
      list.dispatchEvent(new Event('scroll'));
    });
    expect(scrollToSpy).toHaveBeenCalledWith({ left: 180, behavior: 'smooth' });
    expect(list.scrollLeft).toBe(180);
    expect(host.querySelector('[data-tabs-scroll="prev"]')).not.toBeNull();
    expect(host.querySelector('[data-tabs-scroll="next"]')).toBeNull();

    // Scroll to middle -> both arrows visible
    act(() => {
      list.scrollLeft = 90;
      list.dispatchEvent(new Event('scroll'));
    });
    expect(host.querySelector('[data-tabs-scroll="prev"]')).not.toBeNull();
    expect(host.querySelector('[data-tabs-scroll="next"]')).not.toBeNull();
  });

  it('reveals an obscured active tab inside the tab bar on selection and ResizeObserver without scrollIntoView', async () => {
    const scrollIntoViewSpy = vi.fn();
    Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, value: scrollIntoViewSpy });

    const host = await mountTabs('summary');
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    const scrollToSpy = vi.fn(function (this: HTMLDivElement, options: ScrollToOptions) {
      if (typeof options.left === 'number') this.scrollLeft = options.left;
    });
    Object.defineProperty(list, 'scrollTo', { configurable: true, value: scrollToSpy });
    mockListGeometry(list, 335, 480);
    act(() => resizeCallbacks.forEach((cb) => cb()));

    // External selection (e.g. citation jump or selecting last tab 'recipe' spanning 406..480)
    await mountTabs('recipe');
    expect(scrollToSpy).toHaveBeenCalledWith({ left: 145, behavior: 'smooth' });
    expect(list.scrollLeft).toBe(145);
    expect(scrollIntoViewSpy).not.toHaveBeenCalled();

    // Simulate panel narrowing further on ResizeObserver -> snaps immediately via scrollLeft
    mockListGeometry(list, 260, 480);
    const smoothCallsBeforeResize = scrollToSpy.mock.calls.length;
    act(() => resizeCallbacks.forEach((cb) => cb()));
    expect(list.scrollLeft).toBe(220);
    expect(scrollToSpy).toHaveBeenCalledTimes(smoothCallsBeforeResize);
  });

  it('reveals a keyboard-focused tab without altering aria-pressed selection and honors reduced motion', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockReturnValue({ matches: true }));
    const host = await mountTabs('summary');
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    const scrollToSpy = vi.fn();
    Object.defineProperty(list, 'scrollTo', { configurable: true, value: scrollToSpy });
    mockListGeometry(list, 300, 480);
    act(() => resizeCallbacks.forEach((cb) => cb()));

    const buttons = [...list.querySelectorAll<HTMLButtonElement>(':scope > button')];
    const lastTab = buttons[buttons.length - 1];
    act(() => {
      lastTab.focus();
      lastTab.dispatchEvent(new FocusEvent('focus', { bubbles: true }));
    });

    expect(list.scrollLeft).toBe(180);
    expect(scrollToSpy).not.toHaveBeenCalled();
    // Focus moved to last tab while 'summary' remains selected
    expect(buttons[0].getAttribute('aria-pressed')).toBe('true');
    expect(lastTab.getAttribute('aria-pressed')).toBe('false');
    mockListGeometry(list, 260, 480);
    act(() => resizeCallbacks.forEach((cb) => cb()));
    expect(list.scrollLeft).toBe(220);
  });

  it('disconnects ResizeObserver on unmount', async () => {
    await mountTabs('summary');
    act(() => root?.unmount());
    root = null;
    expect(disconnectSpy).toHaveBeenCalledTimes(1);
  });
});
