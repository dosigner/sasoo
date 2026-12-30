import { useState } from 'react';
import type { ReactNode } from 'react';
import type { Components } from 'react-markdown';
import { AppIcon } from '@/components/icons';
import type { SynthesisResult } from '@/lib/api';
import { formatMetricValue } from '@/lib/synthesisBlocks';
import { S } from '@/lib/strings';
import { CopyButton } from '@/components/ui';
import { Markdown, TableScrollContainer } from '@/components/Markdown';
import { hasActiveTextSelection } from '@/lib/clipboard';
import '@/styles/tables-figures-audit.css';

const T = S.synthesis;

export function BlockSection({
  icon,
  title,
  meta,
  action,
  children,
}: {
  icon: ReactNode;
  title: string;
  meta?: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="space-y-3">
      <header className="flex items-center gap-2">
        {icon}
        <h3 className="text-sm font-semibold text-fg">{title}</h3>
        {(meta || action) && (
          <div className="ml-auto flex items-center gap-1.5">
            {meta && <span className="text-2xs text-fg-muted tabular-nums">{meta}</span>}
            {action}
          </div>
        )}
      </header>
      {children}
    </section>
  );
}

const PROBLEM_MARKDOWN_COMPONENTS: Components = {
  p: ({ children }) => <span className="block">{children}</span>,
  strong: ({ children }) => <strong className="font-semibold text-fg">{children}</strong>,
  mark: ({ children }) => (
    <mark className="box-decoration-clone rounded-[3px] bg-[rgb(254_240_138/0.56)] px-0.5 py-px font-medium text-fg dark:bg-[rgb(250_204_21/0.18)]">
      {children}
    </mark>
  ),
  u: ({ children }) => (
    <u className="text-fg underline decoration-accent/42 decoration-[1.5px] underline-offset-[3px] dark:decoration-accent/48">
      {children}
    </u>
  ),
};

function ClampText({
  text,
  lines,
  className = '',
  markdown = false,
}: {
  text: string;
  lines: 2 | 3;
  className?: string;
  markdown?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const clampClass = `cursor-text ${open ? '' : lines === 2 ? 'line-clamp-2' : 'line-clamp-3'} ${className}`;
  const onClick = () => {
    if (hasActiveTextSelection()) return;
    setOpen((v) => !v);
  };
  const title = open ? T.less : T.more;
  if (markdown) {
    return (
      <div className={clampClass} onClick={onClick} title={title}>
        <Markdown components={PROBLEM_MARKDOWN_COMPONENTS}>{text}</Markdown>
      </div>
    );
  }
  return (
    <p className={clampClass} onClick={onClick} title={title}>
      {text}
    </p>
  );
}

/** 요약 카드: 문장 2개와 핵심 수치 타일 최대 3개. 타일은 칩이 아니다(PR #43 계약). */
export function SummaryBlock({ synthesis }: { synthesis: SynthesisResult }) {
  const metrics = synthesis.key_metrics.slice(0, 3);
  const metricGridCols =
    metrics.length === 1
      ? 'grid-cols-1'
      : metrics.length === 2
        ? 'grid-cols-1 @[360px]:grid-cols-2'
        : 'grid-cols-1 @[360px]:grid-cols-3';
  return (
    <div className="@container card space-y-3">
      <ClampText text={synthesis.problem_sentence} lines={2} className="text-base leading-relaxed text-fg" />
      <ClampText text={synthesis.method_sentence} lines={2} className="text-base leading-relaxed text-fg" />
      {metrics.length > 0 && (
        <div
          className={`grid ${metricGridCols} gap-x-6 gap-y-3 border-t border-border/50 pt-3`}
          data-summary-metrics-grid="true"
        >
          {metrics.map((m, i) => (
            <div key={`${m.label}-${i}`} className="flex min-w-0 flex-col" title={m.evidence}>
              <span className="text-xl font-semibold leading-none tabular-nums text-fg">{formatMetricValue(m)}</span>
              <span className="mt-1.5 text-2xs leading-snug text-fg-muted">{m.label}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

const asText = (v: unknown): string =>
  typeof v === 'string' ? v.trim() : Array.isArray(v) ? v.filter((x) => typeof x === 'string').join('\n') : '';

export function problemFields(deepDive: Record<string, unknown> | null) {
  return {
    asIs: asText(deepDive?.as_is),
    toBe: asText(deepDive?.to_be),
    solution: asText(deepDive?.solution),
  };
}

/** 문제와 기여: as_is와 to_be 2열, 패널이 좁으면 컨테이너 쿼리로 1열(스펙 §3.2). */
export function ProblemBlock({ deepDive }: { deepDive: Record<string, unknown> | null }) {
  const { asIs, toBe, solution } = problemFields(deepDive);
  if (!asIs && !toBe) return null;
  return (
    <div className="@container">
      <div className="grid grid-cols-1 gap-3 @[560px]:grid-cols-2">
        {[
          { label: T.asIs, text: asIs },
          { label: T.toBe, text: toBe },
        ].map(({ label, text }) => (
          <div key={label} className="card">
            <div className="mb-1 flex items-center justify-between gap-2">
              <p className="text-xs font-medium text-fg-muted">{label}</p>
              {text && <CopyButton text={text} label={`${label} 복사`} size="xs" />}
            </div>
            {text ? (
              <ClampText text={text} lines={3} markdown className="text-xs leading-relaxed text-fg-secondary" />
            ) : (
              <p className="text-xs text-fg-muted">-</p>
            )}
          </div>
        ))}
      </div>
      {solution && (
        <div className="mt-3 flex items-start gap-2 text-xs leading-relaxed text-fg-secondary">
          <span className="shrink-0 font-medium text-fg">{T.solution}</span>
          <ClampText text={solution} lines={2} markdown className="min-w-0 flex-1" />
        </div>
      )}
    </div>
  );
}

/** 재현 핵심: 이름, 값+단위, 비고(있을 때만) 최대 5행과 레시피 탭 링크(스펙 §3.5). */
export function ReproductionBlock({
  rows,
  showNotes,
  onOpenRecipe,
}: {
  rows: { name: string; value: string; notes: string }[];
  showNotes: boolean;
  onOpenRecipe: () => void;
}) {
  return (
    <div className="card overflow-hidden p-0">
      {rows.length > 0 && (
        <TableScrollContainer scrollKey="synthesis-repro" embedded ariaLabel={T.blockTitleRepro}>
          <table className="w-full text-xs">
            <thead>
              <tr>
                <th scope="col">{T.parameter}</th>
                <th scope="col">{T.value}</th>
                {showNotes && <th scope="col">{T.notes}</th>}
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.name}>
                  <td className="font-medium text-fg">{r.name}</td>
                  <td className="font-mono tabular-nums text-fg-secondary">{r.value}</td>
                  {showNotes && <td className="text-fg-muted">{r.notes}</td>}
                </tr>
              ))}
            </tbody>
          </table>
        </TableScrollContainer>
      )}
      <button
        type="button"
        className="flex w-full items-center gap-1 border-t border-border/50 px-4 py-2 text-left text-xs font-medium text-accent transition hover:bg-surface-hover"
        onClick={onOpenRecipe}
      >
        {T.viewInRecipe}
        <AppIcon name="arrow-right" className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}
