import { expect, it } from 'vitest';
import type { Paper } from '@/lib/api';
import { buildAnalysisStats } from './analysisStats';

const NOW = new Date('2026-12-27T00:00:00Z');
const paper = (analyzed_at: string | null, year: number | null, domain = 'optics') =>
  ({ analyzed_at, year, domain }) as Paper;
const filled = (columns: { name: string; domains: string[] }[]) =>
  columns.filter((c) => c.domains.length > 0).map((c) => [c.name, c.domains.length]);

it('returns null until a paper has been analyzed', () => {
  expect(buildAnalysisStats([], NOW)).toBeNull();
  expect(buildAnalysisStats([paper(null, 2026)], NOW)).toBeNull();
});

it('counts analyzed papers by field, month and publication year', () => {
  const stats = buildAnalysisStats([
    paper('2026-12-01 00:10:00', 2026, 'ai_ml'),
    paper('2026-11-30 23:50:00', 2025),
    paper('2026-01-05 09:00:00', 2015),
    paper('2025-12-31 09:00:00', 2003),
    paper('2026-01-06 09:00:00', null),
    paper(null, 2026, 'bio'),
  ], NOW)!;

  expect(stats).toMatchObject({ total: 5, thisMonth: 1, unknownYear: 1 });
  expect(stats.fields).toEqual([
    { domain: 'optics', label: '광학', count: 4 },
    { domain: 'ai_ml', label: 'AI·머신러닝', count: 1 },
  ]);
  // 2025년 12월은 최근 12개월 밖이라 총계에만 들어간다.
  expect(filled(stats.months)).toEqual([['2026년 1월', 2], ['2026년 11월', 1], ['2026년 12월', 1]]);
  expect(filled(stats.years)).toEqual([['2015년 이전', 2], ['2025년', 1], ['2026년', 1]]);
  expect(stats.months).toHaveLength(12);
  expect(stats.years).toHaveLength(12);
});

it('keeps the oldest column a single year when nothing is older, and makes room for a future year', () => {
  expect(filled(buildAnalysisStats([paper('2026-12-01', 2015)], NOW)!.years)).toEqual([['2015년', 1]]);
  expect(filled(buildAnalysisStats([paper('2026-12-01', 2027)], NOW)!.years)).toEqual([['2027년', 1]]);
});
