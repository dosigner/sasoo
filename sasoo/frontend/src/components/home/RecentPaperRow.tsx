import type { Paper } from '@/lib/api';
import { effectivePaperStatus } from '@/lib/analysisRuntime';
import { S } from '@/lib/strings';
import { paperFieldLabel } from '@/lib/workbenchSummaries';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import { hasActiveTextSelection, shouldIgnoreCardClick } from '@/lib/clipboard';
import { formatPaperCitation } from '@/lib/copyFormatters';

export function formatPaperDate(dateStr: string | null): string {
  if (!dateStr) return S.upload.noTimestamp;

  return new Date(dateStr).toLocaleDateString('ko-KR', {
    month: 'short',
    day: 'numeric',
  });
}

export function paperStatusLabel(status: Paper['status']): string {
  switch (status) {
    case 'completed':
      return S.status.analyzed;
    case 'analyzing':
      return S.status.analyzing;
    case 'error':
      return S.status.error;
    case 'partial':
      return '부분 완료';
    case 'unknown':
      return '상태 확인 필요';
    case 'cancelled':
      return '취소됨';
    case 'pending':
    default:
      return S.status.pending;
  }
}

function paperStatusClass(status: Paper['status']): string {
  switch (status) {
    case 'completed':
      return 'border-success/40 text-success-fg';
    case 'analyzing':
      return 'border-accent/40 text-accent';
    case 'error':
      return 'border-danger/40 text-danger-fg';
    case 'partial':
      return 'border-accent/40 text-accent';
    case 'unknown':
    case 'cancelled':
      return 'border-danger/40 text-danger-fg';
    case 'pending':
    default:
      return 'border-warning/40 text-warning-fg';
  }
}

// 점은 텍스트와 별도로 원래 채도의 색을 유지한다(대비 기준은 텍스트에만 적용).
export function paperStatusDotClass(status: Paper['status']): string {
  switch (status) {
    case 'completed':
      return 'bg-success';
    case 'analyzing':
      return 'bg-accent';
    case 'error':
      return 'bg-danger';
    case 'partial':
      return 'bg-accent';
    case 'unknown':
    case 'cancelled':
      return 'bg-danger';
    case 'pending':
    default:
      return 'bg-warning';
  }
}

export default function RecentPaperRow({
  paper,
  metaLabel,
  metaValue,
  onOpen,
}: {
  paper: Paper;
  metaLabel: string;
  metaValue: string;
  onOpen: (id: string) => void;
}) {
  const displayStatus = effectivePaperStatus(paper);
  const fieldLabel = paperFieldLabel(paper);
  const subtitle = paper.authors || paper.journal || null;

  return (
    <article
      onClick={(event) => {
        if (shouldIgnoreCardClick(event)) return;
        onOpen(String(paper.id));
      }}
      className="group w-full cursor-pointer rounded-surface border border-border/50 bg-surface px-4 py-3 text-left transition-colors duration-150 hover:border-border hover:bg-surface-hover/50 focus-within:ring-2 focus-within:ring-accent focus-within:ring-offset-2 focus-within:ring-offset-surface"
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <h3 className="text-[14px] font-semibold leading-5 text-fg">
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
              <span className="line-clamp-1">{paper.title}</span>
            </button>
          </h3>
          {subtitle && (
            <p className="mt-1 line-clamp-1 text-[13px] leading-5 text-fg-muted">
              {subtitle}
            </p>
          )}
          <div className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-[13px] leading-5 text-fg-muted">
            <span className="tabular-nums">{metaLabel} {metaValue}</span>
            <span className="text-border" aria-hidden="true">·</span>
            <span>{fieldLabel}</span>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1.5 pt-0.5">
          <CopyButton
            text={() => formatPaperCitation(paper)}
            label={`${paper.title} 정보 복사`}
            revealOnHover
          />
          <span className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-xs font-medium whitespace-nowrap ${paperStatusClass(displayStatus)}`}>
            <span className={`h-1.5 w-1.5 rounded-full ${paperStatusDotClass(displayStatus)}`} />
            {paperStatusLabel(displayStatus)}
          </span>
          <span className="inline-flex h-7 w-7 items-center justify-center rounded-full text-fg-muted transition-colors group-hover:text-fg">
            <AppIcon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
          </span>
        </div>
      </div>
    </article>
  );
}
