// Lucian UX/UI Prompt #092 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/#092

import { useState, useCallback, useEffect, useId, useMemo, useRef } from 'react';
import { useNavigate } from 'react-router';
import { usePapers } from '@/hooks/usePapers';
import { usePendingDelete } from '@/hooks/usePendingDelete';
import { getSettings, type Paper, type PaperStatus } from '@/lib/api';
import { effectivePaperStatus } from '@/lib/analysisRuntime';
import { getAllAgents, type AgentMeta } from '@/lib/agents';
import { LEVEL_LABELS, type LevelKey } from '@/components/LevelSlider';
import { S } from '@/lib/strings';
import { DOMAIN_LABELS, paperFieldLabel } from '@/lib/workbenchSummaries';
import { useToast } from '@/components/Toast';
import { ContentState, CopyButton, Modal, Select } from '@/components/ui';
import { hasActiveTextSelection, shouldIgnoreCardClick } from '@/lib/clipboard';
import { formatPaperCitation } from '@/lib/copyFormatters';
import { AppIcon } from '@/components/icons';
import SelectionIndicator from '@/components/ui/SelectionIndicator';
import '@/styles/pages-editorial.css';

type ViewMode = 'grid' | 'list';

function formatDate(dateStr: string): string {
  const date = new Date(dateStr);
  return date.toLocaleDateString('ko-KR', {
    year: 'numeric',
    month: 'long',
    day: 'numeric',
  });
}

function agentDomainLabel(agent: Pick<AgentMeta, 'domain' | 'domain_display' | 'domain_display_ko'>): string {
  return agent.domain_display_ko || DOMAIN_LABELS[agent.domain] || agent.domain_display || agent.domain;
}

function statusLabel(status: PaperStatus): string {
  switch (status) {
    case 'completed':
      return S.status.analyzed;
    case 'analyzing':
      return S.status.analyzing;
    case 'pending':
      return S.status.pending;
    case 'error':
      return S.status.error;
    case 'partial':
      return '부분 완료';
    case 'unknown':
      return '상태 확인 필요';
    case 'cancelled':
      return '취소됨';
    default:
      return status;
  }
}

function statusTone(status: PaperStatus): {
  line: string;
  panel: string;
  dot: string;
} {
  switch (status) {
    case 'completed':
      return {
        line: 'bg-success',
        panel: 'bg-success/5',
        dot: 'bg-success',
      };
    case 'analyzing':
      return {
        line: 'bg-accent',
        panel: 'bg-accent/5',
        dot: 'bg-accent',
      };
    case 'error':
    case 'unknown':
    case 'cancelled':
      return {
        line: 'bg-danger',
        panel: 'bg-danger/5',
        dot: 'bg-danger',
      };
    case 'partial':
      return {
        line: 'bg-warning',
        panel: 'bg-warning/5',
        dot: 'bg-warning',
      };
    case 'pending':
    default:
      return {
        line: 'bg-warning',
        panel: 'bg-warning/5',
        dot: 'bg-warning',
      };
  }
}

function activityLabel(paper: Paper): string {
  const date = paper.analyzed_at || paper.created_at;
  return date ? formatDate(date) : '-';
}

// 분석 시 실제 적용된 설명 수준 라벨. 값이 없으면(구 데이터·미분석) '미지정'.
function explanationLevelLabel(paper: Paper): string {
  const key = paper.explanation_level as LevelKey | null | undefined;
  return key && key in LEVEL_LABELS ? LEVEL_LABELS[key] : '미지정';
}

type TableSortKey = 'title' | 'year' | 'analyzed_at';

interface SortableThProps {
  label: string;
  colKey: TableSortKey;
  activeKey?: string;
  order?: 'asc' | 'desc';
  align?: 'left' | 'right';
  onSort: (key: TableSortKey) => void;
}

function SortableTh({ label, colKey, activeKey, order, align = 'left', onSort }: SortableThProps) {
  const active = activeKey === colKey;
  return (
    <th
      scope="col"
      aria-sort={active ? (order === 'asc' ? 'ascending' : 'descending') : 'none'}
      className={`library-th-sortable ${align === 'right' ? 'text-right' : 'text-left'}`}
    >
      <button
        type="button"
        onClick={() => onSort(colKey)}
        className={`inline-flex items-center gap-1 tracking-[inherit] ${align === 'right' ? 'justify-end' : ''}`}
      >
        {label}
        {active &&
          (order === 'asc' ? (
            <AppIcon name="chevron-up" className="h-3.5 w-3.5" />
          ) : (
            <AppIcon name="chevron-down" className="h-3.5 w-3.5" />
          ))}
      </button>
    </th>
  );
}

