// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import AnalysisTabs, { type AnalysisTabItem } from './AnalysisTabs';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const SAMPLE_TABS: ReadonlyArray<AnalysisTabItem<string>> = [
  { key: 'summary', label: '요약' },
  { key: 'synthesis', label: '종합' },
  { key: 'visuals', label: '시각자료', count: 57 },
  { key: 'recipe', label: '레시피', count: 30 },
  { key: 'reading', label: '읽기 도구' },
];

const TAB_WIDTHS = [72, 72, 108, 96, 92]; // total 440px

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

function mockListGeometry(list: HTMLDivElement, clientWidth: number, scrollWidth = 440) {
  Object.defineProperty(list, 'clientWidth', { configurable: true, value: clientWidth });
  Object.defineProperty(list, 'scrollWidth', { configurable: true, value: scrollWidth });
  let left = 0;
  const buttons = [...list.querySelectorAll<HTMLButtonElement>(':scope > button')];
  buttons.forEach((button, index) => {
    const width = TAB_WIDTHS[index] ?? 80;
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
  it('renders ARIA tablist/tab with roving tabindex, sliding underline, and count cues', async () => {
    const onSelect = vi.fn();
    const host = await mountTabs('summary', onSelect);
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    mockListGeometry(list, 500, 440);
    act(() => resizeCallbacks.forEach((cb) => cb()));

    expect(list.getAttribute('role')).toBe('tablist');
    const buttons = [...list.querySelectorAll<HTMLButtonElement>(':scope > button[role="tab"]')];
    expect(buttons).toHaveLength(5);
    expect(buttons[0].getAttribute('aria-selected')).toBe('true');
    expect(buttons[0].tabIndex).toBe(0);
    expect(buttons[1].getAttribute('aria-selected')).toBe('false');
    expect(buttons[1].tabIndex).toBe(-1);
    expect(buttons[2].textContent).toBe('시각자료57');
    expect(host.querySelector('[data-tab-indicator]')).not.toBeNull();
    expect(host.querySelector('[data-tabs-scroll="prev"]')).toBeNull();
    expect(host.querySelector('[data-tabs-scroll="next"]')).toBeNull();

    act(() => buttons[2].click());
    expect(onSelect).toHaveBeenCalledWith('visuals');
  });

  it('supports ArrowRight, ArrowLeft, Home, and End keyboard navigation with wrapping', async () => {
    const onSelect = vi.fn();
    const host = await mountTabs('summary', onSelect);
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    mockListGeometry(list, 500, 440);
    act(() => resizeCallbacks.forEach((cb) => cb()));

    const buttons = [...list.querySelectorAll<HTMLButtonElement>(':scope > button[role="tab"]')];

    act(() => {
      buttons[0].focus();
      buttons[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith('synthesis');
    expect(document.activeElement).toBe(buttons[1]);

    act(() => {
      buttons[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith('reading');
    expect(document.activeElement).toBe(buttons[4]);

    act(() => {
      buttons[2].dispatchEvent(new KeyboardEvent('keydown', { key: 'Home', bubbles: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith('summary');
    expect(document.activeElement).toBe(buttons[0]);

    act(() => {
      buttons[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith('reading');
    expect(document.activeElement).toBe(buttons[4]);
  });

  it('shows edge scroll buttons only on overflowing sides and keeps them out of Tab order', async () => {
    const host = await mountTabs('summary');
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    const scrollToSpy = vi.fn(function (this: HTMLDivElement, options: ScrollToOptions) {
      if (typeof options.left === 'number') this.scrollLeft = options.left;
    });
    Object.defineProperty(list, 'scrollTo', { configurable: true, value: scrollToSpy });
    mockListGeometry(list, 280, 440);

    act(() => resizeCallbacks.forEach((cb) => cb()));
    expect(host.querySelector('[data-tabs-scroll="prev"]')).toBeNull();
    const nextBtn = host.querySelector<HTMLButtonElement>('[data-tabs-scroll="next"]');
    expect(nextBtn).not.toBeNull();
    expect(nextBtn?.tabIndex).toBe(-1);

    // Click next arrow -> scrolls to the right end (440 - 280 = 160)
    act(() => {
      nextBtn?.click();
      list.dispatchEvent(new Event('scroll'));
    });
    expect(scrollToSpy).toHaveBeenCalledWith({ left: 160, behavior: 'smooth' });
    expect(list.scrollLeft).toBe(160);
    expect(host.querySelector('[data-tabs-scroll="prev"]')).not.toBeNull();
    expect(host.querySelector('[data-tabs-scroll="next"]')).toBeNull();

    // Scroll to middle -> both arrows visible
    act(() => {
      list.scrollLeft = 80;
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
    mockListGeometry(list, 300, 440);
    act(() => resizeCallbacks.forEach((cb) => cb()));

    // External selection of last tab 'reading' spanning 348..440
    await mountTabs('reading');
    expect(scrollToSpy).toHaveBeenCalledWith({ left: 140, behavior: 'smooth' });
    expect(list.scrollLeft).toBe(140);
    expect(scrollIntoViewSpy).not.toHaveBeenCalled();

    // Simulate panel narrowing further on ResizeObserver -> snaps immediately via scrollLeft
    mockListGeometry(list, 240, 440);
    const smoothCallsBeforeResize = scrollToSpy.mock.calls.length;
    act(() => resizeCallbacks.forEach((cb) => cb()));
    expect(list.scrollLeft).toBe(200);
    expect(scrollToSpy).toHaveBeenCalledTimes(smoothCallsBeforeResize);
  });

  it('reveals a keyboard-focused tab without altering aria-selected selection and honors reduced motion', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockReturnValue({ matches: true }));
    const host = await mountTabs('summary');
    const list = host.querySelector<HTMLDivElement>('.analysis-tabs')!;
    const scrollToSpy = vi.fn();
    Object.defineProperty(list, 'scrollTo', { configurable: true, value: scrollToSpy });
    mockListGeometry(list, 280, 440);
    act(() => resizeCallbacks.forEach((cb) => cb()));

    const buttons = [...list.querySelectorAll<HTMLButtonElement>(':scope > button')];
    const lastTab = buttons[buttons.length - 1];
    act(() => {
      lastTab.focus();
      lastTab.dispatchEvent(new FocusEvent('focus', { bubbles: true }));
    });

    expect(list.scrollLeft).toBe(160);
    expect(scrollToSpy).not.toHaveBeenCalled();
    // Focus moved to last tab while 'summary' remains selected
    expect(buttons[0].getAttribute('aria-selected')).toBe('true');
    expect(lastTab.getAttribute('aria-selected')).toBe('false');
    mockListGeometry(list, 240, 440);
    act(() => resizeCallbacks.forEach((cb) => cb()));
    expect(list.scrollLeft).toBe(200);
  });

  it('disconnects ResizeObserver on unmount', async () => {
    await mountTabs('summary');
    act(() => root?.unmount());
    root = null;
    expect(disconnectSpy).toHaveBeenCalledTimes(1);
  });
});
