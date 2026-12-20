import type { CostSummary } from './api';

function prevMonthKey(month: string): string {
  const [y, m] = month.split('-').map(Number);
  if (!y || !m) return '';
  return m === 1 ? `${y - 1}-12` : `${y}-${String(m - 1).padStart(2, '0')}`;
}

export function monthChangePercent(data: CostSummary): number | null {
  const current = data.current_month;
  const previous = data.monthly_costs?.find((entry) => entry.month === prevMonthKey(current.month));
  if (current.cost_usd == null || previous?.total_usd == null || previous.total_usd <= 0
    || current.unknown_cost_count || previous.unknown_cost_count) return null;
  return ((current.cost_usd - previous.total_usd) / previous.total_usd) * 100;
}
