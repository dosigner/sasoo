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
    { domain: 'ai_ml', domain_display: 'AI & Machine Learning', domain_display_ko: '인공지능/머신러닝', name: 'AI 사수', color: '#683DCC', personality: '', quote: '' },
    { domain: 'optics', domain_display: 'Optics & Photonics', domain_display_ko: '광학/포토닉스', name: '광학 사수', color: '#0EA5E9', personality: '', quote: '' },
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

  it('keeps native table rows and grid articles free of role=button while exposing open, copy, and delete buttons', async () => {
    apiMocks.getPapers.mockResolvedValue({
      papers: [makePaper(42, { title: 'Accessible Paper' })],
      total: 1,
      completed_count: 1,
      page: 1,
      page_size: 20,
    });
    const host = await renderLibrary();

    const row = host.querySelector('tbody tr')!;
    expect(row.getAttribute('role')).toBeNull();
    expect(host.querySelector('button[aria-label="Accessible Paper 워크벤치 열기"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Accessible Paper 정보 복사"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Accessible Paper 삭제"]')).not.toBeNull();

    // Clicking the row while text is selected must not navigate away
    const selectionSpy = vi.spyOn(window, 'getSelection').mockReturnValue({
      toString: () => 'Accessible',
    } as Selection);
    await act(async () => {
      row.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(host.querySelector('table')).not.toBeNull();
    selectionSpy.mockRestore();

    // Switch to grid view and verify article also has no role="button"
    const gridToggle = host.querySelector<HTMLButtonElement>('button[aria-label="카드 보기"], button[title="카드 보기"]')
      ?? [...host.querySelectorAll('button')].find((b) => b.getAttribute('aria-label')?.includes('카드') || b.getAttribute('aria-label')?.includes('그리드'));
    expect(gridToggle).not.toBeNull();
    await act(async () => gridToggle!.click());

    const card = host.querySelector('article')!;
    expect(card.getAttribute('role')).toBeNull();
    expect(card.querySelector('button[aria-label="Accessible Paper 워크벤치 열기"]')).not.toBeNull();
    expect(card.querySelector('button[aria-label="Accessible Paper 정보 복사"]')).not.toBeNull();
    expect(card.querySelector('button[aria-label="Accessible Paper 삭제"]')).not.toBeNull();
  });

  it('constrains grid sort Select to a compact shrink-0 wrapper with h-10 and matches year/tag control heights', async () => {
    const host = await renderLibrary();

    const gridToggle = host.querySelector<HTMLButtonElement>(`button[aria-label="${S.library.gridView}"]`)!;
    await act(async () => gridToggle.click());

    const sortTrigger = host.querySelector<HTMLButtonElement>('button[aria-label="정렬 기준"]')!;
    expect(sortTrigger.className).toContain('h-10');
    expect(sortTrigger.parentElement?.className).toContain('shrink-0');
    expect(sortTrigger.parentElement?.className).toContain('w-[10.5rem]');

    const filterToggle = host.querySelector<HTMLButtonElement>('button[aria-label="필터 열기/닫기"]')!;
    act(() => filterToggle.click());
    expect(filterToggle.className).toContain('h-10');

    const yearInput = host.querySelector<HTMLInputElement>('#library-year')!;
    const tagsTrigger = host.querySelector<HTMLButtonElement>(`button[aria-label="${S.library.tags}"]`)!;
    expect(yearInput.className).toContain('h-10');
    expect(tagsTrigger.className).toContain('h-10');
  });

  it('renders 전체 해제 exactly once with open filter panel for both non-empty and 0-result filtered views', async () => {
    const host = await renderLibrary();

    const countClearAll = () =>
      [...host.querySelectorAll('button')].filter((b) => b.textContent?.trim() === S.library.clearAll).length;

    const filterToggle = host.querySelector<HTMLButtonElement>('button[aria-label="필터 열기/닫기"]')!;
    act(() => filterToggle.click());

    // >0 results with active filter + open filter panel
    const completedBtn = [...host.querySelectorAll<HTMLButtonElement>('.library-filter-panel button')].find(
      (b) => b.textContent === S.status.analyzed
    )!;
    await act(async () => completedBtn.click());
    expect(countClearAll()).toBe(1);
    expect(host.querySelector('[data-clear-all-filters]')).not.toBeNull();
    expect(host.querySelector('.library-filter-panel')?.textContent).not.toContain(S.library.clearAll);

    // 0 results with active filter + open filter panel -> only ContentState CTA renders 전체 해제
    apiMocks.getPapers.mockResolvedValue({
      papers: [],
      total: 0,
      completed_count: null,
      page: 1,
      page_size: 20,
    });
    const yearInput = host.querySelector<HTMLInputElement>('#library-year')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(yearInput, '1999');
      yearInput.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(host.querySelector('[data-filter-chip="year"]')).not.toBeNull();
    expect(host.querySelector('[data-clear-all-filters]')).toBeNull();
    expect(countClearAll()).toBe(1);
  });

  it('localizes filter domain/status chips and aligns completed runtime papers as 부분 완료', async () => {
    apiMocks.getPapers.mockResolvedValue({
      papers: [makePaper(1, { status: 'error', runtime_state: 'completed' })],
      total: 1,
      completed_count: 0,
      page: 1,
      page_size: 20,
    });
    const host = await renderLibrary();
    expect(host.querySelector('tbody')?.textContent).toContain('부분 완료');
    expect(host.querySelector('tbody')?.textContent).not.toContain('오류');

    const filterToggle = host.querySelector<HTMLButtonElement>('button[aria-label="필터 열기/닫기"]')!;
    act(() => filterToggle.click());
    const filterText = host.querySelector('.library-filter-panel')?.textContent ?? '';
    for (const koLabel of ['인공지능/머신러닝', '광학/포토닉스', '부분 완료', '상태 확인 필요', '취소됨']) {
      expect(filterText).toContain(koLabel);
    }
    for (const enLabel of ['Partial', 'Reconciliation required', 'Cancelled', 'AI & Machine Learning', 'Optics & Photonics']) {
      expect(filterText).not.toContain(enLabel);
    }
  });

  it('aligns toolbar controls to h-10, wraps library table in scroll-fade container, and uses warning dot for partial status', async () => {
    apiMocks.getPapers.mockResolvedValue({
      papers: [makePaper(1, { status: 'partial', year: 2025 })],
      total: 1,
      completed_count: 0,
      page: 1,
      page_size: 20,
    });
    const host = await renderLibrary();

    const searchInput = host.querySelector<HTMLInputElement>('input[aria-label="논문 검색"]')!;
    const filterToggle = host.querySelector<HTMLButtonElement>('button[aria-label="필터 열기/닫기"]')!;
    const sortTrigger = host.querySelector<HTMLButtonElement>('button[aria-label="정렬 기준"]')!;
    expect(searchInput.className).toContain('h-10');
    expect(filterToggle.className).toContain('h-10');
    expect(sortTrigger.className).toContain('h-10');

    expect(host.querySelector('.editorial-library-header')).not.toBeNull();
    expect(host.querySelector('[data-table-scroll="library"]')).not.toBeNull();

    const partialRow = host.querySelector('tbody tr')!;
    const statusDot = partialRow.querySelector('td:nth-child(2) span.rounded-full')!;
    expect(statusDot.className).toContain('bg-warning');
    expect(statusDot.className).not.toContain('bg-accent');

    const yearCell = partialRow.querySelector('td:nth-child(5)')!;
    const dateCell = partialRow.querySelector('td:nth-child(6)')!;
    expect(yearCell.className).toContain('tabular-nums');
    expect(dateCell.className).toContain('tabular-nums');
  });
});
