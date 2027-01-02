// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter, Route, Routes } from 'react-router';
import { afterEach, describe, expect, it, vi } from 'vitest';
import Workbench from './Workbench';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({
  getPaper: vi.fn(),
  getPaperSkim: vi.fn(),
  getSettings: vi.fn(),
  getCostSummary: vi.fn(),
}));

vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  getPaper: mocks.getPaper,
  getPaperSkim: mocks.getPaperSkim,
  getSettings: mocks.getSettings,
  getCostSummary: mocks.getCostSummary,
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
    statusLoadFailed: false,
    getLastStartError: () => null,
    startAnalysis: vi.fn(),
    retryStage: vi.fn(),
  }),
}));
vi.mock('@/hooks/useWorkbenchAnalysisControls', () => ({
  useWorkbenchAnalysisControls: () => ({
    showAnalysisConfirm: true,
    setShowAnalysisConfirm: vi.fn(),
    openAnalysisConfirm: vi.fn(),
    handleStartAnalysis: vi.fn(),
    handleCancelAnalysis: vi.fn(),
    canStartAnalysis: true,
    terminalState: null,
    setTerminalState: vi.fn(),
    cancelPending: false,
  }),
}));
vi.mock('@/components/Toast', () => ({
  useToast: () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }),
}));
vi.mock('@/lib/agents', () => ({ getAgentMeta: () => null, getAllAgents: () => [] }));
vi.mock('@/components/ReadingGuideProvider', () => ({
  default: ({ children }: { children: React.ReactNode }) => children,
}));
vi.mock('@/components/AnalysisPanel', () => ({ default: () => <div>Analysis</div> }));
vi.mock('@/components/ChatPanel', () => ({ default: () => null }));
vi.mock('@/components/PdfViewer', () => ({ default: () => <div>PDF</div> }));

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

async function renderConfirm(familiarity: string) {
  mocks.getPaper.mockResolvedValue({
    id: 8,
    title: 'Wavefront Reconstruction',
    status: 'pending',
    text_ready: true,
    visual_ready: true,
    visual_state: 'ready',
  });
  mocks.getSettings.mockResolvedValue({ ai_provider: 'gemini', active_provider: 'gemini' });
  mocks.getCostSummary.mockResolvedValue(null);
  mocks.getPaperSkim.mockResolvedValue({
    paper_id: 8,
    document_revision: 'v1:abc',
    source_index: {
      title: 'Wavefront Reconstruction',
      venue: 'Nature Photonics',
      doi: null,
      first_page_label: null,
      abstract_text: 'Abstract',
      section_headings: ['Intro', 'Methods'],
      figure_captions: ['Figure 1. Setup'],
      table_captions: ['Table 1. Metrics'],
      coverage: {
        total_pages: 8,
        extracted_chars: 18000,
        missing_sections: [],
        used_fallback_excerpts: false,
        text_deficient: false,
        reference_count: 24,
      },
    },
    local_domain_hints: {
      broad_domain: 'physics',
      sub_domains: ['optics'],
      source: 'local_skim',
    },
    familiarity: {
      familiarity,
      recommended_quick_check: true,
      matched_areas: [],
      matched_topics: [],
      detected_broad_domain: 'physics',
      detected_sub_domains: ['optics'],
    },
    active_model: {
      provider: 'gemini',
      model: 'gemini-helium',
      display_name: 'Gemini Helium',
      profile_key: 'gemini:gemini-helium',
      has_api_key: true,
    },
    latest_session: null,
  });

  const container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(
      <MemoryRouter initialEntries={['/workbench/8']}>
        <Routes>
          <Route path="/workbench/:id" element={<Workbench />} />
        </Routes>
      </MemoryRouter>,
    );
  });
}

describe('Workbench analysis confirm modal with local skim', () => {
  it('shows active Settings model, zero-cost local skim summary, and unfamiliar-field note', async () => {
    await renderConfirm('unfamiliar');

    const dialog = document.body.querySelector('[role="dialog"]')!;
    expect(dialog).not.toBeNull();
    expect(dialog.textContent).toContain('현재 설정 모델: Gemini Helium');
    expect(dialog.textContent).toContain('설정에서 변경');
    const skimBox = dialog.querySelector('[data-confirm-local-skim]')!;
    expect(skimBox.textContent).toContain('로컬 사전 확인 (무료)');
    expect(skimBox.textContent).toContain('물리학 · 광학');
    expect(skimBox.textContent).toContain('8쪽');
    expect(skimBox.textContent).toContain('그림 1');
    expect(skimBox.textContent).toContain('표 1');
    expect(skimBox.textContent).toContain('참고문헌 24');
    expect(skimBox.textContent).toContain('프로필에 없는 새 분야로 보여요');
  });

  it('offers Quick Check but not profile reuse when the profile is empty', async () => {
    await renderConfirm('profile_unset');

    const offer = document.body.querySelector('[data-quick-check-offer]')!;
    expect(offer.textContent).toContain('이해도 확인 후 분석 (추천)');
    expect(offer.textContent).not.toContain('기존 프로필 사용');
  });
});
