// @vitest-environment jsdom
import { act, useEffect } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import PdfViewer, { type PdfSearchRequest } from './PdfViewer';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const viewer = vi.hoisted(() => ({
  onLayoutReady: vi.fn(),
  goToResult: vi.fn(),
  searchAllPages: vi.fn(),
  scrollToPage: vi.fn(),
}));

vi.mock('@/hooks/useLongWaitBeam', () => ({ useResolvedTheme: () => 'light' }));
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
    onPageChange: () => () => {},
    onScroll: () => () => {},
    forDocument: () => ({
      getTotalPages: () => 12,
      scrollToPage: viewer.scrollToPage,
    }),
  };
  const registry = {
    getPlugin: (id: string) => {
      if (id === 'search') return { provides: () => search };
      if (id === 'scroll') return { provides: () => scroll };
      return undefined;
    },
  };
  return {
    PDFViewer: ({ onReady }: { onReady: (value: typeof registry) => void }) => {
      useEffect(() => onReady(registry), [onReady]);
      return null;
    },
    ZoomMode: { FitWidth: 'fit-width' },
  };
});

let root: Root;
const results = { results: [{ pageIndex: 0 }, { pageIndex: 4 }] };
const first: PdfSearchRequest = { requestId: 's1', term: 'first', page: null };
const second: PdfSearchRequest = { requestId: 's2', term: 'second', page: 5 };
const navigation = { requestId: 'n1', page: 8, source: 'guide' } as const;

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
  viewer.onLayoutReady.mockReturnValue(() => {});
  root = createRoot(document.createElement('div'));
});

afterEach(async () => {
  await act(async () => root.unmount());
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
