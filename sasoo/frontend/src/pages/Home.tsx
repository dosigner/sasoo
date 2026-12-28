import { monthChangePercent } from '@/lib/costSummary';
import { useEffect, useState, useCallback } from 'react';
import { Link, useNavigate } from 'react-router';
import { getPapers, getCostSummary, type Paper } from '@/lib/api';
import { S } from '@/lib/strings';
import UploadPanel from '@/components/home/UploadPanel';
import RecentPaperRow, { formatPaperDate } from '@/components/home/RecentPaperRow';
import { ContentState } from '@/components/ui';
import { AppIcon } from '@/components/icons';
import '@/styles/pages-editorial.css';

function todayLabel(): string {
  return new Date().toLocaleDateString('ko-KR', {
    year: 'numeric',
    month: 'long',
    day: 'numeric',
    weekday: 'long',
  });
}

interface CostTileData {
  costUsd: number | null;
  unknownCount: number;
  papersAnalyzed: number;
  // 지난달 비용이 있을 때만 채워지는 부호 포함 증감률 문자열 (예: "+12%", "-8%")
  delta: string | null;
}

export default function Home() {
  const navigate = useNavigate();
  const [recentPapers, setRecentPapers] = useState<Paper[]>([]);
  const [papersTotal, setPapersTotal] = useState<number | null>(null);
  const [completedTotal, setCompletedTotal] = useState<number | null>(null);
  const [cost, setCost] = useState<CostTileData | null>(null);
  const [papersLoading, setPapersLoading] = useState(true);
  const [papersError, setPapersError] = useState(false);
  const [papersAttempt, setPapersAttempt] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setPapersLoading(true);
    setPapersError(false);

    // 분석했으면 분석 시각, 아니면 추가 시각 — 마지막 활동 기준으로 정렬한다.
    getPapers({ page: 1, page_size: 8, sort_by: 'created_at', sort_order: 'desc' })
      .then((response) => {
        if (cancelled) return;
        const lastActivity = (p: Paper) => p.analyzed_at ?? p.created_at ?? '';
        const sorted = [...response.papers].sort((a, b) =>
          lastActivity(b).localeCompare(lastActivity(a))
        );
        setRecentPapers(sorted.slice(0, 5));
        setPapersTotal(response.total);
        setCompletedTotal(
          typeof response.completed_count === 'number' ? response.completed_count : null
        );
      })
      .catch(() => {
        if (cancelled) return;
        setRecentPapers([]);
        setPapersTotal(null);
        setCompletedTotal(null);
        setPapersError(true);
      })
      .finally(() => {
        if (!cancelled) setPapersLoading(false);
      });

    return () => { cancelled = true; };
  }, [papersAttempt]);

  useEffect(() => {
    let cancelled = false;
    getCostSummary()
      .then((data) => {
        if (cancelled) return;
        const current = data.current_month;
        const pct = monthChangePercent(data);
        const delta = pct === null ? null : `${pct >= 0 ? '+' : '-'}${Math.abs(pct).toFixed(0)}%`;
        setCost({
          costUsd: current?.cost_usd ?? null,
          unknownCount: current?.unknown_cost_count ?? 0,
          papersAnalyzed: current?.papers_analyzed ?? 0,
          delta,
        });
      })
      .catch(() => {
        if (!cancelled) setCost(null);
      });

    return () => {
      cancelled = true;
    };
  }, []);

  const handleOpenRecent = useCallback(
    (id: string) => navigate(`/workbench/${id}`),
    [navigate]
  );

  const costMetaLine = cost
    ? cost.papersAnalyzed > 0
      ? [
          S.home.costMeta(cost.papersAnalyzed),
          cost.unknownCount > 0 ? S.home.costUnknown(cost.unknownCount) : null,
          cost.delta ? S.home.costDelta(cost.delta) : null,
        ]
          .filter(Boolean)
          .join(' · ')
      : cost.unknownCount > 0 ? `사용량 확인 필요: ${cost.unknownCount}건` : S.home.costEmptyMeta
    : null;

  const hasSummaryRail = cost !== null || papersTotal !== null;

  return (
    <div className="editorial-home-container">
      <div className="home-stagger space-y-6">
        <header className="flex flex-wrap items-baseline justify-between gap-2">
          <h1 className="text-2xl font-semibold tracking-tight text-fg">
            {S.home.greeting}
          </h1>
          <span className="text-xs text-fg-muted tabular-nums">{todayLabel()}</span>
        </header>

        <UploadPanel paperCount={papersTotal ?? 0} />

        <div className="grid items-stretch gap-6 lg:grid-cols-3">
          <section
            className={`editorial-surface flex h-full flex-col overflow-hidden ${
              hasSummaryRail ? 'lg:col-span-2' : 'lg:col-span-3'
            }`}
          >
            <div className="flex items-center justify-between gap-3 border-b border-border/60 px-5 py-4">
              <h2 className="text-lg font-semibold leading-snug tracking-tight text-fg">
                {S.home.recentPapers}
              </h2>
              {recentPapers.length > 0 && (
                <Link
                  to="/library"
                  className="inline-flex items-center gap-1 text-sm font-medium text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
                >
                  <span>{S.home.viewAll}</span>
                  <AppIcon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
                </Link>
              )}
            </div>

            <div className="flex-1">
              {papersLoading ? (
                <div className="p-5">
                  <ContentState
                    icon={(props) => <AppIcon name="spinner" {...props} />}
                    title={S.library.loading}
                    loading
                    compact
                    tone="muted"
                  />
                </div>
              ) : papersError ? (
                <div className="p-5">
                  <ContentState
                    icon={(props) => <AppIcon name="error" {...props} />}
                    title={S.error.loadPapersFailed}
                    description="연결 상태를 확인하고 다시 시도하세요."
                    actionLabel="다시 시도"
                    onAction={() => setPapersAttempt((attempt) => attempt + 1)}
                    tone="error"
                    compact
                  />
                </div>
              ) : recentPapers.length > 0 ? (
                <div className="divide-y divide-border/50">
                  {recentPapers.map((paper) => (
                    <RecentPaperRow
                      key={`recent-${paper.id}`}
                      paper={paper}
                      metaLabel={paper.analyzed_at ? S.upload.lastAnalyzed : S.upload.addedLabel}
                      metaValue={formatPaperDate(paper.analyzed_at ?? paper.created_at)}
                      onOpen={handleOpenRecent}
                    />
                  ))}
                </div>
              ) : (
                <p className="px-5 py-6 text-sm leading-6 text-fg-muted">{S.home.recentEmpty}</p>
              )}
            </div>
          </section>

          {hasSummaryRail && (
            <aside
              aria-label="연구 요약"
              className="editorial-surface flex h-full flex-col divide-y divide-border/60 overflow-hidden"
            >
              {cost !== null && (
                <section className="flex flex-1 flex-col justify-between p-5 animate-fade-in">
                  <div>
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-xs font-medium text-fg-muted">
                        {S.home.costTitle}
                      </span>
                      <AppIcon name="dollar" className="h-4 w-4 text-fg-muted" aria-hidden="true" />
                    </div>
                    <div className="mt-2 font-mono text-2xl font-semibold leading-none tracking-apple-body text-fg tabular-nums">
                      {cost.unknownCount > 0 || cost.costUsd === null ? '미확인' : `$${cost.costUsd.toFixed(2)}`}
                    </div>
                    {costMetaLine && (
                      <p className="mt-2 text-xs leading-5 text-fg-muted tabular-nums">{costMetaLine}</p>
                    )}
                  </div>
                  <Link
                    to="/settings#cost"
                    className="mt-4 inline-flex items-center gap-1 text-sm font-medium text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
                  >
                    <span>{S.home.costOpenSettings}</span>
                    <AppIcon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
                  </Link>
                </section>
              )}

              {papersTotal !== null && (
                <section className="flex flex-1 flex-col justify-between p-5">
                  <div>
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-xs font-medium text-fg-muted">
                        {S.home.libraryTitle}
                      </span>
                      <AppIcon name="library" className="h-4 w-4 text-fg-muted" aria-hidden="true" />
                    </div>
                    <div className="mt-2 flex items-baseline gap-1.5">
                      <span className="font-mono text-2xl font-semibold leading-none tracking-apple-body text-fg tabular-nums">
                        {papersTotal}
                      </span>
                      <span className="text-sm text-fg-muted">
                        {S.home.libraryUnit}
                      </span>
                    </div>
                    <p className="mt-2 text-xs leading-5 text-fg-muted tabular-nums">
                      {completedTotal !== null
                        ? S.library.collectionReady(completedTotal)
                        : S.home.actionLibraryDesc}
                    </p>
                  </div>
                  <Link
                    to="/library"
                    className="mt-4 inline-flex items-center gap-1 text-sm font-medium text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
                  >
                    <span>{S.home.libraryOpen}</span>
                    <AppIcon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
                  </Link>
                </section>
              )}
            </aside>
          )}
        </div>
      </div>
    </div>
  );
}
