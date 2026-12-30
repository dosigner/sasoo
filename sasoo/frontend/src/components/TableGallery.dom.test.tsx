// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import TableGallery from './TableGallery';
import type { Table } from '@/lib/api';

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
  container.remove();
});

describe('TableGallery (Axis 16:B)', () => {
  it('says that no table was extracted and points to other places without fake buttons', () => {
    act(() => root.render(<TableGallery tables={[]} visualState="ready" />));

    const empty = container.querySelector('[data-tables-empty]');
    expect(empty).not.toBeNull();
    expect(empty?.className).toContain('workbench-empty-state');
    expect(container.textContent).toContain('추출한 표가 없어요');
    expect(container.textContent).not.toContain('지원하지 않아요');
    expect(container.textContent).toContain('요약 · 종합 탭');
    expect(container.textContent).toContain('레시피 탭');
    // Must not render any fake unwired CTA button
    expect(container.querySelectorAll('button')).toHaveLength(0);
  });

  it('renders extracted tables inside scroll containers with row expand/collapse and labeled PDF jump', () => {
    const onJump = vi.fn();
    const longMarkdown = [
      '| Model | Score |',
      '| --- | --- |',
      '| A | 10.1 |',
      '| B | 20.2 |',
      '| C | 30.3 |',
      '| D | 40.4 |',
      '| E | 50.5 |',
      '| F | 60.6 |',
    ].join('\n');
    const table: Table = {
      id: 1,
      paper_id: 7,
      table_num: 'Table 1',
      page_number: 4,
      caption: 'Benchmark comparison',
      markdown_text: longMarkdown,
      confidence: 0.92,
    };

    act(() => root.render(<TableGallery tables={[table]} visualState="ready" onJumpToTablePage={onJump} />));

    expect(container.querySelector('[data-citation-anchor="table-1"]')).not.toBeNull();
    expect(container.querySelector('.sasoo-table-scroll')).not.toBeNull();
    expect(container.querySelector('.line-clamp-6')).toBeNull();
    // Collapsed preview shows first 4 body rows
    expect(container.querySelectorAll('tbody tr')).toHaveLength(4);

    // Expand reveals all 6 rows
    const expandBtn = [...container.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('전체 6행 펼치기'),
    )!;
    expect(expandBtn).toBeDefined();
    act(() => expandBtn.click());
    expect(container.querySelectorAll('tbody tr')).toHaveLength(6);

    // Labeled PDF jump button works
    const jumpBtn = [...container.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('PDF p.4 보기'),
    )!;
    expect(jumpBtn).toBeDefined();
    act(() => jumpBtn.click());
    expect(onJump).toHaveBeenCalledWith(table);
  });
});