interface PaperTableRowProps {
  paper: Paper;
  onOpen: (id: string) => void;
  onDelete: (id: string, title: string) => void;
  canDelete: boolean;
}

function PaperTableRow({ paper, onOpen, onDelete, canDelete }: PaperTableRowProps) {
  const displayStatus = effectivePaperStatus(paper);
  const tone = statusTone(displayStatus);

  return (
    <tr
      className="group"
      onClick={(event) => {
        if (shouldIgnoreCardClick(event)) return;
        onOpen(String(paper.id));
      }}
    >
      <td>
        <div className="min-w-0 max-w-152">
          <button
            type="button"
            onClick={(event) => {
              event.stopPropagation();
              if (hasActiveTextSelection()) return;
              onOpen(String(paper.id));
            }}
            aria-label={`${paper.title} 워크벤치 열기`}
            className="block max-w-full cursor-pointer select-text text-left font-medium leading-snug text-fg transition-colors hover:text-accent focus-visible:text-accent focus-visible:underline focus-visible:outline-hidden"
          >
            <span className="line-clamp-2" title={paper.title}>
              {paper.title}
            </span>
          </button>
          {paper.authors && (
            <div className="mt-0.5 truncate text-2xs text-fg-muted" title={paper.authors}>
              {paper.authors}
            </div>
          )}
        </div>
      </td>
      <td>
        <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
          <span className={`h-1.5 w-1.5 rounded-full ${tone.dot}`} />
          {statusLabel(displayStatus)}
        </span>
      </td>
      <td className="whitespace-nowrap">{paperFieldLabel(paper)}</td>
      <td className="whitespace-nowrap">{explanationLevelLabel(paper)}</td>
      <td className="library-cell-num text-right tabular-nums">{paper.year || '—'}</td>
      <td className="library-cell-num text-right tabular-nums">{activityLabel(paper)}</td>
      <td>
        <div className="flex items-center justify-end gap-1">
          <CopyButton
            text={() => formatPaperCitation(paper)}
            label={`${paper.title} 정보 복사`}
            revealOnHover
          />
          {canDelete && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                onDelete(String(paper.id), paper.title);
              }}
              className="library-row-action"
              title={S.library.delete}
              aria-label={`${paper.title} ${S.library.delete}`}
            >
              <AppIcon name="delete" className="h-4 w-4" />
            </button>
          )}
        </div>
      </td>
    </tr>
  );
}

function PaperArchiveCard({ paper, onOpen, onDelete, canDelete }: PaperTableRowProps) {
  const displayStatus = effectivePaperStatus(paper);
  const tone = statusTone(displayStatus);

  return (
    <article
      className="library-soft-card group"
      onClick={(event) => {
        if (shouldIgnoreCardClick(event)) return;
        onOpen(String(paper.id));
      }}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="text-2xs text-fg-muted tabular-nums">
          {paper.year || '연도 미상'}, {paperFieldLabel(paper)}
        </div>
        <span className="library-soft-pill">
          <span className={`h-1.5 w-1.5 rounded-full ${tone.dot}`} />
          {statusLabel(displayStatus)}
        </span>
      </div>

      <h3 className="mt-3 text-base font-semibold leading-snug tracking-apple-body text-fg">
        <button
          type="button"
          onClick={(event) => {
            event.stopPropagation();
            if (hasActiveTextSelection()) return;
            onOpen(String(paper.id));
          }}
          aria-label={`${paper.title} 워크벤치 열기`}
          className="block w-full cursor-pointer select-text text-left transition-colors hover:text-accent focus-visible:text-accent focus-visible:underline focus-visible:outline-hidden"
        >
          <span className="line-clamp-2" title={paper.title}>
            {paper.title}
          </span>
        </button>
      </h3>
      {paper.authors && (
        <div className="mt-1.5 line-clamp-1 text-xs text-fg-muted" title={paper.authors}>
          {paper.authors}
        </div>
      )}

      <div className="mt-auto flex items-center justify-between gap-2 pt-4">
        <div className="flex min-w-0 items-center gap-2 text-xs text-fg-muted">
          <span className="truncate text-fg-secondary">{explanationLevelLabel(paper)}</span>
          <span className="h-1 w-1 shrink-0 rounded-full bg-border" />
          <span className="library-cell-num truncate">{activityLabel(paper)}</span>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <CopyButton
            text={() => formatPaperCitation(paper)}
            label={`${paper.title} 정보 복사`}
            revealOnHover
          />
          {canDelete && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                onDelete(String(paper.id), paper.title);
              }}
              className="library-row-action shrink-0 opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
              title={S.library.delete}
              aria-label={`${paper.title} ${S.library.delete}`}
            >
              <AppIcon name="delete" className="h-4 w-4" />
            </button>
          )}
        </div>
      </div>
    </article>
  );
}

