// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it } from 'vitest';
import TableGallery from './TableGallery';
import type { Table } from '@/lib/api';
import { S } from '@/lib/strings';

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

const table: Table = {
  id: 1,
  paper_id: 7,
  table_num: 'Table II',
  page_number: 4,
  caption: 'TABLE II. Results',
  image_path: '/static/library/one/tables/table-II.png',
  markdown_text: '| Model | Cost |\n| --- | --- |\n| A\\_1 | \\$5 and \\$6 |',
  parse_method: 'xberg-native',
  extraction_status: 'partial',
};

it('shows the printed table above its text and does not call the text confirmed', () => {
  act(() => root.render(<TableGallery tables={[table]} visualState="ready" />));

  const image = container.querySelector('img')!;
  expect(image.getAttribute('src')).toContain('/static/library/one/tables/table-II.png');
  expect(image.alt).toBe('TABLE II. Results');
  expect(container.textContent).toContain(S.tables.checkAgainstImage);
  expect(container.querySelector(`[aria-label="${S.tables.statusAutomatic}"]`)).not.toBeNull();
  // Escaped cells show their characters, not markup or a formula.
  expect([...container.querySelectorAll('td')].map((cell) => cell.textContent)).toEqual(['A_1', '$5 and $6']);
});

it('keeps tables without an image as they were', () => {
  act(() => root.render(<TableGallery tables={[{ ...table, image_path: null }]} visualState="ready" />));

  expect(container.querySelector('img')).toBeNull();
  expect(container.textContent).not.toContain(S.tables.checkAgainstImage);
});
