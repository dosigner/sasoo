import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  PDFViewer,
  PdfAnnotationBorderStyle,
  PdfAnnotationSubtype,
  ZoomMode,
  type AnnotationPlugin,
  type DocumentManagerPlugin,
  type EmbedPdfContainer,
  type PDFViewerConfig,
  type PDFViewerRef,
  type PluginRegistry,
  type ScrollPlugin,
  type SearchPlugin,
  type SelectionPlugin,
  type UIPlugin,
  type ViewportPlugin,
} from '@embedpdf/react-pdf-viewer';
import { ContentState } from '@/components/ui';
import { AppIcon } from '@/components/icons';
import { useResolvedTheme } from '@/hooks/useLongWaitBeam';
import { type PdfNavigationRequest } from '@/lib/api';
import {
  SASOO_EMBEDPDF_THEME,
  SASOO_KOREAN_LOCALE,
  evidenceBboxToEmbedPdfRect,
} from '@/lib/embedPdfConfig';
import { normalizeSelectionText } from '@/lib/selectionExplain';
import { S } from '@/lib/strings';

/** 외부(읽기 안내 등)에서 본문 검색을 시키는 요청. page가 있으면 그 페이지부터 찾는다. */
export interface PdfSearchRequest {
  term: string;
  page: number | null;
  requestId: string;
}

/** 드래그(또는 더블클릭)로 고른 텍스트 선택 한 건. */
export interface PdfTextSelection {
  text: string;
  page: number;
  endPage: number;
  rawText: string;
  rect: DOMRect;
}

interface PdfViewerProps {
  pdfUrl: string;
  title?: string;
  navigationRequest?: PdfNavigationRequest | null;
  searchRequest?: PdfSearchRequest | null;
  onPageChange?: (page: number) => void;
  onTextSelected?: (selection: PdfTextSelection | null) => void;
}

interface ActiveEvidenceAnno {
  docId: string;
  pageIndex: number;
  id: string;
}

type PdfRequest =
  | { kind: 'navigation'; request: PdfNavigationRequest }
  | { kind: 'search'; request: PdfSearchRequest };

const DISABLED_CATEGORIES = [
  'document-open',
  'document-close',
  'document-protect',
  'redaction',
  'mode-redact',
  'form',
  'mode-form',
];

const UI_FONT_FAMILY =
  "'Pretendard Variable', -apple-system, BlinkMacSystemFont, 'Apple SD Gothic Neo', 'Noto Sans KR', sans-serif";

function clampPage(page: number, totalPages: number): number {
  if (!Number.isFinite(page)) return 1;
  return Math.min(Math.max(Math.round(page), 1), Math.max(totalPages, 1));
}

function resolveAbsoluteUrl(url: string): string {
  try {
    return new URL(url, document.baseURI).href;
  } catch {
    return url;
  }
}