export default function Library() {
  const indicatorId = useId();
  const searchInputRef = useRef<HTMLInputElement>(null);
  const chipRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const tableScrollRef = useRef<HTMLDivElement>(null);
  const [tableScrollFade, setTableScrollFade] = useState({ left: false, right: false });
  const [instantView, setInstantView] = useState(false);
  const navigate = useNavigate();
  const { toast } = useToast();
  const [viewMode, setViewMode] = useState<ViewMode>('list');
  const [showFilters, setShowFilters] = useState(false);
  const [searchValue, setSearchValue] = useState('');
  const [canMutate, setCanMutate] = useState(false);
  const [deleteModal, setDeleteModal] = useState<{
    show: boolean;
    paperId: string | null;
    paperTitle: string;
  }>({
    show: false,
    paperId: null,
    paperTitle: '',
  });

  const pendingDelete = usePendingDelete();

  useEffect(() => {
    let cancelled = false;
    getSettings().then((settings) => {
      if (!cancelled) setCanMutate(settings.mutation_supported !== false);
    }).catch(() => {});
    return () => { cancelled = true; };
  }, []);

  const {
    papers,
    total,
    completedTotal,
    page,
    totalPages,
    loading,
    error,
    filters,
    setFilters,
    setSearch,
    goToPage,
    refresh,
    deletePaper,
    availableTags,
  } = usePapers();

  // 삭제 예약 중인 논문은 목록에서만 낙관적으로 숨긴다. total/페이지네이션은
  // 실제 삭제(커밋)가 끝나야 서버 값으로 갱신된다.
  const hiddenPendingPapers = papers.filter((p) => pendingDelete.isPending(String(p.id)));
  const visiblePapers = papers.filter((p) => !pendingDelete.isPending(String(p.id)));
  const allRowsPendingDelete =
    papers.length > 0 && visiblePapers.length === 0 && hiddenPendingPapers.length > 0;

  const handleOpenPaper = useCallback(
    (id: string) => {
      navigate(`/workbench/${id}`);
    },
    [navigate]
  );

  const handleDeletePaper = useCallback(async (id: string, title: string) => {
    if (!canMutate) return;
    setDeleteModal({
      show: true,
      paperId: id,
      paperTitle: title,
    });
  }, [canMutate]);

  const confirmDelete = useCallback(() => {
    const { paperId, paperTitle } = deleteModal;
    if (!paperId) return;
    setDeleteModal({ show: false, paperId: null, paperTitle: '' });

    // 즉시 삭제하지 않고 6초 뒤로 미룬다. 그동안 목록에서는 낙관적으로 숨기고,
    // 토스트의 "되돌리기"를 누르면 예약을 취소해 다시 보이게 한다.
    pendingDelete.schedule(paperId, async () => {
      try {
        await deletePaper(paperId);
      } catch {
        await refresh();
        toast.error(S.toast.deleteFailed);
      }
    });

    toast.success(S.toast.paperDeleted, paperTitle, {
      action: { label: S.library.undoDelete, onClick: () => pendingDelete.cancel(paperId) },
      onDismiss: () => pendingDelete.flush(paperId),
    });
  }, [deleteModal, deletePaper, refresh, pendingDelete, toast]);

  const cancelDelete = useCallback(() => {
    setDeleteModal({ show: false, paperId: null, paperTitle: '' });
  }, []);

  const clearSearch = useCallback(() => {
    setSearchValue('');
    setSearch('');
  }, [setSearch]);

  const clearFilters = useCallback(() => {
    setFilters({
      search: undefined,
      domain: undefined,
      year: undefined,
      status: undefined,
      tags: undefined,
      sort_by: 'created_at',
      sort_order: 'desc',
    });
    setSearch('');
    setSearchValue('');
  }, [setFilters, setSearch]);

  const hasActiveFilters = Boolean(
    filters.search || filters.domain || filters.year || filters.status || (filters.tags && filters.tags.length > 0)
  );
  const isZeroFilteredResults = !loading && !error && papers.length === 0 && hasActiveFilters;
  const activeSearchLabel = searchValue.trim() || (filters.search?.trim() ?? '');

  const activeFilterChips = useMemo(() => {
    const chips: Array<{
      id: string;
      label: string;
      ariaLabel: string;
      onRemove: () => void;
    }> = [];

    if (activeSearchLabel) {
      chips.push({
        id: 'search',
        label: `검색 "${activeSearchLabel}"`,
        ariaLabel: `검색어 ${activeSearchLabel} 해제`,
        onRemove: clearSearch,
      });
    }

    if (filters.domain) {
      const matchedAgent = getAllAgents().find((agent) => agent.domain === filters.domain);
      const domainLabel =
        (matchedAgent ? agentDomainLabel(matchedAgent) : undefined) ??
        DOMAIN_LABELS[filters.domain] ??
        filters.domain;
      chips.push({
        id: 'domain',
        label: `${S.library.domain} ${domainLabel}`,
        ariaLabel: `${S.library.domain} ${domainLabel} 조건 해제`,
        onRemove: () => setFilters({ domain: undefined }),
      });
    }

    if (filters.year) {
      chips.push({
        id: 'year',
        label: `${S.library.year} ${filters.year}`,
        ariaLabel: `${S.library.year} ${filters.year} 조건 해제`,
        onRemove: () => setFilters({ year: undefined }),
      });
    }

    if (filters.status) {
      const label = statusLabel(filters.status);
      chips.push({
        id: 'status',
        label,
        ariaLabel: `${label} 조건 해제`,
        onRemove: () => setFilters({ status: undefined }),
      });
    }

    if (filters.tags && filters.tags.length > 0) {
      for (const tag of filters.tags) {
        chips.push({
          id: `tag:${tag}`,
          label: `#${tag}`,
          ariaLabel: `태그 ${tag} 조건 해제`,
          onRemove: () => {
            const remaining = (filters.tags ?? []).filter((item) => item !== tag);
            setFilters({ tags: remaining.length > 0 ? remaining : undefined });
          },
        });
      }
    }

    return chips;
  }, [activeSearchLabel, clearSearch, filters.domain, filters.status, filters.tags, filters.year, setFilters]);

  chipRefs.current.length = activeFilterChips.length;

  const handleDismissChip = useCallback(
    (index: number, onRemove: () => void) => {
      const remainingCount = activeFilterChips.length - 1;
      onRemove();
      requestAnimationFrame(() => {
        if (remainingCount <= 0) {
          searchInputRef.current?.focus({ preventScroll: true });
          return;
        }
        const nextIndex = Math.min(index, remainingCount - 1);
        const nextButton = chipRefs.current[nextIndex];
        (nextButton ?? searchInputRef.current)?.focus({ preventScroll: true });
      });
    },
    [activeFilterChips.length]
  );

  const handleClearAllFromBar = useCallback(() => {
    clearFilters();
    requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
  }, [clearFilters]);

  const from = (page - 1) * (filters.page_size || 20) + 1;
  const to = Math.min(page * (filters.page_size || 20), total);
  const handleGoUpload = useCallback(() => navigate('/'), [navigate]);

  // 테이블 헤더 클릭 정렬: 같은 컬럼이면 방향 토글, 다른 컬럼이면 그 컬럼의 기본 방향으로.
  const toggleSort = useCallback(
    (key: TableSortKey) => {
      if (filters.sort_by === key) {
        setFilters({ sort_order: filters.sort_order === 'asc' ? 'desc' : 'asc' });
      } else {
        setFilters({ sort_by: key, sort_order: key === 'title' ? 'asc' : 'desc' });
      }
    },
    [filters.sort_by, filters.sort_order, setFilters]
  );

  const updateTableScrollFade = useCallback(() => {
    const node = tableScrollRef.current;
    if (!node) {
      setTableScrollFade((prev) => (prev.left || prev.right ? { left: false, right: false } : prev));
      return;
    }
    const left = node.scrollLeft > 1;
    const right = node.scrollLeft + node.clientWidth < node.scrollWidth - 1;
    setTableScrollFade((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
  }, []);

  useEffect(() => {
    if (viewMode !== 'list') return;
    updateTableScrollFade();
    const node = tableScrollRef.current;
    if (!node) return;
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(updateTableScrollFade) : null;
    observer?.observe(node);
    window.addEventListener('resize', updateTableScrollFade);
    return () => {
      observer?.disconnect();
      window.removeEventListener('resize', updateTableScrollFade);
    };
  }, [viewMode, visiblePapers.length, updateTableScrollFade]);

  return (
    <div className="editorial-library-container">
      <section className="editorial-library-header">
        <div className="flex flex-wrap items-baseline justify-between gap-3">
          <h1 className="text-2xl font-semibold tracking-tight text-fg">
            {S.library.title}
          </h1>
          <div className="page-status-strip tabular-nums">
            <span>{loading ? S.library.loading : error ? '논문 수를 확인할 수 없어요' : S.library.paperCount(total)}</span>
            {completedTotal !== null && (
              <>
                <span className="h-1 w-1 rounded-full bg-border" />
                <span>{S.library.collectionReady(completedTotal)}</span>
              </>
            )}
          </div>
        </div>

        <div className="library-controlbar mt-4">
          <div className="library-search-wrap relative" role="search">
            <AppIcon name="search" className="pointer-events-none absolute left-3.5 top-1/2 h-4 w-4 -translate-y-1/2 text-fg-muted" />
            <input
              ref={searchInputRef}
              type="text"
              placeholder={S.library.searchPlaceholder}
              value={searchValue}
              onChange={(e) => {
                setSearchValue(e.target.value);
                setSearch(e.target.value);
              }}
              className={`h-10 w-full rounded-full border border-border bg-surface py-0 pl-10 text-sm text-fg outline-hidden transition-colors placeholder:text-fg-muted focus:border-accent focus-visible:ring-2 focus-visible:ring-accent ${
                searchValue ? 'pr-10' : 'pr-4'
              }`}
              aria-label="논문 검색"
            />
            {searchValue && (
              <button
                type="button"
                data-search-clear
                onClick={() => {
                  clearSearch();
                  searchInputRef.current?.focus({ preventScroll: true });
                }}
                aria-label="검색어 지우기"
                className="absolute right-1.5 top-1/2 inline-flex h-7 w-7 -translate-y-1/2 items-center justify-center rounded-full text-fg-muted transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="close" className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            )}
          </div>

          <div className="library-control-group">
            <button
              type="button"
              onClick={() => setShowFilters(!showFilters)}
              className={`inline-flex h-10 shrink-0 items-center justify-center gap-2 rounded-full border px-4 text-sm font-medium whitespace-nowrap transition-colors focus-visible:outline-2 focus-visible:outline-accent ${
                showFilters || hasActiveFilters
                  ? 'border-accent/35 bg-accent/10 text-accent'
                  : 'border-border bg-surface text-fg-secondary hover:border-fg-muted hover:text-fg'
              }`}
              aria-expanded={showFilters}
              aria-label="필터 열기/닫기"
            >
              <AppIcon name="filter" className="h-3.5 w-3.5" />
              {S.library.filters}
              {hasActiveFilters && <span className="h-1.5 w-1.5 rounded-full bg-accent" />}
              <AppIcon
                name="chevron-down"
                className={`h-3 w-3 transition-transform ${showFilters ? 'rotate-180' : ''}`}
              />
            </button>

            <div className="w-[10.5rem] shrink-0">
              <Select
                value={`${filters.sort_by}:${filters.sort_order}`}
                onValueChange={(value) => {
                  const [sort_by, sort_order] = value.split(':') as [
                    'created_at' | 'title' | 'year' | 'analyzed_at',
                    'asc' | 'desc',
                  ];
                  setFilters({ sort_by, sort_order });
                }}
                aria-label="정렬 기준"
                className="h-10 rounded-full px-3.5 py-0 text-sm whitespace-nowrap"
                options={[
                  { value: 'created_at:desc', label: S.library.newestFirst },
                  { value: 'created_at:asc', label: S.library.oldestFirst },
                  { value: 'title:asc', label: S.library.titleAZ },
                  { value: 'title:desc', label: S.library.titleZA },
                  { value: 'year:desc', label: S.library.yearNewest },
                  { value: 'year:asc', label: S.library.yearOldest },
                  { value: 'analyzed_at:desc', label: S.library.recentlyAnalyzed },
                ]}
              />
            </div>

            <div className="inline-flex h-10 shrink-0 items-center rounded-full border border-border bg-surface p-1">
              <button
                type="button"
                onClick={(event) => { setInstantView(event.detail === 0); setViewMode('list'); }}
                className={`relative h-8 rounded-full px-3 text-sm whitespace-nowrap transition-colors ${
                  viewMode === 'list'
                    ? 'font-medium text-accent'
                    : 'text-fg-muted hover:text-fg-secondary'
                }`}
                aria-label={S.library.listView}
                aria-pressed={viewMode === 'list'}
              >
                {viewMode === 'list' && <SelectionIndicator id={`library-view-${indicatorId}`} instant={instantView} className="rounded-full bg-accent/10" />}
                <span className="relative">{S.library.listView}</span>
              </button>
              <button
                type="button"
                onClick={(event) => { setInstantView(event.detail === 0); setViewMode('grid'); }}
                className={`relative h-8 rounded-full px-3 text-sm whitespace-nowrap transition-colors ${
                  viewMode === 'grid'
                    ? 'font-medium text-accent'
                    : 'text-fg-muted hover:text-fg-secondary'
                }`}
                aria-label={S.library.gridView}
                aria-pressed={viewMode === 'grid'}
              >
                {viewMode === 'grid' && <SelectionIndicator id={`library-view-${indicatorId}`} instant={instantView} className="rounded-full bg-accent/10" />}
                <span className="relative">{S.library.gridView}</span>
              </button>
            </div>
          </div>
        </div>

        {activeFilterChips.length > 0 && (
          <div
            data-active-filters
            role="group"
            aria-label="적용된 조건"
            className="library-active-filters"
          >
            <div className="library-active-filters-list">
              {activeFilterChips.map((chip, index) => (
                <button
                  key={chip.id}
                  ref={(node) => {
                    chipRefs.current[index] = node;
                  }}
                  type="button"
                  data-filter-chip={chip.id}
                  aria-label={chip.ariaLabel}
                  onClick={() => handleDismissChip(index, chip.onRemove)}
                  className="library-filter-chip"
                >
                  <span className="truncate">{chip.label}</span>
                  <span className="library-filter-chip-x" aria-hidden="true">
                    <AppIcon name="close" className="h-3 w-3" />
                  </span>
                </button>
              ))}
            </div>
            {!isZeroFilteredResults && (
              <button
                type="button"
                data-clear-all-filters
                onClick={handleClearAllFromBar}
                className="library-clear-all-btn"
              >
                {S.library.clearAll}
              </button>
            )}
          </div>
        )}
      </section>

      {showFilters && (
        <section className="library-filter-panel editorial-filter-drawer mb-5">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
            <h2 className="text-xs font-semibold text-fg-secondary">필터</h2>
          </div>

          <div className="mb-4">
            <div className="mb-2 text-2xs text-fg-muted">{S.library.domain}</div>
            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                onClick={() => setFilters({ domain: undefined })}
                className={`rounded-full px-3 py-2 text-xs transition-colors ${
                  !filters.domain
                    ? 'bg-accent/10 text-accent'
                    : 'border border-border text-fg-muted hover:border-fg-muted hover:text-fg'
                }`}
              >
                {S.library.allDomains}
              </button>
              {getAllAgents().map((agent) => (
                <button
                  key={agent.domain}
                  type="button"
                  onClick={() => setFilters({ domain: agent.domain })}
                  className={`rounded-full px-3 py-2 text-xs transition-colors ${
                    filters.domain === agent.domain
                      ? 'bg-accent/10 text-accent'
                      : 'border border-border text-fg-muted hover:border-fg-muted hover:text-fg'
                  }`}
                >
                  {agentDomainLabel(agent)}
                </button>
              ))}
            </div>
          </div>

          <div className="grid gap-4 md:grid-cols-[minmax(0,1.2fr)_minmax(0,0.8fr)]">
            <div>
              <div className="mb-2 text-2xs text-fg-muted">{S.library.status}</div>
              <div className="flex flex-wrap gap-2">
                {[
                  { value: '', label: S.library.allStatuses },
                  { value: 'pending', label: S.status.pending },
                  { value: 'analyzing', label: S.status.analyzing },
                  { value: 'completed', label: S.status.analyzed },
                  { value: 'partial', label: '부분 완료' },
                  { value: 'unknown', label: '상태 확인 필요' },
                  { value: 'cancelled', label: '취소됨' },
                  { value: 'error', label: S.status.error },
                ].map((option) => (
                  <button
                    key={option.value || 'all'}
                    type="button"
                    onClick={() => setFilters({ status: (option.value as PaperStatus) || undefined })}
                    className={`rounded-full px-3 py-2 text-xs transition-colors ${
                      (filters.status || '') === option.value
                        ? 'bg-accent/10 text-accent'
                        : 'border border-border text-fg-muted hover:border-fg-muted hover:text-fg'
                    }`}
                  >
                    {option.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="grid gap-4 sm:grid-cols-2">
              <div>
                <label htmlFor="library-year" className="mb-2 block text-2xs text-fg-muted">
                  {S.library.year}
                </label>
                <input
                  id="library-year"
                  type="number"
                  min={1990}
                  max={new Date().getFullYear()}
                  placeholder={S.library.anyYear}
                  value={filters.year || ''}
                  onChange={(e) =>
                    setFilters({
                      year: e.target.value ? parseInt(e.target.value, 10) : undefined,
                    })
                  }
                  className="h-10 w-full rounded-full border border-border bg-surface px-4 py-0 text-sm text-fg outline-hidden transition-colors placeholder:text-fg-muted focus:border-accent focus-visible:ring-2 focus-visible:ring-accent"
                />
              </div>

              <div>
                <label className="mb-2 block text-2xs text-fg-muted">
                  {S.library.tags}
                </label>
                <Select
                  value={filters.tags?.[0] || 'all'}
                  onValueChange={(value) => setFilters({ tags: value === 'all' ? undefined : [value] })}
                  className="h-10 w-full rounded-full px-4 py-0"
                  aria-label={S.library.tags}
                  options={[
                    { value: 'all', label: S.library.allTags },
                    ...availableTags.map((tag) => ({ value: tag, label: tag })),
                  ]}
                />
              </div>
            </div>
          </div>
        </section>
      )}

      {error && (
        <ContentState
          icon={(props) => <AppIcon name="error" {...props} />}
          title={error}
          description="연결 상태를 확인하고 목록을 다시 불러오세요."
          actionLabel="다시 시도"
          onAction={() => void refresh()}
          tone="error"
          className="mb-5"
        />
      )}

      {!error && loading && (
        <div className="flex items-center justify-center py-20" role="status" aria-busy="true">
          <span className="text-sm shimmer-label">{S.library.loading}</span>
        </div>
      )}

      {!loading && !error && allRowsPendingDelete && (
        <ContentState
          icon={(props) => <AppIcon name="delete" {...props} />}
          title="선택한 논문을 삭제하고 있어요"
          description="잠시 후 보관함에서 영구 삭제돼요. 취소하면 바로 목록으로 돌아와요."
          actionLabel="삭제 취소"
          onAction={() => {
            hiddenPendingPapers.forEach((paper) => pendingDelete.cancel?.(String(paper.id)));
          }}
          tone="muted"
          className="mb-5"
        />
      )}

      {!loading && !error && papers.length === 0 && (
        hasActiveFilters ? (
          <ContentState
            icon={(props) => <AppIcon name="search" {...props} />}
            title={S.library.noMatch}
            description={S.library.noMatchDesc}
            actionLabel={S.library.clearFilters}
            onAction={clearFilters}
            tone="muted"
            className="mb-5"
          />
        ) : canMutate ? (
          <ContentState
            icon={(props) => <AppIcon name="library" {...props} />}
            title={S.library.noPapers}
            description={S.library.noPapersDesc}
            actionLabel={S.library.emptyCta}
            onAction={handleGoUpload}
            tone="default"
            className="mb-5"
          />
        ) : (
          <ContentState
            icon={(props) => <AppIcon name="library" {...props} />}
            title={S.library.noPapers}
            description="현재 읽기 전용 실행 환경에서는 새 논문을 업로드할 수 없어요."
            tone="muted"
            className="mb-5"
          />
        )
      )}

      {!loading && !error && visiblePapers.length > 0 && viewMode === 'list' && (
        <section
          className="editorial-table-scroll"
          data-table-scroll="library"
          data-scroll-left={tableScrollFade.left ? 'true' : 'false'}
          data-scroll-right={tableScrollFade.right ? 'true' : 'false'}
        >
          <div
            ref={tableScrollRef}
            onScroll={updateTableScrollFade}
            className="editorial-table-scroll-inner"
          >
            <table className="library-table editorial-library-table min-w-[720px]">
              <thead>
                <tr>
                  <SortableTh
                    label="제목"
                    colKey="title"
                    activeKey={filters.sort_by}
                    order={filters.sort_order}
                    onSort={toggleSort}
                  />
                  <th scope="col">{S.library.status}</th>
                  <th scope="col">학술 분야</th>
                  <th scope="col">설명 수준</th>
                  <SortableTh
                    label={S.library.year}
                    colKey="year"
                    activeKey={filters.sort_by}
                    order={filters.sort_order}
                    align="right"
                    onSort={toggleSort}
                  />
                  <SortableTh
                    label={S.library.recentActivity}
                    colKey="analyzed_at"
                    activeKey={filters.sort_by}
                    order={filters.sort_order}
                    align="right"
                    onSort={toggleSort}
                  />
                  <th scope="col" className="w-24">
                    <span className="sr-only">{S.library.more}</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {visiblePapers.map((paper) => (
                  <PaperTableRow
                    key={paper.id}
                    paper={paper}
                    onOpen={handleOpenPaper}
                    onDelete={handleDeletePaper}
                    canDelete={canMutate && paper.mutation_supported !== false}
                  />
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}

      {!loading && !error && visiblePapers.length > 0 && viewMode === 'grid' && (
        <section className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
          {visiblePapers.map((paper) => (
            <PaperArchiveCard
              key={paper.id}
              paper={paper}
              onOpen={handleOpenPaper}
              onDelete={handleDeletePaper}
              canDelete={canMutate && paper.mutation_supported !== false}
            />
          ))}
        </section>
      )}

      {!loading && !error && totalPages > 1 && (
        <div className="mt-8 flex flex-wrap items-center justify-between gap-3 border-t border-border/50 pt-5">
          <span className="text-xs text-fg-muted tabular-nums">
            {S.library.showing(from, to, total)}
          </span>

          <div className="flex items-center gap-1 tabular-nums">
            <button
              onClick={() => goToPage(page - 1)}
              disabled={page <= 1}
              className="flex h-9 w-9 items-center justify-center rounded-full text-fg-muted transition-colors hover:bg-surface-hover hover:text-fg disabled:opacity-40"
              aria-label={S.library.prevPage}
            >
              <AppIcon name="chevron-left" className="h-4 w-4" />
            </button>

            {Array.from({ length: Math.min(totalPages, 5) }, (_, i) => {
              let pageNum: number;
              if (totalPages <= 5) {
                pageNum = i + 1;
              } else if (page <= 3) {
                pageNum = i + 1;
              } else if (page >= totalPages - 2) {
                pageNum = totalPages - 4 + i;
              } else {
                pageNum = page - 2 + i;
              }

              return (
                <button
                  key={pageNum}
                  onClick={() => goToPage(pageNum)}
                  className={`flex h-9 w-9 items-center justify-center rounded-full text-xs transition-colors ${
                    pageNum === page
                      ? 'bg-accent/10 text-accent'
                      : 'text-fg-muted hover:bg-surface-hover hover:text-fg'
                  }`}
                >
                  {pageNum}
                </button>
              );
            })}

            <button
              onClick={() => goToPage(page + 1)}
              disabled={page >= totalPages}
              className="flex h-9 w-9 items-center justify-center rounded-full text-fg-muted transition-colors hover:bg-surface-hover hover:text-fg disabled:opacity-40"
              aria-label={S.library.nextPage}
            >
              <AppIcon name="chevron-right" className="h-4 w-4" />
            </button>
          </div>
        </div>
      )}

      <Modal open={deleteModal.show} onClose={cancelDelete} title={S.library.deleteTitle}>
        <div className="mb-4 flex items-start gap-3">
          <div
            className="border border-danger/20 bg-danger/10 p-2"
            style={{ borderRadius: 'var(--radius-control)' }}
          >
            <AppIcon name="error" className="h-5 w-5 text-danger" />
          </div>
          <div className="flex-1">
            <h3 className="mb-1 text-base font-semibold text-fg">
              {S.library.deleteTitle}
            </h3>
            <p className="text-sm text-fg-muted">
              {S.library.deleteWarning}
            </p>
          </div>
        </div>

        <div className="mb-6 space-y-3">
          <div
            className="border border-border/50 bg-surface/30 p-3"
            style={{ borderRadius: 'var(--radius-control)' }}
          >
            <p className="mb-1 text-sm font-medium text-fg-secondary">
              {deleteModal.paperTitle}
            </p>
            <p className="text-2xs text-fg-muted">
              {S.library.paperId(deleteModal.paperId ?? '')}
            </p>
          </div>

          <div
            className="border border-danger/20 bg-danger/5 p-3"
            style={{ borderRadius: 'var(--radius-control)' }}
          >
            <p className="text-xs leading-relaxed text-danger-fg">
              <strong>{S.library.deleteDetails}</strong>
              <br />
              • {S.library.deleteItem1}
              <br />
              • {S.library.deleteItem2}
              <br />
              • {S.library.deleteItem3}
            </p>
          </div>
        </div>

        <div className="flex items-center justify-end gap-2">
          <button
            onClick={cancelDelete}
            className="btn-ghost text-sm"
          >
            {S.library.cancelBtn}
          </button>
          <button
            onClick={confirmDelete}
            className="btn-danger text-sm"
          >
            <AppIcon name="delete" className="w-3.5 h-3.5" />
            {S.library.deleteBtn}
          </button>
        </div>
      </Modal>
    </div>
  );
}
