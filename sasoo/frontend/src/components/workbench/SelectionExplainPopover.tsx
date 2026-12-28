import {
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type RefObject,
} from 'react';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import { TerminologyContext } from '@/lib/readingGuideContext';
import type { TerminologyEntry } from '@/lib/readingGuide';
import { matchTerms } from '@/lib/terminology';
import { S } from '@/lib/strings';
import '@/styles/pdf-viewer-audit.css';

export interface PdfSelectionState {
  text: string;
  page: number;
  rect?: DOMRect | null;
}

interface SelectionExplainPopoverProps {
  selection: PdfSelectionState | null;
  /** PDF 영역 래퍼 참조(스마트 앵커링 및 경계 클램핑에 사용). */
  containerRef: RefObject<HTMLElement | null>;
  onExplain: () => void;
  tooLong: boolean;
  /** 선택한 단어나 구절을 PDF 본문 전체에서 바로 검색할 때 호출한다. */
  onSearch?: (term: string, page: number) => void;
  /** 선택 바를 수동으로 닫을 때 호출한다. */
  onDismiss?: () => void;
}

export interface PopoverRectLike {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface PopoverPositionOptions {
  margin?: number;
  gap?: number;
  topInset?: number;
  bottomInset?: number;
}

export type ComputedPopoverPosition =
  | {
      mode: 'anchored';
      left: number;
      top: number;
      placement: 'above' | 'below';
    }
  | {
      mode: 'fallback';
      bottom: number;
    };

const QUICK_SEARCH_MAX_CHARS = 80;
const DEFAULT_MARGIN = 12;
const DEFAULT_GAP = 10;
const DEFAULT_TOP_INSET = 52;
const DEFAULT_BOTTOM_INSET = 60;

function clamp(value: number, min: number, max: number): number {
  if (max < min) return min;
  return Math.min(Math.max(value, min), max);
}

function isFiniteRect(rect: PopoverRectLike | null | undefined): rect is PopoverRectLike {
  if (!rect) return false;
  return (
    Number.isFinite(rect.left) &&
    Number.isFinite(rect.top) &&
    Number.isFinite(rect.width) &&
    Number.isFinite(rect.height)
  );
}

/**
 * 선택된 문장(selectionRect)이 가려지지 않도록 위/아래 자동 뒤집기 및 컨테이너 경계 클램핑을 계산한다.
 * rect가 없거나 측정되지 않은 경우 하단 안전 여백 위 중앙 폴백을 반환한다.
 */
export function computePopoverPosition(
  selectionRect: PopoverRectLike | null | undefined,
  containerRect: PopoverRectLike | null | undefined,
  popoverSize: { width: number; height: number },
  options: PopoverPositionOptions = {},
): ComputedPopoverPosition {
  const margin = options.margin ?? DEFAULT_MARGIN;
  const gap = options.gap ?? DEFAULT_GAP;
  const topInset = options.topInset ?? DEFAULT_TOP_INSET;
  const bottomInset = options.bottomInset ?? DEFAULT_BOTTOM_INSET;

  if (!isFiniteRect(containerRect) || containerRect.width <= 0 || containerRect.height <= 0) {
    return { mode: 'fallback', bottom: bottomInset };
  }

  if (!isFiniteRect(selectionRect) || (selectionRect.width <= 0 && selectionRect.height <= 0)) {
    return { mode: 'fallback', bottom: bottomInset };
  }

  // PdfViewer가 rect 계산 실패 시 컨테이너 전체 rect를 폴백으로 넘긴 경우를 감지한다.
  const isContainerFallbackRect =
    Math.abs(selectionRect.left - containerRect.left) <= 2 &&
    Math.abs(selectionRect.top - containerRect.top) <= 2 &&
    selectionRect.width >= containerRect.width - 2 &&
    selectionRect.height >= containerRect.height - 2;
  if (isContainerFallbackRect) {
    return { mode: 'fallback', bottom: bottomInset };
  }

  const effectiveWidth = Math.min(
    Math.max(popoverSize.width, 0),
    Math.max(containerRect.width - margin * 2, 0),
  );
  const effectiveHeight = Math.max(popoverSize.height, 0);

  const selTop = selectionRect.top - containerRect.top;
  const selBottom = selectionRect.top + selectionRect.height - containerRect.top;
  const selCenterX = selectionRect.left + selectionRect.width / 2 - containerRect.left;

  const minLeft = margin;
  const maxLeft = Math.max(margin, containerRect.width - effectiveWidth - margin);
  const left = clamp(selCenterX - effectiveWidth / 2, minLeft, maxLeft);

  const safeBottomEdge = containerRect.height - bottomInset;
  const spaceAbove = selTop - topInset;
  const spaceBelow = safeBottomEdge - selBottom;
  const needed = effectiveHeight + gap;

  let placement: 'above' | 'below';
  let rawTop: number;
  if (spaceAbove >= needed) {
    placement = 'above';
    rawTop = selTop - effectiveHeight - gap;
  } else if (spaceBelow >= needed) {
    placement = 'below';
    rawTop = selBottom + gap;
  } else if (spaceBelow >= spaceAbove) {
    placement = 'below';
    rawTop = selBottom + gap;
  } else {
    placement = 'above';
    rawTop = selTop - effectiveHeight - gap;
  }

  const maxTop = Math.max(topInset, safeBottomEdge - effectiveHeight);
  const top = clamp(rawTop, topInset, maxTop);

  return {
    mode: 'anchored',
    left: Math.round(left),
    top: Math.round(top),
    placement,
  };
}

export function cleanQuickSearchTerm(raw: string): string {
  const cleaned = raw.trim().replace(/^[("'[{]+|[)"'\]}.,;:!?]+$/g, '');
  return cleaned || raw.trim();
}

/**
 * 선택한 텍스트(예: 더블클릭한 영문 용어·약어)가 현재 논문의 용어 사전에 있으면
 * 즉시 논문 맥락 정의를 찾아 반환한다(추가 API 호출 없음).
 */
export function findSelectedGlossaryEntry(
  rawSelected: string,
  terms: readonly TerminologyEntry[],
): TerminologyEntry | null {
  const cleaned = cleanQuickSearchTerm(rawSelected);
  if (!cleaned || cleaned.length > 120 || terms.length === 0) return null;

  const lower = cleaned.toLowerCase();
  for (const entry of terms) {
    const termLower = entry.term.toLowerCase();
    if (termLower === lower) return entry;
    const acronymMatch = entry.term.match(/^(.+?)\s*\(([A-Za-z][A-Za-z0-9-]{1,14})\)$/);
    if (acronymMatch) {
      if (acronymMatch[1].trim().toLowerCase() === lower) return entry;
      if (acronymMatch[2] === cleaned || acronymMatch[2].toLowerCase() === lower) return entry;
    }
    if (entry.korean && entry.korean.trim().toLowerCase() === lower) return entry;
  }

  if (cleaned.length <= 60) {
    const matches = matchTerms(cleaned, terms);
    if (matches.length > 0) return matches[0].entry;
  }

  return null;
}

/**
 * 선택한 문장 바로 위/아래에 스마트 배치되는 액션·용어 즉시 풀이 카드.
 * 컨테이너 경계 안으로 클램핑하고, 하단 캡슐과 겹치지 않으며 Escape로 즉시 닫힌다.
 */
export default function SelectionExplainPopover({
  selection,
  containerRef,
  onExplain,
  tooLong,
  onSearch,
  onDismiss,
}: SelectionExplainPopoverProps) {
  const terms = useContext(TerminologyContext);
  const popoverRef = useRef<HTMLDivElement>(null);

  const matchedTerm = useMemo(
    () => (selection ? findSelectedGlossaryEntry(selection.text, terms) : null),
    [selection, terms],
  );

  const [position, setPosition] = useState<ComputedPopoverPosition>({
    mode: 'fallback',
    bottom: DEFAULT_BOTTOM_INSET,
  });

  useEffect(() => {
    if (!selection || !onDismiss) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      event.preventDefault();
      onDismiss();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [selection, onDismiss]);

  useLayoutEffect(() => {
    if (!selection) return;

    const updatePosition = () => {
      const containerEl = containerRef.current;
      const popoverEl = popoverRef.current;
      const containerRect = containerEl?.getBoundingClientRect() ?? null;
      const measuredPopover = popoverEl?.getBoundingClientRect();
      const estimatedWidth = containerRect ? Math.min(448, Math.max(containerRect.width - 24, 240)) : 448;
      const estimatedHeight = matchedTerm ? 156 : 86;
      const popoverSize = {
        width: measuredPopover && measuredPopover.width > 0 ? measuredPopover.width : estimatedWidth,
        height: measuredPopover && measuredPopover.height > 0 ? measuredPopover.height : estimatedHeight,
      };
      setPosition(computePopoverPosition(selection.rect, containerRect, popoverSize));
    };

    updatePosition();

    window.addEventListener('resize', updatePosition);
    const containerEl = containerRef.current;
    let resizeObserver: ResizeObserver | null = null;
    if (containerEl && typeof ResizeObserver !== 'undefined') {
      resizeObserver = new ResizeObserver(updatePosition);
      resizeObserver.observe(containerEl);
    }

    return () => {
      window.removeEventListener('resize', updatePosition);
      resizeObserver?.disconnect();
    };
  }, [containerRef, matchedTerm, selection, tooLong]);

  if (!selection) return null;

  const canQuickSearch = Boolean(onSearch) && !tooLong && selection.text.length <= QUICK_SEARCH_MAX_CHARS;
  const triggerQuickSearch = () => {
    if (!onSearch) return;
    onSearch(cleanQuickSearchTerm(selection.text), selection.page);
    onDismiss?.();
  };

  const positionClassName =
    position.mode === 'anchored'
      ? 'absolute z-20'
      : 'absolute left-1/2 z-20 -translate-x-1/2';

  const positionStyle: CSSProperties =
    position.mode === 'anchored'
      ? { left: `${position.left}px`, top: `${position.top}px` }
      : { bottom: `${position.bottom}px` };

  return (
    <div
      ref={popoverRef}
      role="region"
      aria-label={matchedTerm ? `${matchedTerm.term} 용어 풀이` : '선택한 원문 빠른 작업'}
      data-selection-popover="true"
      data-popover-placement={position.mode === 'anchored' ? position.placement : 'fallback'}
      style={positionStyle}
      className={`liquid-glass-pill pdf-selection-popover pointer-events-auto ${positionClassName} w-[min(28rem,calc(100%-24px))] rounded-surface border p-3`}
    >
      {matchedTerm ? (
        <div className="space-y-2">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="chip-tint text-2xs">용어 사전</span>
                <span className="text-sm font-semibold text-fg">{matchedTerm.term}</span>
                {matchedTerm.korean && (
                  <span className="text-xs text-fg-secondary">{matchedTerm.korean}</span>
                )}
              </div>
            </div>
            {onDismiss && (
              <button
                type="button"
                onClick={onDismiss}
                aria-label="선택 카드 닫기"
                className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-control text-fg-muted hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="close" tier="sm" />
              </button>
            )}
          </div>

          <p className="text-sm leading-relaxed text-fg-secondary">{matchedTerm.definition}</p>

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2">
            <span className="text-xs tabular-nums text-fg-muted">
              선택 위치 p.{selection.page}
              {matchedTerm.page ? ` · 첫 등장 p.${matchedTerm.page}` : ''}
            </span>
            <div className="flex flex-wrap items-center gap-1.5">
              <CopyButton
                text={`${matchedTerm.term}${matchedTerm.korean ? ` (${matchedTerm.korean})` : ''}: ${matchedTerm.definition}`}
                label="용어 설명 복사"
                textLabel="복사"
              />
              {canQuickSearch && onSearch && (
                <button
                  type="button"
                  onClick={triggerQuickSearch}
                  className="inline-flex items-center gap-1 rounded-control border border-border bg-bg px-2.5 py-1 text-xs font-medium text-fg-secondary transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
                >
                  <AppIcon name="search" tier="sm" />
                  본문에서 찾기
                </button>
              )}
              <button
                type="button"
                onClick={onExplain}
                aria-label={S.readingGuide.explainSelectionAria}
                className="liquid-glass-spring inline-flex items-center gap-1.5 rounded-control bg-accent px-2.5 py-1 text-xs font-semibold accent-solid-fg hover:bg-accent-hover focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="sparkles" tier="sm" />
                사수에게 더 묻기
              </button>
            </div>
          </div>
        </div>
      ) : (
        <div className="space-y-2">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0 flex-1">
              <div className="truncate text-sm font-medium text-fg" title={selection.text}>
                “{selection.text}”
              </div>
              <div className="mt-0.5 text-xs tabular-nums text-fg-muted">
                {tooLong ? S.readingGuide.explainTooLong : `p.${selection.page} 선택됨`}
              </div>
            </div>
            {onDismiss && (
              <button
                type="button"
                onClick={onDismiss}
                aria-label="선택 카드 닫기"
                className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-control text-fg-muted hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="close" tier="sm" />
              </button>
            )}
          </div>
          <div className="flex flex-wrap items-center justify-end gap-1.5 border-t border-border/60 pt-2">
            <CopyButton text={selection.text} label="선택한 원문 복사" textLabel="복사" />
            {canQuickSearch && onSearch && (
              <button
                type="button"
                onClick={triggerQuickSearch}
                className="inline-flex items-center gap-1 rounded-control border border-border bg-bg px-2.5 py-1 text-xs font-medium text-fg-secondary transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="search" tier="sm" />
                찾기
              </button>
            )}
            {!tooLong && (
              <button
                type="button"
                onClick={onExplain}
                aria-label={S.readingGuide.explainSelectionAria}
                className="liquid-glass-spring inline-flex items-center gap-1.5 rounded-control bg-accent px-2.5 py-1 text-xs font-semibold accent-solid-fg hover:bg-accent-hover focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="sparkles" tier="sm" />
                {S.readingGuide.explainSelection}
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