export default function PdfViewer({
  pdfUrl,
  title,
  navigationRequest,
  searchRequest,
  onPageChange,
  onTextSelected,
}: PdfViewerProps) {
  const resolvedTheme = useResolvedTheme();
  const rootRef = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<PDFViewerRef>(null);
  const containerRef = useRef<EmbedPdfContainer | null>(null);
  const registryRef = useRef<PluginRegistry | null>(null);
  const activeDocIdRef = useRef<string | null>(null);
  const layoutReadyRef = useRef(false);
  const evidenceAnnoRef = useRef<ActiveEvidenceAnno | null>(null);
  const firedNullRef = useRef(true);
  const selectionSeqRef = useRef(0);
  const pendingRequestRef = useRef<PdfRequest | null>(null);
  const requestSequenceRef = useRef(0);
  const onPageChangeRef = useRef(onPageChange);
  const onTextSelectedRef = useRef(onTextSelected);
  const unsubscribersRef = useRef<Array<() => void>>([]);

  const [loadError, setLoadError] = useState<string | null>(null);
  const [viewerReady, setViewerReady] = useState(false);

  onPageChangeRef.current = onPageChange;
  onTextSelectedRef.current = onTextSelected;

  const initialThemeRef = useRef(resolvedTheme);

  const config = useMemo<PDFViewerConfig>(() => {
    const absPdfUrl = resolveAbsoluteUrl(pdfUrl);
    const absWasmUrl = resolveAbsoluteUrl(`${import.meta.env.BASE_URL}embedpdf/pdfium.wasm`);
    const isFileProtocol = typeof window !== 'undefined' && window.location.protocol === 'file:';

    return {
      src: absPdfUrl,
      wasmUrl: absWasmUrl,
      // file:// 프로토콜(Electron 배포 번들)에서는 blob 워커가 file:// WASM fetch를 차단하므로
      // 메인 스레드 direct-engine을 사용하고, http:// 개발/웹 환경에서는 Web Worker를 쓴다.
      worker: !isFileProtocol,
      // 오프라인 데스크톱 앱이므로 외부 CDN(Google Fonts / jsDelivr) 폰트 요청을 막는다.
      fontFallback: null,
      fonts: {
        ui: {
          family: UI_FONT_FAMILY,
          stylesheetUrl: null,
        },
        signature: null,
      },
      tabBar: 'never',
      disabledCategories: DISABLED_CATEGORIES,
      theme: {
        ...SASOO_EMBEDPDF_THEME,
        preference: initialThemeRef.current,
      },
      i18n: {
        defaultLocale: 'ko',
        locales: [SASOO_KOREAN_LOCALE],
      },
      zoom: {
        defaultZoomLevel: ZoomMode.FitWidth,
      },
      annotations: {
        autoCommit: true,
      },
      // 오프라인 CSP 준수: 기본 원격 jsDelivr 스탬프 매니페스트 요청을 비활성화한다.
      stamp: {
        manifests: [],
      },
      export: {
        defaultFileName: title ? `${title.replace(/[\\/:*?"<>|]/g, '_').slice(0, 80)}.pdf` : 'paper.pdf',
      },
    };
  }, [pdfUrl, title]);

  // Sasoo 라이트/다크 테마 전환을 EmbedPDF Shadow DOM에 실시간 반영한다.
  useEffect(() => {
    containerRef.current?.setTheme({
      ...SASOO_EMBEDPDF_THEME,
      preference: resolvedTheme,
    });
  }, [resolvedTheme]);

  const clearEvidenceAnnotation = useCallback(() => {
    const prev = evidenceAnnoRef.current;
    evidenceAnnoRef.current = null;
    if (!prev) return;
    const registry = registryRef.current;
    if (!registry) return;
    const annotation = registry.getPlugin<AnnotationPlugin>('annotation')?.provides();
    annotation?.forDocument(prev.docId).purgeAnnotation(prev.pageIndex, prev.id);
  }, []);

  const emitNullSelection = useCallback(() => {
    selectionSeqRef.current += 1;
    if (firedNullRef.current) return;
    firedNullRef.current = true;
    onTextSelectedRef.current?.(null);
  }, []);

  const computeSelectionScreenRect = useCallback(
    (docId: string, pageIndex: number): DOMRect => {
      const fallbackRect = rootRef.current?.getBoundingClientRect() ?? new DOMRect(0, 0, 0, 0);
      const registry = registryRef.current;
      if (!registry) return fallbackRect;

      const selectionCap = registry.getPlugin<SelectionPlugin>('selection')?.provides();
      const scrollCap = registry.getPlugin<ScrollPlugin>('scroll')?.provides();
      const viewportCap = registry.getPlugin<ViewportPlugin>('viewport')?.provides();
      if (!selectionCap || !scrollCap || !viewportCap) return fallbackRect;

      const bounding = selectionCap.forDocument(docId).getBoundingRectForPage(pageIndex);
      if (!bounding) return fallbackRect;

      const pos = scrollCap.forDocument(docId).getRectPositionForPage(pageIndex, bounding);
      if (!pos) return fallbackRect;

      const metrics = viewportCap.forDocument(docId).getMetrics();
      const left = fallbackRect.left + (pos.origin.x - metrics.scrollLeft);
      const top = fallbackRect.top + (pos.origin.y - metrics.scrollTop) + 44;
      return new DOMRect(left, top, pos.size.width, pos.size.height);
    },
    [],
  );

  const emitCurrentSelection = useCallback(
    (docId: string) => {
      const callback = onTextSelectedRef.current;
      const registry = registryRef.current;
      if (!callback || !registry) return;

      const selectionCap = registry.getPlugin<SelectionPlugin>('selection')?.provides();
      if (!selectionCap) return;
      const scope = selectionCap.forDocument(docId);
      const state = scope.getState();
      const range = state.selection;
      if (!range) {
        emitNullSelection();
        return;
      }

      const seq = ++selectionSeqRef.current;
      void scope
        .getSelectedText()
        .toPromise()
        .then((lines) => {
          if (selectionSeqRef.current !== seq) return;
          const rawText = lines.join('\n');
          const text = normalizeSelectionText(rawText);
          if (!text) {
            emitNullSelection();
            return;
          }
          const pageA = range.start.page + 1;
          const pageB = range.end.page + 1;
          const page = Math.min(pageA, pageB);
          const endPage = Math.max(pageA, pageB);
          const rect = computeSelectionScreenRect(docId, Math.min(range.start.page, range.end.page));
          firedNullRef.current = false;
          callback({ text, rawText, page, endPage, rect });
        })
        .catch(() => {
          // 선택 해제 직후 경쟁 호출은 조용히 무시한다.
        });
    },
    [computeSelectionScreenRect, emitNullSelection],
  );

  const applyNavigation = useCallback(
    (req: PdfNavigationRequest) => {
      requestSequenceRef.current += 1;
      const registry = registryRef.current;
      const docId = activeDocIdRef.current;
      if (!registry || !docId || !layoutReadyRef.current) {
        pendingRequestRef.current = { kind: 'navigation', request: req };
        return;
      }

      const scrollCap = registry.getPlugin<ScrollPlugin>('scroll')?.provides();
      const docManager = registry.getPlugin<DocumentManagerPlugin>('document-manager')?.provides();
      const annotationCap = registry.getPlugin<AnnotationPlugin>('annotation')?.provides();
      if (!scrollCap) return;

      const scrollScope = scrollCap.forDocument(docId);
      const totalPages = scrollScope.getTotalPages();
      const nextPage = clampPage(req.page, totalPages);
      const pageIndex = nextPage - 1;

      clearEvidenceAnnotation();

      const doc = docManager?.getDocument(docId);
      const pageObj = doc?.pages?.[pageIndex];
      const highlightRect =
        req.highlight?.bbox && pageObj
          ? evidenceBboxToEmbedPdfRect(req.highlight.bbox, pageObj.size.width, pageObj.size.height)
          : null;

      scrollScope.scrollToPage({
        pageNumber: nextPage,
        ...(highlightRect
          ? {
              pageCoordinates: { x: highlightRect.origin.x, y: highlightRect.origin.y },
              alignY: 25,
            }
          : {}),
        behavior: 'smooth',
      });

      if (highlightRect && annotationCap) {
        const evidenceId = `sasoo-evidence-${req.requestId}`;
        annotationCap.forDocument(docId).createAnnotation(pageIndex, {
          id: evidenceId,
          type: PdfAnnotationSubtype.SQUARE,
          pageIndex,
          rect: highlightRect,
          color: '#FACC15',
          opacity: 0.28,
          strokeColor: '#EAB308',
          strokeWidth: 1.5,
          strokeStyle: PdfAnnotationBorderStyle.SOLID,
          flags: ['locked', 'readOnly'],
        });
        evidenceAnnoRef.current = { docId, pageIndex, id: evidenceId };
      }
    },
    [clearEvidenceAnnotation],
  );

  const applySearch = useCallback((req: PdfSearchRequest) => {
    const term = req.term.trim();
    if (!term) return;

    const sequence = ++requestSequenceRef.current;
    const registry = registryRef.current;
    const docId = activeDocIdRef.current;
    if (!registry || !docId || !layoutReadyRef.current) {
      pendingRequestRef.current = { kind: 'search', request: req };
      return;
    }

    const searchCap = registry.getPlugin<SearchPlugin>('search')?.provides();
    const scrollCap = registry.getPlugin<ScrollPlugin>('scroll')?.provides();
    const uiCap = registry.getPlugin<UIPlugin>('ui')?.provides();
    if (!searchCap) return;

    // 검색 결과 목록과 다음/이전 이동을 바로 볼 수 있도록 EmbedPDF 검색 패널을 연다.
    uiCap?.forDocument(docId).setActiveSidebar('right', 'main', 'search-panel');

    const scope = searchCap.forDocument(docId);
    scope.startSearch();

    if (typeof req.page === 'number' && scrollCap) {
      const scrollScope = scrollCap.forDocument(docId);
      scrollScope.scrollToPage({
        pageNumber: clampPage(req.page, scrollScope.getTotalPages()),
        behavior: 'instant',
      });
    }

    void scope
      .searchAllPages(term)
      .toPromise()
      .then((res) => {
        if (sequence !== requestSequenceRef.current) return;
        if (!res?.results?.length) return;
        let targetIndex = 0;
        if (typeof req.page === 'number') {
          const wantedPageIdx = Math.max(0, req.page - 1);
          const onOrAfter = res.results.findIndex((item) => item.pageIndex >= wantedPageIdx);
          if (onOrAfter >= 0) targetIndex = onOrAfter;
        }
        scope.goToResult(targetIndex);
      })
      .catch(() => {
        // 검색 도중 문서가 바뀌거나 취소된 경우 조용히 무시한다.
      });
  }, []);

  const setActiveDocument = useCallback((docId: string | null) => {
    if (activeDocIdRef.current === docId) return;
    activeDocIdRef.current = docId;
    layoutReadyRef.current = false;
    requestSequenceRef.current += 1;
  }, []);

  const handleInit = useCallback(
    (container: EmbedPdfContainer) => {
      containerRef.current = container;
      container.setTheme({
        ...SASOO_EMBEDPDF_THEME,
        preference: resolvedTheme,
      });
    },
    [resolvedTheme],
  );

  const handleReady = useCallback(
    (registry: PluginRegistry) => {
      // 이전 구독 정리
      unsubscribersRef.current.forEach((unsub) => unsub());
      unsubscribersRef.current = [];
      if (registryRef.current !== registry) setActiveDocument(null);
      registryRef.current = registry;

      const docManager = registry.getPlugin<DocumentManagerPlugin>('document-manager')?.provides();
      const scrollCap = registry.getPlugin<ScrollPlugin>('scroll')?.provides();
      const selectionCap = registry.getPlugin<SelectionPlugin>('selection')?.provides();

      setActiveDocument(docManager?.getActiveDocumentId() ?? null);

      if (docManager) {
        unsubscribersRef.current.push(
          docManager.onDocumentOpened((docState) => {
            setActiveDocument(docState.id);
            setLoadError(null);
          }),
          docManager.onActiveDocumentChanged((evt) => {
            setActiveDocument(evt.currentDocumentId);
          }),
          docManager.onDocumentError((err) => {
            setLoadError(err.message || 'PDF 문서를 불러오지 못했어요.');
          }),
        );
      }

      if (scrollCap) {
        unsubscribersRef.current.push(
          scrollCap.onLayoutReady((evt) => {
            const activeDocument = docManager?.getActiveDocumentId();
            if (activeDocument && activeDocument !== evt.documentId) return;
            setActiveDocument(evt.documentId);
            layoutReadyRef.current = true;
            setViewerReady(true);

            const pending = pendingRequestRef.current;
            pendingRequestRef.current = null;
            if (pending?.kind === 'navigation') applyNavigation(pending.request);
            if (pending?.kind === 'search') applySearch(pending.request);
          }),
          scrollCap.onPageChange((evt) => {
            onPageChangeRef.current?.(evt.pageNumber);
          }),
          scrollCap.onScroll(() => {
            emitNullSelection();
          }),
        );
      }

      if (selectionCap) {
        unsubscribersRef.current.push(
          selectionCap.onSelectionChange((evt) => {
            if (!evt.selection) {
              emitNullSelection();
              return;
            }
            // 더블클릭 등 드래그가 아닌 즉시 선택은 바로 반영한다.
            const docState = selectionCap.forDocument(evt.documentId).getState();
            if (!docState.selecting) {
              emitCurrentSelection(evt.documentId);
            }
          }),
          selectionCap.onEndSelection((evt) => {
            emitCurrentSelection(evt.documentId);
          }),
        );
      }
    },
    [applyNavigation, applySearch, emitCurrentSelection, emitNullSelection, setActiveDocument],
  );

  useEffect(() => {
    if (!navigationRequest) return;
    applyNavigation(navigationRequest);
  }, [applyNavigation, navigationRequest]);

  useEffect(() => {
    if (!searchRequest) return;
    applySearch(searchRequest);
  }, [applySearch, searchRequest]);

  useEffect(() => {
    return () => {
      requestSequenceRef.current += 1;
      pendingRequestRef.current = null;
      clearEvidenceAnnotation();
      unsubscribersRef.current.forEach((unsub) => unsub());
      unsubscribersRef.current = [];
      registryRef.current = null;
      containerRef.current = null;
      activeDocIdRef.current = null;
      layoutReadyRef.current = false;
    };
  }, [clearEvidenceAnnotation]);

  return (
    <div
      ref={rootRef}
      className="pdf-viewer-shell relative flex h-full w-full flex-col bg-bg"
      aria-label={title || 'PDF viewer'}
      data-pdf-engine="embedpdf"
      data-pdf-ready={viewerReady ? 'true' : undefined}
      tabIndex={-1}
    >
      <PDFViewer
        ref={viewerRef}
        config={config}
        onInit={handleInit}
        onReady={handleReady}
        className="h-full w-full min-h-0 flex-1"
        style={{ width: '100%', height: '100%' }}
      />

      {loadError && (
        <div className="absolute inset-0 z-20 flex items-center justify-center bg-bg/95 p-6">
          <ContentState
            icon={(props) => <AppIcon name="library" {...props} />}
            title={S.pdf.loadFailed}
            description={loadError}
            tone="error"
          />
        </div>
      )}
    </div>
  );
}
