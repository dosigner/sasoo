// @vitest-environment jsdom
import { act, useEffect } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { PDFViewerConfig } from '@embedpdf/react-pdf-viewer';
import { PDF_DARK_DIMMING_STORAGE_KEY } from '@/lib/embedPdfConfig';
import PdfViewer, { type PdfSearchRequest } from './PdfViewer';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const viewer = vi.hoisted(() => ({
  theme: 'light' as 'light' | 'dark',
  reducedMotion: false,
  lastConfig: null as PDFViewerConfig | null,
  shadowHost: null as HTMLElement | null,
  onLayoutReady: vi.fn(),
  onPageChange: vi.fn(),
  onZoomChange: vi.fn(),
  goToResult: vi.fn(),
  searchAllPages: vi.fn(),
  scrollToPage: vi.fn(),
  disableOverlay: vi.fn(),
  zoomIn: vi.fn(),
  zoomOut: vi.fn(),
  requestZoom: vi.fn(),
}));

vi.mock('@/hooks/useLongWaitBeam', () => ({
  useResolvedTheme: () => viewer.theme,
  usePrefersReducedMotion: () => viewer.reducedMotion,
}));

vi.mock('@embedpdf/react-pdf-viewer', () => {
  const search = {
    forDocument: () => ({
      startSearch: vi.fn(),
      searchAllPages: viewer.searchAllPages,
      goToResult: viewer.goToResult,
    }),
  };
  const scroll = {
    onLayoutReady: viewer.onLayoutReady,
    onPageChange: viewer.onPageChange,
    onScroll: () => () => {},
    forDocument: () => ({
      getCurrentPage: () => 1,
      getTotalPages: () => 12,
      scrollToPage: viewer.scrollToPage,
    }),
  };
  const ui = {
    forDocument: () => ({
      setActiveSidebar: vi.fn(),
      disableOverlay: viewer.disableOverlay,
    }),
  };
  const zoom = {
    onZoomChange: viewer.onZoomChange,
    forDocument: () => ({
      getState: () => ({ zoomLevel: 'fit-width', currentZoomLevel: 1.08, isMarqueeZoomActive: false }),
      zoomIn: viewer.zoomIn,
      zoomOut: viewer.zoomOut,
      requestZoom: viewer.requestZoom,
    }),
  };
  const registry = {
    getPlugin: (id: string) => {
      if (id === 'search') return { provides: () => search };
      if (id === 'scroll') return { provides: () => scroll };
      if (id === 'ui') return { provides: () => ui };
      if (id === 'zoom') return { provides: () => zoom };
      return undefined;
    },
  };
  return {
    PDFViewer: ({
      config,
      onInit,
      onReady,
    }: {
      config?: PDFViewerConfig;
      onInit?: (container: { setTheme: () => void; shadowRoot: ShadowRoot | null; setAttribute: (k: string, v: string) => void }) => void;
      onReady: (value: typeof registry) => void;
    }) => {
      viewer.lastConfig = config ?? null;
      useEffect(() => {
        if (viewer.shadowHost && onInit) {
          onInit(
            Object.assign(viewer.shadowHost, {
              setTheme: vi.fn(),
            }),
          );
        }
        onReady(registry);
      }, [onInit, onReady]);
      return null;
    },
    ZoomMode: { FitWidth: 'fit-width' },
    PdfAnnotationSubtype: { SQUARE: 'square' },
    PdfAnnotationBorderStyle: { SOLID: 'solid' },
  };
});

let root: Root;
let hostEl: HTMLDivElement;
let storageMap: Map<string, string>;
const results = { results: [{ pageIndex: 0 }, { pageIndex: 4 }] };
const first: PdfSearchRequest = { requestId: 's1', term: 'first', page: null };
const second: PdfSearchRequest = { requestId: 's2', term: 'second', page: 5 };
const navigation = { requestId: 'n1', page: 8, source: 'guide' } as const;

