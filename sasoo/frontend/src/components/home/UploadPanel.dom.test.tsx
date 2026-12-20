// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { ApiError } from '@/lib/api';
import UploadPanel from './UploadPanel';

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(), error: vi.fn(), analyze: vi.fn(), upload: vi.fn(),
}));
vi.mock('react-router', () => ({ useNavigate: () => mocks.navigate }));
vi.mock('@/components/Toast', () => ({ useToast: () => ({ toast: { error: mocks.error } }) }));
vi.mock('@/lib/api', async (original) => ({
  ...await original<typeof import('@/lib/api')>(),
  getSettings: async () => ({
    backend_mode: 'rust-development', upload_analysis_supported: true, auto_analyze: true,
  }),
  uploadPaper: mocks.upload, runAnalysis: mocks.analyze,
}));

it('opens the saved paper when automatic analysis needs approval', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('matchMedia', () => ({
    matches: false,
    media: '',
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
  const container = document.createElement('div');
  const root = createRoot(container);
  try {
    mocks.upload.mockResolvedValue({ id: 7 });
    mocks.analyze.mockRejectedValue(new ApiError(402, 'blocked'));
    await act(async () => root.render(<UploadPanel />));
    const input = container.querySelector('input')!;
    Object.defineProperty(input, 'files', { value: [new File(['pdf'], 'test.pdf')] });
    await act(async () => { input.dispatchEvent(new Event('change', { bubbles: true })); });
    const button = Array.from(container.querySelectorAll('button'))
      .find((item) => item.textContent?.includes('PDF 업로드 후 분석'));
    await act(async () => button!.click());
    expect(mocks.upload).toHaveBeenCalledTimes(1);
    expect(mocks.analyze).toHaveBeenCalledExactlyOnceWith('7');
    expect(mocks.error).toHaveBeenCalledWith(expect.stringContaining('PDF는 저장'));
    expect(mocks.navigate).toHaveBeenCalledWith('/workbench/7');
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
