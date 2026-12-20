// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { UploadResponse } from '@/lib/api';
import UploadPanel from './UploadPanel';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const apiMocks = vi.hoisted(() => ({
  getSettings: vi.fn(),
  uploadPaper: vi.fn(),
  updatePaper: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  ApiError: class ApiError extends Error {},
  getSettings: apiMocks.getSettings,
  uploadPaper: apiMocks.uploadPaper,
  updatePaper: apiMocks.updatePaper,
}));
vi.mock('@/lib/agents', () => ({ getAgentMeta: () => null, getAllAgents: () => [] }));
vi.mock('@/components/Toast', () => ({
  useToast: () => ({ toast: { success: apiMocks.toastSuccess, error: apiMocks.toastError } }),
}));

let root: Root | null = null;
let container: HTMLDivElement | null = null;
let reducedMotionMatches = false;

function stubMatchMedia() {
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    configurable: true,
    value: (query: string) => ({
      matches: query === '(prefers-reduced-motion: reduce)' ? reducedMotionMatches : false,
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }),
  });
}

async function renderPanel(paperCount = 0) {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(
      <MemoryRouter>
        <UploadPanel paperCount={paperCount} />
      </MemoryRouter>
    );
  });
  return container;
}

function selectFilesOnInput(input: HTMLInputElement, files: File[]) {
  Object.defineProperty(input, 'files', { configurable: true, value: files });
  act(() => {
    input.dispatchEvent(new Event('change', { bubbles: true }));
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  reducedMotionMatches = false;
  stubMatchMedia();
  apiMocks.getSettings.mockResolvedValue({ default_explanation_level: 'masters' });
  apiMocks.uploadPaper.mockResolvedValue({
    id: 1,
    title: 'Example Paper',
    domain: 'ai_ml',
    agent_used: 'general',
  } satisfies Partial<UploadResponse>);
  apiMocks.updatePaper.mockResolvedValue(undefined);
});

afterEach(() => {
  vi.useRealTimers();
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

describe('UploadPanel unified PDF dropzone', () => {
  it('consolidates unselected state into one span-only button with external file input and opens picker once per click', async () => {
    const host = await renderPanel(0);
    const buttons = [...host.querySelectorAll('button')];
    expect(buttons).toHaveLength(1);

    const dropzone = host.querySelector<HTMLButtonElement>('[data-upload-dropzone]')!;
    expect(dropzone).toBe(buttons[0]);
    expect(dropzone.querySelectorAll('div, p, h1, h2, h3, button, input')).toHaveLength(0);
    expect(dropzone.textContent).toContain('PDF 선택');
    expect(dropzone.textContent).toContain('PDF만 올릴 수 있어요');
    expect(dropzone.textContent).toContain('최대 50.0 MB');

    const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
    expect(input).not.toBeNull();
    expect(dropzone.contains(input)).toBe(false);

    const clickSpy = vi.spyOn(input, 'click').mockImplementation(() => {});
    act(() => dropzone.click());
    expect(clickSpy).toHaveBeenCalledTimes(1);

    // Keyboard activation (Enter/Space on native button fires click once)
    act(() => dropzone.click());
    expect(clickSpy).toHaveBeenCalledTimes(2);
    clickSpy.mockRestore();
  });

  it('uses compact returning layout when papers already exist', async () => {
    const host = await renderPanel(5);
    const section = host.querySelector('section')!;
    expect(section.getAttribute('data-upload-density')).toBe('returning');
    const dropzone = host.querySelector<HTMLButtonElement>('[data-upload-dropzone]')!;
    expect(dropzone.classList.contains('upload-dropzone--returning')).toBe(true);
    expect(dropzone.textContent).toContain('PDF 선택');
  });

  it('handles cancel, invalid file validation, drop without drag flicker, clear, and retry', async () => {
    const host = await renderPanel(0);
    const section = host.querySelector('section')!;
    const dropzone = host.querySelector<HTMLButtonElement>('[data-upload-dropzone]')!;
    const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;

    // Cancel picker (no files selected) -> stays idle without error
    selectFilesOnInput(input, []);
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(host.querySelector('[data-upload-dropzone]')).not.toBeNull();

    // Invalid file type -> alert shown, stays unselected
    selectFilesOnInput(input, [new File(['hello'], 'notes.txt', { type: 'text/plain' })]);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain('PDF 파일만');
    expect(host.querySelector('[data-upload-dropzone]')).not.toBeNull();

    // Empty PDF file -> alert shown
    selectFilesOnInput(input, [new File([], 'empty.pdf', { type: 'application/pdf' })]);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain('비어 있어요');

    // Drag enter/leave across child span does not clear dragging prematurely
    const innerSpan = dropzone.querySelector('span')!;
    act(() => {
      section.dispatchEvent(new Event('dragenter', { bubbles: true, cancelable: true }));
      innerSpan.dispatchEvent(new Event('dragenter', { bubbles: true, cancelable: true }));
      innerSpan.dispatchEvent(new Event('dragleave', { bubbles: true, cancelable: true }));
    });
    expect(section.getAttribute('data-dragging')).toBe('true');

    // Drop valid PDF -> clears drag & error, shows filename & size
    const pdf = new File(['%PDF-1.7 sample'], 'quadruped.pdf', { type: 'application/pdf' });
    const dropEvent = new Event('drop', { bubbles: true, cancelable: true }) as DragEvent;
    Object.defineProperty(dropEvent, 'dataTransfer', { value: { files: [pdf] } });
    act(() => section.dispatchEvent(dropEvent));

    expect(section.getAttribute('data-dragging')).toBeNull();
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(host.textContent).toContain('quadruped.pdf');
    expect(host.textContent).toContain('15 B');

    // Clear file returns to dropzone
    const clearBtn = [...host.querySelectorAll('button')].find((b) => b.textContent === '선택 해제')!;
    act(() => clearBtn.click());
    expect(host.querySelector('[data-upload-dropzone]')).not.toBeNull();

    // Select again -> fail upload -> retry succeeds
    selectFilesOnInput(input, [pdf]);
    apiMocks.uploadPaper.mockRejectedValueOnce(new Error('네트워크 오류'));
    const uploadBtn = [...host.querySelectorAll('button')].find((b) => b.textContent?.includes('아카이브에 추가'))!;
    await act(async () => uploadBtn.click());
    expect(host.querySelector('[role="alert"]')?.textContent).toContain('네트워크 오류');

    const retryBtn = [...host.querySelectorAll('button')].find((b) => b.textContent === '다시 시도')!;
    await act(async () => retryBtn.click());
    expect(apiMocks.uploadPaper).toHaveBeenCalledTimes(2);
    expect(host.textContent).toContain('Example Paper');
  });

  it('never displays analysis completed while parsing after 100% upload', async () => {
    let resolveUpload!: (res: UploadResponse) => void;
    let progressCb: ((pct: number) => void) | undefined;
    apiMocks.uploadPaper.mockImplementation((_file: File, onProgress?: (pct: number) => void) => {
      progressCb = onProgress;
      return new Promise<UploadResponse>((resolve) => {
        resolveUpload = resolve;
      });
    });

    const host = await renderPanel(0);
    const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
    selectFilesOnInput(input, [new File(['%PDF'], 'parsing-test.pdf', { type: 'application/pdf' })]);

    const uploadBtn = [...host.querySelectorAll('button')].find((b) => b.textContent?.includes('아카이브에 추가'))!;
    act(() => uploadBtn.click());

    // Reach 100% upload -> transitions to parsing
    act(() => progressCb?.(100));
    const section = host.querySelector('section')!;
    expect(section.getAttribute('data-upload-stage')).toBe('parsing');
    expect(host.textContent).toContain('논문 구조와 분야를 읽고 있어요...');
    expect(host.textContent).not.toContain('분석 완료');
    expect(host.textContent).not.toContain('워크벤치 열기');

    await act(async () => {
      resolveUpload({
        id: 2,
        title: 'Parsed Paper',
        domain: 'ai_ml',
        agent_used: 'ai_ml',
        status: 'pending',
        folder_name: 'parsed',
      } as UploadResponse);
    });
    expect(section.getAttribute('data-upload-stage')).toBe('classified');
  });

  it('keeps entered options while closed content is inert', async () => {
    const host = await renderPanel(0);
    const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
    selectFilesOnInput(input, [new File(['pdf'], 'paper.pdf', { type: 'application/pdf' })]);

    const upload = [...host.querySelectorAll('button')].find((button) => button.textContent?.includes('아카이브에 추가'))!;
    await act(async () => upload.click());

    const toggle = host.querySelector<HTMLButtonElement>('[aria-expanded="false"][aria-label="분석 옵션 펼치기"]')!;
    const options = host.querySelector('.analysis-options')!;
    expect(options.hasAttribute('inert')).toBe(true);
    expect(options.getAttribute('aria-hidden')).toBe('true');

    act(() => toggle.click());
    expect(options.hasAttribute('inert')).toBe(false);
    const textarea = options.querySelector('textarea')!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(textarea, '수식 유도');
      textarea.dispatchEvent(new Event('input', { bubbles: true }));
    });
    act(() => toggle.click());
    expect(options.hasAttribute('inert')).toBe(true);
    act(() => toggle.click());
    expect(options.querySelector('textarea')?.value).toBe('수식 유도');
  });

  it('activates bottom parsing BorderBeam only after 3s of indeterminate parsing and clears on finish or reduced motion', async () => {
    vi.useFakeTimers();
    let resolveUpload!: (res: UploadResponse) => void;
    let progressCb: ((pct: number) => void) | undefined;
    apiMocks.uploadPaper.mockImplementation((_file: File, onProgress?: (pct: number) => void) => {
      progressCb = onProgress;
      return new Promise<UploadResponse>((resolve) => {
        resolveUpload = resolve;
      });
    });

    const host = await renderPanel(2);
    const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
    selectFilesOnInput(input, [new File(['%PDF'], 'long-parse.pdf', { type: 'application/pdf' })]);

    const uploadBtn = [...host.querySelectorAll('button')].find((b) => b.textContent?.includes('아카이브에 추가'))!;
    act(() => uploadBtn.click());

    // Uploading with numeric progressbar (even >3s) must never trigger parsing beam
    act(() => progressCb?.(45));
    act(() => {
      vi.advanceTimersByTime(4000);
    });
    const statusShell = host.querySelector('.upload-status-shell')!;
    expect(statusShell.getAttribute('data-parsing-beam-active')).toBeNull();

    // Reach 100% -> parsing stage starts, beam stays off for first 3 seconds
    act(() => progressCb?.(100));
    act(() => {
      vi.advanceTimersByTime(2900);
    });
    expect(statusShell.getAttribute('data-parsing-beam-active')).toBeNull();
    expect(host.querySelector('.shimmer-label')).toBeNull();

    // Past 3 seconds of parsing -> beam turns on
    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(statusShell.getAttribute('data-parsing-beam-active')).toBe('true');
    expect(host.textContent).not.toContain('분석 완료');

    // Finish parsing -> status shell unmounts cleanly
    await act(async () => {
      resolveUpload({
        id: 7,
        title: 'Long Parsed Paper',
        domain: 'ai_ml',
        agent_used: 'ai_ml',
        status: 'pending',
        folder_name: 'long-parsed',
      } as UploadResponse);
    });
    expect(host.querySelector('.upload-status-shell')).toBeNull();

    // Reduced motion keeps parsing beam off even past 3 seconds
    act(() => root?.unmount());
    root = null;
    container?.remove();
    container = null;
    reducedMotionMatches = true;
    stubMatchMedia();

    const reducedHost = await renderPanel(0);
    const reducedInput = reducedHost.querySelector<HTMLInputElement>('input[type="file"]')!;
    selectFilesOnInput(reducedInput, [new File(['%PDF'], 'reduced.pdf', { type: 'application/pdf' })]);
    const reducedUploadBtn = [...reducedHost.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('아카이브에 추가')
    )!;
    act(() => reducedUploadBtn.click());
    act(() => progressCb?.(100));
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(reducedHost.querySelector('.upload-status-shell')?.getAttribute('data-parsing-beam-active')).toBeNull();
  });
});
