// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter, Route, Routes } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import AnalysisFocusOptions from './AnalysisFocusOptions';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const wbMocks = vi.hoisted(() => ({
  getPaper: vi.fn(),
  getSettings: vi.fn(),
  getCostSummary: vi.fn(),
  updatePaper: vi.fn(),
  handleStartAnalysis: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
  callOrder: [] as string[],
}));

vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  getPaper: wbMocks.getPaper,
  getSettings: wbMocks.getSettings,
  getCostSummary: wbMocks.getCostSummary,
  updatePaper: (...args: unknown[]) => {
    wbMocks.callOrder.push('updatePaper');
    return wbMocks.updatePaper(...args);
  },
  getPdfUrl: () => '/example.pdf',
}));
vi.mock('@/hooks/useAnalysis', () => ({
  useAnalysis: () => ({
    status: null,
    results: null,
    figures: null,
    tables: null,
    recipe: null,
    mermaid: null,
    visualizations: null,
    synthesis: null,
    refreshSynthesis: vi.fn(),
    refresh: vi.fn(),
    isRunning: false,
    error: null,
    startAnalysis: vi.fn(),
  }),
}));
vi.mock('@/hooks/useWorkbenchAnalysisControls', () => ({
  useWorkbenchAnalysisControls: () => ({
    showAnalysisConfirm: true,
    setShowAnalysisConfirm: vi.fn(),
    openAnalysisConfirm: vi.fn(),
    handleStartAnalysis: () => {
      wbMocks.callOrder.push('handleStartAnalysis');
      return wbMocks.handleStartAnalysis();
    },
    handleCancelAnalysis: vi.fn(),
    canStartAnalysis: true,
    terminalState: null,
    setTerminalState: vi.fn(),
  }),
}));
vi.mock('@/components/Toast', () => ({
  useToast: () => ({
    toast: {
      success: wbMocks.toastSuccess,
      error: wbMocks.toastError,
      info: wbMocks.toastInfo,
    },
  }),
}));
vi.mock('@/components/ReadingGuideProvider', () => ({
  default: ({ children }: { children: React.ReactNode }) => children,
}));
vi.mock('@/components/AnalysisPanel', () => ({ default: () => <div>Analysis</div> }));
vi.mock('@/components/ChatPanel', () => ({ default: () => null }));
vi.mock('@/components/PdfViewer', () => ({ default: () => <div>PDF</div> }));

const { default: Workbench } = await import('@/pages/Workbench');

let root: Root | null = null;
let container: HTMLDivElement | null = null;

