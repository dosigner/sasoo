import { useState, useCallback, useEffect, useMemo, useRef } from 'react';
import { createPortal } from 'react-dom';
import { Markdown } from '@/components/Markdown';
import {
  cancelFigureExplanation,
  generateFigureExplanation,
  getLibraryAssetUrl,
  reconcileFigureExplanation,
  type Figure,
  type VisualState,
} from '@/lib/api';
import { S } from '@/lib/strings';
import { assetExtension, downloadBlob, safeAssetFilename } from '@/lib/download';
import { resolveArtifactPlaceholder } from '@/lib/artifactState';
import { CONFIDENCE_REVIEW_THRESHOLD } from '@/lib/confidence';
import { useFocusTrap } from '@/hooks/useFocusTrap';
import { AppIcon } from '@/components/icons';
import { Badge, CopyButton, Tooltip } from '@/components/ui';
import { formatFigureText } from '@/lib/copyFormatters';
import type { BadgeProps } from '@/components/ui/Badge';
import '@/styles/tables-figures-audit.css';

type BadgeVariant = BadgeProps['variant'];
type FigureViewMode = 'inspector' | 'grid';
type FigureFilterMode = 'all' | 'official' | 'embedded';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

interface FigureGalleryProps {
  figures: Figure[];
  paperId: string;
  generationSupported?: boolean;
  cancelSupported?: boolean;
  loading?: boolean;
  visualState?: VisualState;
  visualError?: string | null;
  artifactsReady?: boolean;
  artifactsError?: string | null;
  onJumpToFigurePage?: (figure: Figure) => void;
}

interface CachedExplanation {
  explanation: string;
  modelUsed: string;
}

interface FigureGroup {
  parent: Figure;
  children: Figure[];
}

interface OrderedFigureCard {
  key: string | number;
  figure: Figure;
  orderedIndex: number;
  childCount: number;
}

// ---------------------------------------------------------------------------
// Helpers — Honest Figure vs Raw Image Classification & Anchors (Axis 17:B)
// ---------------------------------------------------------------------------

const RAW_IMAGE_PATTERN = /^image\s+(\d+)$/i;
const OFFICIAL_FIGURE_PATTERN = /^(?:fig(?:ure)?\.?)\s*(\d+)/i;

export function isRawEmbeddedImage(figure: Figure): boolean {
  const label = figure.figure_num?.trim() ?? '';
  return RAW_IMAGE_PATTERN.test(label);
}

/**
 * Generates a collision-free citation anchor:
 * - Official figure labels ("Fig. 3a", "Figure 1") -> "figure-3", "figure-1"
 * - Raw embedded images ("Image 1") -> "image-1" (never collides with Fig. 1!)
 */
export function citationAnchor(figure: Figure): string | undefined {
  const label = figure.figure_num?.trim() ?? '';
  const officialMatch = label.match(OFFICIAL_FIGURE_PATTERN);
  if (officialMatch?.[1]) return `figure-${officialMatch[1]}`;
  const rawMatch = label.match(RAW_IMAGE_PATTERN);
  if (rawMatch?.[1]) return `image-${rawMatch[1]}`;
  return undefined;
}

function getFigureCaptionFallback(figure: Figure): string {
  if (isRawEmbeddedImage(figure)) {
    return typeof figure.page_number === 'number'
      ? `자동 캡션 없음 · p.${figure.page_number} 추출 이미지`
      : '자동 캡션 없음 · 추출 이미지';
  }
  return '캡션이 추출되지 않았어요.';
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || target.isContentEditable;
}

// 3-color coding (scite-style): pass = success, minor concern = warning,
// Red Flag (statistical risk signal) = danger, unknown = neutral.
function qualityBadge(quality: string | null): {
  label: string;
  variant: BadgeVariant;
  isRedFlag: boolean;
} {
  switch (quality) {
    case 'high':
      return { label: S.figures.qualityHigh, variant: 'success', isRedFlag: false };
    case 'medium':
      return { label: S.figures.qualityMedium, variant: 'warning', isRedFlag: false };
    case 'low':
      return { label: S.figures.qualityLow, variant: 'danger', isRedFlag: true };
    default:
      return { label: S.figures.qualityUnknown, variant: 'neutral', isRedFlag: false };
  }
}

function buildConsolidatedStatus(figure: Figure): {
  tone: 'danger' | 'warning' | 'success' | null;
  label: string;
  tooltip: string;
} {
  const quality = qualityBadge(figure.quality);
  const hasConfidence = typeof figure.confidence === 'number' && !Number.isNaN(figure.confidence);
  const isUncertain = figure.extraction_status === 'uncertain';
  const confidenceIsLow = hasConfidence && figure.confidence! < CONFIDENCE_REVIEW_THRESHOLD;

  if (quality.isRedFlag) {
    return {
      tone: 'danger',
      label: quality.label,
      tooltip: figure.ai_analysis || quality.label,
    };
  }
  if (isUncertain || confidenceIsLow) {
    const pct = hasConfidence ? ` ${Math.round(figure.confidence! * 100)}%` : '';
    const reason = isUncertain ? '추출이 불확실해요, 검토를 권해요' : '검토를 권해요';
    return {
      tone: 'warning',
      label: `검토 권장${pct}`,
      tooltip: hasConfidence ? `신뢰도 ${Math.round(figure.confidence! * 100)}%, ${reason}` : reason,
    };
  }
  if (quality.variant === 'warning') {
    return { tone: 'warning', label: quality.label, tooltip: quality.label };
  }
  if (hasConfidence) {
    const pct = Math.round(figure.confidence! * 100);
    return { tone: 'success', label: `신뢰도 ${pct}%`, tooltip: `신뢰도 ${pct}%` };
  }
  return { tone: null, label: quality.label, tooltip: quality.label };
}

function getFigureImageUrl(figure: Figure): string {
  return getLibraryAssetUrl(figure.file_path);
}

function compareFiguresNaturally(a: Figure, b: Figure): number {
  const numA = a.figure_num?.trim() ?? '';
  const numB = b.figure_num?.trim() ?? '';
  if (numA !== numB) {
    if (!numA) return 1;
    if (!numB) return -1;
    const cmp = numA.localeCompare(numB, undefined, { numeric: true, sensitivity: 'base' });
    if (cmp !== 0) return cmp;
  }

  const pageA = typeof a.page_number === 'number' ? a.page_number : Number.POSITIVE_INFINITY;
  const pageB = typeof b.page_number === 'number' ? b.page_number : Number.POSITIVE_INFINITY;
  if (pageA !== pageB) return pageA - pageB;

  const idA = typeof a.id === 'number' ? a.id : Number.POSITIVE_INFINITY;
  const idB = typeof b.id === 'number' ? b.id : Number.POSITIVE_INFINITY;
  return idA - idB;
}

