// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ReadingRecordView, ReadingSessionView } from '@/lib/api';
import ReaderPanel from './ReaderPanel';
import ReadingRecordSection from '../ReadingRecordSection';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({ step: vi.fn(), get: vi.fn(), toggle: vi.fn(), reset: vi.fn() }));
vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  stepReadingSession: mocks.step,
  getReadingRecord: mocks.get,
  setReadingRecordEnabled: mocks.toggle,
  resetReadingRecord: mocks.reset,
}));

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

async function mount(node: React.ReactNode) {
  const container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => { root!.render(node); });
  return container;
}

describe('reader panel and record', () => {
  it('asks for the explanation only on click', async () => {
    mocks.step.mockResolvedValue({});
    const session = { session: { session_id: 's', state: 'published', revision: 3 } } as ReadingSessionView;
    const container = await mount(<ReaderPanel session={session} />);
    expect(mocks.step).not.toHaveBeenCalled();
    await act(async () => { container.querySelector<HTMLButtonElement>('[data-reader-explain]')!.click(); });
    expect(mocks.step).toHaveBeenCalledWith(session, 'explain');
  });

  it('renders math in the explanation', async () => {
    const session = {
      session: { session_id: 's', state: 'published', revision: 4 },
      explanation: { content: {
        headline: '핵심', summary_ko: '식은 $y = 2x + 1$이에요.', concept_notes: [], next_step_ko: '다음',
      } },
    } as unknown as ReadingSessionView;
    const container = await mount(<ReaderPanel session={session} />);
    expect(container.querySelector('.katex')).not.toBeNull();
    expect(container.textContent).not.toContain('$');
  });

  it('is off by default and needs a second click to reset', async () => {
    const record: ReadingRecordView = {
      enabled: false,
      concepts: [{ concept_id: 'phase retrieval', state: 'partial', evidence_count: 1, updated_at_ms: 0 }],
    };
    mocks.get.mockResolvedValue(record);
    mocks.toggle.mockResolvedValue({ ...record, enabled: true });
    mocks.reset.mockResolvedValue({ enabled: true, concepts: [] });
    const container = await mount(<ReadingRecordSection />);
    const toggle = container.querySelector<HTMLButtonElement>('[role="switch"]')!;
    expect(toggle.getAttribute('aria-checked')).toBe('false');
    await act(async () => { toggle.click(); });
    expect(mocks.toggle).toHaveBeenCalledWith(true);
    const reset = container.querySelector<HTMLButtonElement>('[data-reading-record-reset]')!;
    await act(async () => { reset.click(); });
    expect(mocks.reset).not.toHaveBeenCalled();
    await act(async () => { reset.click(); });
    expect(mocks.reset).toHaveBeenCalledOnce();
  });
});
