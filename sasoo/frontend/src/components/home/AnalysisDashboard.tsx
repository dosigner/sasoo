import { useEffect, useState, type CSSProperties } from 'react';
import { Link } from 'react-router';
import { getPapers, type Paper } from '@/lib/api';
import { buildAnalysisStats, type AnalysisStats, type StatsColumn } from '@/lib/analysisStats';
import { S } from '@/lib/strings';
import { Tooltip } from '@/components/ui';

const PLOT_HEIGHT = 104;
const BRICK = 8;
const PAGE_SIZE = 100;

// shortcut: 목록 전체를 100편씩 받아 화면에서 센다, 수천 편이 되면 집계 API로 바꾼다
async function getAllPapers(): Promise<Paper[]> {
  const first = await getPapers({ page: 1, page_size: PAGE_SIZE });
  const rest = await Promise.all(
    Array.from({ length: Math.max(0, Math.ceil(first.total / PAGE_SIZE) - 1) }, (_, i) =>
      getPapers({ page: i + 2, page_size: PAGE_SIZE })
    )
  );
  return [first, ...rest].flatMap((page) => page.papers);
}

/** 논문 한 편이 벽돌 하나다. 벽돌이 너무 얇아지면 틈을 없애고 막대로 그린다. */
function BrickChart({
  title,
  note,
  columns,
  fields,
  active,
}: {
  title: string;
  note?: string;
  columns: StatsColumn[];
  fields: AnalysisStats['fields'];
  active: string | null;
}) {
  const brick = Math.min(BRICK, PLOT_HEIGHT / Math.max(...columns.map((c) => c.domains.length)));
  const mask = brick >= 5
    ? `repeating-linear-gradient(to top, #000 0 ${brick - 2}px, transparent ${brick - 2}px ${brick}px)`
    : undefined;

  return (
    <div className="flex min-w-0 flex-col">
      <div className="flex items-baseline justify-between gap-2 text-xs text-fg-muted">
        <h3 className="font-medium text-fg-secondary">{title}</h3>
        {note && <span>{note}</span>}
      </div>
      <ol className="mt-auto flex pt-3" aria-label={title}>
        {columns.map((column, index) => {
          const count = column.domains.length;
          const inField = (domain: string) => column.domains.filter((d) => d === domain).length;
          const shown = active === null ? count : inField(active);
          const cell = (
            <li key={column.name} className="group/col min-w-0 flex-1 text-center">
              <span className="sr-only">{`${column.name} ${S.home.paperCount(count)}`}</span>
              <div aria-hidden="true">
                <div
                  className="relative flex flex-col items-center justify-end border-b border-border"
                  style={{ height: PLOT_HEIGHT + 20 }}
                >
                  <div
                    className="dashboard-bricks relative w-3/5 max-w-5 overflow-hidden rounded-t-[3px]"
                    style={{ height: count * brick, maskImage: mask, '--i': index } as CSSProperties}
                  >
                    <div
                      className={`absolute inset-0 transition-colors duration-150 ${
                        active === null ? 'bg-accent group-hover/col:bg-accent-hover' : 'bg-fg-muted/20'
                      }`}
                    />
                    {active !== null && (
                      <div className="absolute inset-x-0 bottom-0 bg-accent" style={{ height: shown * brick }} />
                    )}
                  </div>
                  {shown > 0 && (
                    <span
                      className="absolute text-2xs leading-none tabular-nums text-fg"
                      style={{ bottom: shown * brick + 4 }}
                    >
                      {shown}
                    </span>
                  )}
                </div>
                <div className="mt-1.5 whitespace-nowrap text-2xs leading-none tabular-nums text-fg-muted">
                  {column.label}
                </div>
              </div>
            </li>
          );
          if (count === 0) return cell;
          return (
            <Tooltip
              key={column.name}
              content={
                <>
                  <div className="font-semibold">{`${column.name} ${S.home.paperCount(count)}`}</div>
                  {fields.filter(({ domain }) => inField(domain) > 0).map(({ domain, label }) => (
                    <div key={domain} className="flex justify-between gap-4 text-fg-muted">
                      <span>{label}</span>
                      <span className="tabular-nums">{inField(domain)}</span>
                    </div>
                  ))}
                </>
              }
            >
              {cell}
            </Tooltip>
          );
        })}
      </ol>
    </div>
  );
}

/** 지금까지 분석한 논문을 분야, 월, 발행 연도로 보여준다. 분석한 논문이 없거나 불러오지 못하면 숨긴다. */
export default function AnalysisDashboard() {
  const [stats, setStats] = useState<AnalysisStats | null>(null);
  const [active, setActive] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    getAllPapers()
      .then((papers) => {
        if (!cancelled) setStats(buildAnalysisStats(papers));
      })
      .catch(() => {
        if (!cancelled) setStats(null);
      });
    return () => { cancelled = true; };
  }, []);

  if (!stats) return null;

  return (
    <section
      aria-labelledby="analysis-dashboard-title"
      className="card mt-4 grid gap-x-8 gap-y-6 md:grid-cols-2 lg:grid-cols-[minmax(0,0.8fr)_minmax(0,1fr)_minmax(0,1fr)]"
    >
      <div className="min-w-0 md:col-span-2 lg:col-span-1">
        <h2 id="analysis-dashboard-title" className="text-[18px] font-semibold leading-snug tracking-tight text-fg">
          {S.home.dashboardTitle}
        </h2>
        <p className="mt-2 flex items-baseline gap-1 text-fg">
          <span className="text-5xl font-semibold leading-none tracking-tight">{stats.total}</span>
          <span className="text-base font-medium text-fg-secondary">편</span>
          <span className="ml-2 text-sm text-fg-muted">{S.home.dashboardThisMonth(stats.thisMonth)}</span>
        </p>
        <ul className="-mx-2 mt-3" onMouseLeave={() => setActive(null)}>
          {stats.fields.map(({ domain, label, count }) => (
            <li key={domain}>
              <Link
                to="/library"
                state={{ domain }}
                onMouseEnter={() => setActive(domain)}
                onFocus={() => setActive(domain)}
                onBlur={() => setActive(null)}
                className="grid grid-cols-[6.5rem_minmax(0,1fr)_2rem] items-center gap-3 rounded-control px-2 py-1 text-sm text-fg transition-colors hover:bg-surface-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent"
              >
                <span className="truncate" title={label}>{label}</span>
                <span className="h-1.5 rounded-full bg-accent/10" aria-hidden="true">
                  <span
                    className={`block h-full min-w-1.5 rounded-full transition-colors duration-150 ${
                      active === null || active === domain ? 'bg-accent' : 'bg-fg-muted/25'
                    }`}
                    style={{ width: `${(count / stats.total) * 100}%` }}
                  />
                </span>
                <span className="text-right tabular-nums text-fg-secondary">
                  {count}<span className="sr-only">편</span>
                </span>
              </Link>
            </li>
          ))}
        </ul>
      </div>
      <BrickChart title={S.home.dashboardMonths} columns={stats.months} fields={stats.fields} active={active} />
      <BrickChart
        title={S.home.dashboardYears}
        note={stats.unknownYear > 0 ? S.home.dashboardUnknownYear(stats.unknownYear) : undefined}
        columns={stats.years}
        fields={stats.fields}
        active={active}
      />
    </section>
  );
}
