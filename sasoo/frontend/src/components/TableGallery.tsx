import { useState } from 'react';
import { Markdown, ReadingInlineText } from '@/components/Markdown';
import { getLibraryAssetUrl, type Table, type VisualState } from '@/lib/api';
import { S } from '@/lib/strings';
import { resolveArtifactPlaceholder } from '@/lib/artifactState';
import { CONFIDENCE_REVIEW_THRESHOLD } from '@/lib/confidence';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import { formatTableCardText } from '@/lib/copyFormatters';
import '@/styles/tables-figures-audit.css';

const PREVIEW_DATA_ROWS = 4;

function sliceMarkdownTablePreview(markdown: string): {
  preview: string;
  totalRows: number;
  truncated: boolean;
} {
  const lines = markdown.trim().split(/\r?\n/);
  if (lines.length <= PREVIEW_DATA_ROWS + 2) {
    return { preview: markdown, totalRows: Math.max(0, lines.length - 2), truncated: false };
  }
  const hasPipeHeader = lines[0]?.includes('|') && /^\s*\|?[\s:-]+\|/.test(lines[1] ?? '');
  if (!hasPipeHeader) {
    return { preview: markdown, totalRows: 0, truncated: false };
  }
  const bodyLines = lines.slice(2).filter((line) => line.trim().length > 0);
  if (bodyLines.length <= PREVIEW_DATA_ROWS) {
    return { preview: markdown, totalRows: bodyLines.length, truncated: false };
  }
  return {
    preview: [...lines.slice(0, 2), ...bodyLines.slice(0, PREVIEW_DATA_ROWS)].join('\n'),
    totalRows: bodyLines.length,
    truncated: true,
  };
}

interface TableGalleryProps {
  tables: Table[];
  loading?: boolean;
  visualState?: VisualState;
  visualError?: string | null;
  artifactsReady?: boolean;
  artifactsError?: string | null;
  onJumpToTablePage?: (table: Table) => void;
}

function formatPercent(confidence: number | null | undefined): string | null {
  if (typeof confidence !== 'number' || Number.isNaN(confidence)) return null;
  return `${Math.round(confidence * 100)}%`;
}

const REPAIR_REASON_LABELS: Record<string, string> = {
  irregular_row_widths: '열 폭 불균형',
  multiline_header: '멀티라인 헤더',
  sparse_header: '빈 헤더 셀',
  caption_linked_but_grid_weak: '캡션 근처 약한 그리드',
  page_audit_suspect: '감사 대상 페이지',
  ruled_bbox_without_grid: '선형 표 후보 재검토',
};

function formatRepairReason(reason: string | null | undefined): string | null {
  if (!reason) return null;
  const parts = reason
    .split('|')
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => REPAIR_REASON_LABELS[part] || part.replace(/_/g, ' '));

  return parts.length > 0 ? parts.join(' · ') : null;
}

// FigureGallery의 색점 문법과 동일: pill 대신 7px 색점 1개 + title 툴팁.
// I6: 상태 점과 신뢰도 점을 하나로 합친다 — review_required거나 신뢰도가
// 검토 임계값 미만이면 warning, 아니면 success. 문구만 원인별로 분기한다.
function buildStatusDot(table: Table): { isWarning: boolean; label: string } {
  const hasConfidence = typeof table.confidence === 'number' && !Number.isNaN(table.confidence);
  const confidenceIsLow = hasConfidence && table.confidence! < CONFIDENCE_REVIEW_THRESHOLD;
  const needsReview = table.review_required || table.extraction_status === 'uncertain' || confidenceIsLow;

  if (!needsReview) {
    return {
      isWarning: false,
      label: hasConfidence
        ? `신뢰도 ${Math.round(table.confidence! * 100)}%`
        : table.image_path
          ? S.tables.statusAutomatic
          : S.tables.statusReady,
    };
  }

  if (hasConfidence) {
    return {
      isWarning: true,
      label: `신뢰도 ${Math.round(table.confidence! * 100)}%, 검토를 권해요`,
    };
  }

  return { isWarning: true, label: S.tables.reviewRequired };
}

