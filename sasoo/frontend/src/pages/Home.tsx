import { monthChangePercent } from '@/lib/costSummary';
import { useEffect, useState, useCallback } from 'react';
import { Link, useNavigate } from 'react-router';
import { getPapers, getCostSummary, type Paper, type PaperStatus } from '@/lib/api';
import { S } from '@/lib/strings';
import UploadPanel from '@/components/home/UploadPanel';
import AnalysisDashboard from '@/components/home/AnalysisDashboard';
import RecentPaperRow, { formatPaperDate, paperStatusDotClass, paperStatusLabel } from '@/components/home/RecentPaperRow';
import { ContentState } from '@/components/ui';
import { AppIcon } from '@/components/icons';

// 사용자가 손대야 끝나는 상태만 센다. partial은 Python 시절 결과 전체가 해당되고 cancelled는 사용자가 직접 멈춘 것이라 뺀다.
const ATTENTION_STATUSES: PaperStatus[] = ['unknown', 'error', 'pending'];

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
  const [cost, setCost] = useState<CostTileData | null>(null);
  const [attention, setAttention] = useState<{ status: PaperStatus; total: number }[]>([]);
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

    Promise.all(
      ATTENTION_STATUSES.map(async (status) => ({
        status,
        total: (await getPapers({ status, page_size: 1 })).total,
      }))
    )
      .then((counts) => {
        if (!cancelled) setAttention(counts.filter(({ total }) => total > 0));
      })
      .catch(() => {
        if (!cancelled) setAttention([]);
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

  return (
    <div className="page-container-compact">
      <div className="home-stagger">
        <header className="mb-4 flex flex-wrap items-baseline justify-between gap-2">
          <h1 className="text-2xl font-semibold tracking-tight text-fg">
            {S.home.greeting}
          </h1>
          <span className="text-xs text-fg-muted">{todayLabel()}</span>
        </header>

        <UploadPanel paperCount={papersTotal ?? 0} />

        <AnalysisDashboard />

        <div className="mt-4 grid items-start gap-4 lg:grid-cols-3">
          <section className="card lg:col-span-2">
            <div className="flex items-center justify-between gap-3">
              <h2 className="text-[18px] font-semibold leading-snug tracking-tight text-fg">
                {S.home.recentPapers}
              </h2>
              {recentPapers.length > 0 && (
                <Link
                  to="/library"
                  className="text-[13px] font-medium text-accent transition-colors hover:text-accent-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-surface"
                >
                  {S.home.viewAll(papersTotal ?? recentPapers.length)}
                </Link>
              )}
            </div>
            <div className="mt-3 grid gap-2.5">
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
              <section className="card animate-fade-in">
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

            {attention.length > 0 && (
              <section className="card animate-fade-in">
                <h2 className="text-2xs font-semibold uppercase tracking-[0.08em] text-fg-muted">
                  {S.home.attentionTitle}
                </h2>
                <ul className="mt-2 -mx-2">
                  {attention.map(({ status, total }) => (
                    <li key={status}>
                      <Link
                        to="/library"
                        state={{ status }}
                        className="flex items-center gap-2 rounded-lg px-2 py-2 text-sm text-fg transition-colors hover:bg-surface-hover focus:outline-hidden focus-visible:ring-2 focus-visible:ring-accent"
                      >
                        <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${paperStatusDotClass(status)}`} aria-hidden="true" />
                        <span className="flex-1">{paperStatusLabel(status)}</span>
                        <span className="tabular-nums text-fg-muted">{S.home.paperCount(total)}</span>
                        <AppIcon name="arrow-right" className="h-3.5 w-3.5 text-fg-muted" aria-hidden="true" />
                      </Link>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
