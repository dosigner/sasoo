import { useState, useCallback, useEffect, useRef } from 'react';
import { Markdown } from '@/components/Markdown';
import { getLibraryAssetUrl, type Figure, type VisualState } from '@/lib/api';
import { S } from '@/lib/strings';
import { assetExtension, downloadBlob, safeAssetFilename } from '@/lib/download';
import { resolveArtifactPlaceholder } from '@/lib/artifactState';
import { CONFIDENCE_REVIEW_THRESHOLD } from '@/lib/confidence';
import { cancelFigureExplanation, generateFigureExplanation, reconcileFigureExplanation } from '@/lib/api';
import { useFocusTrap } from '@/hooks/useFocusTrap';
import { AppIcon } from '@/components/icons';
import { Badge, CopyButton, Tooltip } from '@/components/ui';
import { shouldIgnoreCardClick } from '@/lib/clipboard';
import { formatFigureText } from '@/lib/copyFormatters';
import type { BadgeProps } from '@/components/ui/Badge';
import CoverFlow from '@/components/amicro/CoverFlow';

type BadgeVariant = BadgeProps['variant'];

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

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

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

// The card corner status dot is only shown for attention states (warning /
// danger) so a risky figure is spottable while scanning the gallery.
function statusDotClass(variant: BadgeVariant): string | null {
  switch (variant) {
    case 'danger':
      return 'bg-danger';
    case 'warning':
      return 'bg-warning';
    default:
      return null;
  }
}

// Numeric anchor derived from the figure label (e.g. "Figure 3a" → "3"), used
// by citation click-back to scroll this card into view.
function citationAnchor(figure: Figure): string | undefined {
  const num = figure.figure_num?.match(/\d+/)?.[0];
  return num ? `figure-${num}` : undefined;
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
// Skeleton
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
    <div className="space-y-4 animate-pulse p-6">
      <div className="flex items-center gap-2 mb-6">
        <div className="w-5 h-5 bg-accent/20 rounded-sm" />
        <div className="h-5 bg-border rounded-sm w-48" />
      </div>
      <div className="space-y-3">
        <div className="h-4 bg-border rounded-sm w-full" />
        <div className="h-4 bg-border rounded-sm w-5/6" />
        <div className="h-4 bg-border rounded-sm w-4/5" />
      </div>
      <div className="h-5 bg-border rounded-sm w-36 mt-6" />
      <div className="space-y-3">
        <div className="h-4 bg-border rounded-sm w-full" />
        <div className="h-4 bg-border rounded-sm w-11/12" />
        <div className="h-4 bg-border rounded-sm w-4/5" />
        <div className="h-4 bg-border rounded-sm w-full" />
        <div className="h-4 bg-border rounded-sm w-3/4" />
      </div>
      <div className="h-5 bg-border rounded-sm w-44 mt-6" />
      <div className="space-y-3">
        <div className="h-4 bg-border rounded-sm w-full" />
        <div className="h-4 bg-border rounded-sm w-5/6" />
        <div className="h-4 bg-border rounded-sm w-full" />
        <div className="h-4 bg-border rounded-sm w-2/3" />
      </div>
      <div className="flex items-center gap-2 mt-8 text-fg-muted">
        <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
        <span className="text-xs">{S.figures.explanationLoading}</span>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Lightbox (Split Panel)
// ---------------------------------------------------------------------------

interface LightboxProps {
  figures: Figure[];
  paperId: string;
  generationSupported: boolean;
  cancelSupported: boolean;
  currentIndex: number;
  isClosing: boolean;
  onClose: () => void;
  onPrev: () => void;
  onNext: () => void;
}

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
    <div className="flex items-center gap-2 px-6 pt-4">
      <button type="button" className="btn-secondary text-xs" disabled={pending} onClick={cancel}>
        {pending ? '취소 요청 중' : '그림 설명 취소'}
      </button>
      {message && <span role="status" className="text-xs text-fg-muted">{message}</span>}
    </div>
  );
}

