// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { MapPaper } from '@/lib/api';
import { TooltipProvider } from '@/components/ui';
import { S } from '@/lib/strings';
import ResearchMap from './ResearchMap';

const getResearchMap = vi.hoisted(() => vi.fn());
vi.mock('@/lib/api', async (actual) => ({ ...await actual<typeof import('@/lib/api')>(), getResearchMap }));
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

function Path() {
  return <output>{useLocation().pathname}</output>;
}
async function render() {
  await act(async () => root.render(
    <TooltipProvider>
      <MemoryRouter>
        <Routes>
          <Route path="/" element={<ResearchMap />} />
          <Route path="*" element={<Path />} />
        </Routes>
      </MemoryRouter>
    </TooltipProvider>
  ));
}
const paper: MapPaper = {
  id: 7, title: 'Free-space links in turbulence', doi: null, year: 2024, type: 'review', key_topics: [],
};

it('shows each paper in its topic and year and opens it', async () => {
  getResearchMap.mockResolvedValue({
    topics: [{ name: '광통신', keywords: ['free space'] }, { name: '난류', keywords: ['turbulence'] }, { name: '로봇', keywords: [] }],
    papers: [paper],
  });
  await render();
  expect([...container.querySelectorAll('tbody th')].map((th) => th.textContent)).toEqual(['광통신1편', '난류1편', '로봇0편']);
  const marks = [...container.querySelectorAll<HTMLAnchorElement>('tbody a')];
  expect(marks.map((a) => a.getAttribute('aria-label'))).toEqual(
    Array(2).fill('Free-space links in turbulence, 2024년, 리뷰')
  );
  await act(async () => marks[1].click());
  expect(container.querySelector('output')?.textContent).toBe('/workbench/7');
});

it('asks for topics before it draws the map', async () => {
  getResearchMap.mockResolvedValue({ topics: [], papers: [paper] });
  await render();
  expect(container.querySelector('table')).toBeNull();
  const link = container.querySelector('a')!;
  expect(link.textContent).toBe(S.researchMap.setTopics);
  await act(async () => link.click());
  expect(container.querySelector('output')?.textContent).toBe('/profile');
});

it('stays hidden when nothing is analyzed or the server cannot answer', async () => {
  getResearchMap.mockResolvedValue({ topics: [], papers: [] });
  await render();
  expect(container.textContent).toBe('');
  act(() => root.unmount());
  root = createRoot(container);
  getResearchMap.mockRejectedValue(new Error('404'));
  await render();
  expect(container.textContent).toBe('');
});
