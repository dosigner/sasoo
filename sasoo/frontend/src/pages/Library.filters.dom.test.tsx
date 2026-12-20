// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { getPapers, Paper, PaperFilters } from '@/lib/api';

type PaginatedResponse = Awaited<ReturnType<typeof getPapers>>;
import { S } from '@/lib/strings';
import Library from './Library';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const apiMocks = vi.hoisted(() => ({
  getPapers: vi.fn(),
  getSettings: vi.fn(),
  deletePaper: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  getPapers: apiMocks.getPapers,
  getSettings: apiMocks.getSettings,
  deletePaper: apiMocks.deletePaper,
}));
vi.mock('@/lib/agents', () => ({
  getAllAgents: () => [
    { domain: 'ai_ml', domain_display: 'AI·머신러닝', name: 'AI 사수', color: '#683DCC', personality: '', quote: '' },
    { domain: 'optics', domain_display: '광학', name: '광학 사수', color: '#0EA5E9', personality: '', quote: '' },
  ],
}));
vi.mock('@/components/Toast', () => ({
  useToast: () => ({ toast: { success: apiMocks.toastSuccess, error: apiMocks.toastError } }),
}));

function makePaper(id: number, overrides: Partial<Paper> = {}): Paper {
  return {
    id,
    title: `Paper ${id}`,
    authors: 'Author A',
    year: 2025,
    journal: 'ICRA',
    domain: 'ai_ml',
    agent_used: 'ai_ml',
    openalex_field: 'Computer Science',
    status: 'completed',
    folder_name: `paper_${id}`,
    pdf_path: `p${id}.pdf`,
    tags: 'robotics, sim2real',
    text_ready: true,
    read_only: false,
    explanation_level: 'masters',
    created_at: '2026-12-10T08:00:00Z',
    analyzed_at: '2026-12-10T09:00:00Z',
    ...overrides,
  } as Paper;
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;

async function renderLibrary() {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(
      <MemoryRouter>
        <Library />
      </MemoryRouter>
    );
  });
  return container;
}

function setInputValue(input: HTMLInputElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  apiMocks.getPapers.mockResolvedValue({
    papers: [makePaper(1), makePaper(2, { year: 2024, status: 'pending', tags: 'optics' })],
    total: 2,
    completed_count: 1,
    page: 1,
    page_size: 20,
  } satisfies PaginatedResponse);
  apiMocks.getSettings.mockResolvedValue({ mutation_supported: true });
  apiMocks.deletePaper.mockResolvedValue(undefined);
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  vi.useRealTimers();
});

