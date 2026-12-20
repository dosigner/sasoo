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
      return 'border-danger/40 text-danger';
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

  return (
    <button
      type="button"
      onClick={() => onOpen(String(paper.id))}
      className="group w-full rounded-surface bg-surface/30 px-4 py-3.5 text-left transition-colors duration-200 hover:bg-surface/40 focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-bg"
      aria-label={`${paper.title} 워크벤치 열기`}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className={`inline-flex items-center gap-2 rounded-full border px-2.5 py-1 text-2xs ${paperStatusClass(paper.status)}`}>
            <span className={`h-1.5 w-1.5 rounded-full ${paperStatusDotClass(paper.status)}`} />
            {paperStatusLabel(paper.status)}
          </div>
          <h3 className="mt-3 line-clamp-2 text-base font-semibold leading-6 text-fg transition-colors group-hover:text-fg">
            {paper.title}
          </h3>
          <p className="mt-1.5 line-clamp-1 text-sm leading-5 text-fg-muted">
            {paper.authors || paper.journal || paperFieldLabel(paper)}
          </p>
        </div>
        <span className="mt-0.5 shrink-0 rounded-full bg-surface/70 p-2 text-fg-muted transition-colors group-hover:text-fg">
          <AppIcon name="arrow-right" className="h-3.5 w-3.5" />
        </span>
      </div>

      <div className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-2 text-sm leading-5 text-fg-muted">
        <span>{metaLabel} {metaValue}</span>
        <span className="h-1 w-1 rounded-full bg-border" />
        <span>{paperFieldLabel(paper)}</span>
        {agent && (
          <>
            <span className="h-1 w-1 rounded-full bg-border" />
            <span>{agent.name}</span>
          </>
        )}
      </div>
    </button>
  );
}
