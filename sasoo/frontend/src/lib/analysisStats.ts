import type { Paper } from '@/lib/api';
import { DOMAIN_LABELS } from '@/lib/workbenchSummaries';

export interface StatsColumn {
  /** 축에 쓰는 짧은 이름 */
  label: string;
  /** 툴팁과 스크린 리더가 쓰는 전체 이름 */
  name: string;
  /** 이 칸에 든 논문의 분야. 논문 한 편이 원소 하나다. */
  domains: string[];
}

export interface AnalysisStats {
  total: number;
  thisMonth: number;
  unknownYear: number;
  fields: { domain: string; label: string; count: number }[];
  months: StatsColumn[];
  years: StatsColumn[];
}

const COLUMNS = 12;

/** 분석을 마친 적이 있는 논문만 센다. 월은 비용 카드와 같은 UTC 기준이다. */
export function buildAnalysisStats(papers: Paper[], now = new Date()): AnalysisStats | null {
  const analyzed = papers.filter((p) => p.analyzed_at);
  if (analyzed.length === 0) return null;

  const domainsOf = (match: (p: Paper) => boolean) => analyzed.filter(match).map((p) => p.domain);

  const months = Array.from({ length: COLUMNS }, (_, i) => {
    const date = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - (COLUMNS - 1 - i), 1));
    const key = date.toISOString().slice(0, 7);
    const month = date.getUTCMonth() + 1;
    return {
      label: String(month),
      name: `${date.getUTCFullYear()}년 ${month}월`,
      domains: domainsOf((p) => p.analyzed_at!.startsWith(key)),
    };
  });

  // 마지막 칸은 올해, 첫 칸은 그보다 오래된 논문이 있으면 '이전'으로 묶는다.
  const lastYear = Math.max(now.getUTCFullYear(), ...analyzed.map((p) => p.year ?? 0));
  const firstYear = lastYear - (COLUMNS - 1);
  const hasOlder = analyzed.some((p) => p.year && p.year < firstYear);
  const years = Array.from({ length: COLUMNS }, (_, i) => {
    const year = firstYear + i;
    return i === 0 && hasOlder
      ? { label: '이전', name: `${year}년 이전`, domains: domainsOf((p) => !!p.year && p.year <= year) }
      : { label: `'${String(year).slice(2)}`, name: `${year}년`, domains: domainsOf((p) => p.year === year) };
  });

  const counts = new Map<string, number>();
  for (const { domain } of analyzed) counts.set(domain, (counts.get(domain) ?? 0) + 1);

  return {
    total: analyzed.length,
    thisMonth: months[COLUMNS - 1].domains.length,
    unknownYear: analyzed.filter((p) => !p.year).length,
    fields: [...counts]
      .map(([domain, count]) => ({ domain, label: DOMAIN_LABELS[domain] || domain || '—', count }))
      .sort((a, b) => b.count - a.count),
    months,
    years,
  };
}
