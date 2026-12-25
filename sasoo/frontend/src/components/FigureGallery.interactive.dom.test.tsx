// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import FigureGallery from './FigureGallery';
import type { Figure } from '@/lib/api';

const api = vi.hoisted(() => ({
  generateFigureExplanation: vi.fn(), cancelFigureExplanation: vi.fn(), getLibraryAssetUrl: () => '/figure.png',
}));
vi.mock('@/lib/api', () => api);
vi.mock('@/components/Markdown', () => ({ Markdown: ({ children }: { children: string }) => <p>{children}</p> }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root;
let container: HTMLDivElement;
const figure: Figure = {
  id: 3, paper_id: 7, figure_num: 'Figure 1', file_path: 'figure.png',
  ai_analysis: null, caption: 'caption', quality: 'high', detailed_explanation: null,
};

beforeEach(() => {
  vi.resetAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function open(supported: boolean, saved: string | null = null) {
  await act(async () => root.render(<FigureGallery figures={[{ ...figure, detailed_explanation: saved }]}
    paperId="7" visualState="ready" generationSupported={supported} cancelSupported={supported} />));
  expect(api.generateFigureExplanation).not.toHaveBeenCalled();
  await act(async () => container.querySelector<HTMLElement>('[data-citation-anchor="figure-1"]')!.click());
}

it('preserves partial text after a confirmed interruption, then allows retry', async () => {
  let interrupt!: (error: Error) => void;
  api.generateFigureExplanation.mockImplementationOnce((_paper, _figure, progress) => {
    progress('첫 문장');
    return new Promise((_, reject) => { interrupt = reject; });
  }).mockResolvedValueOnce({ explanation: '완료된 설명', model_used: 'test' });
  api.cancelFigureExplanation.mockResolvedValue(true);
  await open(true);
  expect(container.textContent).toContain('첫 문장');
  const button = [...container.querySelectorAll('button')].find((button) => button.textContent === '그림 설명 취소')!;
  await act(async () => button.click());
  expect(api.cancelFigureExplanation).toHaveBeenCalledWith('7', 3);
  expect(button.disabled).toBe(true);
  expect(container.textContent).not.toContain('생성이 중단된 설명');
  await act(async () => interrupt(new Error('취소됨')));
  expect(container.textContent).toContain('생성이 중단된 설명');
  expect(container.textContent).toContain('첫 문장');
  await act(async () => container.querySelector<HTMLButtonElement>('.figure-explanation-panel button')!.click());
  expect(container.textContent).toContain('완료된 설명');
  expect(container.textContent).not.toContain('첫 문장');
  expect(api.generateFigureExplanation).toHaveBeenCalledTimes(2);
});

it.each([true, false])('opens a stored explanation without generation when supported=%s', async (supported) => {
  await open(supported, '저장된 설명');
  expect(container.textContent).toContain('저장된 설명');
  expect(api.generateFigureExplanation).not.toHaveBeenCalled();
});

it('does not start a stream for a read-only paper', async () => {
  await open(false);
  expect(container.textContent).toContain('현재 실행 환경에서는 새 그림 설명을 만들 수 없어요.');
  expect(container.textContent).not.toContain('Unsupported');
  expect(api.generateFigureExplanation).not.toHaveBeenCalled();
});

it('sorts figures in natural numeric order', async () => {
  const unsorted: Figure[] = ['Image 1', 'Image 10', 'Image 11', 'Image 2'].map((figure_num, idx) => ({
    ...figure,
    id: 100 + idx,
    figure_num,
    page_number: 1,
  }));
  await act(async () => root.render(
    <FigureGallery figures={unsorted} paperId="7" visualState="ready" />,
  ));
  const titles = [...container.querySelectorAll('h4')].map((el) => el.textContent?.trim());
  expect(titles).toEqual(['Image 1', 'Image 2', 'Image 10', 'Image 11']);
});