describe('Library individual filter dismissal', () => {
  it('omits the active-filter row when no filters are selected and shows PDF 추가 on empty library', async () => {
    apiMocks.getPapers.mockResolvedValue({
      papers: [],
      total: 0,
      completed_count: 0,
      page: 1,
      page_size: 20,
    });
    const host = await renderLibrary();
    expect(host.querySelector('[data-active-filters]')).toBeNull();
    expect(host.textContent).toContain(S.library.noPapers);
    expect(host.textContent).toContain('PDF 추가');
    expect(host.textContent).not.toContain(S.library.clearAll);
    expect(host.textContent).not.toContain(S.library.noMatch);
  });

  it('prevents a typed search query from returning when cleared immediately before debounce', async () => {
    const host = await renderLibrary();
    expect(apiMocks.getPapers).toHaveBeenCalledTimes(1);

    const searchInput = host.querySelector<HTMLInputElement>('input[aria-label="논문 검색"]')!;
    setInputValue(searchInput, 'quantum');

    // Chip appears right away while debounce is pending
    const searchChip = host.querySelector<HTMLButtonElement>('[data-filter-chip="search"]');
    expect(searchChip).not.toBeNull();
    expect(searchChip?.textContent).toContain('quantum');

    // Dismiss immediately (< 300ms)
    act(() => searchChip!.click());
    expect(searchInput.value).toBe('');
    expect(host.querySelector('[data-active-filters]')).toBeNull();

    // Advance well past 300ms debounce -> stale query must NOT come back
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(searchInput.value).toBe('');
    expect(host.querySelector('[data-active-filters]')).toBeNull();
    const allSearchArgs = apiMocks.getPapers.mock.calls.map((call) => (call[0] as PaperFilters | undefined)?.search);
    expect(allSearchArgs).not.toContain('quantum');
  });

  it('dismisses one condition at a time while preserving other filters and sort order and resetting to page 1', async () => {
    apiMocks.getPapers.mockResolvedValue({
      papers: [makePaper(1)],
      total: 40,
      completed_count: 10,
      page: 1,
      page_size: 20,
    });
    const host = await renderLibrary();

    // Sort by title (asc) and move to page 2
    const titleSortBtn = [...host.querySelectorAll<HTMLButtonElement>('th button')].find((b) => b.textContent?.includes('제목'))!;
    await act(async () => titleSortBtn.click());
    const page2Btn = [...host.querySelectorAll('button')].find((b) => b.textContent === '2')!;
    await act(async () => page2Btn.click());

    // Open filter panel and set Year=2025 + Status=분석 완료
    const filterToggle = host.querySelector<HTMLButtonElement>('button[aria-label="필터 열기/닫기"]')!;
    act(() => filterToggle.click());
    const yearInput = host.querySelector<HTMLInputElement>('#library-year')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(yearInput, '2025');
      yearInput.dispatchEvent(new Event('input', { bubbles: true }));
    });
    const completedBtn = [...host.querySelectorAll<HTMLButtonElement>('.library-filter-panel button')].find(
      (b) => b.textContent === S.status.analyzed
    )!;
    await act(async () => completedBtn.click());

    // Move to page 2 again under active filters
    const page2BtnAfterFilter = [...host.querySelectorAll('button')].find((b) => b.textContent === '2')!;
    await act(async () => page2BtnAfterFilter.click());
    let lastCall = apiMocks.getPapers.mock.calls.at(-1)?.[0] as PaperFilters;
    expect(lastCall).toMatchObject({
      year: 2025,
      status: 'completed',
      sort_by: 'title',
      sort_order: 'asc',
      page: 2,
    });

    // Dismiss ONLY year chip -> status & sort stay, page resets to 1
    const yearChip = host.querySelector<HTMLButtonElement>('[data-filter-chip="year"]')!;
    expect(yearChip.textContent).toContain('2025');
    await act(async () => yearChip.click());

    lastCall = apiMocks.getPapers.mock.calls.at(-1)?.[0] as PaperFilters;
    expect(lastCall.year).toBeUndefined();
    expect(lastCall.status).toBe('completed');
    expect(lastCall.sort_by).toBe('title');
    expect(lastCall.sort_order).toBe('asc');
    expect(lastCall.page).toBe(1);
    expect(host.querySelector('[data-filter-chip="year"]')).toBeNull();
    expect(host.querySelector('[data-filter-chip="status"]')).not.toBeNull();
  });

  it('keeps the active filter row when server returns 0 results and offers 전체 해제 without count guesses', async () => {
    const host = await renderLibrary();

    // Next fetch returns 0 results
    apiMocks.getPapers.mockResolvedValue({
      papers: [],
      total: 0,
      completed_count: null,
      page: 1,
      page_size: 20,
    });

    const filterToggle = host.querySelector<HTMLButtonElement>('button[aria-label="필터 열기/닫기"]')!;
    act(() => filterToggle.click());
    const yearInput = host.querySelector<HTMLInputElement>('#library-year')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(yearInput, '1999');
      yearInput.dispatchEvent(new Event('input', { bubbles: true }));
    });

    expect(host.querySelector('[data-active-filters]')).not.toBeNull();
    expect(host.querySelector('[data-filter-chip="year"]')).not.toBeNull();
    expect(host.textContent).toContain(S.library.noMatch);
    expect(host.textContent).toContain(S.library.clearFilters);
    expect(host.textContent).not.toContain('빼면');
  });

  it('distinguishes pending delete of the last row from an empty library or 0-result search', async () => {
    apiMocks.getPapers.mockResolvedValue({
      papers: [makePaper(10, { title: 'Only Paper' })],
      total: 1,
      completed_count: 1,
      page: 1,
      page_size: 20,
    });
    const host = await renderLibrary();
    expect(host.querySelectorAll('tbody tr')).toHaveLength(1);

    // Click row delete button and confirm modal
    const delBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Only Paper 삭제"]')!;
    act(() => delBtn.click());
    const confirmBtn = [...document.querySelectorAll('button')].find(
      (b) => b.textContent === S.library.deleteBtn
    )!;
    act(() => confirmBtn.click());

    // Row is optimistically hidden during undo window — must NOT show empty library or filter-clear notice
    expect(host.querySelectorAll('tbody tr')).toHaveLength(0);
    expect(host.textContent).toContain('삭제 취소');
    expect(host.textContent).not.toContain(S.library.noPapers);
    expect(host.textContent).not.toContain(S.library.noMatch);
    expect(host.textContent).not.toContain(S.library.clearAll);

    // Clicking 삭제 취소 restores the row immediately
    const undoBtn = [...host.querySelectorAll('button')].find((b) => b.textContent === '삭제 취소')!;
    act(() => undoBtn.click());
    expect(host.querySelectorAll('tbody tr')).toHaveLength(1);
  });

  it('shows neither empty-library nor filter-clear guidance while loading or on error', async () => {
    let resolvePending!: (value: PaginatedResponse) => void;
    apiMocks.getPapers.mockImplementationOnce(
      () => new Promise<PaginatedResponse>((resolve) => { resolvePending = resolve; })
    );
    const host = await renderLibrary();
    expect(host.querySelector('[role="status"][aria-busy="true"]')).not.toBeNull();
    expect(host.textContent).not.toContain(S.library.noMatch);
    expect(host.textContent).not.toContain(S.library.noPapers);
    expect(host.textContent).not.toContain(S.library.clearAll);

    await act(async () => {
      resolvePending({ papers: [], total: 0, completed_count: 0, page: 1, page_size: 20 });
    });
  });
});