function Lightbox({
  figures,
  paperId,
  generationSupported,
  cancelSupported,
  currentIndex,
  isClosing,
  onClose,
  onPrev,
  onNext,
}: LightboxProps) {
  const figure = figures[currentIndex];
  const [explanations, setExplanations] = useState<Record<number, CachedExplanation>>({});
  const [loadingId, setLoadingId] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The server refuses to explain this figure again until the user accepts a possible second charge.
  const [unconfirmedId, setUnconfirmedId] = useState<number | null>(null);
  const [reconciling, setReconciling] = useState(false);
  const [partial, setPartial] = useState<{ figureId: number; text: string } | null>(null);
  const [retryCount, setRetryCount] = useState(0);
  const [scrolled, setScrolled] = useState(false);
  const rightPanelRef = useRef<HTMLDivElement>(null);
  const modalRef = useRef<HTMLDivElement>(null);
  const [saving, setSaving] = useState(false);
  useFocusTrap(modalRef, true, onClose);

  // Download the figure image. The asset is served same-origin from the
  // backend (/static/library/...), so fetching it into a blob is enough — no
  // dependency on the heavy Mermaid export module.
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
      setError(null);
    } catch (err) {
      console.error('Figure download failed:', err);
      setError(S.figures.saveFailed);
    } finally {
      setSaving(false);
    }
  }, [figure, currentIndex]);

  // Fetch explanation when figure changes
  useEffect(() => {
    if (!figure || !figure.id) return;

    const figureId = figure.id;

    // Already cached
    if (explanations[figureId]) {
      setError(null);
      return;
    }

    // Already have a pre-existing detailed_explanation from the DB
    if (figure.detailed_explanation) {
      setExplanations((prev) => ({
        ...prev,
        [figureId]: {
          explanation: figure.detailed_explanation!,
          modelUsed: 'cached',
        },
      }));
      setError(null);
      return;
    }

    if (!generationSupported) return;

    // Fetch from API
    let cancelled = false;
    setLoadingId(figureId);
    setError(null);

    generateFigureExplanation(paperId, figureId, (text) => {
      if (!cancelled) setPartial({ figureId, text });
    })
      .then((res) => {
        if (cancelled) return;
        setExplanations((prev) => ({
          ...prev,
          [figureId]: {
            explanation: res.explanation,
            modelUsed: res.model_used,
          },
        }));
        setLoadingId(null);
      })
      .catch((err) => {
        if (cancelled) return;
        setError(err.message || S.figures.explanationFailed);
        setUnconfirmedId(err.needsReconciliation ? figureId : null);
        setLoadingId(null);
      });

    return () => {
      cancelled = true;
    };
  }, [figure, paperId, generationSupported, explanations, retryCount]);

  // Scroll right panel to top when changing figures
  useEffect(() => {
    if (rightPanelRef.current) {
      rightPanelRef.current.scrollTop = 0;
    }
    setScrolled(false);
  }, [currentIndex]);

  // Scroll edge effect: header border/shadow only appears once explanation
  // content has actually scrolled behind it, not as a permanent hairline.
  const handleRightPanelScroll = useCallback((e: React.UIEvent<HTMLDivElement>) => {
    const next = e.currentTarget.scrollTop > 0;
    setScrolled((prev) => (prev === next ? prev : next));
  }, []);

  if (!figure) return null;

  const badge = qualityBadge(figure.quality);
  const figureId = figure.id ?? 0;
  const cached = explanations[figureId];
  const isLoading = loadingId === figureId;
  const streamedText = partial?.figureId === figureId ? partial.text : '';
  const unconfirmed = unconfirmedId === figureId;

  const retry = async () => {
    if (unconfirmed) {
      setReconciling(true);
      try {
        await reconcileFigureExplanation(paperId, figureId);
      } catch (err) {
        setError(err instanceof Error ? err.message : S.figures.explanationFailed);
        return;
      } finally {
        setReconciling(false);
      }
      setUnconfirmedId(null);
    }
    setPartial(null);
    setRetryCount((count) => count + 1);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-6">
      {/* Backdrop – click to close */}
      <div
        className={`absolute inset-0 bg-black/60 backdrop-blur-md ${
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
        className={`figure-modal relative z-10 flex w-full max-w-[90vw] h-[85vh] bg-surface border border-border/60 rounded-2xl shadow-2xl overflow-hidden ${
          isClosing ? 'animate-modal-out' : 'animate-modal-in'
        }`}
      >
        {/* Header bar */}
        <div
          className="figure-modal-header absolute top-0 left-0 right-0 h-12 flex items-center justify-between px-4 bg-surface/95 backdrop-blur-sm z-10"
          data-scrolled={scrolled || undefined}
        >
          <div className="flex items-center gap-3">
            <h4 className="text-sm font-semibold text-fg flex items-center gap-2">
              <AppIcon name="figures" className="w-4 h-4 text-accent" />
              {figure.figure_num || 'Figure'}
            </h4>
            <Badge variant={badge.variant}>{badge.label}</Badge>
            {figure.caption && (
              <span className="text-2xs text-fg-muted truncate max-w-[300px] hidden lg:inline">
                {figure.caption}
              </span>
            )}
          </div>
          <div className="flex items-center gap-2">
            {/* Prev / Next */}
            <div className="flex items-center gap-1 mr-2">
              <button
                onClick={onPrev}
                disabled={currentIndex <= 0}
                className="p-1.5 rounded-md text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors disabled:opacity-30 disabled:pointer-events-none"
                aria-label="이전 그림"
              >
                <AppIcon name="chevron-left" className="w-4 h-4" />
              </button>
              <span className="text-2xs text-fg-muted tabular-nums min-w-[36px] text-center">
                {currentIndex + 1} / {figures.length}
              </span>
              <button
                onClick={onNext}
                disabled={currentIndex >= figures.length - 1}
                className="p-1.5 rounded-md text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors disabled:opacity-30 disabled:pointer-events-none"
                aria-label="다음 그림"
              >
                <AppIcon name="chevron-right" className="w-4 h-4" />
              </button>
            </div>
            {/* Copy figure info */}
            <CopyButton
              text={() => formatFigureText(figure, cached?.explanation ?? streamedText)}
              label="그림 정보 복사"
            />
            {/* Download */}
            <button
              onClick={handleDownload}
              disabled={saving || !figure?.file_path}
              className="p-1.5 rounded-md text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors disabled:opacity-30 disabled:pointer-events-none"
              aria-label={S.figures.saveImage}
              title={S.figures.saveImage}
            >
              {saving ? (
                <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
              ) : (
                <AppIcon name="download" className="h-4 w-4" />
              )}
            </button>
            {/* Close */}
            <button
              onClick={onClose}
              className="p-1.5 rounded-md text-fg-muted hover:text-fg hover:bg-surface-hover transition-colors"
              aria-label="닫기"
            >
              <AppIcon name="close" className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Body – two panels below header */}
        <div className="flex w-full h-full pt-12 min-h-0">
          {/* LEFT: Image */}
          <div className="figure-modal-image w-[45%] flex-shrink-0 flex flex-col items-center justify-center p-6 bg-bg/50 min-w-0">
            <div className="flex-1 flex items-center justify-center w-full overflow-hidden">
              <img
                src={getFigureImageUrl(figure)}
                alt={figure.caption || `Figure ${figure.figure_num}`}
                className="max-w-full max-h-full object-contain rounded-lg"
              />
            </div>
            {figure.caption && (
              <p className="mt-3 text-xs text-fg-muted leading-relaxed text-center max-w-md line-clamp-3 lg:line-clamp-none">
                {figure.caption}
              </p>
            )}
          </div>

          {/* Divider */}
          <div className="figure-modal-divider w-px bg-border/40 flex-shrink-0" />

          {/* RIGHT: Explanation */}
          <div
            ref={rightPanelRef}
            className="flex-1 overflow-y-auto min-w-0 min-h-0 figure-explanation-panel"
            onScroll={handleRightPanelScroll}
          >
            {cancelSupported && generationSupported && isLoading && (
              <CancelExplanation key={figureId} paperId={paperId} figureId={figureId} />
            )}
            {isLoading && !streamedText ? (
              <ExplanationSkeleton />
            ) : error ? (
              <div className="flex flex-col items-center justify-center min-h-full text-center p-8">
                <div className="w-12 h-12 rounded-full bg-danger/10 flex items-center justify-center mb-4">
                  <AppIcon name="error" className="w-6 h-6 text-danger" />
                </div>
                <p role="alert" className="text-sm text-fg-secondary mb-2">{S.figures.explanationFailed}</p>
                <p className="text-xs text-fg-muted mb-4">{error}</p>
                {streamedText && (
                  <div className="text-left w-full mb-4">
                    <p className="text-xs text-danger mb-3">생성이 중단된 설명입니다. 완료된 결과로 저장되지 않았습니다.</p>
                    <Markdown>{streamedText}</Markdown>
                  </div>
                )}
                {unconfirmed && <p className="text-xs text-fg-secondary mb-3">{S.figures.unconfirmedCharge}</p>}
                <button
                  onClick={() => void retry()}
                  disabled={reconciling}
                  className="btn-secondary text-xs"
                >
                  {unconfirmed ? S.figures.settleAndRetry : S.figures.retry}
                </button>
              </div>
            ) : cached || streamedText ? (
              <div className="p-6">
                <div className="flex items-center gap-2 mb-5 pb-3 border-b border-border/50">
                  <AppIcon name="sparkles" className="w-4 h-4 text-accent" />
                  <h3 className="text-sm font-semibold text-fg">
                    {S.figures.expertExplanation}
                  </h3>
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
                  <p role="status" className="flex items-center gap-2 text-xs text-fg-muted mb-4">
                    <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
                    {S.figures.explanationLoading}
                  </p>
                )}
                <div className="analysis-content figure-explanation-content">
                  <Markdown>{cached?.explanation ?? streamedText}</Markdown>
                </div>
              </div>
            ) : (
              <div className="flex flex-col items-center justify-center h-full text-center p-8">
                <AppIcon name="library" className="w-10 h-10 text-fg-muted mb-3" />
                <p className="text-sm text-fg-muted">
                  {generationSupported ? S.figures.clickForExplanation : cancelSupported ? '그림 설명을 생성하려면 이 논문의 그림 모델을 승인해 주세요.' : '현재 실행 환경에서는 새 그림 설명을 만들 수 없어요.'}
                </p>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Figure Card
// ---------------------------------------------------------------------------

interface FigureCardProps {
  figure: Figure;
  index: number;
  childCount?: number;
  onOpen: (index: number) => void;
  onJumpToFigurePage?: (figure: Figure) => void;
}

function FigureCard({
  figure,
  index,
  childCount = 0,
  onOpen,
  onJumpToFigurePage,
}: FigureCardProps) {
  const badge = qualityBadge(figure.quality);
  const dotClass = statusDotClass(badge.variant);
  // Red Flag reason: reuse the existing AI analysis field when present — no new
  // data field is invented. Absent → dot tooltip falls back to the quality label
  // so color never carries meaning alone (spec §6).
  const redFlagReason = badge.isRedFlag && figure.ai_analysis ? figure.ai_analysis : null;
  const dotTooltip = redFlagReason ?? badge.label;

  // Confidence dot: reuses CONFIDENCE_REVIEW_THRESHOLD (backend document_audit's
  // 0.72 audit cut) — no threshold invented here. I1 재리뷰: extraction_status
  // === 'uncertain' 신호도 Table의 buildStatusDot과 동일하게 warning 판정에
  // 합류시킨다(이관 없이 소실되던 신호).
  const hasConfidence = typeof figure.confidence === 'number' && !Number.isNaN(figure.confidence);
  const isUncertain = figure.extraction_status === 'uncertain';
  const confidenceIsHigh = hasConfidence && !isUncertain && figure.confidence! >= CONFIDENCE_REVIEW_THRESHOLD;
  const showReviewDot = hasConfidence || isUncertain;
  const reviewReason = isUncertain ? '추출이 불확실해요, 검토를 권해요' : '검토를 권해요';
  const confidenceDotTitle = hasConfidence
    ? confidenceIsHigh
      ? `신뢰도 ${Math.round(figure.confidence! * 100)}%`
      : `신뢰도 ${Math.round(figure.confidence! * 100)}%, ${reviewReason}`
    : isUncertain
      ? reviewReason
      : undefined;

  // I2: 서브피겨 개수 + 페이지를 캡션 아래 한 줄로 합친다(가운뎃점 1개).
  const subfigureMetaLine = [
    childCount > 0 ? S.figures.childGroup(childCount) : null,
    typeof figure.page_number === 'number' ? S.figures.pageLabel(figure.page_number) : null,
  ]
    .filter(Boolean)
    .join(' · ');

  return (
    <div
      className="group relative workbench-result-card p-0 transition-colors hover:border-accent/40 focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent"
      data-citation-anchor={citationAnchor(figure)}
      role="button"
      tabIndex={0}
      onClick={(event) => {
        if (shouldIgnoreCardClick(event)) return;
        onOpen(index);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onOpen(index);
        }
      }}
      aria-label={S.figures.viewDetail(figure.figure_num || 'Figure')}
    >
      <div className="relative aspect-4/3 overflow-hidden bg-surface">
        <img
          src={getFigureImageUrl(figure)}
          alt={figure.caption || `Figure ${figure.figure_num}`}
          className="h-full w-full object-cover transition-transform duration-200 motion-safe:group-hover:scale-105"
          loading="lazy"
        />
        <div className="absolute inset-0 flex items-center justify-center bg-black/0 transition-colors group-hover:bg-black/30">
          <AppIcon name="maximize" className="h-5 w-5 text-white opacity-0 transition-opacity group-hover:opacity-100" />
        </div>
        {dotClass && (
          <Tooltip content={dotTooltip} className="max-w-xs whitespace-normal leading-snug">
            <span
              role="img"
              aria-label={dotTooltip}
              className={`absolute bottom-2 left-2 h-2.5 w-2.5 rounded-full ring-2 ring-surface ${dotClass}`}
            />
          </Tooltip>
        )}
      </div>

      <div className="space-y-2 p-3">
        <div>
          <div className="flex items-center gap-2">
            <h4 className="min-w-0 flex-1 select-text truncate text-xs font-[650] text-fg">
              {figure.figure_num || `Figure ${index + 1}`}
            </h4>
            {showReviewDot && (
              <span
                role="img"
                className={`h-[7px] w-[7px] flex-shrink-0 rounded-full ${confidenceIsHigh ? 'bg-success' : 'bg-warning'}`}
                title={confidenceDotTitle}
                aria-label={confidenceDotTitle}
              />
            )}
          </div>
          {import.meta.env.DEV && figure.is_composite && (
            <div className="mt-1 flex flex-wrap items-center gap-2">
              <span className="status-pill border-accent/20 bg-accent/10 text-accent">
                {S.figures.composite}
              </span>
            </div>
          )}
          {figure.caption && (
            <p className="mt-2 select-text line-clamp-3 text-xs leading-relaxed text-fg-muted">
              {figure.caption}
            </p>
          )}
        </div>

        {import.meta.env.DEV && (figure.classifier_model || figure.resolver_version) && (
          <div className="flex flex-wrap gap-2">
            {figure.classifier_model && (
              <span className="status-pill border-border/50 bg-surface/80 text-fg-secondary">
                {S.figures.provenanceLabel(figure.classifier_model)}
              </span>
            )}
            {figure.resolver_version && (
              <span className="status-pill border-border/50 bg-surface/80 text-fg-muted">
                {figure.resolver_version}
              </span>
            )}
          </div>
        )}

        <div className="flex items-center justify-between gap-2 text-[11px] tabular-nums text-fg-muted">
          <span>{subfigureMetaLine}</span>
          <div className="flex items-center gap-0.5">
            <CopyButton
              text={() => formatFigureText(figure)}
              label={`${figure.figure_num || `Figure ${index + 1}`} 정보 복사`}
              size="xs"
            />
            {typeof figure.page_number === 'number' && onJumpToFigurePage && (
              <button
                type="button"
                onClick={(event) => {
                  event.stopPropagation();
                  onJumpToFigurePage(figure);
                }}
                className="-mr-1.5 flex h-9 w-9 flex-shrink-0 items-center justify-center rounded-md text-fg-muted transition-colors hover:bg-surface-hover hover:text-fg"
                aria-label={S.figures.jumpToPage}
                title="PDF에서 보기"
              >
                <AppIcon name="document" className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Main Component
// ---------------------------------------------------------------------------

export default function FigureGallery({
  figures,
  paperId,
  generationSupported = true,
  cancelSupported = false,
  loading = false,
  // 기본값이 'ready'면 "아직 모른다"가 "없다"로 바뀐다.
  // 부모는 visualState={figures?.visual_state}를 넘기는데, /figures 응답이 도착하기
  // 전이나 요청이 실패하면 undefined다. 그때 'ready'로 떨어지면 figures.length === 0과
  // 겹쳐 "이 논문에서 뽑은 그림이 아직 없어요"를 띄운다 — 추출이 멀쩡히 진행 중인데도
  // 사용자에겐 실패로 보인다(실측: 아티팩트 생성 중이던 논문에서 이 문구가 떴다).
  // 모를 때는 'running'으로 두어 스피너와 "준비 중"을 보여주는 쪽이 정직하다.
  visualState = 'running',
  visualError = null,
  artifactsError = null,
  onJumpToFigurePage,
}: FigureGalleryProps) {
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);
  const [lightboxVisible, setLightboxVisible] = useState(false);
  const [lightboxClosing, setLightboxClosing] = useState(false);
  const [viewMode, setViewMode] = useState<'grid' | 'coverflow'>('grid');
  const [coverflowIndex, setCoverflowIndex] = useState(0);
  const figureGroups = buildFigureGroups(figures);
  const figureCards = figureGroups.flatMap(({ parent, children }, groupIndex) => {
    const parentIndex = Math.max(figures.indexOf(parent), 0);

    return [
      {
        key: parent.id ?? `group-${groupIndex}`,
        figure: parent,
        index: parentIndex,
        childCount: children.length,
      },
      ...children.map((child, childIndex) => ({
        key: child.id ?? `child-${groupIndex}-${childIndex}`,
        figure: child,
        index: Math.max(figures.indexOf(child), 0),
        childCount: 0,
      })),
    ];
  });

  const openLightbox = useCallback((index: number) => {
    setLightboxIndex(index);
    setLightboxVisible(true);
    setLightboxClosing(false);
  }, []);

  const closeLightbox = useCallback(() => {
    setLightboxClosing(true);
    setTimeout(() => {
      setLightboxVisible(false);
      setLightboxClosing(false);
      setLightboxIndex(null);
    }, 170);
  }, []);

  const prevFigure = useCallback(() => {
    setLightboxIndex((i) => (i !== null && i > 0 ? i - 1 : i));
  }, []);

  const nextFigure = useCallback(() => {
    setLightboxIndex((i) =>
      i !== null && i < figures.length - 1 ? i + 1 : i
    );
  }, [figures.length]);

  useEffect(() => {
    if (lightboxIndex === null) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'ArrowLeft') prevFigure();
      if (e.key === 'ArrowRight') nextFigure();
    };

    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [lightboxIndex, prevFigure, nextFigure]);

  const effectiveError = visualError ?? artifactsError;
  const placeholder = resolveArtifactPlaceholder(visualState, Boolean(effectiveError));
  const hasArtifactError = placeholder === 'error';
  const isPreparingArtifacts = placeholder === 'preparing';
  const isPartialArtifacts = placeholder === 'partial';

  if (loading) {
    return (
      <div>
        <h3 className="text-sm font-semibold text-fg mb-3 flex items-center gap-2">
          <AppIcon name="figures" className="w-4 h-4 text-accent" />
          {S.figures.title}
        </h3>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4">
          <FigureSkeleton />
          <FigureSkeleton />
          <FigureSkeleton />
        </div>
      </div>
    );
  }

  if (figures.length === 0) {
    return (
      <div>
        <h3 className="text-sm font-semibold text-fg mb-3 flex items-center gap-2">
          <AppIcon name="figures" className="w-4 h-4 text-accent" />
          {S.figures.title}
        </h3>
        <div className="card flex flex-col items-center justify-center py-8 text-center">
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
      </div>
    );
  }

  return (
    <div>
      <div className="mb-3 flex items-center justify-between gap-2">
        <h3 className="text-sm font-semibold text-fg flex items-center gap-2">
          <AppIcon name="figures" className="w-4 h-4 text-accent" />
          {S.figures.title}
          <span className="text-xs font-normal tabular-nums text-fg-muted">
            {figures.length}
          </span>
        </h3>
        <div className="flex items-center gap-1 rounded-lg border border-border p-0.5">
          <button
            type="button"
            onClick={() => setViewMode('grid')}
            className={`rounded-md px-2 py-1 text-2xs transition-colors ${
              viewMode === 'grid' ? 'bg-surface-hover text-fg' : 'text-fg-muted hover:text-fg'
            }`}
          >
            {S.figures.viewGrid}
          </button>
          <button
            type="button"
            onClick={() => setViewMode('coverflow')}
            className={`rounded-md px-2 py-1 text-2xs transition-colors ${
              viewMode === 'coverflow' ? 'bg-surface-hover text-fg' : 'text-fg-muted hover:text-fg'
            }`}
          >
            {S.figures.viewCoverflow}
          </button>
        </div>
      </div>

      {hasArtifactError ? (
        <div className="mb-3 flex items-center gap-2 rounded-lg border border-danger/20 bg-danger/8 px-3 py-2 text-xs text-danger-fg">
          <AppIcon name="error" className="w-3.5 h-3.5 text-danger" />
          <span>{effectiveError}</span>
        </div>
      ) : isPreparingArtifacts && (
        <div className="mb-3 flex items-center gap-2 rounded-lg border border-accent/20 bg-accent/8 px-3 py-2 text-xs text-accent">
          <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin text-accent motion-reduce:animate-none" />
          <span>{S.figures.syncing}</span>
        </div>
      )}

      {!hasArtifactError && !isPreparingArtifacts && isPartialArtifacts && (
        <div className="mb-3 flex items-center gap-2 rounded-lg border border-warning/20 bg-warning/10 px-3 py-2 text-xs text-warning-fg">
          <AppIcon name="warning" className="w-3.5 h-3.5 text-warning" />
          <span>{S.figures.partialWarning}</span>
        </div>
      )}

      {viewMode === 'coverflow' ? (
        <CoverFlow
          items={figureCards.map(({ figure, index }) => ({
            src: getFigureImageUrl(figure),
            title: figure.figure_num || `Figure ${index + 1}`,
          }))}
          activeIndex={Math.min(coverflowIndex, Math.max(figureCards.length - 1, 0))}
          onActiveChange={setCoverflowIndex}
          onOpen={(i) => openLightbox(figureCards[i].index)}
        />
      ) : (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4">
          {figureCards.map(({ key, figure, index, childCount }) => (
            <FigureCard
              key={key}
              figure={figure}
              index={index}
              childCount={childCount}
              onOpen={openLightbox}
              onJumpToFigurePage={onJumpToFigurePage}
            />
          ))}
        </div>
      )}

      {lightboxVisible && lightboxIndex !== null && (
        <Lightbox
          figures={figures}
          paperId={paperId}
          generationSupported={generationSupported}
          cancelSupported={cancelSupported}
          currentIndex={lightboxIndex}
          isClosing={lightboxClosing}
          onClose={closeLightbox}
          onPrev={prevFigure}
          onNext={nextFigure}
        />
      )}
    </div>
  );
}
