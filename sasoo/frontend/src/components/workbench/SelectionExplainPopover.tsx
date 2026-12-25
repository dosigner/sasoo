import { useContext, useMemo, type RefObject } from 'react';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import { TerminologyContext } from '@/lib/readingGuideContext';
import type { TerminologyEntry } from '@/lib/readingGuide';
import { matchTerms } from '@/lib/terminology';
import { S } from '@/lib/strings';

export interface PdfSelectionState {
  text: string;
  page: number;
  rect: DOMRect;
}

interface SelectionExplainPopoverProps {
  selection: PdfSelectionState | null;
  /** PDF 영역 래퍼 참조(기존 Workbench 계약 유지). */
  containerRef: RefObject<HTMLElement | null>;
  onExplain: () => void;
  tooLong: boolean;
  /** 선택한 단어나 구절을 PDF 본문 전체에서 바로 검색할 때 호출한다. */
  onSearch?: (term: string, page: number) => void;
  /** 선택 바를 수동으로 닫을 때 호출한다. */
  onDismiss?: () => void;
}

const QUICK_SEARCH_MAX_CHARS = 80;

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
 * PDF 하단 중앙에 떠 있는 선택 액션·용어 즉시 풀이 카드.
 * EmbedPDF의 내장 텍스트 선택 메뉴(형광펜·밑줄·복사)와 겹치지 않도록 하단에 분리 배치한다.
 */
export default function SelectionExplainPopover({
  selection,
  onExplain,
  tooLong,
  onSearch,
  onDismiss,
}: SelectionExplainPopoverProps) {
  const terms = useContext(TerminologyContext);

  const matchedTerm = useMemo(
    () => (selection ? findSelectedGlossaryEntry(selection.text, terms) : null),
    [selection, terms],
  );

  if (!selection) return null;

  const canQuickSearch = Boolean(onSearch) && !tooLong && selection.text.length <= QUICK_SEARCH_MAX_CHARS;
  const triggerQuickSearch = () => {
    if (!onSearch) return;
    onSearch(cleanQuickSearchTerm(selection.text), selection.page);
    onDismiss?.();
  };

  return (
    <div
      role="region"
      aria-label={matchedTerm ? `${matchedTerm.term} 용어 풀이` : '선택한 원문 빠른 작업'}
      data-selection-popover="true"
      className="liquid-glass-pill pointer-events-auto absolute bottom-4 left-1/2 z-20 w-[min(28rem,calc(100%-24px))] -translate-x-1/2 rounded-surface border p-3"
    >
      {matchedTerm ? (
        <div className="space-y-2">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="chip-tint text-[11px]">용어 사전</span>
                <span className="text-[13px] font-semibold text-fg">{matchedTerm.term}</span>
                {matchedTerm.korean && (
                  <span className="text-[12px] text-fg-secondary">{matchedTerm.korean}</span>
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
                <AppIcon name="close" className="h-3.5 w-3.5" />
              </button>
            )}
          </div>

          <p className="text-[13px] leading-relaxed text-fg-secondary">{matchedTerm.definition}</p>

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-2">
            <span className="text-[12px] tabular-nums text-fg-muted">
              선택 위치 p.{selection.page}
              {matchedTerm.page ? ` · 첫 등장 p.${matchedTerm.page}` : ''}
            </span>
            <div className="flex items-center gap-1.5">
              <CopyButton
                text={`${matchedTerm.term}${matchedTerm.korean ? ` (${matchedTerm.korean})` : ''}: ${matchedTerm.definition}`}
                label="용어 설명 복사"
                textLabel="복사"
              />
              {canQuickSearch && onSearch && (
                <button
                  type="button"
                  onClick={triggerQuickSearch}
                  className="inline-flex items-center gap-1 rounded-control border border-border bg-bg px-2.5 py-1 text-[12px] font-medium text-fg-secondary transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
                >
                  <AppIcon name="search" className="h-3.5 w-3.5" />
                  본문에서 찾기
                </button>
              )}
              <button
                type="button"
                onClick={onExplain}
                aria-label={S.readingGuide.explainSelectionAria}
                className="liquid-glass-spring inline-flex items-center gap-1.5 rounded-control bg-accent px-2.5 py-1 text-[12px] font-semibold accent-solid-fg hover:bg-accent-hover focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="sparkles" className="h-3.5 w-3.5" />
                사수에게 더 묻기
              </button>
            </div>
          </div>
        </div>
      ) : (
        <div className="flex items-center justify-between gap-2">
          <div className="min-w-0 flex-1">
            <div className="truncate text-[13px] font-medium text-fg" title={selection.text}>
              “{selection.text}”
            </div>
            <div className="mt-0.5 text-[12px] tabular-nums text-fg-muted">
              {tooLong ? S.readingGuide.explainTooLong : `p.${selection.page} 선택됨`}
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <CopyButton text={selection.text} label="선택한 원문 복사" textLabel="복사" />
            {canQuickSearch && onSearch && (
              <button
                type="button"
                onClick={triggerQuickSearch}
                className="inline-flex items-center gap-1 rounded-control border border-border bg-bg px-2.5 py-1.5 text-[12px] font-medium text-fg-secondary transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="search" className="h-3.5 w-3.5" />
                찾기
              </button>
            )}
            {!tooLong && (
              <button
                type="button"
                onClick={onExplain}
                aria-label={S.readingGuide.explainSelectionAria}
                className="liquid-glass-spring inline-flex items-center gap-1.5 rounded-control bg-accent px-2.5 py-1.5 text-[12px] font-semibold accent-solid-fg hover:bg-accent-hover focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="sparkles" className="h-3.5 w-3.5" />
                {S.readingGuide.explainSelection}
              </button>
            )}
            {onDismiss && (
              <button
                type="button"
                onClick={onDismiss}
                aria-label="선택 카드 닫기"
                className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-control text-fg-muted hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="close" className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
