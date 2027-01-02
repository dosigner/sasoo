// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { beforeEach, expect, it, vi } from 'vitest';
import { ApiError } from '@/lib/api';
import { S } from '@/lib/strings';
import UploadPanel from './UploadPanel';

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(), error: vi.fn(), analyze: vi.fn(), upload: vi.fn(),
  skim: vi.fn(), settings: vi.fn(),
}));
vi.mock('react-router', () => ({ useNavigate: () => mocks.navigate }));
vi.mock('@/components/Toast', () => ({ useToast: () => ({ toast: { error: mocks.error } }) }));
vi.mock('@/lib/api', async (original) => ({
  ...await original<typeof import('@/lib/api')>(),
  getSettings: mocks.settings, getPaperSkim: mocks.skim,
  uploadPaper: mocks.upload, runAnalysis: mocks.analyze,
}));

const AUTO = { backend_mode: 'rust-development', upload_analysis_supported: true, auto_analyze: true };

async function uploadOnce(label: string) {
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
    await act(async () => root.render(<UploadPanel />));
    const input = container.querySelector('input')!;
    Object.defineProperty(input, 'files', { value: [new File(['pdf'], 'test.pdf')] });
    await act(async () => { input.dispatchEvent(new Event('change', { bubbles: true })); });
    const button = Array.from(container.querySelectorAll('button'))
      .find((item) => item.textContent?.includes(label));
    await act(async () => button!.click());
    expect(mocks.upload).toHaveBeenCalledTimes(1);
    expect(mocks.navigate).toHaveBeenCalledWith('/workbench/7');
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
}

beforeEach(() => {
  vi.resetAllMocks();
  mocks.settings.mockResolvedValue(AUTO);
  mocks.skim.mockResolvedValue({ familiarity: { familiarity: 'familiar' } });
});

it('opens the saved paper when automatic analysis needs approval', async () => {
  mocks.analyze.mockRejectedValue(new ApiError(402, 'blocked'));
  await uploadOnce('PDF 업로드 후 분석');
  expect(mocks.analyze).toHaveBeenCalledExactlyOnceWith('7');
  expect(mocks.error).toHaveBeenCalledWith(expect.stringContaining('PDF는 저장'));
});

it.each([
  ['unfamiliar', 0],
  ['profile_unset', 1],
  ['familiar', 1],
])('auto analysis with a %s field starts %i runs', async (familiarity, runs) => {
  mocks.skim.mockResolvedValue({ familiarity: { familiarity } });
  await uploadOnce('PDF 업로드 후 분석');
  expect(mocks.analyze).toHaveBeenCalledTimes(runs);
});

it('keeps auto analysis when the local skim fails', async () => {
  mocks.skim.mockRejectedValue(new Error('offline'));
  await uploadOnce('PDF 업로드 후 분석');
  expect(mocks.analyze).toHaveBeenCalledTimes(1);
});

it('does not analyze in the packaged app when auto analysis is off', async () => {
  mocks.settings.mockResolvedValue({ ...AUTO, backend_mode: 'rust', auto_analyze: false });
  await uploadOnce(S.upload.uploadBtn);
  expect(mocks.analyze).not.toHaveBeenCalled();
});