beforeEach(() => {
  vi.clearAllMocks();
  wbMocks.callOrder.length = 0;
  wbMocks.getPaper.mockResolvedValue({
    id: 1,
    title: 'Focus Paper',
    status: 'pending',
    text_ready: true,
    visual_ready: false,
    explanation_level: 'masters',
    analysis_focus: null,
  });
  wbMocks.getSettings.mockResolvedValue({
    default_explanation_level: 'masters',
    active_provider: 'gemini',
  });
  wbMocks.getCostSummary.mockResolvedValue(null);
  wbMocks.updatePaper.mockImplementation(async (_id: number, patch: Record<string, unknown>) => ({
    id: 1,
    title: 'Focus Paper',
    status: 'pending',
    text_ready: true,
    visual_ready: false,
    explanation_level: patch.explanation_level ?? 'masters',
    analysis_focus: patch.analysis_focus ?? null,
  }));
  wbMocks.handleStartAnalysis.mockResolvedValue(true);
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

function setTextareaValue(textarea: HTMLTextAreaElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(textarea, value);
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

describe('AnalysisFocusOptions', () => {
  it('keeps entered chips and note while closed content is inert and shows summary hint', () => {
    function Harness() {
      const [chips, setChips] = useState<string[]>([]);
      const [note, setNote] = useState('');
      const [level, setLevel] = useState('masters');
      return (
        <AnalysisFocusOptions
          chips={chips}
          note={note}
          level={level}
          onChipsChange={setChips}
          onNoteChange={setNote}
          onLevelChange={setLevel}
        />
      );
    }

    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => {
      root!.render(<Harness />);
    });

    const toggle = container.querySelector<HTMLButtonElement>('[aria-expanded="false"]')!;
    const options = container.querySelector('.analysis-options')!;
    expect(options.hasAttribute('inert')).toBe(true);
    expect(options.getAttribute('aria-hidden')).toBe('true');

    act(() => toggle.click());
    expect(options.hasAttribute('inert')).toBe(false);

    const theoryChip = [...options.querySelectorAll('button')].find(
      (b) => b.textContent?.includes('수식·이론'),
    )!;
    act(() => theoryChip.click());
    expect(theoryChip.getAttribute('aria-pressed')).toBe('true');

    const textarea = options.querySelector('textarea')!;
    setTextareaValue(textarea, '수식 유도');

    act(() => toggle.click());
    expect(options.hasAttribute('inert')).toBe(true);
    expect(toggle.textContent).toContain('초점 1개 · 메모 있음');

    act(() => toggle.click());
    expect(options.querySelector('textarea')?.value).toBe('수식 유도');
  });

  it('toggles chips and calls onLevelChange when LevelSlider changes', () => {
    const onChipsChange = vi.fn();
    const onLevelChange = vi.fn();

    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => {
      root!.render(
        <AnalysisFocusOptions
          chips={['reproduction']}
          note=""
          level="masters"
          onChipsChange={onChipsChange}
          onNoteChange={vi.fn()}
          onLevelChange={onLevelChange}
          defaultOpen
        />,
      );
    });

    const reproChip = [...container.querySelectorAll('button')].find(
      (b) => b.textContent?.includes('재현 방법'),
    )!;
    expect(reproChip.getAttribute('aria-pressed')).toBe('true');
    act(() => reproChip.click());
    expect(onChipsChange).toHaveBeenCalledWith([]);

    expect(container.querySelector('input[type="range"]')).toBeNull();
    const levelGroup = container.querySelector('[role="radiogroup"][aria-label="설명 수준"]');
    expect(levelGroup).not.toBeNull();
    expect(levelGroup?.querySelectorAll('[role="radio"]')).toHaveLength(6);

    const phdBtn = [...container.querySelectorAll<HTMLButtonElement>('.level-label')].find(
      (b) => b.textContent === '박사생',
    )!;
    act(() => phdBtn.click());
    expect(onLevelChange).toHaveBeenCalledWith('phd');
  });

  it('saves modified focus and level before starting analysis in Workbench confirm modal, and skips PATCH when unchanged', async () => {
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root!.render(
        <MemoryRouter initialEntries={['/workbench/1']}>
          <Routes>
            <Route path="/workbench/:id" element={<Workbench />} />
          </Routes>
        </MemoryRouter>,
      );
    });

    const dialog = document.querySelector('[role="dialog"]')!;
    const confirmBtn = [...dialog.querySelectorAll('button')].find(
      (b) => b.textContent?.includes('분석 시작'),
    )!;

    // Case 1: Nothing changed -> must NOT call updatePaper
    await act(async () => confirmBtn.click());
    expect(wbMocks.updatePaper).not.toHaveBeenCalled();
    expect(wbMocks.handleStartAnalysis).toHaveBeenCalledTimes(1);

    // Case 2: User selects chip, enters note, and changes level -> PATCH runs before startAnalysis
    wbMocks.callOrder.length = 0;
    const toggle = dialog.querySelector<HTMLButtonElement>('[aria-expanded="false"]')!;
    act(() => toggle.click());
    const reproChip = [...dialog.querySelectorAll('button')].find(
      (b) => b.textContent?.includes('재현 방법'),
    )!;
    act(() => reproChip.click());
    const textarea = dialog.querySelector('textarea')!;
    setTextareaValue(textarea, '실험 조건을 상세히');
    const phdBtn = [...dialog.querySelectorAll<HTMLButtonElement>('.level-label')].find(
      (b) => b.textContent === '박사생',
    )!;
    act(() => phdBtn.click());

    await act(async () => confirmBtn.click());
    expect(wbMocks.updatePaper).toHaveBeenCalledWith(1, {
      analysis_focus: { chips: ['reproduction'], note: '실험 조건을 상세히' },
      explanation_level: 'phd',
    });
    expect(wbMocks.callOrder).toEqual(['updatePaper', 'handleStartAnalysis']);
  });
});
