import type { Paper } from '@/lib/api';
import { getAgentMeta } from '@/lib/agents';
import { S } from '@/lib/strings';
import { paperFieldLabel } from '@/lib/workbenchSummaries';
import { AppIcon } from '@/components/icons';

export function formatPaperDate(dateStr: string | null): string {
  if (!dateStr) return S.upload.noTimestamp;

  return new Date(dateStr).toLocaleDateString('ko-KR', {
    month: 'short',
    day: 'numeric',
  });
}

function paperStatusLabel(status: Paper['status']): string {
  switch (status) {
    case 'completed':
      return S.status.analyzed;
    case 'analyzing':
      return S.status.analyzing;
    case 'error':
      return S.status.error;
    case 'partial':
      return 'Partial';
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
    case 'pending':
    default:
      return 'border-warning/40 text-warning-fg';
  }
}

// 점은 텍스트와 별도로 원래 채도의 색을 유지한다(대비 기준은 텍스트에만 적용).
function paperStatusDotClass(status: Paper['status']): string {
  switch (status) {
    case 'completed':
      return 'bg-success';
    case 'analyzing':
      return 'bg-accent';
    case 'error':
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
  const agent = getAgentMeta(paper.agent_used);
  const fieldLabel = paperFieldLabel(paper);
  const subtitle = paper.authors || paper.journal || null;

  return (
    <button
      type="button"
      onClick={() => onOpen(String(paper.id))}
      className="group w-full rounded-surface border border-border/50 bg-surface px-4 py-3 text-left transition-colors duration-150 hover:border-border hover:bg-surface-hover/50 focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
      aria-label={`${paper.title} 워크벤치 열기`}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <h3 className="line-clamp-1 text-[14px] font-semibold leading-5 text-fg">
            {paper.title}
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
            {agent && (
              <>
                <span className="text-border" aria-hidden="true">·</span>
                <span>{agent.name}</span>
              </>
            )}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2 pt-0.5">
          <span className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-xs font-medium whitespace-nowrap ${paperStatusClass(paper.status)}`}>
            <span className={`h-1.5 w-1.5 rounded-full ${paperStatusDotClass(paper.status)}`} />
            {paperStatusLabel(paper.status)}
          </span>
          <span className="inline-flex h-7 w-7 items-center justify-center rounded-full text-fg-muted transition-colors group-hover:text-fg">
            <AppIcon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
          </span>
        </div>
      </div>
    </button>
  );
}
