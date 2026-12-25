// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import ReportExport from './ReportExport';
import { getAnalysisReport } from '@/lib/api';
import { downloadReport } from '@/lib/reportExport';

vi.mock('@/lib/api', () => ({ getAnalysisReport: vi.fn() }));
vi.mock('@/lib/reportExport', () => ({ downloadReport: vi.fn() }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.resetAllMocks();
});

function renderExport(supported = true) {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const mounted = createRoot(container);
  root = mounted;
  act(() => mounted.render(<ReportExport paperId="7" supported={supported} />));
  return container;
}

it('reads the report only on explicit export and passes the chosen format to download', async () => {
  const report = { paper_id: 7, title: 'fixture', markdown: '질문과 답', generated_at: '2026-01-01T00:00:00Z' };
  vi.mocked(getAnalysisReport).mockResolvedValue(report);
  const container = renderExport();
  expect(getAnalysisReport).not.toHaveBeenCalled();
  const select = container.querySelector('select');
  if (!select) throw new Error('Missing format control');
  act(() => {
    select.value = 'html';
    select.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await act(async () => container.querySelector('button')?.click());
  expect(getAnalysisReport).toHaveBeenCalledExactlyOnceWith('7');
  expect(downloadReport).toHaveBeenCalledExactlyOnceWith(report, 'html');
  expect(container.querySelector('[role="status"]')?.textContent).toContain('다운로드를 시작했어요');
});

it('disables report export when the Rust route is unavailable', async () => {
  const container = renderExport(false);
  expect(container.querySelector('button')?.disabled).toBe(true);
  expect(container.querySelector('[role="status"]')?.textContent).toContain('현재 실행 환경에서는 보고서 내보내기를 지원하지 않아요.');
  expect(container.querySelector('[role="status"]')?.textContent).not.toContain('Unsupported');
  await act(async () => container.querySelector('button')?.click());
  expect(getAnalysisReport).not.toHaveBeenCalled();
});

it('reports an export failure without starting a download', async () => {
  vi.mocked(getAnalysisReport).mockRejectedValue(new Error('No saved report'));
  const container = renderExport();
  await act(async () => container.querySelector('button')?.click());
  expect(downloadReport).not.toHaveBeenCalled();
  expect(container.querySelector('[role="status"]')?.textContent).toContain('내보내지 못했어요');
  expect(container.querySelector('button')?.disabled).toBe(false);
});

it('downloads the Markdown returned by the report API without rewriting evidence', async () => {
  const report = {
    paper_id: 7,
    title: '검증',
    generated_at: '2026-01-02T00:00:00+00:00',
    markdown: '# Analysis Report: 검증\n\n### Figure 2 (p. 3)\n\n**Total Cost:** 미확인',
  };
  vi.mocked(getAnalysisReport).mockResolvedValue(report);
  const container = renderExport();
  await act(async () => container.querySelector('button')?.click());
  expect(downloadReport).toHaveBeenCalledExactlyOnceWith(report, 'md');
});
