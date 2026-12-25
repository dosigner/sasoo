// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter, Route, Routes } from 'react-router';
import { expect, it, vi } from 'vitest';
import Workbench from './Workbench';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({
  getPaper: vi.fn().mockResolvedValue({ id: 1, title: 'Example', status: 'pending', text_ready: true, visual_ready: false }),
  refresh: vi.fn(),
  setTerminalState: vi.fn(),
}));
vi.mock('@/lib/api', async (actual) => ({
  ...await actual<typeof import('@/lib/api')>(),
  getPaper: mocks.getPaper,
  getPdfUrl: () => '/example.pdf',
}));
vi.mock('@/hooks/useAnalysis', () => ({ useAnalysis: () => ({
  status: null, results: null, figures: null, tables: null, recipe: null,
  mermaid: null, visualizations: null, synthesis: null, refreshSynthesis: vi.fn(),
  refresh: mocks.refresh, isRunning: false, error: null, startAnalysis: vi.fn(),
}) }));
vi.mock('@/hooks/useWorkbenchAnalysisControls', () => ({ useWorkbenchAnalysisControls: () => ({
  showAnalysisConfirm: false, setShowAnalysisConfirm: vi.fn(), openAnalysisConfirm: vi.fn(),
  handleStartAnalysis: vi.fn(), handleCancelAnalysis: vi.fn(), canStartAnalysis: false,
  terminalState: null, setTerminalState: mocks.setTerminalState,
}) }));
vi.mock('@/components/Toast', () => ({ useToast: () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }) }));
vi.mock('@/lib/agents', () => ({ getAgentMeta: () => null, getAllAgents: () => [] }));
vi.mock('@/components/ReadingGuideProvider', () => ({ default: ({ children }: { children: React.ReactNode }) => children }));
vi.mock('@/components/AnalysisPanel', () => ({ default: () => <div>Analysis</div> }));
vi.mock('@/components/ChatPanel', () => ({ default: () => null }));
vi.mock('@/components/PdfViewer', async () => {
  const { useState } = await import('react');
  function MockPdfViewer() {
    const [page, setPage] = useState(1);
    return <button type="button" onClick={() => setPage(page + 1)}>PDF page {page}</button>;
  }
  return { default: MockPdfViewer };
});

it('keeps the PDF viewer state mounted while its panel is hidden', async () => {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => root.render(<MemoryRouter initialEntries={['/workbench/1']}>
    <Routes><Route path="/workbench/:id" element={<Workbench />} /></Routes>
  </MemoryRouter>));
  const pdfButton = [...container.querySelectorAll('button')].find((button) => button.textContent === 'PDF page 1')!;
  expect(pdfButton).toBeDefined();
  act(() => pdfButton.click());
  expect(pdfButton.textContent).toBe('PDF page 2');

  act(() => container.querySelector<HTMLButtonElement>('[aria-label="PDF 숨기기"]')!.click());
  expect(container.contains(pdfButton)).toBe(true);
  expect(pdfButton.closest('[aria-hidden="true"][inert]')).not.toBeNull();
  act(() => container.querySelector<HTMLButtonElement>('[aria-label="PDF 표시"]')!.click());
  expect(pdfButton.textContent).toBe('PDF page 2');
  expect(pdfButton.closest('[aria-hidden="true"]')).toBeNull();

  act(() => root.unmount());
  container.remove();
});