function TableSkeleton() {
  return (
    <div className="card animate-pulse space-y-4">
      <div className="h-4 w-32 rounded-sm bg-border" />
      <div className="flex gap-2">
        <div className="h-5 w-20 rounded-full bg-border" />
        <div className="h-5 w-16 rounded-full bg-border" />
      </div>
      <div className="space-y-2">
        <div className="h-3 w-full rounded-sm bg-border" />
        <div className="h-3 w-5/6 rounded-sm bg-border" />
        <div className="h-3 w-2/3 rounded-sm bg-border" />
      </div>
    </div>
  );
}

export default function TableGallery({
  tables,
  loading = false,
  // FigureGallery와 동일한 이유로 'ready'가 아니라 'running'이 기본값이다.
  // 응답 전/실패로 undefined면 "표가 없다"가 아니라 "준비 중"으로 보여야 한다.
  visualState = 'running',
  visualError = null,
  artifactsError = null,
  onJumpToTablePage,
}: TableGalleryProps) {
  const [expandedTables, setExpandedTables] = useState<Record<string, boolean>>({});
  const effectiveError = visualError ?? artifactsError;
  const placeholder = resolveArtifactPlaceholder(visualState, Boolean(effectiveError));
  const hasArtifactError = placeholder === 'error';
  const isPreparingArtifacts = placeholder === 'preparing';
  const isPartialArtifacts = placeholder === 'partial';

  if (loading && tables.length === 0) {
    return (
      <div className="grid gap-3">
        <TableSkeleton />
        <TableSkeleton />
      </div>
    );
  }

  if (tables.length === 0) {
    if (isPreparingArtifacts || hasArtifactError || isPartialArtifacts) {
      return (
        <div className="workbench-empty-state">
          {isPreparingArtifacts ? (
            <AppIcon name="spinner" className="mb-2 h-6 w-6 animate-spin text-accent motion-reduce:animate-none" />
          ) : hasArtifactError ? (
            <AppIcon name="error" className="mb-2 h-6 w-6 text-danger" />
          ) : (
            <AppIcon name="warning" className="mb-2 h-6 w-6 text-warning" />
          )}
          <p className="text-sm text-fg-muted">
            {isPreparingArtifacts
              ? S.tables.preparing
              : hasArtifactError
                ? effectiveError
                : S.tables.partialWarning}
          </p>
        </div>
      );
    }

    return (
      <div className="workbench-empty-state text-left items-stretch" data-tables-empty>
        <div className="flex items-start gap-3">
          <div className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-control bg-surface-hover text-fg-muted">
            <AppIcon name="tables" className="h-4 w-4" />
          </div>
          <div className="min-w-0 flex-1 space-y-1.5">
            <h4 className="text-sm font-semibold text-fg">
              추출한 표가 없어요
            </h4>
            <p className="text-xs leading-relaxed text-fg-secondary">
              {S.tables.noTables}
            </p>
          </div>
        </div>

        <div className="mt-4 grid gap-2 border-t border-border/60 pt-3 text-xs text-fg-secondary">
          <p className="text-2xs font-medium text-fg-muted">대신 아래에서 표와 수치를 확인할 수 있어요</p>
          <ul className="space-y-1.5">
            <li className="flex items-start gap-2">
              <AppIcon name="summary" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-accent" />
              <span><strong className="font-medium text-fg">요약 · 종합 탭</strong>의 본문 Markdown 표에서 정리된 비교 수치를 확인해요.</span>
            </li>
            <li className="flex items-start gap-2">
              <AppIcon name="recipe" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-accent" />
              <span><strong className="font-medium text-fg">레시피 탭</strong>에서 실험 파라미터 표와 근거 검증 상태를 확인해요.</span>
            </li>
            <li className="flex items-start gap-2">
              <AppIcon name="search" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-accent" />
              <span><strong className="font-medium text-fg">원문 PDF 뷰어</strong> 검색창에서 <code className="rounded-sm bg-surface-hover px-1 py-0.5 font-mono text-2xs text-fg">Table</code>을 검색해 표 원본을 바로 찾을 수 있어요.</span>
            </li>
          </ul>
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {hasArtifactError ? (
        <div className="flex items-center gap-2 rounded-lg border border-danger/20 bg-danger/10 px-3 py-2 text-xs text-danger-fg">
          <AppIcon name="error" className="h-3.5 w-3.5 text-danger" />
          <span>{effectiveError}</span>
        </div>
      ) : isPreparingArtifacts && (
        <div className="flex items-center gap-2 rounded-lg border border-accent/20 bg-accent/10 px-3 py-2 text-xs text-accent">
          <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin text-accent motion-reduce:animate-none" />
          <span>{S.tables.syncing}</span>
        </div>
      )}

      {!hasArtifactError && !isPreparingArtifacts && isPartialArtifacts && (
        <div className="flex items-center gap-2 rounded-lg border border-warning/20 bg-warning/10 px-3 py-2 text-xs text-warning-fg">
          <AppIcon name="warning" className="h-3.5 w-3.5 text-warning" />
          <span>{S.tables.partialWarning}</span>
        </div>
      )}

      <div className="grid gap-3">
        {tables.map((table, index) => {
          const tableKey = String(table.id ?? `${table.table_num ?? 'table'}-${index}`);
          const isExpanded = Boolean(expandedTables[tableKey]);
          const previewSlice = table.markdown_text ? sliceMarkdownTablePreview(table.markdown_text) : null;
          const statusDot = buildStatusDot(table);
          const metaLine = [
            typeof table.page_number === 'number' ? S.tables.pageLabel(table.page_number) : null,
            // C2: parse_method는 내부 파이프라인 용어라 개발자 모드에서만 노출한다.
            import.meta.env.DEV && table.parse_method ? S.tables.parseMethod(table.parse_method) : null,
          ]
            .filter(Boolean)
            .join(' · ');
          const imageUrl = getLibraryAssetUrl(table.image_path);
          const csvUrl = getLibraryAssetUrl(table.csv_path);
          const htmlUrl = getLibraryAssetUrl(table.html_path);

          return (
            <div
              key={tableKey}
              data-citation-anchor={
                table.table_num?.match(/\d+/)?.[0]
                  ? `table-${table.table_num.match(/\d+/)![0]}`
                  : undefined
              }
              className="workbench-result-card space-y-4 p-4"
            >
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <h3 className="min-w-0 truncate text-base font-semibold text-fg">
                      {table.table_num || `Table ${index + 1}`}
                    </h3>
                    <span
                      role="img"
                      className={`h-2 w-2 flex-shrink-0 rounded-full ${statusDot.isWarning ? 'bg-warning' : 'bg-success'}`}
                      title={statusDot.label}
                      aria-label={statusDot.label}
                    />
                    <CopyButton
                      text={() => formatTableCardText(table)}
                      label={`${table.table_num || `Table ${index + 1}`} 복사`}
                      size="xs"
                      className="ml-auto"
                    />
                  </div>
                  {table.caption && (
                    <p className="mt-2 text-sm leading-6 text-fg-secondary">
                      <ReadingInlineText>{table.caption}</ReadingInlineText>
                    </p>
                  )}
                  {(metaLine || (typeof table.page_number === 'number' && onJumpToTablePage)) && (
                    <div className="mt-2 flex flex-wrap items-center justify-between gap-2 text-xs tabular-nums text-fg-muted">
                      <span>{metaLine}</span>
                      {typeof table.page_number === 'number' && onJumpToTablePage && (
                        <button
                          type="button"
                          onClick={(event) => {
                            event.stopPropagation();
                            onJumpToTablePage(table);
                          }}
                          className="btn-ghost gap-1.5 px-2 py-1 text-xs font-medium text-fg-secondary hover:text-fg"
                          aria-label={S.tables.jumpToPage}
                          title={S.tables.jumpToPage}
                        >
                          <AppIcon name="document" className="h-3.5 w-3.5" />
                          PDF p.{table.page_number} 보기
                        </button>
                      )}
                    </div>
                  )}
                </div>

                {import.meta.env.DEV && (table.resolver_version || table.classifier_model) && (
                  <div className="flex flex-wrap items-center justify-end gap-2">
                    {table.resolver_version && (
                      <span className="status-pill border-border/50 bg-surface/80 text-fg-muted">
                        {S.tables.resolverLabel(table.resolver_version)}
                      </span>
                    )}
                    {table.classifier_model && (
                      <span className="status-pill border-border/50 bg-surface/80 text-fg-muted">
                        {S.tables.modelLabel(table.classifier_model)}
                      </span>
                    )}
                  </div>
                )}
              </div>

              {imageUrl && (
                <img
                  src={imageUrl}
                  alt={table.caption || table.table_num || `Table ${index + 1}`}
                  loading="lazy"
                  className="max-h-[480px] w-full rounded-lg border border-border/30 bg-white object-contain p-2"
                />
              )}

              {(table.review_required || table.repair_attempted) && (
                <div className="rounded-surface bg-bg/40 px-4 py-3">
                  <div className="flex flex-wrap items-center gap-2 text-2xs text-fg-muted">
                    {table.review_required && (
                      <span className="status-pill border-warning/20 bg-warning/10 text-warning-fg">
                        {S.tables.reviewRequired}
                      </span>
                    )}
                    {table.repair_attempted && (
                      <span className="status-pill border-accent/20 bg-accent/10 text-accent">
                        {S.tables.repairAttempted}
                      </span>
                    )}
                    {table.repair_confidence != null && (
                      <span className="status-pill border-border/50 bg-surface/60 text-fg-secondary tabular-nums">
                        {S.tables.repairConfidence(formatPercent(table.repair_confidence) || '0%')}
                      </span>
                    )}
                  </div>
                  {formatRepairReason(table.repair_reason) && (
                    <p className="mt-2 text-sm leading-5 text-fg-muted">
                      {formatRepairReason(table.repair_reason)}
                    </p>
                  )}
                </div>
              )}

              {table.markdown_text && previewSlice && (
                <div className="rounded-surface border border-border/50 bg-surface p-3">
                  <div className="mb-2 flex flex-wrap items-center gap-2 text-xs font-medium text-fg-muted">
                    <AppIcon name="tables" className="h-3.5 w-3.5 text-accent" />
                    <span>{S.tables.markdownPreview}</span>
                    {previewSlice.truncated && (
                      <span className="text-2xs tabular-nums text-fg-muted">
                        ({isExpanded ? `${previewSlice.totalRows}행 전체` : `처음 ${PREVIEW_DATA_ROWS}행 / 전체 ${previewSlice.totalRows}행`})
                      </span>
                    )}
                    <CopyButton
                      text={table.markdown_text}
                      label="표 Markdown 복사"
                      textLabel="Markdown 복사"
                      size="xs"
                      className="ml-auto"
                    />
                  </div>
                  <div className="analysis-content text-sm leading-6 text-fg-secondary">
                    <Markdown>{isExpanded || !previewSlice.truncated ? table.markdown_text : previewSlice.preview}</Markdown>
                  </div>
                  {imageUrl && (
                    <p className="mt-2 text-2xs text-fg-muted">{S.tables.checkAgainstImage}</p>
                  )}
                  {previewSlice.truncated && (
                    <div className="mt-2 flex justify-end">
                      <button
                        type="button"
                        onClick={() =>
                          setExpandedTables((prev) => ({ ...prev, [tableKey]: !prev[tableKey] }))
                        }
                        className="btn-ghost gap-1 px-2 py-1 text-xs font-medium text-accent"
                        aria-expanded={isExpanded}
                      >
                        <AppIcon
                          name={isExpanded ? 'chevron-up' : 'chevron-down'}
                          className="h-3.5 w-3.5"
                        />
                        {isExpanded ? '미리보기 접기' : `전체 ${previewSlice.totalRows}행 펼치기`}
                      </button>
                    </div>
                  )}
                </div>
              )}

              {(csvUrl || htmlUrl) && (
                <div className="flex flex-wrap items-center gap-2">
                  {csvUrl && (
                    <a
                      href={csvUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="btn-ghost text-xs"
                    >
                      <AppIcon name="download" className="h-3.5 w-3.5" />
                      {S.tables.csvAsset}
                    </a>
                  )}
                  {htmlUrl && (
                    <a
                      href={htmlUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="btn-ghost text-xs"
                    >
                      <AppIcon name="external-link" className="h-3.5 w-3.5" />
                      {S.tables.htmlAsset}
                    </a>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
