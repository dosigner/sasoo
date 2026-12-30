import { monthChangePercent } from '@/lib/costSummary';
import { useState, useEffect, useMemo, useCallback, useId } from 'react';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import { getCostSummary, type CostPeriod, type CostSummary } from '@/lib/api';
import { downloadBlob } from '@/lib/download';
import { S } from '@/lib/strings';
import '@/styles/pages-editorial.css';

// ---------------------------------------------------------------------------
// Local strings — CostDashboard C1 재구성 및 Axis 16:B 정직 표기용 문자열.
// strings.ts는 범위 외이므로 여기 로컬로 유지한다.
// ---------------------------------------------------------------------------

const L = {
  subtitleThisMonth: '이번 달 · 논문 ',
  subtitlePapersMid: '편 · 편당 평균 ',
  deltaDown: (pct: number) => `▼ ${pct}% 지난달보다 적게`,
  deltaUp: (pct: number) => `▲ ${pct}% 지난달보다 많이`,
  deltaFlat: '지난달과 동일',
  unknownLabel: '미확인',
  reviewQueueWaiting: '표 검증 대기',
  reviewQueueLegacyWaiting: '기존 표 검증 대기',
  tableExtractionUnsupported: '자동 표 추출 미지원',
  callsSuffix: '회',
  itemsSuffix: '건',
  exportCsv: 'CSV 저장',
  copyTable: '복사',
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function formatCurrency(amount: number | null): string {
  return amount === null ? L.unknownLabel : `$${amount.toFixed(2)}`;
}

function formatTokens(n: number | null): string {
  if (n === null) return L.unknownLabel;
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
  return amount && amount > 0
    ? `${L.unknownLabel} (확인된 금액 ${formatCurrency(amount)})`
    : L.unknownLabel;
}

function escapeCsvCell(value: string): string {
  const safe = value.replace(/"/g, '""');
  return safe.includes(',') || safe.includes('"') || safe.includes('\n') ? `"${safe}"` : safe;
}

type MonthlyCost = CostSummary['monthly_costs'][number];

// ---------------------------------------------------------------------------
// Sparkbar — 6개월/12개월 요약 막대. 키보드 포커스 및 클릭 토글로 툴팁 접근 가능.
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
  const tooltipPrefix = useId();
  const [activeMonth, setActiveMonth] = useState<string | null>(null);
  const maxCost = Math.max(...months.map((m) => m.total_usd ?? 0), 0.01);

  return (
    <div
      className={`flex items-end ${gapClass} ${maxHeightClass}`}
      onKeyDown={(event) => {
        if (event.key === 'Escape' && activeMonth !== null) {
          setActiveMonth(null);
        }
      }}
    >
      {months.map((month) => {
        const isCurrent = month.month === currentMonthKey;
        const isActive = activeMonth === month.month;
        const monthText = S.cost.monthLabel(month.month.slice(5));
        const costText = formatRowCost(month.total_usd, month.unknown_cost_count);
        const paperText = S.cost.paperCount(month.papers_analyzed);
        const tooltipId = `${tooltipPrefix}-${month.month}`;

        return (
          <div
            key={month.month}
            className={`group relative flex h-full flex-col items-center justify-end ${
              showLabels ? 'flex-1' : barWidthClass
            }`}
          >
            <button
              type="button"
              aria-label={`${monthText} ${costText}, ${paperText}`}
              aria-describedby={tooltipId}
              aria-expanded={isActive}
              onClick={() => setActiveMonth((prev) => (prev === month.month ? null : month.month))}
              onBlur={() => setActiveMonth((prev) => (prev === month.month ? null : prev))}
              className="flex h-full w-full flex-col items-center justify-end rounded-control focus-visible:outline-2 focus-visible:outline-accent"
            >
              <span className="flex w-full flex-1 flex-col-reverse items-stretch">
                <span
                  className={`block w-full rounded-t transition-colors ${
                    isCurrent
                      ? 'bg-accent group-hover:bg-accent-hover group-focus-within:bg-accent-hover'
                      : 'bg-fg-muted/30 group-hover:bg-fg-muted/50 group-focus-within:bg-fg-muted/50'
                  }`}
                  style={{ height: `${getBarHeight(month.unknown_cost_count ? 0 : month.total_usd ?? 0, maxCost)}%` }}
                />
              </span>
              {showLabels && (
                <span className="mt-1 text-2xs text-fg-muted tabular-nums">
                  {monthText}
                </span>
              )}
            </button>

            {/* Keyboard + hover accessible tooltip */}
            <div
              id={tooltipId}
              role="tooltip"
              data-month-tooltip={month.month}
              className={`pointer-events-none absolute bottom-full left-1/2 z-10 mb-1.5 -translate-x-1/2 ${
                isActive ? 'block' : 'hidden group-hover:block group-focus-within:block'
              }`}
            >
              <div className="whitespace-nowrap rounded-control border border-border bg-surface px-2.5 py-1.5 shadow-md">
                <div className="text-2xs font-medium text-fg-muted tabular-nums">
                  {monthText}
                </div>
                <div className="font-mono text-2xs text-fg tabular-nums">
                  {costText}
                </div>
                <div className="text-2xs text-fg-muted tabular-nums">
                  {paperText}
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
      <summary className="flex cursor-pointer list-none items-center justify-between gap-2 rounded-control focus-visible:outline-2 focus-visible:outline-accent [&::-webkit-details-marker]:hidden">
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
  /** Rust P1-8 환경에서는 자동 PDF 표 추출이 꺼져 있다. 명시하지 않으면 백엔드 메타로 판별한다. */
  supportsTableExtraction?: boolean;
}

export default function CostDashboard({
  refreshKey,
  enablePeriodFilter,
  supportsTableExtraction,
}: CostDashboardProps) {
  const [period, setPeriod] = useState<CostPeriod>();
  const [from, setFrom] = useState('');
  const [to, setTo] = useState('');
  return (
    <div>
      {enablePeriodFilter && (
        <form
          className="flex flex-wrap items-end gap-3 border-b border-border/50 px-4 py-3 text-xs"
          onSubmit={(event) => {
            event.preventDefault();
            if (from && to && from <= to) setPeriod({ from, to });
          }}
        >
          <label className="flex flex-col gap-1 text-fg-muted">
            <span>시작 월 (UTC)</span>
            <input
              type="month"
              required
              className="input h-9 py-0 tabular-nums"
              value={from}
              max={to || undefined}
              onChange={(event) => setFrom(event.target.value)}
            />
          </label>
          <label className="flex flex-col gap-1 text-fg-muted">
            <span>종료 월 (UTC)</span>
            <input
              type="month"
              required
              className="input h-9 py-0 tabular-nums"
              value={to}
              min={from || undefined}
              onChange={(event) => setTo(event.target.value)}
            />
          </label>
          <button type="submit" className="btn-primary h-9 px-3.5 text-xs">조회</button>
          <button
            type="button"
            className="btn-ghost h-9 px-3 text-xs"
            onClick={() => {
              setFrom('');
              setTo('');
              setPeriod(undefined);
            }}
          >
            전체 기간
          </button>
        </form>
      )}
      <CostResults
        key={period ? period.from + period.to : 'all'}
        period={period}
        refreshKey={refreshKey}
        enablePeriodFilter={enablePeriodFilter}
        supportsTableExtraction={supportsTableExtraction}
      />
    </div>
  );
}

function CostResults({
  refreshKey,
  period,
  enablePeriodFilter,
  supportsTableExtraction,
}: {
  refreshKey?: number;
  period?: CostPeriod;
  enablePeriodFilter?: boolean;
  supportsTableExtraction?: boolean;
}) {
  const [costData, setCostData] = useState<CostSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [modelTableScrollNode, setModelTableScrollNode] = useState<HTMLDivElement | null>(null);
  const [tableScrollFade, setTableScrollFade] = useState({ left: false, right: false });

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

  const updateModelTableScroll = useCallback(() => {
    const node = modelTableScrollNode;
    if (!node) {
      setTableScrollFade((prev) => (prev.left || prev.right ? { left: false, right: false } : prev));
      return;
    }
    const left = node.scrollLeft > 1;
    const right = node.scrollLeft + node.clientWidth < node.scrollWidth - 1;
    setTableScrollFade((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
  }, [modelTableScrollNode]);

  useEffect(() => {
    updateModelTableScroll();
    if (!modelTableScrollNode) return;
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(updateModelTableScroll) : null;
    observer?.observe(modelTableScrollNode);
    window.addEventListener('resize', updateModelTableScroll);
    return () => {
      observer?.disconnect();
      window.removeEventListener('resize', updateModelTableScroll);
    };
  }, [modelTableScrollNode, costData, updateModelTableScroll]);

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

  const buildModelTableMarkdown = useCallback(() => {
    if (!costData) return '';
    const unknownTotalCount = costData.totals.unknown_cost_count ?? 0;
    const totalCalls = costData.by_model.reduce((s, m) => s + m.calls, 0);
    const lines = [
      `| ${S.cost.modelName} | ${S.cost.calls} | ${S.cost.tokensIn} | ${S.cost.tokensOut} | ${S.cost.cost} |`,
      '| --- | ---: | ---: | ---: | ---: |',
      ...costData.by_model.map((m) => {
        const name = m.provider ? `${m.model} (${m.provider})` : m.model;
        const tIn = formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_in);
        const tOut = formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_out);
        const rowCost = formatRowCost(m.cost_usd, m.unknown_cost_count);
        return `| ${name} | ${m.calls} | ${tIn} | ${tOut} | ${rowCost} |`;
      }),
      `| 합계 | ${totalCalls} | ${formatTokens(costData.totals.total_tokens_in)} | ${formatTokens(costData.totals.total_tokens_out)} | ${unknownTotalCount > 0 ? L.unknownLabel : formatCurrency(costData.totals.total_cost_usd)} |`,
    ];
    return lines.join('\n');
  }, [costData]);

  const handleExportModelCsv = useCallback(() => {
    if (!costData) return;
    if (typeof URL === 'undefined' || typeof URL.createObjectURL !== 'function') return;
    const unknownTotalCount = costData.totals.unknown_cost_count ?? 0;
    const totalCalls = costData.by_model.reduce((s, m) => s + m.calls, 0);
    const rows: string[][] = [
      [S.cost.modelName, '공급사', S.cost.calls, S.cost.tokensIn, S.cost.tokensOut, S.cost.cost],
      ...costData.by_model.map((m) => [
        m.model,
        m.provider ?? '',
        String(m.calls),
        formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_in),
        formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_out),
        formatRowCost(m.cost_usd, m.unknown_cost_count),
      ]),
      [
        '합계',
        '',
        String(totalCalls),
        formatTokens(costData.totals.total_tokens_in),
        formatTokens(costData.totals.total_tokens_out),
        unknownTotalCount > 0 ? L.unknownLabel : formatCurrency(costData.totals.total_cost_usd),
      ],
    ];
    const csv = '\uFEFF' + rows.map((row) => row.map(escapeCsvCell).join(',')).join('\n');
    const filename = period
      ? `sasoo-cost-by-model-${period.from}-${period.to}.csv`
      : 'sasoo-cost-by-model.csv';
    downloadBlob(filename, new Blob([csv], { type: 'text/csv;charset=utf-8;' }));
  }, [costData, period]);

  if (loading) {
    return (
      <div className="divide-y divide-border/50 animate-pulse">
        <div className="p-4">
          <div className="mb-3 h-3 w-20 rounded-control bg-border" />
          <div className="mb-2 h-9 w-32 rounded-control bg-border" />
          <div className="h-3 w-48 rounded-control bg-border" />
        </div>
        {[1, 2, 3].map((i) => (
          <div key={i} className="px-4 py-3">
            <div className="h-4 w-32 rounded-control bg-border/60" />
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
        <p className="text-sm font-medium text-fg-secondary">{S.cost.noData}</p>
        <p className="mt-1 max-w-xs text-xs text-fg-muted">{S.cost.noDataDesc}</p>
      </div>
    );
  }

  const totalPhaseCalls = Object.values(costData.efficiency?.phase_call_counts ?? {}).reduce(
    (sum, n) => sum + n,
    0
  );
  const cachedSavings = costData.efficiency?.estimated_cached_cost_usd_saved ?? 0;

  // Honest Rust P1-8: Rust backend sets cost_basis ('recorded_cost_or_dispatch_rate_estimate')
  // and enablePeriodFilter=true while native PDF table extraction is disabled (extract_tables: false).
  const isRustNativeBackend =
    costData.cost_basis === 'recorded_cost_or_dispatch_rate_estimate' || enablePeriodFilter === true;
  const tableExtractionSupported = supportsTableExtraction ?? !isRustNativeBackend;

  return (
    <div className="divide-y divide-border/50">
      {/* Hero line: this month's cost + MoM delta + 6-month sparkbar */}
      <div className="p-4">
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <div className="text-xs text-fg-muted tabular-nums">
              {period ? `${period.from} ~ ${period.to} (UTC)` : S.cost.thisMonth}
            </div>
            <div className="mt-1 flex flex-wrap items-baseline gap-2">
              <span className="font-mono text-3xl font-semibold text-fg tabular-nums">
                {unknownThisMonth > 0 ? L.unknownLabel : formatCurrency(hero.currentCost)}
              </span>
              {hero.deltaKind === 'down' && (
                <span className="font-mono text-xs text-success-fg tabular-nums">
                  {L.deltaDown(hero.deltaPctAbs)}
                </span>
              )}
              {hero.deltaKind === 'up' && (
                <span className="font-mono text-xs text-fg-muted tabular-nums">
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
                {unknownThisMonth > 0 ? L.unknownLabel : formatCurrency(hero.avgThisMonth)}
              </span>
            </div>
            {cachedSavings > 0 && (
              <div className="mt-1 text-xs text-fg-muted">
                {S.cost.cacheSavings}{' '}
                <span className="font-mono text-fg-secondary tabular-nums">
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
        <p className="px-4 py-2.5 text-xs text-fg-muted">
          기록된 비용과 요청 시점의 단가로 추정한 금액을 합산했어요. 실제 청구액과 다를 수 있어요.
        </p>
      )}

      {/* Savings & verification — flat hairline row (no nested rounded-surface box) */}
      {costData.efficiency ? (
        <div className="flex flex-wrap items-center gap-x-1.5 gap-y-1 bg-bg/40 px-4 py-3 text-xs text-fg-secondary">
          <span>{S.cost.cacheSavings}</span>
          <span className="font-mono text-fg tabular-nums">
            {formatCurrency(costData.efficiency.estimated_cached_cost_usd_saved)}
          </span>
          <span className="text-fg-muted" aria-hidden="true">·</span>
          <span>{S.cost.phaseCalls}</span>
          <span className="font-mono text-fg tabular-nums">
            {totalPhaseCalls}
            {L.callsSuffix}
          </span>
          <span className="text-fg-muted" aria-hidden="true">·</span>
          {tableExtractionSupported ? (
            <>
              <span>{L.reviewQueueWaiting}</span>
              <span className="font-mono text-fg tabular-nums">
                {costData.efficiency.review_required_tables}
                {L.itemsSuffix}
              </span>
            </>
          ) : costData.efficiency.review_required_tables > 0 ? (
            <>
              <span>{L.reviewQueueLegacyWaiting}</span>
              <span className="font-mono text-fg tabular-nums">
                {costData.efficiency.review_required_tables}
                {L.itemsSuffix}
              </span>
            </>
          ) : (
            <span className="text-fg-muted">{L.tableExtractionUnsupported}</span>
          )}
        </div>
      ) : (
        <p className="px-4 py-3 text-xs text-fg-muted">
          현재 실행 환경에서는 단계별 호출과 캐시 절감량을 집계하지 않아요.
        </p>
      )}

      {/* Accordions — flat hairline-divided sections inside parent surface (no redundant nested border) */}
      {costData.by_model && costData.by_model.length > 0 && (
        <Accordion
          icon={<AppIcon name="cpu" className="h-3.5 w-3.5 text-accent" />}
          title={S.cost.modelBreakdown}
        >
          <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
            <span className="text-2xs text-fg-muted tabular-nums">
              {costData.by_model.length}개 모델
            </span>
            <div className="flex items-center gap-1.5">
              <CopyButton
                text={buildModelTableMarkdown}
                label="모델별 사용량 표 복사"
                textLabel={L.copyTable}
                size="sm"
              />
              <button
                type="button"
                onClick={handleExportModelCsv}
                data-export-cost-csv
                className="inline-flex h-7 items-center gap-1.5 rounded-control bg-accent px-2.5 text-2xs font-medium accent-solid-fg transition-colors hover:bg-accent-hover focus-visible:outline-2 focus-visible:outline-accent"
              >
                <AppIcon name="download" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{L.exportCsv}</span>
              </button>
            </div>
          </div>

          <div
            className="editorial-table-scroll editorial-table-scroll--embedded editorial-table-scroll--capped"
            data-table-scroll="cost-models"
            data-scroll-left={tableScrollFade.left ? 'true' : 'false'}
            data-scroll-right={tableScrollFade.right ? 'true' : 'false'}
          >
            <div
              ref={setModelTableScrollNode}
              onScroll={updateModelTableScroll}
              className="editorial-table-scroll-inner"
            >
              <table className="editorial-cost-table">
                <thead>
                  <tr>
                    <th scope="col" className="text-left">{S.cost.modelName}</th>
                    <th scope="col" className="text-right">{S.cost.calls}</th>
                    <th scope="col" className="text-right">{S.cost.tokensIn}</th>
                    <th scope="col" className="text-right">{S.cost.tokensOut}</th>
                    <th scope="col" className="text-right">{S.cost.cost}</th>
                  </tr>
                </thead>
                <tbody>
                  {costData.by_model.map((m) => (
                    <tr key={JSON.stringify([m.provider, m.model])}>
                      <td className="text-fg-secondary">
                        <span className="font-medium text-fg">{m.model}</span>
                        {m.provider && <span className="block text-2xs text-fg-muted">{m.provider}</span>}
                      </td>
                      <td className="text-right font-mono text-fg-muted tabular-nums">{m.calls}</td>
                      <td className="text-right font-mono text-fg-muted tabular-nums">
                        {formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_in)}
                      </td>
                      <td className="text-right font-mono text-fg-muted tabular-nums">
                        {formatTokens((m.unknown_token_count ?? m.unknown_cost_count) ? null : m.tokens_out)}
                      </td>
                      <td className="text-right font-mono font-semibold text-fg tabular-nums">
                        {formatRowCost(m.cost_usd, m.unknown_cost_count)}
                        {(m.unknown_cost_count ?? 0) > 0 && (
                          <span className="block font-sans text-2xs font-normal text-warning-fg">
                            {S.cost.unknownCostCount(m.unknown_cost_count ?? 0)}
                          </span>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
                <tfoot>
                  <tr>
                    <td className="font-semibold text-fg-secondary">합계</td>
                    <td className="text-right font-mono font-semibold text-fg-secondary tabular-nums">
                      {costData.by_model.reduce((s, m) => s + m.calls, 0)}
                    </td>
                    <td className="text-right font-mono font-semibold text-fg-secondary tabular-nums">
                      {formatTokens(costData.totals.total_tokens_in)}
                    </td>
                    <td className="text-right font-mono font-semibold text-fg-secondary tabular-nums">
                      {formatTokens(costData.totals.total_tokens_out)}
                    </td>
                    <td className="text-right font-mono font-semibold text-fg tabular-nums">
                      {unknownTotal > 0 ? L.unknownLabel : formatCurrency(costData.totals.total_cost_usd)}
                      {unknownTotal > 0 && (
                        <span className="block font-sans text-2xs font-normal text-warning-fg">
                          {S.cost.unknownCostCount(unknownTotal)}
                        </span>
                      )}
                    </td>
                  </tr>
                </tfoot>
              </table>
            </div>
          </div>
        </Accordion>
      )}

      {costData.per_paper_costs.length > 0 && (
        <Accordion
          icon={<AppIcon name="document" className="h-3.5 w-3.5 text-accent" />}
          title={S.cost.perPaperCost}
        >
          <div className="divide-y divide-border/50">
            {costData.per_paper_costs.map((paper) => (
              <div
                key={paper.paper_id}
                className="py-2.5 first:pt-0 last:pb-0"
              >
                <div className="mb-1.5 flex items-center justify-between gap-2 text-xs">
                  <span className="min-w-0 flex-1 truncate font-medium text-fg-secondary">
                    {paper.title}
                  </span>
                  <span className="shrink-0 font-mono font-semibold text-fg tabular-nums">
                    {formatRowCost(paper.total_usd, paper.unknown_cost_count)}
                  </span>
                  {(paper.unknown_cost_count ?? 0) > 0 && (
                    <span className="shrink-0 text-xs text-warning-fg">
                      {S.cost.unknownCostCount(paper.unknown_cost_count ?? 0)}
                    </span>
                  )}
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {!paper.unknown_cost_count && Object.entries(paper.phases).map(([phase, cost]) => (
                    <span
                      key={phase}
                      className="rounded-control bg-surface-hover px-2 py-0.5 text-2xs text-fg-secondary tabular-nums"
                    >
                      {phase}: {formatCurrency(cost)}
                    </span>
                  ))}
                  <span className="rounded-control bg-surface-hover px-2 py-0.5 text-2xs text-fg-secondary tabular-nums">
                    {formatTokens((paper.unknown_token_count ?? paper.unknown_cost_count) ? null : paper.tokens_in + paper.tokens_out)} 토큰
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
          <dl className="mt-3 divide-y divide-border/40 text-xs">
            {monthlyChartData.months.map((month) => (
              <div key={month.month} className="flex justify-between gap-2 py-1.5">
                <dt className="font-mono text-fg-muted tabular-nums">{month.month}</dt>
                <dd className="font-mono text-fg-secondary tabular-nums">
                  {formatRowCost(month.total_usd, month.unknown_cost_count)}
                  {!!month.unknown_cost_count && ` (${S.cost.unknownCostCount(month.unknown_cost_count)})`}
                </dd>
              </div>
            ))}
          </dl>
        </Accordion>
      )}
    </div>
  );
}