function installMemoryStorage(): Map<string, string> {
  const store = new Map<string, string>();
  const mockStorage: Storage = {
    get length() {
      return store.size;
    },
    clear() {
      store.clear();
    },
    getItem(key: string) {
      return store.has(key) ? store.get(key)! : null;
    },
    key(index: number) {
      return [...store.keys()][index] ?? null;
    },
    removeItem(key: string) {
      store.delete(key);
    },
    setItem(key: string, value: string) {
      store.set(key, String(value));
    },
  };
  Object.defineProperty(window, 'localStorage', {
    configurable: true,
    writable: true,
    value: mockStorage,
  });
  return store;
}

function deferSearch() {
  let resolveSearch!: (value: typeof results) => void;
  const promise = new Promise<typeof results>((resolve) => {
    resolveSearch = resolve;
  });
  viewer.searchAllPages.mockReturnValueOnce({ toPromise: () => promise });
  return () => act(async () => resolveSearch(results));
}

async function ready(documentId = 'paper') {
  await act(async () => viewer.onLayoutReady.mock.lastCall?.[0]({ documentId }));
}

beforeEach(() => {
  vi.resetAllMocks();
  viewer.theme = 'light';
  viewer.reducedMotion = false;
  viewer.lastConfig = null;
  viewer.shadowHost = null;
  storageMap = installMemoryStorage();
  viewer.onLayoutReady.mockReturnValue(() => {});
  viewer.onPageChange.mockReturnValue(() => {});
  viewer.onZoomChange.mockReturnValue(() => {});
  hostEl = document.createElement('div');
  document.body.appendChild(hostEl);
  root = createRoot(hostEl);
});

afterEach(async () => {
  await act(async () => root?.unmount());
  hostEl?.remove();
  storageMap?.clear();
});

it('keeps a newer page navigation when an earlier search finishes', async () => {
  const finish = deferSearch();
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" searchRequest={first} />));
  await ready();
  await act(async () => root.render(
    <PdfViewer pdfUrl="/paper.pdf" searchRequest={first} navigationRequest={navigation} />,
  ));
  await finish();

  expect(viewer.scrollToPage).toHaveBeenLastCalledWith({ pageNumber: 8, behavior: 'smooth' });
  expect(viewer.goToResult).not.toHaveBeenCalled();
});

it('only moves to the newest search result when searches finish out of order', async () => {
  const finishFirst = deferSearch();
  const finishSecond = deferSearch();
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" searchRequest={first} />));
  await ready();
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" searchRequest={second} />));
  await finishSecond();
  await finishFirst();

  expect(viewer.goToResult.mock.calls).toEqual([[1]]);
});

it('keeps only the newest pending request while the document is loading', async () => {
  deferSearch();
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" searchRequest={first} />));
  await act(async () => root.render(
    <PdfViewer pdfUrl="/paper.pdf" searchRequest={first} navigationRequest={navigation} />,
  ));
  await ready();

  expect(viewer.scrollToPage).toHaveBeenLastCalledWith({ pageNumber: 8, behavior: 'smooth' });
  expect(viewer.searchAllPages).not.toHaveBeenCalled();
});

it('ignores a result from a document that is no longer active', async () => {
  const finish = deferSearch();
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" searchRequest={first} />));
  await ready();
  await ready('new-paper');
  await finish();

  expect(viewer.goToResult).not.toHaveBeenCalled();
});

it('configures slimmed reading toolbar categories and disables overlapping page-controls overlay', async () => {
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" />));
  await ready();

  const disabled = viewer.lastConfig?.disabledCategories ?? [];
  expect(disabled).toEqual(
    expect.arrayContaining([
      'mode-annotate',
      'mode-shapes',
      'mode-insert',
      'panel-comment',
      'capture',
      'print',
    ]),
  );
  expect(disabled).not.toContain('zoom');
  expect(disabled).not.toContain('panel-search');
  expect(viewer.disableOverlay).toHaveBeenCalledWith('page-controls');
});

