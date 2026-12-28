import { monthChangePercent } from '@/lib/costSummary';
import { useState, useEffect, useMemo } from 'react';
import { AppIcon } from '@/components/icons';
import { getCostSummary, type CostPeriod, type CostSummary } from '@/lib/api';
import { S } from '@/lib/strings';

// ---------------------------------------------------------------------------
// Local strings — CostDashboard C1 재구성 전용 신규 문자열.
// strings.ts가 다른 세션에서 편집 중(dirty)이라 여기 로컬로 둔다.
// TODO(strings.ts 이관 대상): L.subtitleThisMonth / L.subtitlePapersMid /
// L.deltaDown / L.deltaUp / L.deltaFlat / L.reviewQueueWaiting /
// L.callsSuffix / L.itemsSuffix
// ---------------------------------------------------------------------------

const L = {
  // 히어로 부제 텍스트 조각 — 논문 수·편당 평균 수치는 JSX에서
  // font-mono tabular-nums span으로 감싸 조립한다.
  subtitleThisMonth: '이번 달 · 논문 ',
  subtitlePapersMid: '편 · 편당 평균 ',
  deltaDown: (pct: number) => `▼ ${pct}% 지난달보다 적게`,
  deltaUp: (pct: number) => `▲ ${pct}% 지난달보다 많이`,
  deltaFlat: '지난달과 동일',
  reviewQueueWaiting: '표 검증 대기',
  callsSuffix: '회',
  itemsSuffix: '건',
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function formatCurrency(amount: number | null): string {
  return amount === null ? 'Unknown' : `$${amount.toFixed(2)}`;
}

function formatTokens(n: number | null): string {
  if (n === null) return 'Unknown';
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(n);
}

function getBarHeight(value: number, maxValue: number): number {
  if (value === 0 || maxValue === 0) return 0;
  return Math.max(4, Math.round((value / maxValue) * 100));
}

function formatRowCost(amount: number | null, unknown = 0): string {
  if (!unknown) return formatCurrency(amount);
  return amount && amount > 0 ? `Unknown (확인된 금액 ${formatCurrency(amount)})` : 'Unknown';
}

type MonthlyCost = CostSummary['monthly_costs'][number];

// ---------------------------------------------------------------------------
// Sparkbar — 6개월 요약 막대. 현재 월만 accent, 과거는 뉴트럴.
// ---------------------------------------------------------------------------

interface MonthBarsProps {
  months: MonthlyCost[];
  currentMonthKey: string;
  maxHeightClass: string;
  barWidthClass: string;
  gapClass: string;
  showLabels?: boolean;
}

function MonthBars({
  months,
  currentMonthKey,
  maxHeightClass,
  barWidthClass,
  gapClass,
  showLabels = false,
}: MonthBarsProps) {
  const maxCost = Math.max(...months.map((m) => m.total_usd ?? 0), 0.01);

  return (
    <div className={`flex items-end ${gapClass} ${maxHeightClass}`}>
      {months.map((month) => {
        const isCurrent = month.month === currentMonthKey;
        return (
          <div
            key={month.month}
            className={`group relative flex h-full flex-col items-center justify-end ${
              showLabels ? 'flex-1' : barWidthClass
            }`}
          >
            <div className="flex w-full flex-1 flex-col-reverse items-stretch">
              <div
                className={`w-full rounded-t transition-colors ${
                  isCurrent
                    ? 'bg-accent group-hover:bg-accent-hover'
                    : 'bg-fg-muted/30 group-hover:bg-fg-muted/50'
                }`}
                style={{ height: `${getBarHeight(month.unknown_cost_count ? 0 : month.total_usd ?? 0, maxCost)}%` }}
              />
            </div>
            {showLabels && (
              <div className="mt-1 text-2xs text-fg-muted">
                {S.cost.monthLabel(month.month.slice(5))}
              </div>
            )}
            {/* Tooltip */}
            <div className="absolute bottom-full left-1/2 z-10 mb-1 hidden -translate-x-1/2 group-hover:block">
              <div className="whitespace-nowrap rounded-sm border border-border bg-surface px-2 py-1 shadow-lg">
                <div className="text-2xs text-fg-muted">
                  {S.cost.monthLabel(month.month.slice(5))}
                </div>
                <div className="text-2xs font-mono tabular-nums text-fg-secondary">
                  {formatRowCost(month.total_usd, month.unknown_cost_count)}
                </div>
                <div className="text-2xs text-fg-muted">
                  {S.cost.paperCount(month.papers_analyzed)}
                </div>
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Accordion — 시맨틱 details/summary. 라이브러리 없이 키보드 접근 가능.
// ---------------------------------------------------------------------------

interface AccordionProps {
  icon: React.ReactNode;
  title: string;
  children: React.ReactNode;
}

function Accordion({ icon, title, children }: AccordionProps) {
  return (
    <details className="group/acc px-4 py-3">
      <summary className="flex cursor-pointer list-none items-center justify-between gap-2 [&::-webkit-details-marker]:hidden">
        <span className="flex items-center gap-2 text-xs font-semibold text-fg-secondary">
          {icon}
          {title}
        </span>
        <AppIcon name="chevron-down" className="h-4 w-4 shrink-0 text-fg-muted transition-transform duration-150 motion-reduce:transition-none group-open/acc:rotate-180" />
      </summary>
      <div className="mt-3 border-t border-border/50 pt-3">{children}</div>
    </details>
  );
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

interface CostDashboardProps {
  refreshKey?: number;
  enablePeriodFilter?: boolean;
}

export default function CostDashboard({ refreshKey, enablePeriodFilter }: CostDashboardProps) {
  const [period, setPeriod] = useState<CostPeriod>();
  const [from, setFrom] = useState('');
  const [to, setTo] = useState('');
  return (
    <div className="space-y-4">
      {enablePeriodFilter && (
        <form className="flex flex-wrap items-end gap-2 text-xs" onSubmit={(event) => {
          event.preventDefault();
          if (from && to && from <= to) setPeriod({ from, to });
        }}>
          <label>시작 월 (UTC)
            <input type="month" required className="input" value={from} max={to || undefined}
              onChange={(event) => setFrom(event.target.value)} />
          </label>
          <label>종료 월 (UTC)
            <input type="month" required className="input" value={to} min={from || undefined}
              onChange={(event) => setTo(event.target.value)} />
          </label>
          <button type="submit" className="btn-primary">조회</button>
          <button type="button" className="btn-ghost" onClick={() => {
            setFrom('');
            setTo('');
            setPeriod(undefined);
          }}>전체 기간</button>
        </form>
      )}
      <CostResults key={period ? period.from + period.to : 'all'} period={period} refreshKey={refreshKey} />
    </div>
  );
}

function CostResults({ refreshKey, period }: { refreshKey?: number; period?: CostPeriod }) {
  const [costData, setCostData] = useState<CostSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;

    async function fetchCosts() {
      setLoading(true);
      setError(null);
      try {
        const data = await getCostSummary(period);
        if (!cancelled) {
          setCostData(data);
        }
      } catch (err) {
        if (!cancelled) {
          setError(
            err instanceof Error ? err.message : S.settings.costLoadFailed
          );
        }
      } finally {
        if (!cancelled) {
          setLoading(false);
        }
      }
    }

    fetchCosts();
    return () => {
      cancelled = true;
    };
  }, [refreshKey, period]);

  const monthlyChartData = useMemo(() => {
    if (!costData?.monthly_costs || costData.monthly_costs.length === 0)
      return { months: [] as MonthlyCost[] };
    return { months: costData.monthly_costs };
  }, [costData]);

  // Hero metrics: current-month cost, MoM delta (computed client-side from the
  // monthly array — backend is unchanged), and per-paper average this month.
  const hero = useMemo(() => {
    if (!costData) return null;
    const currentMonthKey = costData.current_month.month;
    const currentCost = period ? costData.totals.total_cost_usd : costData.current_month.cost_usd;
    const papersThisMonth = period
      ? costData.totals.papers_analyzed ?? costData.per_paper_costs.length
      : costData.current_month.papers_analyzed;
    const avgThisMonth = currentCost === null || !papersThisMonth ? null : currentCost / papersThisMonth;

    let deltaKind: 'down' | 'up' | 'flat' | null = null;
    let deltaPctAbs = 0;
    const rawPct = period ? null : monthChangePercent(costData);
    if (rawPct !== null) {
      const rounded = Math.round(rawPct);
      deltaPctAbs = Math.abs(rounded);
      deltaKind = rounded === 0 ? 'flat' : rounded < 0 ? 'down' : 'up';
    }

    return {
      currentMonthKey,
      currentCost,
      papersThisMonth,
      avgThisMonth,
      deltaKind,
      deltaPctAbs,
    };
  }, [costData, period]);

  if (loading) {
    return (
      <div className="divide-y divide-border/50 animate-pulse">
        <div className="p-4">
          <div className="mb-3 h-3 w-20 rounded-sm bg-border" />
          <div className="mb-2 h-9 w-32 rounded-sm bg-border" />
          <div className="h-3 w-48 rounded-sm bg-border" />
        </div>
        {[1, 2, 3].map((i) => (
          <div key={i} className="px-4 py-3">
            <div className="h-4 w-32 rounded-sm bg-border/60" />
          </div>
        ))}
      </div>
    );
  }

  if (error) {
    return (
      <div className="flex flex-col items-center justify-center px-4 py-8 text-center">
        <AppIcon name="dollar" className="mb-2 h-6 w-6 text-fg-muted" />
        <p className="text-sm text-fg-muted">{error}</p>
      </div>
    );
  }

  if (!costData || !hero) return null;

  const unknownTotal = costData.totals.unknown_cost_count ?? 0;
  const unknownThisMonth = period ? unknownTotal : costData.current_month.unknown_cost_count ?? 0;
  const hasData =
    costData.by_model.length > 0 || costData.per_paper_costs.length > 0 ||
    costData.totals.total_cost_usd === null || costData.totals.total_cost_usd > 0 || (costData.totals.total_tokens_in ?? 0) > 0 || unknownTotal > 0;

  if (!hasData) {
    return (
      <div className="flex flex-col items-center justify-center px-4 py-8 text-center">
        <AppIcon name="bar-chart" className="mb-2.5 h-6 w-6 text-fg-muted" />
        <p className="text-sm text-fg-secondary font-medium">{S.cost.noData}</p>
        <p className="text-xs text-fg-muted mt-1 max-w-xs">{S.cost.noDataDesc}</p>
      </div>
    );
  }

  const totalPhaseCalls = Object.values(costData.efficiency?.phase_call_counts ?? {}).reduce(
    (sum, n) => sum + n,
    0
  );
  const cachedSavings = costData.efficiency?.estimated_cached_cost_usd_saved ?? 0;

  return (
    <div className="divide-y divide-border/50">
      {/* Hero line: this month's cost + MoM delta + 6-month sparkbar */}
      <div className="p-4">
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <div className="text-xs text-fg-muted">
              {period ? `${period.from} ~ ${period.to} (UTC)` : S.cost.thisMonth}
            </div>
            <div className="mt-1 flex items-baseline gap-2 flex-wrap">
              <span className="font-mono tabular-nums text-3xl font-semibold text-fg">
                {unknownThisMonth > 0 ? 'Unknown' : formatCurrency(hero.currentCost)}
              </span>
              {hero.deltaKind === 'down' && (
                <span className="text-xs font-mono tabular-nums text-success-fg">
                  {L.deltaDown(hero.deltaPctAbs)}
                </span>
              )}
              {hero.deltaKind === 'up' && (
                <span className="text-xs font-mono tabular-nums text-fg-muted">
                  {L.deltaUp(hero.deltaPctAbs)}
                </span>
              )}
              {hero.deltaKind === 'flat' && (
                <span className="text-xs text-fg-muted">{L.deltaFlat}</span>
              )}
            </div>
            <div className="mt-1 text-xs text-fg-muted">
              {period ? '선택 기간 논문 ' : L.subtitleThisMonth}
              <span className="font-mono tabular-nums">{hero.papersThisMonth}</span>
              {L.subtitlePapersMid}
              <span className="font-mono tabular-nums">
                {unknownThisMonth > 0 ? 'Unknown' : formatCurrency(hero.avgThisMonth)}
              </span>
            </div>
            {cachedSavings > 0 && (
              <div className="mt-1 text-xs text-fg-muted">
                {S.cost.cacheSavings}{' '}
                <span className="font-mono tabular-nums text-fg-secondary">
                  {formatCurrency(cachedSavings)}
                </span>
              </div>
            )}
            {unknownThisMonth > 0 && (
              <p className="mt-1 text-xs text-warning-fg">{S.cost.unknownCostNotice(unknownThisMonth)}</p>
            )}
          </div>

          {monthlyChartData.months.length > 0 && (
            <MonthBars
              months={monthlyChartData.months.slice(-6)}
              currentMonthKey={hero.currentMonthKey}
              maxHeightClass="h-12"
              barWidthClass="w-3"
              gapClass="gap-1"
              showLabels={false}
            />
          )}
        </div>
      </div>

      {costData.cost_basis === 'recorded_cost_or_dispatch_rate_estimate' && (
        <p className="text-xs text-fg-muted">기록된 비용과 요청 시점의 단가로 추정한 금액을 합산했어요. 실제 청구액과 다를 수 있어요.</p>
      )}

      {/* Savings & verification — single neutral line */}
      {costData.efficiency ? <div className="rounded-surface border border-border/60 bg-bg/40 px-4 py-3 text-xs text-fg-secondary">
        <span>{S.cost.cacheSavings} </span>
        <span className="font-mono tabular-nums text-fg">
          {formatCurrency(costData.efficiency.estimated_cached_cost_usd_saved)}
        </span>
        <span className="mx-1.5 text-fg-muted">·</span>
        <span>{S.cost.phaseCalls} </span>
        <span className="font-mono tabular-nums text-fg">{totalPhaseCalls}</span>
        <span>{L.callsSuffix}</span>
        <span className="mx-1.5 text-fg-muted">·</span>
        <span>{L.reviewQueueWaiting} </span>
        <span className="font-mono tabular-nums text-fg">
          {costData.efficiency.review_required_tables}
        </span>
        <span>{L.itemsSuffix}</span>
      </div> : <p className="text-xs text-fg-muted">현재 실행 환경에서는 단계별 호출과 캐시 절감량을 집계하지 않아요.</p>}

      {/* Accordions — collapsed by default, state does not persist */}
      <div className="divide-y divide-border/60 rounded-surface border border-border/60 bg-surface">
        {costData.by_model && costData.by_model.length > 0 && (
          <Accordion
            icon={<AppIcon name="cpu" className="h-3.5 w-3.5 text-accent" />}
            title={S.cost.modelBreakdown}
          >
            <div className="overflow-x-auto">
              <table className="w-full text-xs">
                <thead>
                  <tr className="text-xs text-fg-muted border-b border-border/60">
                    <th className="text-left py-2 pr-2 font-medium">{S.cost.modelName}</th>
                    <th className="text-right py-2 px-2 font-medium">{S.cost.calls}</th>
                    <th className="text-right py-2 px-2 font-medium">{S.cost.tokensIn}</th>
                    <th className="text-right py-2 px-2 font-medium">{S.cost.tokensOut}</th>
                    <th className="text-right py-2 pl-2 font-medium">{S.cost.cost}</th>
                  </tr>
                </thead>
                <tbody>
                  {costData.by_model.map((m) => (
                    <tr key={JSON.stringify([m.provider, m.model])} className="border-b border-border/50 last:border-0">
                      <td className="py-2 pr-2 text-fg-secondary">
                        {m.model}
                        {m.provider && <span className="block text-2xs text-fg-muted">{m.provider}</span>}
                      </td>
                      <td className="py-2 px-2 text-right text-fg-muted font-mono tabular-nums">{m.calls}</td>
                      <td className="py-2 px-2 text-right text-fg-muted font-mono tabular-nums">{formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_in)}</td>
                      <td className="py-2 px-2 text-right text-fg-muted font-mono tabular-nums">{formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_out)}</td>
                      <td className="py-2 pl-2 text-right text-fg font-mono tabular-nums font-semibold">
                        {formatRowCost(m.cost_usd, m.unknown_cost_count)}
                        {(m.unknown_cost_count ?? 0) > 0 && (
                          <span className="block text-xs font-normal text-warning-fg">{S.cost.unknownCostCount(m.unknown_cost_count ?? 0)}</span>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
                <tfoot>
                  <tr className="border-t border-border/60">
                    <td className="py-2 pr-2 text-fg-secondary font-semibold">합계</td>
                    <td className="py-2 px-2 text-right text-fg-secondary font-mono tabular-nums font-semibold">
                      {costData.by_model.reduce((s, m) => s + m.calls, 0)}
                    </td>
                    <td className="py-2 px-2 text-right text-fg-secondary font-mono tabular-nums font-semibold">
                      {formatTokens(costData.totals.total_tokens_in)}
                    </td>
                    <td className="py-2 px-2 text-right text-fg-secondary font-mono tabular-nums font-semibold">
                      {formatTokens(costData.totals.total_tokens_out)}
                    </td>
                    <td className="py-2 pl-2 text-right text-accent font-mono tabular-nums font-semibold">
                      {unknownTotal > 0 ? 'Unknown' : formatCurrency(costData.totals.total_cost_usd)}
                      {unknownTotal > 0 && (
                        <span className="block text-xs font-normal text-warning-fg">{S.cost.unknownCostCount(unknownTotal)}</span>
                      )}
                    </td>
                  </tr>
                </tfoot>
              </table>
            </div>
          </Accordion>
        )}

        {costData.per_paper_costs.length > 0 && (
          <Accordion
            icon={<AppIcon name="document" className="h-3.5 w-3.5 text-accent" />}
            title={S.cost.perPaperCost}
          >
            <div className="space-y-2">
              {costData.per_paper_costs.map((paper) => (
                <div
                  key={paper.paper_id}
                  className="border-b border-border/50 last:border-0 pb-2 last:pb-0"
                >
                  <div className="flex items-center justify-between text-xs mb-1">
                    <span className="text-fg-secondary truncate flex-1 mr-2">
                      {paper.title}
                    </span>
                    <span className="text-fg font-mono tabular-nums font-semibold">
                      {formatRowCost(paper.total_usd, paper.unknown_cost_count)}
                    </span>
                    {(paper.unknown_cost_count ?? 0) > 0 && (
                      <span className="ml-2 text-xs text-warning-fg">{S.cost.unknownCostCount(paper.unknown_cost_count ?? 0)}</span>
                    )}
                  </div>
                  <div className="flex gap-2 flex-wrap">
                    {!paper.unknown_cost_count && Object.entries(paper.phases).map(([phase, cost]) => (
                      <span
                        key={phase}
                        className="text-xs text-fg-secondary bg-surface-hover px-1.5 py-0.5 rounded-sm"
                      >
                        {phase}: {formatCurrency(cost)}
                      </span>
                    ))}
                    <span className="text-xs text-fg-secondary bg-surface-hover px-1.5 py-0.5 rounded-sm">
                      {formatTokens((paper.unknown_token_count ?? paper.unknown_cost_count) ? null : paper.tokens_in + paper.tokens_out)} tokens
                    </span>
                  </div>
                </div>
              ))}
            </div>
          </Accordion>
        )}

        {monthlyChartData.months.length > 0 && (
          <Accordion
            icon={<AppIcon name="bar-chart" className="h-3.5 w-3.5 text-accent" />}
            title={S.cost.monthlyTrend}
          >
            <MonthBars
              months={monthlyChartData.months.slice(-12)}
              currentMonthKey={hero.currentMonthKey}
              maxHeightClass="h-32"
              barWidthClass="flex-1"
              gapClass="gap-2"
              showLabels
            />
            <dl className="mt-3 space-y-1 text-xs">
              {monthlyChartData.months.map((month) => (
                <div key={month.month} className="flex justify-between gap-2">
                  <dt>{month.month}</dt>
                  <dd className="font-mono tabular-nums">
                    {formatRowCost(month.total_usd, month.unknown_cost_count)}
                    {!!month.unknown_cost_count && ` (${S.cost.unknownCostCount(month.unknown_cost_count)})`}
                  </dd>
                </div>
              ))}
            </dl>
          </Accordion>
        )}
      </div>
    </div>
  );
}
