import type { MapPaper, ResearchTopic } from '@/lib/api';
import { S } from '@/lib/strings';

export type PaperType = MapPaper['type'];
export interface MapMark {
  id: number;
  title: string;
  year: number | null;
  type: PaperType;
}
export interface MapColumn {
  /** 축에 쓰는 짧은 이름 */
  label: string;
  /** 툴팁과 스크린 리더가 쓰는 전체 이름 */
  name: string;
  has: (year: number | null) => boolean;
}
export interface ResearchMapModel {
  total: number;
  /** 같은 논문이라 세지 않은 건수 */
  copies: number;
  types: Record<PaperType, number>;
  columns: MapColumn[];
  rows: { name: string; marks: MapMark[] }[];
}

const MIN_YEARS = 8;
const MAX_YEARS = 15;
/** 사본의 판정이 갈리면 앞에 있는 유형을 고른다. */
const TYPE_ORDER: PaperType[] = ['review', 'conference', 'preprint', 'article'];

export function parseTopics(text: string): ResearchTopic[] {
  return text
    .split('\n')
    .map((line) => {
      const [name, ...words] = line.split(/[:：]/);
      return {
        name: name.trim(),
        keywords: words.join(':').split(',').map((word) => word.trim()).filter(Boolean),
      };
    })
    .filter((topic) => topic.name);
}

export function formatTopics(topics: ResearchTopic[]): string {
  return topics
    .map(({ name, keywords }) => (keywords.length > 0 ? `${name}: ${keywords.join(', ')}` : name))
    .join('\n');
}

/** 영어는 단어 첫머리부터, 한국어는 띄어쓰기를 무시하고 찾는다. */
function mentions(text: string, keyword: string): boolean {
  if (/[^\x20-\x7e]/.test(keyword)) {
    const compact = (value: string) => value.toLowerCase().replace(/[\s-]/g, '');
    return compact(text).includes(compact(keyword));
  }
  const words = keyword.split(/[\s-]+/).filter(Boolean).map((word) => word.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&'));
  return words.length > 0 && new RegExp(`(?<![a-z0-9])${words.join('[\\s-]*')}`, 'i').test(text);
}

/** DOI가 같으면 한 편이다. DOI가 없는 사본은 제목으로 붙인다. */
function groupCopies(papers: MapPaper[]): MapPaper[][] {
  const groups: MapPaper[][] = [];
  const byDoi = new Map<string, MapPaper[]>();
  const byTitle = new Map<string, MapPaper[]>();
  const titleKey = (paper: MapPaper) => {
    const key = paper.title.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
    // '--- Page 1 ---'처럼 제목을 못 읽은 논문끼리 합치지 않는다.
    return key.length >= 10 ? key : `id:${paper.id}`;
  };
  const doiKey = (paper: MapPaper) => paper.doi?.trim().toLowerCase();
  for (const paper of [...papers].sort((a, b) => Number(!doiKey(a)) - Number(!doiKey(b)))) {
    const doi = doiKey(paper);
    let group = doi ? byDoi.get(doi) : byTitle.get(titleKey(paper));
    if (!group) groups.push((group = []));
    group.push(paper);
    if (doi) byDoi.set(doi, group);
    if (!byTitle.has(titleKey(paper))) byTitle.set(titleKey(paper), group);
  }
  return groups;
}

/** 축은 올해에서 끝난다. 오래된 논문은 첫 칸에, 연도를 모르는 논문은 마지막 칸에 모은다. */
function buildColumns(years: (number | null)[], thisYear: number): MapColumn[] {
  const known = years.filter((year): year is number => year !== null);
  const last = Math.max(thisYear, ...known);
  const oldest = Math.min(last - MIN_YEARS + 1, ...known);
  const first = Math.max(oldest, last - MAX_YEARS + 1);
  const columns: MapColumn[] = Array.from({ length: last - first + 1 }, (_, i) => {
    const at = first + i;
    return { label: String(at), name: S.researchMap.yearName(at), has: (year) => year === at };
  });
  if (oldest < first) {
    columns[0] = {
      label: S.researchMap.older,
      name: S.researchMap.olderName(first),
      has: (year) => year !== null && year <= first,
    };
  }
  if (known.length < years.length) {
    columns.push({
      label: S.researchMap.unknownYear,
      name: S.researchMap.unknownYearName,
      has: (year) => year === null,
    });
  }
  return columns;
}

export function buildResearchMap(
  topics: ResearchTopic[],
  papers: MapPaper[],
  now = new Date()
): ResearchMapModel | null {
  if (papers.length === 0) return null;
  const thisYear = now.getFullYear();

  const items = groupCopies(papers).map((copies) => {
    // 표식을 누르면 가장 최근 사본을 연다.
    const latest = copies.reduce((a, b) => (b.id > a.id ? b : a));
    const year = copies.map((paper) => paper.year).find((y) => y && y > 1800 && y <= thisYear + 1) ?? null;
    const mark: MapMark = {
      id: latest.id,
      title: latest.title,
      year,
      type: TYPE_ORDER.find((type) => copies.some((paper) => paper.type === type)) ?? 'article',
    };
    return { mark, text: copies.flatMap((paper) => [paper.title, ...paper.key_topics]).join('\n') };
  });

  const rows = topics.map(({ name, keywords }) => ({
    name,
    marks: items
      .filter(({ text }) => [name, ...keywords].some((word) => mentions(text, word)))
      .map(({ mark }) => mark),
  }));
  const matched = new Set(rows.flatMap((row) => row.marks.map((mark) => mark.id)));
  const rest = items.map(({ mark }) => mark).filter((mark) => !matched.has(mark.id));
  rows.sort((a, b) => b.marks.length - a.marks.length);
  if (rest.length > 0) rows.push({ name: S.researchMap.other, marks: rest });

  const types: Record<PaperType, number> = { article: 0, review: 0, conference: 0, preprint: 0 };
  for (const { mark } of items) types[mark.type] += 1;

  return {
    total: items.length,
    copies: papers.length - items.length,
    types,
    columns: buildColumns(items.map(({ mark }) => mark.year), thisYear),
    rows,
  };
}