function buildFigureGroups(figures: Figure[]): FigureGroup[] {
  const byId = new Map<number, Figure>();
  const childMap = new Map<number, Figure[]>();
  const rootFigures: Figure[] = [];

  for (const figure of figures) {
    if (typeof figure.id === 'number') {
      byId.set(figure.id, figure);
    }
  }

  for (const figure of figures) {
    if (typeof figure.parent_figure_id === 'number' && byId.has(figure.parent_figure_id)) {
      const siblings = childMap.get(figure.parent_figure_id) ?? [];
      siblings.push(figure);
      childMap.set(figure.parent_figure_id, siblings);
      continue;
    }
    rootFigures.push(figure);
  }

  rootFigures.sort(compareFiguresNaturally);

  return rootFigures.map((parent) => {
    const children = typeof parent.id === 'number' ? childMap.get(parent.id) ?? [] : [];
    children.sort(compareFiguresNaturally);
    return { parent, children };
  });
}

// ---------------------------------------------------------------------------
// Skeletons
// ---------------------------------------------------------------------------

function FigureSkeleton() {
  return (
    <div className="card p-0 overflow-hidden animate-pulse">
      <div className="aspect-4/3 bg-border" />
      <div className="p-3 space-y-2">
        <div className="h-3 bg-border rounded-sm w-3/4" />
        <div className="h-3 bg-border rounded-sm w-1/2" />
      </div>
    </div>
  );
}

