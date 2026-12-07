import { useEffect, useState, useCallback } from 'react';
import { Link, useNavigate } from 'react-router';
import { getPapers, getCostSummary, type Paper } from '@/lib/api';
import { S } from '@/lib/strings';
import UploadPanel from '@/components/home/UploadPanel';
import RecentPaperRow, { formatPaperDate } from '@/components/home/RecentPaperRow';
import ArcCards from '@/components/amicro/ArcCards';
import { ContentState } from '@/components/ui';
import { AppIcon } from '@/components/icons';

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

function prevMonthKey(month: string): string {
  const [y, m] = month.split('-').map(Number);
  if (!y || !m) return '';
  return m === 1 ? `${y - 1}-12` : `${y}-${String(m - 1).padStart(2, '0')}`;
}

export default function Home() {
  const navigate = useNavigate();
  const [recentPapers, setRecentPapers] = useState<Paper[]>([]);
  const [papersTotal, setPapersTotal] = useState<number | null>(null);
  const [cost, setCost] = useState<CostTileData | null>(null);
  const [libraryHovered, setLibraryHovered] = useState(false);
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
      })
      .catch(() => {
        if (cancelled) return;
        setRecentPapers([]);
        setPapersTotal(null);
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
        const prev = data.monthly_costs?.find(
          (mc) => mc.month === prevMonthKey(current?.month ?? '')
        );
        let delta: string | null = null;
        if (current?.cost_usd != null && prev?.total_usd != null && prev.total_usd > 0) {
          const pct = ((current.cost_usd - prev.total_usd) / prev.total_usd) * 100;
          delta = `${pct >= 0 ? '+' : '-'}${Math.abs(pct).toFixed(0)}%`;
        }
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

  return (
    <div className="page-container-compact">
      <div className="home-stagger">
        <section className="page-header-dense mb-4">
          <div>
            <div className="archive-kicker">{todayLabel()}</div>
            <h1 className="mt-1 text-[1.8rem] font-semibold tracking-tighter text-fg">
              {S.home.greeting}
            </h1>
            <p className="mt-1 text-sm text-fg-muted">{S.home.subGreeting}</p>
          </div>
        </section>

        <UploadPanel paperCount={papersTotal ?? 0} />

        <div className="mt-4 grid items-start gap-4 lg:grid-cols-3">
          <section className="card lg:col-span-2">
            <div className="flex items-center justify-between gap-3">
              <div className="text-2xs font-semibold uppercase tracking-[0.08em] text-fg-muted">
                {S.home.recentPapers}
              </div>
              {recentPapers.length > 0 && (
                <Link
                  to="/library"
                  className="text-sm text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
                >
                  {S.home.viewAll}
                </Link>
              )}
            </div>
            <div className="mt-3 grid gap-3">
              {papersLoading ? (
                <ContentState icon={(props) => <AppIcon name="spinner" {...props} />} title={S.library.loading} loading compact tone="muted" />
              ) : papersError ? (
                <ContentState
                  icon={(props) => <AppIcon name="error" {...props} />}
                  title={S.error.loadPapersFailed}
                  description="연결 상태를 확인하고 다시 시도하세요."
                  actionLabel="다시 시도"
                  onAction={() => setPapersAttempt((attempt) => attempt + 1)}
                  tone="error"
                  compact
                />
              ) : recentPapers.length > 0 ? (
                recentPapers.map((paper) => (
                  <RecentPaperRow
                    key={`recent-${paper.id}`}
                    paper={paper}
                    metaLabel={paper.analyzed_at ? S.upload.lastAnalyzed : S.upload.addedLabel}
                    metaValue={formatPaperDate(paper.analyzed_at ?? paper.created_at)}
                    onOpen={handleOpenRecent}
                  />
                ))
              ) : (
                <p className="py-4 text-sm leading-6 text-fg-muted">{S.home.recentEmpty}</p>
              )}
            </div>
          </section>

          <div className="grid gap-4">
            {cost !== null && (
              <section className="card">
                <div className="text-2xs font-semibold uppercase tracking-[0.08em] text-fg-muted">
                  {S.home.costTitle}
                </div>
                <div className="mt-2 font-mono text-[1.7rem] leading-none tracking-apple-body text-fg tabular-nums">
                  {cost.unknownCount > 0 || cost.costUsd === null ? 'Unknown' : `$${cost.costUsd.toFixed(2)}`}
                </div>
                {costMetaLine && (
                  <p className="mt-2 text-sm leading-5 text-fg-muted">{costMetaLine}</p>
                )}
                <Link
                  to="/settings#cost"
                  className="mt-3 inline-flex text-sm text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
                >
                  {S.home.costOpenSettings}
                </Link>
              </section>
            )}

            {papersTotal !== null && (
              <section
                className="card"
                onMouseEnter={() => setLibraryHovered(true)}
                onMouseLeave={() => setLibraryHovered(false)}
              >
                <div className="text-2xs font-semibold uppercase tracking-[0.08em] text-fg-muted">
                  {S.home.libraryTitle}
                </div>
                <div className="mt-2 flex items-end justify-between gap-2">
                  <div className="text-[1.7rem] font-semibold leading-none tracking-apple-body text-fg tabular-nums">
                    {papersTotal}
                    <span className="ml-1 text-base font-normal text-fg-muted">
                      {S.home.libraryUnit}
                    </span>
                  </div>
                  <ArcCards hovered={libraryHovered} className="mr-2" />
                </div>
                <Link
                  to="/library"
                  className="mt-3 inline-flex text-sm text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
                >
                  {S.home.libraryOpen}
                </Link>
              </section>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
