import { describe, expect, it } from 'vitest';
import type { MapPaper } from '@/lib/api';
import { S } from '@/lib/strings';
import { buildResearchMap, formatTopics, parseTopics } from './researchMap';

const now = new Date('2026-12-27T00:00:00Z');
let nextId = 100;
const paper = (over: Partial<MapPaper>): MapPaper => ({
  id: nextId--, title: `Untitled study ${nextId}`, doi: null, year: 2025, type: 'article', key_topics: [], ...over,
});
const build = (topics: string, papers: MapPaper[]) => buildResearchMap(parseTopics(topics), papers, now)!;
const counts = (map: ReturnType<typeof build>) => map.rows.map(({ name, marks }) => [name, marks.length]);

describe('buildResearchMap', () => {
  it('counts copies of one paper once and opens the newest copy', () => {
    const map = build('광학: diffractive', [
      paper({ id: 9, title: 'Fourier-space Diffractive Network:', year: null }),
      paper({ id: 8, title: 'Fourier-space diffractive network', doi: '10.1/A', type: 'preprint', year: 2019 }),
      paper({ id: 7, title: '잘못 읽은 제목입니다 하나', doi: '10.1/a' }),
      paper({ id: 6, title: '--- Page 1 ---' }),
      paper({ id: 5, title: '--- Page 1 ---' }),
    ]);
    expect([map.total, map.copies]).toEqual([3, 2]);
    expect(map.rows[0].marks).toEqual([
      { id: 9, title: 'Fourier-space Diffractive Network:', year: 2019, type: 'preprint' },
    ]);
    expect(map.types).toEqual({ article: 2, review: 0, conference: 0, preprint: 1 });
  });

  it('puts a paper in every matching row, keeps empty rows and collects the rest', () => {
    const map = build('빈 주제\n광통신: free space, 자유공간\n난류: turbulence\n로봇: VLA', [
      paper({ title: 'Free-space links in Turbulence' }),
      paper({ key_topics: ['자유 공간 광통신'] }),
      paper({ title: 'Interval scheduling' }),
    ]);
    expect(counts(map)).toEqual([['광통신', 2], ['난류', 1], ['빈 주제', 0], ['로봇', 0], [S.researchMap.other, 1]]);
    expect(map.total).toBe(3);
  });

  it('ends at this year, folds old papers and separates unknown or impossible years', () => {
    const labels = (years: (number | null)[]) =>
      build('', years.map((year) => paper({ year }))).columns.map(({ label }) => label);
    expect(labels([2025])).toEqual(['2019', '2020', '2021', '2022', '2023', '2024', '2025', '2026']);
    const wide = labels([1998, 2024, null]);
    expect([wide.length, wide[0], wide[1], wide.at(-1)]).toEqual([16, '이전', '2013', '미상']);
    expect(labels([3025]).at(-1)).toBe('미상');

    const map = build('', [paper({ year: 1998 }), paper({ year: 2012 }), paper({ year: 2013 })]);
    const perColumn = map.columns.map(({ has }) => map.rows[0].marks.filter(({ year }) => has(year)).length);
    expect(perColumn.slice(0, 3)).toEqual([2, 1, 0]);
  });

  it('has nothing to show without analyzed papers', () => {
    expect(buildResearchMap([], [], now)).toBeNull();
  });
});

it('reads one topic per line and writes the same text back', () => {
  const topics = parseTopics(' 회절 신경망/광 컴퓨팅： D2NN , optical (computing),\n\n메타표면\n: 이름 없음');
  expect(topics).toEqual([
    { name: '회절 신경망/광 컴퓨팅', keywords: ['D2NN', 'optical (computing)'] },
    { name: '메타표면', keywords: [] },
  ]);
  expect(parseTopics(formatTopics(topics))).toEqual(topics);
});