function ExplanationSkeleton() {
  return (
    <div className="space-y-3 animate-pulse p-4">
      <div className="flex items-center gap-2">
        <div className="w-4 h-4 bg-accent/20 rounded-sm" />
        <div className="h-4 bg-border rounded-sm w-36" />
      </div>
      <div className="space-y-2">
        <div className="h-3.5 bg-border rounded-sm w-full" />
        <div className="h-3.5 bg-border rounded-sm w-5/6" />
        <div className="h-3.5 bg-border rounded-sm w-4/5" />
      </div>
      <div className="flex items-center gap-2 pt-2 text-fg-muted">
        <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
        <span className="text-xs">{S.figures.explanationLoading}</span>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Shared Figure Explanation State & Panel
// ---------------------------------------------------------------------------

function CancelExplanation({ paperId, figureId }: { paperId: string; figureId: number }) {
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState('');
  const cancel = async () => {
    setPending(true);
    setMessage('');
    try {
      // Only the stream can confirm whether cancellation won the race with completion.
      if (await cancelFigureExplanation(paperId, figureId)) return;
      setMessage('취소할 요청을 찾지 못했어요. 응답을 기다리고 있어요.');
    } catch {
      setMessage('취소 요청을 확인하지 못했어요. 다시 시도해 주세요.');
    }
    setPending(false);
  };
  return (
    <div className="flex flex-wrap items-center gap-2 pb-3">
      <button type="button" className="btn-secondary text-xs" disabled={pending} onClick={cancel}>
        {pending ? '취소 요청 중' : '그림 설명 취소'}
      </button>
      {message && <span role="status" className="text-xs text-fg-muted">{message}</span>}
    </div>
  );
}

interface ExplanationController {
  explanations: Record<number, CachedExplanation>;
  loadingId: number | null;
  errorById: Record<number, string>;
  unconfirmedById: Record<number, boolean>;
  reconcilingId: number | null;
  partial: { figureId: number; text: string } | null;
  requestedIds: Record<number, boolean>;
  requestExplanation: (figure: Figure) => void;
  retryExplanation: (figure: Figure) => Promise<void>;
}

function useFigureExplanations(paperId: string, generationSupported: boolean): ExplanationController {
  const [explanations, setExplanations] = useState<Record<number, CachedExplanation>>({});
  const [requestedIds, setRequestedIds] = useState<Record<number, boolean>>({});
  const [loadingId, setLoadingId] = useState<number | null>(null);
  const [errorById, setErrorById] = useState<Record<number, string>>({});
  const [unconfirmedById, setUnconfirmedById] = useState<Record<number, boolean>>({});
  const [reconcilingId, setReconcilingId] = useState<number | null>(null);
  const [partial, setPartial] = useState<{ figureId: number; text: string } | null>(null);
  const [activeFigure, setActiveFigure] = useState<Figure | null>(null);
  const [retrySeq, setRetrySeq] = useState(0);

  const explanationsRef = useRef(explanations);
  explanationsRef.current = explanations;

  const requestExplanation = useCallback((figure: Figure) => {
    if (!figure.id) return;
    const figureId = figure.id;
    setRequestedIds((prev) => (prev[figureId] ? prev : { ...prev, [figureId]: true }));
    setActiveFigure(figure);
  }, []);

  useEffect(() => {
    if (!activeFigure?.id) return;
    const figureId = activeFigure.id;
    if (!requestedIds[figureId]) return;

    if (explanationsRef.current[figureId]) {
      setErrorById((prev) => {
        if (!(figureId in prev)) return prev;
        const next = { ...prev };
        delete next[figureId];
        return next;
      });
      return;
    }

    if (activeFigure.detailed_explanation) {
      setExplanations((prev) => ({
        ...prev,
        [figureId]: { explanation: activeFigure.detailed_explanation!, modelUsed: 'cached' },
      }));
      return;
    }

    if (!generationSupported) return;

    let cancelled = false;
    setLoadingId(figureId);
    setErrorById((prev) => {
      if (!(figureId in prev)) return prev;
      const next = { ...prev };
      delete next[figureId];
      return next;
    });

    generateFigureExplanation(paperId, figureId, (text) => {
      if (!cancelled) setPartial({ figureId, text });
    })
      .then((res) => {
        if (cancelled) return;
        setExplanations((prev) => ({
          ...prev,
          [figureId]: { explanation: res.explanation, modelUsed: res.model_used },
        }));
        setPartial((prev) => (prev?.figureId === figureId ? null : prev));
        setLoadingId((cur) => (cur === figureId ? null : cur));
      })
      .catch((err) => {
        if (cancelled) return;
        setErrorById((prev) => ({ ...prev, [figureId]: err.message || S.figures.explanationFailed }));
        setUnconfirmedById((prev) => ({ ...prev, [figureId]: Boolean(err.needsReconciliation) }));
        setLoadingId((cur) => (cur === figureId ? null : cur));
      });

    return () => {
      cancelled = true;
    };
  }, [activeFigure, paperId, generationSupported, requestedIds, retrySeq]);

  const retryExplanation = useCallback(
    async (figure: Figure) => {
      if (!figure.id) return;
      const figureId = figure.id;
      if (unconfirmedById[figureId]) {
        setReconcilingId(figureId);
        try {
          await reconcileFigureExplanation(paperId, figureId);
        } catch (err) {
          setErrorById((prev) => ({
            ...prev,
            [figureId]: err instanceof Error ? err.message : S.figures.explanationFailed,
          }));
          return;
        } finally {
          setReconcilingId((cur) => (cur === figureId ? null : cur));
        }
        setUnconfirmedById((prev) => ({ ...prev, [figureId]: false }));
      }
      setPartial((prev) => (prev?.figureId === figureId ? null : prev));
      setActiveFigure(figure);
      setRequestedIds((prev) => ({ ...prev, [figureId]: true }));
      setRetrySeq((n) => n + 1);
    },
    [paperId, unconfirmedById],
  );

  return {
    explanations,
    loadingId,
    errorById,
    unconfirmedById,
    reconcilingId,
    partial,
    requestedIds,
    requestExplanation,
    retryExplanation,
  };
}

function FigureExplanationBody({
  figure,
  paperId,
  generationSupported,
  cancelSupported,
  controller,
  compact = false,
}: {
  figure: Figure;
  paperId: string;
  generationSupported: boolean;
  cancelSupported: boolean;
  controller: ExplanationController;
  compact?: boolean;
}) {
  const figureId = figure.id ?? 0;
  const cached =
    controller.explanations[figureId] ??
    (figure.detailed_explanation
      ? { explanation: figure.detailed_explanation, modelUsed: 'cached' }
      : undefined);
  const isLoading = controller.loadingId === figureId;
  const streamedText = controller.partial?.figureId === figureId ? controller.partial.text : '';
  const error = controller.errorById[figureId] ?? null;
  const unconfirmed = Boolean(controller.unconfirmedById[figureId]);
  const reconciling = controller.reconcilingId === figureId;
  const paddingClass = compact ? 'p-4' : 'p-6';

  if (isLoading && !streamedText) {
    return (
      <div className={paddingClass}>
        {cancelSupported && generationSupported && (
          <CancelExplanation key={figureId} paperId={paperId} figureId={figureId} />
        )}
        <ExplanationSkeleton />
      </div>
    );
  }

  if (error) {
    return (
      <div className={`flex flex-col items-center justify-center text-center ${paddingClass}`}>
        <div className="w-10 h-10 rounded-full bg-danger/10 flex items-center justify-center mb-3">
          <AppIcon name="error" className="w-5 h-5 text-danger" />
        </div>
        <p role="alert" className="text-sm font-medium text-fg-secondary mb-1.5">
          {S.figures.explanationFailed}
        </p>
        <p className="text-xs text-fg-muted mb-3">{error}</p>
        {streamedText && (
          <div className="text-left w-full mb-4 rounded-control border border-border/60 bg-bg/50 p-3">
            <p className="text-xs text-danger mb-2">생성이 중단된 설명입니다. 완료된 결과로 저장되지 않았습니다.</p>
            <Markdown>{streamedText}</Markdown>
          </div>
        )}
        {unconfirmed && <p className="text-xs text-fg-secondary mb-3">{S.figures.unconfirmedCharge}</p>}
        <button
          type="button"
          onClick={() => void controller.retryExplanation(figure)}
          disabled={reconciling}
          className="btn-secondary text-xs"
        >
          {unconfirmed ? S.figures.settleAndRetry : S.figures.retry}
        </button>
      </div>
    );
  }

  if (cached || streamedText) {
    return (
      <div className={paddingClass}>
        {cancelSupported && generationSupported && isLoading && (
          <CancelExplanation key={figureId} paperId={paperId} figureId={figureId} />
        )}
        <div className="flex items-center gap-2 mb-4 pb-2.5 border-b border-border/50">
          <AppIcon name="sparkles" className="w-4 h-4 text-accent" />
          <h4 className="text-sm font-semibold text-fg">{S.figures.expertExplanation}</h4>
          {cached?.modelUsed && cached.modelUsed !== 'cached' && (
            <Badge variant="accent" className="ml-auto">
              {cached.modelUsed}
            </Badge>
          )}
          <CopyButton
            text={cached?.explanation ?? streamedText}
            label="그림 설명 복사"
            textLabel="설명 복사"
            size="xs"
            className={cached?.modelUsed && cached.modelUsed !== 'cached' ? '' : 'ml-auto'}
          />
        </div>
        {isLoading && (
          <p role="status" className="flex items-center gap-2 text-xs text-fg-muted mb-3">
            <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
            {S.figures.explanationLoading}
          </p>
        )}
        <div className="analysis-content figure-explanation-content">
          <Markdown>{cached?.explanation ?? streamedText}</Markdown>
        </div>
      </div>
    );
  }

  return (
    <div className={`flex flex-col items-center justify-center text-center ${paddingClass} py-6`}>
      <AppIcon name="sparkles" className="w-6 h-6 text-fg-muted mb-2.5" />
      <p className="text-xs leading-relaxed text-fg-muted max-w-xs break-keep">
        {generationSupported
          ? S.figures.clickForExplanation
          : cancelSupported
            ? '그림 설명을 생성하려면 이 논문의 그림 모델을 승인해 주세요.'
            : '현재 실행 환경에서는 새 그림 설명을 만들 수 없어요.'}
      </p>
      {generationSupported && (
        <button
          type="button"
          onClick={() => controller.requestExplanation(figure)}
          className="btn-secondary mt-3 gap-1.5 text-xs"
        >
          <AppIcon name="sparkles" className="w-3.5 h-3.5 text-accent" />
          AI 전문가 설명 보기
        </button>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Lightbox (Full-screen Portal over orderedFigures SSOT)
// ---------------------------------------------------------------------------

interface LightboxProps {
  figures: Figure[];
  paperId: string;
  generationSupported: boolean;
  cancelSupported: boolean;
  currentIndex: number;
  isClosing: boolean;
  dimGlare: boolean;
  onToggleDimGlare: () => void;
  controller: ExplanationController;
  onClose: () => void;
  onPrev: () => void;
  onNext: () => void;
  onJumpToFigurePage?: (figure: Figure) => void;
}

function Lightbox({
  figures,
  paperId,
  generationSupported,
  cancelSupported,
  currentIndex,
  isClosing,
  dimGlare,
  onToggleDimGlare,
  controller,
  onClose,
  onPrev,
  onNext,
  onJumpToFigurePage,
}: LightboxProps) {
  const figure = figures[currentIndex];
  const [scrolled, setScrolled] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [downloadError, setDownloadError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const rightPanelRef = useRef<HTMLDivElement>(null);
  const modalRef = useRef<HTMLDivElement>(null);
  useFocusTrap(modalRef, true, onClose);

  const isElectron = typeof window !== 'undefined' && Boolean(window.electronAPI);

  useEffect(() => {
    setZoom(1);
    setDownloadError(null);
    if (rightPanelRef.current) rightPanelRef.current.scrollTop = 0;
    setScrolled(false);
  }, [currentIndex]);

  const handleDownload = useCallback(async () => {
    if (!figure?.file_path) return;
    setSaving(true);
    try {
      const res = await fetch(getFigureImageUrl(figure));
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const blob = await res.blob();
      const fallback = `figure_${currentIndex + 1}`;
      const base = safeAssetFilename(figure.figure_num, fallback);
      downloadBlob(`${base}.${assetExtension(figure.file_path)}`, blob);
      setDownloadError(null);
    } catch (err) {
      console.error('Figure download failed:', err);
      setDownloadError(S.figures.saveFailed);
    } finally {
      setSaving(false);
    }
  }, [figure, currentIndex]);

  const handleRightPanelScroll = useCallback((e: React.UIEvent<HTMLDivElement>) => {
    const next = e.currentTarget.scrollTop > 0;
    setScrolled((prev) => (prev === next ? prev : next));
  }, []);

  if (!figure) return null;

  const badge = qualityBadge(figure.quality);
  const rawImage = isRawEmbeddedImage(figure);
  const figureId = figure.id ?? 0;
  const cached = controller.explanations[figureId];
  const streamedText = controller.partial?.figureId === figureId ? controller.partial.text : '';

  return createPortal(
    <div
      className={`fixed inset-0 z-50 flex items-center justify-center p-4 sm:p-6 titlebar-no-drag ${
        isElectron ? 'top-8' : ''
      }`}
      style={isElectron ? { top: 'var(--titlebar-height, 2rem)' } : undefined}
    >
      {/* Single clean dim backdrop (no double-blur with header) */}
      <div
        className={`absolute inset-0 bg-black/70 ${
          isClosing ? 'animate-backdrop-out' : 'animate-backdrop-in'
        }`}
        onClick={onClose}
        aria-hidden="true"
      />

      {/* Centered modal card */}
      <div
        ref={modalRef}
        role="dialog"
        aria-modal="true"
        aria-label={`그림 상세 보기: ${figure.figure_num || 'Figure'}`}
        className={`figure-modal relative z-10 flex w-full max-w-[92vw] h-[85vh] bg-surface border border-border rounded-surface shadow-xl overflow-hidden ${
          isClosing ? 'animate-modal-out' : 'animate-modal-in'
        }`}
      >
        {/* Solid opaque header bar */}
        <div
          className="figure-modal-header absolute top-0 left-0 right-0 h-12 flex items-center justify-between gap-2 px-4 bg-surface border-b border-border/60 z-10"
          data-scrolled={scrolled || undefined}
        >
          <div className="flex min-w-0 items-center gap-2">
            <h4 className="text-sm font-semibold text-fg flex items-center gap-2 truncate">
              <AppIcon name="figures" className="w-4 h-4 shrink-0 text-accent" />
              <span className="truncate">{figure.figure_num || `Figure ${currentIndex + 1}`}</span>
            </h4>
            {rawImage ? (
              <Badge variant="neutral">추출 이미지</Badge>
            ) : (
              <Badge variant={badge.variant}>{badge.label}</Badge>
            )}
            {typeof figure.page_number === 'number' && (
              <span className="text-2xs tabular-nums text-fg-muted shrink-0">
                p.{figure.page_number}
              </span>
            )}
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {/* Zoom controls */}
            <div className="hidden sm:flex items-center gap-0.5 mr-1">
              <button
                type="button"
                onClick={() => setZoom((z) => Math.max(0.5, Number((z - 0.25).toFixed(2))))}
                disabled={zoom <= 0.5}
                className="btn-ghost p-1.5 disabled:opacity-30"
                aria-label={S.synthesis.zoomOut}
                title={S.synthesis.zoomOut}
              >
                <AppIcon name="minimize" className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                onClick={() => setZoom(1)}
                className="btn-ghost px-1.5 py-1 text-2xs tabular-nums"
                title={S.synthesis.zoomReset}
              >
                {Math.round(zoom * 100)}%
              </button>
              <button
                type="button"
                onClick={() => setZoom((z) => Math.min(3, Number((z + 0.25).toFixed(2))))}
                disabled={zoom >= 3}
                className="btn-ghost p-1.5 disabled:opacity-30"
                aria-label={S.synthesis.zoomIn}
                title={S.synthesis.zoomIn}
              >
                <AppIcon name="plus" className="w-3.5 h-3.5" />
              </button>
            </div>

            {/* Glare dim toggle */}
            <button
              type="button"
              onClick={onToggleDimGlare}
              aria-pressed={dimGlare}
              className={`btn-ghost px-2 py-1 text-2xs ${dimGlare ? 'bg-surface-hover text-fg' : ''}`}
              title="다크 모드 밝은 배경 눈부심 완화"
            >
              <AppIcon name="moon" className="w-3.5 h-3.5" />
              <span className="hidden md:inline">눈부심 완화</span>
            </button>

            {/* PDF page jump */}
            {typeof figure.page_number === 'number' && onJumpToFigurePage && (
              <button
                type="button"
                onClick={() => {
                  onJumpToFigurePage(figure);
                  onClose();
                }}
                className="btn-ghost px-2 py-1 text-2xs"
                title={S.figures.jumpToPage}
              >
                <AppIcon name="document" className="w-3.5 h-3.5" />
                <span className="hidden md:inline">p.{figure.page_number} 이동</span>
              </button>
            )}

            {/* Prev / Next */}
            <div className="flex items-center gap-0.5 mx-1">
              <button
                type="button"
                onClick={onPrev}
                disabled={currentIndex <= 0}
                className="p-1.5 rounded-control text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors disabled:opacity-30 disabled:pointer-events-none"
                aria-label={S.figures.prevFigure}
              >
                <AppIcon name="chevron-left" className="w-4 h-4" />
              </button>
              <span className="text-2xs text-fg-muted tabular-nums min-w-[40px] text-center">
                {currentIndex + 1} / {figures.length}
              </span>
              <button
                type="button"
                onClick={onNext}
                disabled={currentIndex >= figures.length - 1}
                className="p-1.5 rounded-control text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors disabled:opacity-30 disabled:pointer-events-none"
                aria-label={S.figures.nextFigure}
              >
                <AppIcon name="chevron-right" className="w-4 h-4" />
              </button>
            </div>

            {/* Copy & Download */}
            <CopyButton
              text={() => formatFigureText(figure, cached?.explanation ?? streamedText)}
              label="그림 정보 복사"
            />
            <button
              type="button"
              onClick={handleDownload}
              disabled={saving || !figure.file_path}
              className="p-1.5 rounded-control text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors disabled:opacity-30 disabled:pointer-events-none"
              aria-label={S.figures.saveImage}
              title={S.figures.saveImage}
            >
              {saving ? (
                <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
              ) : (
                <AppIcon name="download" className="h-4 w-4" />
              )}
            </button>
            <button
              type="button"
              onClick={onClose}
              className="p-1.5 rounded-control text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors"
              aria-label={S.figures.close}
            >
              <AppIcon name="close" className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Body — responsive split */}
        <div className="flex flex-col md:flex-row w-full h-full pt-12 min-h-0">
          {/* LEFT: Neutral matte image stage */}
          <div className="figure-modal-image md:w-[50%] flex-shrink-0 flex flex-col items-center justify-center p-4 sm:p-6 bg-bg/50 min-w-0 min-h-[38vh] md:min-h-0">
            <div
              className="sasoo-figure-matte flex-1 flex items-center justify-center w-full overflow-auto p-3"
              data-dim-glare={dimGlare ? 'true' : undefined}
            >
              <img
                src={getFigureImageUrl(figure)}
                alt={figure.caption || figure.figure_num || `Figure ${currentIndex + 1}`}
                className="max-w-full max-h-full object-contain rounded-control"
                style={zoom !== 1 ? { transform: `scale(${zoom})`, transformOrigin: 'center' } : undefined}
              />
            </div>
            <p className="mt-3 text-xs text-fg-muted leading-relaxed text-center max-w-md line-clamp-3 lg:line-clamp-none">
              {figure.caption || getFigureCaptionFallback(figure)}
            </p>
            {downloadError && (
              <p role="alert" className="mt-1.5 text-2xs text-danger">
                {downloadError}
              </p>
            )}
          </div>

          <div className="figure-modal-divider h-px md:h-auto md:w-px bg-border/60 flex-shrink-0" />

          {/* RIGHT: Explanation */}
          <div
            ref={rightPanelRef}
            className="flex-1 overflow-y-auto min-w-0 min-h-0 figure-explanation-panel"
            onScroll={handleRightPanelScroll}
          >
            <FigureExplanationBody
              figure={figure}
              paperId={paperId}
              generationSupported={generationSupported}
              cancelSupported={cancelSupported}
              controller={controller}
            />
          </div>
        </div>
      </div>
    </div>,
    document.body,
  );
}

// ---------------------------------------------------------------------------
// Grid Card (Secondary View — zero edge cropping, no nested interactive elements)
// ---------------------------------------------------------------------------

interface FigureCardProps {
  figure: Figure;
  orderedIndex: number;
  childCount?: number;
  dimGlare: boolean;
  onOpen: (orderedIndex: number) => void;
  onJumpToFigurePage?: (figure: Figure) => void;
}

function FigureCard({
  figure,
  orderedIndex,
  childCount = 0,
  dimGlare,
  onOpen,
  onJumpToFigurePage,
}: FigureCardProps) {
  const status = buildConsolidatedStatus(figure);
  const rawImage = isRawEmbeddedImage(figure);
  const displayName = figure.figure_num || `Figure ${orderedIndex + 1}`;
  const subfigureMetaLine = [
    childCount > 0 ? S.figures.childGroup(childCount) : null,
    typeof figure.page_number === 'number' ? S.figures.pageLabel(figure.page_number) : null,
  ]
    .filter(Boolean)
    .join(' · ');

  return (
    <article
      className="group relative workbench-result-card flex flex-col overflow-hidden p-0 transition-colors hover:border-accent/40"
      data-figure-card="true"
    >
      <button
        type="button"
        data-citation-anchor={citationAnchor(figure)}
        onClick={() => onOpen(orderedIndex)}
        aria-label={S.figures.viewDetail(displayName)}
        className="w-full text-left focus:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent"
      >
        <div
          className="sasoo-figure-matte relative aspect-4/3 m-2 mb-0 flex items-center justify-center overflow-hidden p-2"
          data-dim-glare={dimGlare ? 'true' : undefined}
        >
          <img
            src={getFigureImageUrl(figure)}
            alt={figure.caption || displayName}
            className="h-full w-full object-contain"
            loading="lazy"
          />
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center bg-black/0 transition-colors group-hover:bg-black/20">
            <AppIcon name="maximize" className="h-5 w-5 text-white opacity-0 transition-opacity group-hover:opacity-100" />
          </div>
        </div>

        <div className="space-y-1.5 px-3 pt-2.5 pb-1">
          <div className="flex items-center gap-2">
            <h4 className="min-w-0 flex-1 truncate text-xs font-semibold text-fg">
              {displayName}
            </h4>
            {rawImage && (
              <span className="shrink-0 rounded-control bg-surface-hover px-1.5 py-0.5 text-2xs text-fg-muted">
                추출
              </span>
            )}
            {status.tone && (
              <Tooltip content={status.tooltip} className="max-w-xs whitespace-normal leading-snug">
                <span
                  role="img"
                  className={`h-2 w-2 flex-shrink-0 rounded-full ${
                    status.tone === 'danger'
                      ? 'bg-danger'
                      : status.tone === 'warning'
                        ? 'bg-warning'
                        : 'bg-success'
                  }`}
                  aria-label={status.tooltip}
                />
              </Tooltip>
            )}
          </div>
          <p className="line-clamp-2 text-xs leading-relaxed text-fg-muted">
            {figure.caption || getFigureCaptionFallback(figure)}
          </p>
        </div>
      </button>

      <div className="mt-auto flex items-center justify-between gap-2 px-3 pb-2.5 pt-1 text-2xs tabular-nums text-fg-muted">
        <span className="truncate">{subfigureMetaLine}</span>
        <div className="flex items-center gap-1 shrink-0">
          <CopyButton
            text={() => formatFigureText(figure)}
            label={`${displayName} 정보 복사`}
            size="xs"
          />
          {typeof figure.page_number === 'number' && onJumpToFigurePage && (
            <button
              type="button"
              onClick={() => onJumpToFigurePage(figure)}
              className="btn-ghost gap-1 px-1.5 py-1 text-2xs font-medium text-fg-secondary hover:text-fg"
              aria-label={S.figures.jumpToPage}
              title={S.figures.jumpToPage}
            >
              <AppIcon name="document" className="h-3.5 w-3.5" />
              p.{figure.page_number}
            </button>
          )}
        </div>
      </div>
    </article>
  );
}

// ---------------------------------------------------------------------------
// Main Component (Default: Master-Detail Figure Inspector, Axis 17:B)
// ---------------------------------------------------------------------------

export default function FigureGallery({
  figures,
  paperId,
  generationSupported = true,
  cancelSupported = false,
  loading = false,
  visualState = 'running',
  visualError = null,
  artifactsError = null,
  onJumpToFigurePage,
}: FigureGalleryProps) {
  const [viewMode, setViewMode] = useState<FigureViewMode>('inspector');
  const [filterMode, setFilterMode] = useState<FigureFilterMode>('all');
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [dimGlare, setDimGlare] = useState(false);
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);
  const [lightboxVisible, setLightboxVisible] = useState(false);
  const [lightboxClosing, setLightboxClosing] = useState(false);
  const [savingImage, setSavingImage] = useState(false);
  const filmstripRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const explanationController = useFigureExplanations(paperId, generationSupported);

  // SSOT ordered figure list (natural numeric order, shared across filmstrip, grid, lightbox & keyboard)
  const allFigureCards = useMemo<OrderedFigureCard[]>(() => {
    const groups = buildFigureGroups(figures);
    const flat: Array<{ key: string | number; figure: Figure; childCount: number }> = [];
    groups.forEach(({ parent, children }, groupIndex) => {
      flat.push({
        key: parent.id ?? `group-${groupIndex}`,
        figure: parent,
        childCount: children.length,
      });
      children.forEach((child, childIndex) => {
        flat.push({
          key: child.id ?? `child-${groupIndex}-${childIndex}`,
          figure: child,
          childCount: 0,
        });
      });
    });
    return flat.map((item, orderedIndex) => ({ ...item, orderedIndex }));
  }, [figures]);

  const officialCount = useMemo(
    () => allFigureCards.filter((c) => !isRawEmbeddedImage(c.figure)).length,
    [allFigureCards],
  );
  const embeddedCount = allFigureCards.length - officialCount;
  const hasMixedTypes = officialCount > 0 && embeddedCount > 0;
  const allRawEmbedded = allFigureCards.length > 0 && officialCount === 0;

  const visibleCards = useMemo(() => {
    if (!hasMixedTypes || filterMode === 'all') return allFigureCards;
    return allFigureCards
      .filter((c) => (filterMode === 'embedded' ? isRawEmbeddedImage(c.figure) : !isRawEmbeddedImage(c.figure)))
      .map((c, idx) => ({ ...c, orderedIndex: idx }));
  }, [allFigureCards, filterMode, hasMixedTypes]);

  const orderedFigures = useMemo(() => visibleCards.map((c) => c.figure), [visibleCards]);

  const safeSelectedIndex = orderedFigures.length > 0
    ? Math.min(selectedIndex, orderedFigures.length - 1)
    : 0;
  const activeCard = visibleCards[safeSelectedIndex] ?? null;
  const activeFigure = activeCard?.figure ?? null;

  useEffect(() => {
    if (selectedIndex >= orderedFigures.length && orderedFigures.length > 0) {
      setSelectedIndex(0);
    }
  }, [orderedFigures.length, selectedIndex]);

  useEffect(() => {
    const activeEl = filmstripRefs.current[safeSelectedIndex];
    if (activeEl && typeof activeEl.scrollIntoView === 'function') {
      activeEl.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }
  }, [safeSelectedIndex, viewMode]);

  const openLightbox = useCallback(
    (orderedIdx: number) => {
      const target = orderedFigures[orderedIdx];
      setSelectedIndex(orderedIdx);
      setLightboxIndex(orderedIdx);
      setLightboxVisible(true);
      setLightboxClosing(false);
      if (target) explanationController.requestExplanation(target);
    },
    [orderedFigures, explanationController],
  );

  const closeLightbox = useCallback(() => {
    setLightboxClosing(true);
    setTimeout(() => {
      setLightboxVisible(false);
      setLightboxClosing(false);
      setLightboxIndex(null);
    }, 170);
  }, []);

  const prevLightboxFigure = useCallback(() => {
    setLightboxIndex((i) => {
      if (i === null || i <= 0) return i;
      const next = i - 1;
      setSelectedIndex(next);
      const fig = orderedFigures[next];
      if (fig) explanationController.requestExplanation(fig);
      return next;
    });
  }, [orderedFigures, explanationController]);

  const nextLightboxFigure = useCallback(() => {
    setLightboxIndex((i) => {
      if (i === null || i >= orderedFigures.length - 1) return i;
      const next = i + 1;
      setSelectedIndex(next);
      const fig = orderedFigures[next];
      if (fig) explanationController.requestExplanation(fig);
      return next;
    });
  }, [orderedFigures, explanationController]);

  useEffect(() => {
    if (lightboxIndex === null) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (isEditableElement(e.target)) return;
      if (e.key === 'ArrowLeft') prevLightboxFigure();
      if (e.key === 'ArrowRight') nextLightboxFigure();
    };

    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [lightboxIndex, prevLightboxFigure, nextLightboxFigure]);

  const handleInspectorDownload = useCallback(async () => {
    if (!activeFigure?.file_path) return;
    setSavingImage(true);
    try {
      const res = await fetch(getFigureImageUrl(activeFigure));
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const blob = await res.blob();
      const base = safeAssetFilename(activeFigure.figure_num, `figure_${safeSelectedIndex + 1}`);
      downloadBlob(`${base}.${assetExtension(activeFigure.file_path)}`, blob);
    } catch (err) {
      console.error('Figure download failed:', err);
    } finally {
      setSavingImage(false);
    }
  }, [activeFigure, safeSelectedIndex]);

  const effectiveError = visualError ?? artifactsError;
  const placeholder = resolveArtifactPlaceholder(visualState, Boolean(effectiveError));
  const hasArtifactError = placeholder === 'error';
  const isPreparingArtifacts = placeholder === 'preparing';
  const isPartialArtifacts = placeholder === 'partial';

  if (loading) {
    return (
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <FigureSkeleton />
        <FigureSkeleton />
      </div>
    );
  }

  if (figures.length === 0) {
    return (
      <div className="workbench-empty-state">
        {isPreparingArtifacts ? (
          <AppIcon name="spinner" className="mb-2 h-6 w-6 animate-spin text-accent motion-reduce:animate-none" />
        ) : hasArtifactError ? (
          <AppIcon name="error" className="mb-2 h-6 w-6 text-danger" />
        ) : isPartialArtifacts ? (
          <AppIcon name="warning" className="mb-2 h-6 w-6 text-warning" />
        ) : (
          <AppIcon name="figures" className="mb-2 h-6 w-6 text-fg-muted" />
        )}
        <p className="text-sm text-fg-muted">
          {isPreparingArtifacts
            ? S.figures.preparing
            : hasArtifactError
              ? effectiveError
              : isPartialArtifacts
                ? S.figures.partialWarning
                : S.figures.noFigures}
        </p>
      </div>
    );
  }

  const activeStatus = activeFigure ? buildConsolidatedStatus(activeFigure) : null;
  const activeRawImage = activeFigure ? isRawEmbeddedImage(activeFigure) : false;
  const activeName = activeFigure?.figure_num || `Figure ${safeSelectedIndex + 1}`;
  const activeFigureId = activeFigure?.id ?? 0;
  const activeCached = explanationController.explanations[activeFigureId];
  const activeStreamed =
    explanationController.partial?.figureId === activeFigureId
      ? explanationController.partial.text
      : '';

  return (
    <div className="sasoo-figure-inspector-shell space-y-3">
      {/* Compact single control bar (avoids duplicate section header below AnalysisPanel) */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium tabular-nums text-fg-secondary">
            총 {orderedFigures.length}장
            {allRawEmbedded ? ' · 미분류 추출 이미지' : ''}
          </span>
          {hasMixedTypes && (
            <div className="flex items-center gap-1 rounded-control border border-border/80 bg-bg/50 p-0.5">
              {(
                [
                  { id: 'all', label: `전체 ${allFigureCards.length}` },
                  { id: 'official', label: `공식 그림 ${officialCount}` },
                  { id: 'embedded', label: `추출 이미지 ${embeddedCount}` },
                ] as const
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => {
                    setFilterMode(opt.id);
                    setSelectedIndex(0);
                  }}
                  aria-pressed={filterMode === opt.id}
                  className={`rounded-control px-2 py-0.5 text-2xs tabular-nums transition-colors ${
                    filterMode === opt.id
                      ? 'bg-surface font-medium text-fg shadow-xs'
                      : 'text-fg-muted hover:text-fg'
                  }`}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => setDimGlare((v) => !v)}
            aria-pressed={dimGlare}
            className={`btn-ghost gap-1 px-2 py-1 text-2xs ${
              dimGlare ? 'bg-surface-hover text-fg font-medium' : 'text-fg-muted'
            }`}
            title="밝은 배경 그림의 눈부심을 줄여요"
          >
            <AppIcon name="moon" className="h-3.5 w-3.5" />
            눈부심 완화
          </button>

          <div
            role="group"
            aria-label="그림 보기 방식"
            className="flex items-center gap-0.5 rounded-control border border-border bg-bg/50 p-0.5"
          >
            <button
              type="button"
              onClick={() => setViewMode('inspector')}
              aria-pressed={viewMode === 'inspector'}
              className={`rounded-control px-2 py-1 text-2xs transition-colors ${
                viewMode === 'inspector'
                  ? 'bg-surface font-medium text-fg shadow-xs'
                  : 'text-fg-muted hover:text-fg'
              }`}
            >
              인스펙터
            </button>
            <button
              type="button"
              onClick={() => setViewMode('grid')}
              aria-pressed={viewMode === 'grid'}
              className={`rounded-control px-2 py-1 text-2xs transition-colors ${
                viewMode === 'grid'
                  ? 'bg-surface font-medium text-fg shadow-xs'
                  : 'text-fg-muted hover:text-fg'
              }`}
            >
              {S.figures.viewGrid}
            </button>
          </div>
        </div>
      </div>

      {/* Honest raw-image classification notice when PDF only has uncaptioned Image N assets */}
      {allRawEmbedded && (
        <div className="flex items-start gap-2 rounded-control border border-border/70 bg-surface px-3 py-2 text-xs text-fg-secondary">
          <AppIcon name="info" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-muted" />
          <span>
            자동 캡션 매칭이 없는 원문 추출 이미지예요. 번호(<code className="font-mono text-2xs">Image N</code>)는 본문 <code className="font-mono text-2xs">Fig. N</code>과 다를 수 있어요.
          </span>
        </div>
      )}

      {hasArtifactError ? (
        <div className="flex items-center gap-2 rounded-control border border-danger/20 bg-danger/10 px-3 py-2 text-xs text-danger-fg">
          <AppIcon name="error" className="w-3.5 h-3.5 text-danger" />
          <span>{effectiveError}</span>
        </div>
      ) : isPreparingArtifacts && (
        <div className="flex items-center gap-2 rounded-control border border-accent/20 bg-accent/10 px-3 py-2 text-xs text-accent">
          <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin text-accent motion-reduce:animate-none" />
          <span>{S.figures.syncing}</span>
        </div>
      )}

      {!hasArtifactError && !isPreparingArtifacts && isPartialArtifacts && (
        <div className="flex items-center gap-2 rounded-control border border-warning/20 bg-warning/10 px-3 py-2 text-xs text-warning-fg">
          <AppIcon name="warning" className="w-3.5 h-3.5 text-warning" />
          <span>{S.figures.partialWarning}</span>
        </div>
      )}

      {viewMode === 'inspector' && activeFigure ? (
        <div className="space-y-3" data-figure-view="inspector">
          {/* Compact scrollable top filmstrip */}
          {visibleCards.length > 1 && (
            <div className="rounded-surface border border-border/70 bg-surface p-2">
              <div className="mb-1.5 flex items-center justify-between gap-2 px-1">
                <span className="text-2xs font-medium tabular-nums text-fg-muted">
                  {safeSelectedIndex + 1} / {visibleCards.length}
                </span>
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => setSelectedIndex((i) => Math.max(0, i - 1))}
                    disabled={safeSelectedIndex <= 0}
                    className="btn-ghost p-1 disabled:opacity-30"
                    aria-label={S.figures.prevFigure}
                  >
                    <AppIcon name="chevron-left" className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => setSelectedIndex((i) => Math.min(visibleCards.length - 1, i + 1))}
                    disabled={safeSelectedIndex >= visibleCards.length - 1}
                    className="btn-ghost p-1 disabled:opacity-30"
                    aria-label={S.figures.nextFigure}
                  >
                    <AppIcon name="chevron-right" className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
              <div
                className="sasoo-figure-filmstrip"
                role="listbox"
                aria-label="추출 그림 목록"
                onKeyDown={(e) => {
                  if (e.key === 'ArrowLeft') {
                    e.preventDefault();
                    setSelectedIndex((i) => Math.max(0, i - 1));
                  } else if (e.key === 'ArrowRight') {
                    e.preventDefault();
                    setSelectedIndex((i) => Math.min(visibleCards.length - 1, i + 1));
                  }
                }}
              >
                {visibleCards.map(({ key, figure, orderedIndex }) => {
                  const isActive = orderedIndex === safeSelectedIndex;
                  const label = figure.figure_num || `Figure ${orderedIndex + 1}`;
                  return (
                    <button
                      key={key}
                      ref={(el) => {
                        filmstripRefs.current[orderedIndex] = el;
                      }}
                      type="button"
                      role="option"
                      aria-selected={isActive}
                      data-filmstrip-item={orderedIndex}
                      data-citation-anchor={isActive ? undefined : citationAnchor(figure)}
                      onClick={() => setSelectedIndex(orderedIndex)}
                      className={`group flex w-[84px] shrink-0 flex-col gap-1 rounded-control p-1 text-left transition-colors focus-visible:outline-2 focus-visible:outline-accent ${
                        isActive
                          ? 'bg-surface-hover ring-2 ring-accent'
                          : 'hover:bg-surface-hover/60'
                      }`}
                    >
                      <div
                        className="sasoo-figure-matte flex h-[52px] w-full items-center justify-center overflow-hidden p-1"
                        data-dim-glare={dimGlare ? 'true' : undefined}
                      >
                        <img
                          src={getFigureImageUrl(figure)}
                          alt={figure.caption || label}
                          className="h-full w-full object-contain"
                          loading="lazy"
                        />
                      </div>
                      <span className="truncate text-2xs font-medium text-fg">
                        {label}
                      </span>
                      {typeof figure.page_number === 'number' && (
                        <span className="text-2xs tabular-nums text-fg-muted">
                          p.{figure.page_number}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {/* Responsive Master-Detail Grid (side-by-side >= 640px, stacked below for 1024px split) */}
          <div className="sasoo-figure-inspector-grid">
            {/* Master Preview Stage */}
            <div className="card p-3 space-y-3 min-w-0">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <h4 className="truncate text-sm font-semibold text-fg">
                    {activeName}
                  </h4>
                  {activeRawImage && (
                    <Badge variant="neutral">추출 이미지</Badge>
                  )}
                  {activeStatus?.tone && (
                    <Tooltip content={activeStatus.tooltip}>
                      <span
                        tabIndex={0}
                        className="inline-flex items-center gap-1 text-2xs text-fg-muted"
                        aria-label={activeStatus.tooltip}
                      >
                        <span
                          className={`h-2 w-2 rounded-full ${
                            activeStatus.tone === 'danger'
                              ? 'bg-danger'
                              : activeStatus.tone === 'warning'
                                ? 'bg-warning'
                                : 'bg-success'
                          }`}
                          aria-hidden="true"
                        />
                        {activeStatus.label}
                      </span>
                    </Tooltip>
                  )}
                </div>

                <div className="flex flex-wrap items-center gap-1">
                  {typeof activeFigure.page_number === 'number' && onJumpToFigurePage && (
                    <button
                      type="button"
                      onClick={() => onJumpToFigurePage(activeFigure)}
                      className="btn-ghost gap-1 px-2 py-1 text-2xs font-medium text-fg-secondary hover:text-fg"
                      aria-label={S.figures.jumpToPage}
                    >
                      <AppIcon name="document" className="h-3.5 w-3.5" />
                      PDF p.{activeFigure.page_number}
                    </button>
                  )}
                  <CopyButton
                    text={() => formatFigureText(activeFigure, activeCached?.explanation ?? activeStreamed)}
                    label={`${activeName} 정보 복사`}
                    size="xs"
                  />
                  <button
                    type="button"
                    onClick={() => void handleInspectorDownload()}
                    disabled={savingImage || !activeFigure.file_path}
                    className="btn-ghost p-1.5 disabled:opacity-30"
                    aria-label={S.figures.saveImage}
                    title={S.figures.saveImage}
                  >
                    {savingImage ? (
                      <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin motion-reduce:animate-none" />
                    ) : (
                      <AppIcon name="download" className="h-3.5 w-3.5" />
                    )}
                  </button>
                  <button
                    type="button"
                    onClick={() => openLightbox(safeSelectedIndex)}
                    className="btn-ghost gap-1 px-2 py-1 text-2xs font-medium text-fg-secondary hover:text-fg"
                    aria-label={S.synthesis.expand}
                  >
                    <AppIcon name="maximize" className="h-3.5 w-3.5" />
                    {S.synthesis.expand}
                  </button>
                </div>
              </div>

              {/* Neutral matte stage — ZERO edge cropping (object-contain) */}
              <button
                type="button"
                data-citation-anchor={citationAnchor(activeFigure)}
                onClick={() => explanationController.requestExplanation(activeFigure)}
                aria-label={S.figures.viewDetail(activeName)}
                className="sasoo-figure-matte group relative flex min-h-[220px] max-h-[420px] w-full items-center justify-center overflow-hidden p-3 focus-visible:outline-2 focus-visible:outline-accent"
                data-dim-glare={dimGlare ? 'true' : undefined}
              >
                <img
                  src={getFigureImageUrl(activeFigure)}
                  alt={activeFigure.caption || activeName}
                  className="max-h-[396px] w-full object-contain"
                />
              </button>

              {/* Caption / Honest metadata */}
              <div className="space-y-1">
                <p className="text-xs leading-relaxed text-fg-secondary">
                  {activeFigure.caption || getFigureCaptionFallback(activeFigure)}
                </p>
                <div className="flex flex-wrap items-center gap-2 text-2xs tabular-nums text-fg-muted">
                  {typeof activeFigure.page_number === 'number' && (
                    <span>{S.figures.pageLabel(activeFigure.page_number)}</span>
                  )}
                  {activeCard && activeCard.childCount > 0 && (
                    <span>· {S.figures.childGroup(activeCard.childCount)}</span>
                  )}
                </div>
              </div>
            </div>

            {/* Detail Inspector: AI Explanation & Status */}
            <div className="card p-0 overflow-hidden min-w-0">
              <div className="figure-explanation-panel max-h-[520px] overflow-y-auto">
                <FigureExplanationBody
                  figure={activeFigure}
                  paperId={paperId}
                  generationSupported={generationSupported}
                  cancelSupported={cancelSupported}
                  controller={explanationController}
                  compact
                />
              </div>
            </div>
          </div>
        </div>
      ) : (
        /* Secondary Grid View — also uses SSOT orderedFigures and object-contain matte */
        <div
          className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3"
          data-figure-view="grid"
        >
          {visibleCards.map(({ key, figure, orderedIndex, childCount }) => (
            <FigureCard
              key={key}
              figure={figure}
              orderedIndex={orderedIndex}
              childCount={childCount}
              dimGlare={dimGlare}
              onOpen={openLightbox}
              onJumpToFigurePage={onJumpToFigurePage}
            />
          ))}
        </div>
      )}

      {lightboxVisible && lightboxIndex !== null && (
        <Lightbox
          figures={orderedFigures}
          paperId={paperId}
          generationSupported={generationSupported}
          cancelSupported={cancelSupported}
          currentIndex={lightboxIndex}
          isClosing={lightboxClosing}
          dimGlare={dimGlare}
          onToggleDimGlare={() => setDimGlare((v) => !v)}
          controller={explanationController}
          onClose={closeLightbox}
          onPrev={prevLightboxFigure}
          onNext={nextLightboxFigure}
          onJumpToFigurePage={onJumpToFigurePage}
        />
      )}
    </div>
  );
}