it('switches scrollToPage behavior from smooth to auto when prefers-reduced-motion is enabled', async () => {
  viewer.reducedMotion = true;
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" />));
  await ready();
  await act(async () => root.render(
    <PdfViewer pdfUrl="/paper.pdf" navigationRequest={navigation} />,
  ));

  expect(viewer.scrollToPage).toHaveBeenLastCalledWith({ pageNumber: 8, behavior: 'auto' });
});

it('renders safe-margin bottom capsule below the stage and wires page/zoom controls', async () => {
  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" />));
  await ready();

  const stage = hostEl.querySelector('.pdf-viewer-stage');
  const dock = hostEl.querySelector('[data-pdf-capsule-dock="true"]');
  expect(stage).not.toBeNull();
  expect(dock).not.toBeNull();
  // Safe-margin dock must live outside the PDF scroll stage so it never covers text.
  expect(stage?.contains(dock)).toBe(false);
  expect(dock?.textContent).toContain('/ 12');
  expect(dock?.textContent).toContain('108%');

  const nextBtn = hostEl.querySelector<HTMLButtonElement>('[aria-label="다음 페이지"]')!;
  await act(async () => nextBtn.click());
  expect(viewer.scrollToPage).toHaveBeenLastCalledWith({ pageNumber: 2, behavior: 'smooth' });

  const zoomInBtn = hostEl.querySelector<HTMLButtonElement>('[aria-label="확대"]')!;
  const zoomOutBtn = hostEl.querySelector<HTMLButtonElement>('[aria-label="축소"]')!;
  const fitWidthBtn = hostEl.querySelector<HTMLButtonElement>('[aria-label="너비 맞춤"]')!;
  await act(async () => {
    zoomInBtn.click();
    zoomOutBtn.click();
    fitWidthBtn.click();
  });
  expect(viewer.zoomIn).toHaveBeenCalledTimes(1);
  expect(viewer.zoomOut).toHaveBeenCalledTimes(1);
  expect(viewer.requestZoom).toHaveBeenCalledWith('fit-width');

  // Light mode must not show dark dimming toggle or apply dimming.
  expect(hostEl.querySelector('[data-pdf-dimming-toggle="true"]')).toBeNull();
  expect(hostEl.querySelector('.pdf-viewer-shell')?.getAttribute('data-pdf-dimming')).toBe('off');
});

it('keeps dark glare mitigation opt-in (OFF by default), persists preference, and scopes filter to Shadow DOM viewport', async () => {
  viewer.theme = 'dark';
  const shadowHost = document.createElement('div');
  const shadowRoot = shadowHost.attachShadow({ mode: 'open' });
  viewer.shadowHost = shadowHost;

  await act(async () => root.render(<PdfViewer pdfUrl="/paper.pdf" />));
  await ready();

  const toggle = hostEl.querySelector<HTMLButtonElement>('[data-pdf-dimming-toggle="true"]');
  expect(toggle).not.toBeNull();
  expect(toggle?.getAttribute('aria-pressed')).toBe('false');
  expect(hostEl.querySelector('.pdf-viewer-shell')?.getAttribute('data-pdf-dimming')).toBe('off');
  expect(shadowHost.getAttribute('data-sasoo-dimming')).toBe('off');

  await act(async () => toggle!.click());
  expect(toggle?.getAttribute('aria-pressed')).toBe('true');
  expect(toggle?.className).toContain('accent-solid-fg');
  expect(hostEl.querySelector('.pdf-viewer-shell')?.getAttribute('data-pdf-dimming')).toBe('on');
  expect(window.localStorage.getItem(PDF_DARK_DIMMING_STORAGE_KEY)).toBe('on');
  expect(shadowHost.getAttribute('data-sasoo-dimming')).toBe('on');

  const injectedStyle = shadowRoot.querySelector('style[data-sasoo-pdf-dimming="true"]');
  expect(injectedStyle?.textContent).toContain('#document-content .bg-bg-app');
  expect(injectedStyle?.textContent).toContain('brightness(0.86)');
});
