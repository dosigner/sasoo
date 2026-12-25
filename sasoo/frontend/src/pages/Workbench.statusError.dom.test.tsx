// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter, Route, Routes } from 'react-router';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { S } from '@/lib/strings';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({
  getPaper: vi.fn(),
  getSettings: vi.fn(),
  getCostSummary: vi.fn(),
  refresh: vi.fn(),
  handleStartAnalysis: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
  analysisState: {
    status: null as unknown,
    error: null as string | null,
    statusLoadFailed: false,
    lastStartError: null as string | null,
  },
  controlsState: {
    showAnalysisConfirm: false,
    canStartAnalysis: true,
  },
}));

vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  getPaper: mocks.getPaper,
  getSettings: mocks.getSettings,
  getCostSummary: mocks.getCostSummary,
  getPdfUrl: () => '/example.pdf',
}));
vi.mock('@/hooks/useAnalysis', () => ({
  useAnalysis: () => ({
    status: mocks.analysisState.status,
    results: null,
    figures: null,
    tables: null,
    recipe: null,
    mermaid: null,
    visualizations: null,
    synthesis: null,
    refreshSynthesis: vi.fn(),
    refresh: mocks.refresh,
    isRunning: false,
    error: mocks.analysisState.error,
    statusLoadFailed: mocks.analysisState.statusLoadFailed,
    getLastStartError: () => mocks.analysisState.lastStartError,
    startAnalysis: vi.fn(),
    retryStage: vi.fn(),
  }),
}));
vi.mock('@/hooks/useWorkbenchAnalysisControls', () => ({
  useWorkbenchAnalysisControls: () => ({
    showAnalysisConfirm: mocks.controlsState.showAnalysisConfirm,
    setShowAnalysisConfirm: vi.fn(),
    openAnalysisConfirm: vi.fn(),
    handleStartAnalysis: mocks.handleStartAnalysis,
    handleCancelAnalysis: vi.fn(),
    canStartAnalysis: mocks.controlsState.canStartAnalysis,
    terminalState: null,
    cancelPending: false,
    setTerminalState: vi.fn(),
  }),
}));
vi.mock('@/components/Toast', () => ({
  useToast: () => ({
    toast: {
      success: mocks.toastSuccess,
      error: mocks.toastError,
      info: mocks.toastInfo,
    },
  }),
}));
vi.mock('@/components/ReadingGuideProvider', () => ({
  default: ({ children }: { children: React.ReactNode }) => children,
}));
vi.mock('@/components/AnalysisPanel', () => ({ default: () => <div>AnalysisPanelContent</div> }));
vi.mock('@/components/ChatPanel', () => ({ default: () => null }));
vi.mock('@/components/PdfViewer', () => ({ default: () => <div>PDF</div> }));

const { default: Workbench } = await import('./Workbench');

let root: Root | null = null;
let container: HTMLDivElement | null = null;

beforeEach(() => {
  vi.clearAllMocks();
  mocks.getPaper.mockResolvedValue({
    id: 1,
    title: 'Example Paper',
    status: 'pending',
    domain: 'general',
    agent_used: 'general',
    folder_name: 'pdf-1',
    text_ready: true,
    visual_ready: false,
    visual_state: 'ready',
    visual_error: null,
    artifacts_ready: true,
    backend_mode: 'rust-development',
    mutation_supported: true,
  });
  mocks.getSettings.mockResolvedValue({
    ai_provider: 'gemini',
    active_provider: 'gemini',
    default_explanation_level: 'masters',
  });
  mocks.getCostSummary.mockResolvedValue(null);
  mocks.analysisState = {
    status: null,
    error: null,
    statusLoadFailed: false,
    lastStartError: null,
  };
  mocks.controlsState = {
    showAnalysisConfirm: false,
    canStartAnalysis: true,
  };
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

async function renderWorkbench() {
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
  return container;
}

it('keeps AnalysisPanel and start button visible when start fails with statusLoadFailed false', async () => {
  mocks.analysisState = {
    status: null,
    error: S.error.analysisApprovalRequired,
    statusLoadFailed: false,
    lastStartError: S.error.analysisApprovalRequired,
  };
  const el = await renderWorkbench();
  expect(el.textContent).not.toContain('상태 확인 실패');
  expect(el.textContent).not.toContain('분석 상태를 확인하지 못했어요');
  expect(el.textContent).toContain('AnalysisPanelContent');
  expect(el.querySelector('[role="alert"]')?.textContent).toContain(S.error.analysisApprovalRequired);
  const startButton = [...el.querySelectorAll('button')].find((b) => b.textContent?.includes('분석 시작'));
  expect(startButton).toBeDefined();
});

it('shows status check failure and hides start button when statusLoadFailed is true', async () => {
  mocks.analysisState = {
    status: null,
    error: S.error.loadAnalysisFailed,
    statusLoadFailed: true,
    lastStartError: null,
  };
  const el = await renderWorkbench();
  expect(el.textContent).toContain('상태 확인 실패');
  expect(el.textContent).toContain('분석 상태를 확인하지 못했어요');
  expect(el.textContent).not.toContain('AnalysisPanelContent');
  const retryButton = [...el.querySelectorAll('button')].find((b) => b.textContent?.includes('다시 시도'));
  expect(retryButton).toBeDefined();
  const startButton = [...el.querySelectorAll('button')].find((b) => b.textContent?.includes('분석 시작'));
  expect(startButton).toBeUndefined();
});

it('toasts the exact start error returned by getLastStartError when confirm fails', async () => {
  mocks.controlsState.showAnalysisConfirm = true;
  mocks.handleStartAnalysis.mockResolvedValue(false);
  mocks.analysisState.lastStartError = S.error.analysisApprovalRequired;
  await renderWorkbench();
  const dialog = document.querySelector('[role="dialog"]')!;
  const confirmButton = [...dialog.querySelectorAll('button')].find((b) => b.textContent?.includes('분석 시작'))!;
  await act(async () => confirmButton.click());
  expect(mocks.handleStartAnalysis).toHaveBeenCalledTimes(1);
  expect(mocks.toastError).toHaveBeenCalledWith(S.error.analysisApprovalRequired);
});
