// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import FigureGallery, { citationAnchor, isRawEmbeddedImage } from './FigureGallery';
import { FigureStrip, resolveResultFigures } from './synthesis/FigureStrip';
import type { Figure } from '@/lib/api';

const api = vi.hoisted(() => ({
  generateFigureExplanation: vi.fn(), cancelFigureExplanation: vi.fn(), reconcileFigureExplanation: vi.fn(), getLibraryAssetUrl: () => '/figure.png',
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

it('explains an unconfirmed figure again only after the user accepts the charge', async () => {
  const locked = Object.assign(new Error('사용량을 확인할 수 없어.'), { needsReconciliation: true });
  api.generateFigureExplanation.mockRejectedValueOnce(locked).mockResolvedValueOnce({ explanation: '새 설명', model_used: 'test' });
  api.reconcileFigureExplanation.mockRejectedValueOnce(new Error('정산 실패')).mockResolvedValueOnce(undefined);
  await open(true);
  expect(container.textContent).toContain('이미 청구됐을 수 있어요');
  expect(api.reconcileFigureExplanation).not.toHaveBeenCalled();
  const click = async () => act(async () => [...container.querySelectorAll('button')]
    .find((button) => button.textContent === '비용 반영 후 다시 설명')!.click());
  await click();
  expect(container.textContent).toContain('정산 실패');
  expect(api.generateFigureExplanation).toHaveBeenCalledTimes(1);
  await click();
  expect(api.reconcileFigureExplanation).toHaveBeenLastCalledWith('7', 3);
  expect(container.textContent).toContain('새 설명');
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

it('sorts figures in natural numeric order across inspector filmstrip, grid view, and lightbox navigation (SSOT)', async () => {
  const unsorted: Figure[] = ['Image 1', 'Image 10', 'Image 11', 'Image 2'].map((figure_num, idx) => ({
    ...figure,
    id: 100 + idx,
    figure_num,
    caption: null,
    page_number: idx + 1,
  }));
  await act(async () => root.render(
    <FigureGallery figures={unsorted} paperId="7" visualState="ready" generationSupported={false} />,
  ));

  // Default view is Master-Detail Inspector with filmstrip in natural order
  expect(container.querySelector('[data-figure-view="inspector"]')).not.toBeNull();
  const filmstripLabels = [...container.querySelectorAll('[data-filmstrip-item]')].map(
    (el) => el.querySelector('span')?.textContent?.trim(),
  );
  expect(filmstripLabels).toEqual(['Image 1', 'Image 2', 'Image 10', 'Image 11']);

  // Honest fallback caption for uncaptioned raw embedded Image N
  expect(container.textContent).toContain('자동 캡션 없음 · p.1 추출 이미지');

  // Open lightbox from inspector and navigate with ArrowRight -> must visit Image 2 (SSOT), NOT Image 10
  const expandBtn = [...container.querySelectorAll('button')].find((b) => b.textContent?.includes('크게 보기'))!;
  await act(async () => expandBtn.click());
  const dialog = document.body.querySelector('[role="dialog"]')!;
  expect(dialog.textContent).toContain('Image 1');
  expect(dialog.textContent).toContain('1 / 4');

  await act(async () => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
  });
  expect(dialog.textContent).toContain('Image 2');
  expect(dialog.textContent).toContain('2 / 4');

  // Close lightbox and switch to Grid view -> h4 titles also match SSOT order
  await act(async () => dialog.querySelector<HTMLButtonElement>('button[aria-label="닫기"]')!.click());
  const gridBtn = [...container.querySelectorAll('button')].find((b) => b.textContent?.trim() === '그리드')!;
  await act(async () => gridBtn.click());
  const gridTitles = [...container.querySelectorAll('[data-figure-view="grid"] h4')].map((el) => el.textContent?.trim());
  expect(gridTitles).toEqual(['Image 1', 'Image 2', 'Image 10', 'Image 11']);
});

it('separates official Fig. N anchors from raw Image N assets and prevents FigureStrip collision', async () => {
  const rawImg: Figure = { ...figure, id: 10, figure_num: 'Image 1', caption: null, page_number: 2 };
  const officialFig: Figure = { ...figure, id: 11, figure_num: 'Fig. 1', caption: 'Main plot', page_number: 4 };

  expect(isRawEmbeddedImage(rawImg)).toBe(true);
  expect(isRawEmbeddedImage(officialFig)).toBe(false);
  expect(citationAnchor(rawImg)).toBe('image-1');
  expect(citationAnchor(officialFig)).toBe('figure-1');

  // FigureStrip must NOT match raw Image 1 when synthesis references Fig. 1
  const onlyRaw = resolveResultFigures([{ figure_num: 'Fig. 1', interpretation: 'Key graph' }], [rawImg]);
  expect(onlyRaw).toHaveLength(0);

  const mixed = resolveResultFigures([{ figure_num: 'Fig. 1', interpretation: 'Key graph' }], [rawImg, officialFig]);
  expect(mixed).toHaveLength(1);
  expect(mixed[0].fig.id).toBe(11);
});

it('renders neutral matte frame with object-contain and glare-dimming toggle', async () => {
  await act(async () => root.render(
    <FigureGallery figures={[figure]} paperId="7" visualState="ready" generationSupported={false} />,
  ));
  const matte = container.querySelector('.sasoo-figure-matte')!;
  expect(matte).not.toBeNull();
  expect(matte.querySelector('img')?.className).toContain('object-contain');
  expect(matte.getAttribute('data-dim-glare')).toBeNull();

  const glareBtn = [...container.querySelectorAll('button')].find((b) => b.textContent?.includes('눈부심 완화'))!;
  await act(async () => glareBtn.click());
  expect(container.querySelector('.sasoo-figure-matte')?.getAttribute('data-dim-glare')).toBe('true');
});

it('normalizes zero-padded FigureStrip references like Fig. 01 to canonical figure-1 anchor', async () => {
  const officialFig: Figure = { ...figure, id: 21, figure_num: 'Fig. 1', caption: 'Main plot', page_number: 4 };
  const resolved = resolveResultFigures(
    [{ figure_num: 'Fig. 01', interpretation: 'Zero-padded' }],
    [officialFig],
  );
  expect(resolved).toHaveLength(1);
  expect(resolved[0].num).toBe('1');

  const onOpenFigure = vi.fn();
  await act(async () => root.render(
    <FigureStrip
      refs={[{ figure_num: 'Fig. 01', interpretation: 'Zero-padded' }]}
      figures={[officialFig]}
      onOpenFigure={onOpenFigure}
    />,
  ));

  const stripBtn = container.querySelector('button')!;
  expect(stripBtn).not.toBeNull();
  await act(async () => stripBtn.click());
  expect(onOpenFigure).toHaveBeenCalledWith('figure-1');
  expect(onOpenFigure).not.toHaveBeenCalledWith('figure-01');
});
