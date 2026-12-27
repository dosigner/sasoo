// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { PaperFilters } from '@/lib/api';
import { TooltipProvider } from '@/components/ui';
import { S } from '@/lib/strings';
import AnalysisDashboard from './AnalysisDashboard';

const getPapers = vi.hoisted(() => vi.fn());
vi.mock('@/lib/api', async (actual) => ({ ...await actual<typeof import('@/lib/api')>(), getPapers }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root;
let container: HTMLDivElement;
beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = '';
});

function LibraryProbe() {
  return <output>{JSON.stringify(useLocation().state)}</output>;
}
async function render() {
  await act(async () => root.render(
    <TooltipProvider>
      <MemoryRouter>
        <Routes>
          <Route path="/" element={<AnalysisDashboard />} />
          <Route path="/library" element={<LibraryProbe />} />
        </Routes>
      </MemoryRouter>
    </TooltipProvider>
  ));
}
const year = new Date().getUTCFullYear();
const monthNumbers = () =>
  [...container.querySelectorAll(`ol[aria-label="${S.home.dashboardMonths}"] li:last-child [aria-hidden] > div:first-child > span`)]
    .map((n) => n.textContent);

it('reads every page, emphasizes the focused field and opens the library with it', async () => {
  const all = Array.from({ length: 150 }, (_, i) => ({
    id: i, domain: i < 120 ? 'optics' : 'ai_ml', year, analyzed_at: new Date().toISOString(),
  }));
  getPapers.mockImplementation(async ({ page = 1, page_size = 20 }: PaperFilters) => ({
    papers: all.slice((page - 1) * page_size, page * page_size), total: all.length,
  }));
  await render();
  const links = [...container.querySelectorAll('a')];
  expect(links.map((a) => a.textContent)).toEqual(['광학120편', 'AI·머신러닝30편']);
  expect(monthNumbers()).toEqual(['150']);

  act(() => links[1].focus());
  expect(monthNumbers()).toEqual(['30']);
  act(() => links[1].blur());
  expect(monthNumbers()).toEqual(['150']);

  await act(async () => links[1].click());
  expect(container.querySelector('output')?.textContent).toBe('{"domain":"ai_ml"}');
});

it('stays hidden when nothing is analyzed or the list cannot be read', async () => {
  getPapers.mockResolvedValue({ papers: [{ id: 1, domain: 'optics', year, analyzed_at: null }], total: 1 });
  await render();
  expect(container.textContent).toBe('');
  act(() => root.unmount());
  root = createRoot(container);
  getPapers.mockRejectedValue(new Error('offline'));
  await render();
  expect(container.textContent).toBe('');
});
