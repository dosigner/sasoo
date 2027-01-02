// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { PaperSkimView, ReadingSessionView } from '@/lib/api';
import QuickCheck from './QuickCheck';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({ create: vi.fn(), step: vi.fn() }));
vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  createReadingSession: mocks.create,
  stepReadingSession: mocks.step,
}));

const view = (state: string, extra: Partial<ReadingSessionView> = {}) =>
  ({ session: { session_id: 's', state, revision: 1 }, ...extra }) as ReadingSessionView;
const quiz = {
  items: [1, 2, 3, 4, 5].map((n) => ({
    item_id: `q${n}`, stage: n === 5 ? 'transfer' : 'foundation', concept_id: `c${n}`,
    prompt: `질문 ${n}`, choices: ['가', '나', '다', '라'], allow_short_answer: n === 5,
  })),
};
const skim = { latest_session: null } as PaperSkimView;

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

async function mount(mode: 'quiz' | 'reuse', onCoreStarted = vi.fn()) {
  const container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(
      <QuickCheck paperId="8" skim={skim} mode={mode} onSessionUpdated={vi.fn()}
        onCoreStarted={onCoreStarted} onClose={vi.fn()} />,
    );
  });
  return container;
}
const click = async (element: Element) => {
  await act(async () => { (element as HTMLElement).click(); });
};
const button = (container: Element, text: string) =>
  [...container.querySelectorAll('button')].find((b) => b.textContent === text)!;
const steps = () => mocks.step.mock.calls.map((call) => call[1]);

describe('QuickCheck', () => {
  it('asks five questions with a separate unsure choice, submits, then starts Core', async () => {
    mocks.create.mockResolvedValue(view('skimmed'));
    mocks.step.mockImplementation(async (_s: unknown, step: string) =>
      step === 'quiz' ? view('quiz_ready', { quiz })
        : step === 'submit' ? view('reader_ready', {
          reader_plan: { source: 'quick_check', known_concepts: ['c1'], focus_concepts: ['c2'], reading_order: ['c2', 'c1'] },
        })
          : view('analyzing'));
    const started = vi.fn();
    const container = await mount('quiz', started);

    for (let n = 1; n <= 5; n += 1) {
      expect(container.textContent).toContain(`${n}/5`);
      const radios = container.querySelectorAll('input[type="radio"]');
      expect(radios).toHaveLength(5);
      expect(container.querySelector('textarea') !== null).toBe(n === 5);
      const next = button(container, n === 5 ? '제출' : '다음');
      expect(next.disabled).toBe(true);
      await click(radios[n === 2 ? 4 : 0]);
      await click(next);
    }
    const answers = mocks.step.mock.calls[1][2].answers;
    expect(answers).toHaveLength(5);
    expect(answers[1]).toMatchObject({ item_id: 'q2', dont_know: true });
    expect(answers[1].selected_index).toBeUndefined();
    expect(container.textContent).toContain('이미 아는 개념');
    expect(container.textContent).toContain('추천 독해 순서');
    expect(started).not.toHaveBeenCalled();

    await click(button(container, '분석 시작'));
    expect(steps()).toEqual(['quiz', 'submit', 'deep']);
    expect(started).toHaveBeenCalledOnce();
  });

  it('waits on an invalid quiz and lets the reader skip', async () => {
    mocks.create.mockResolvedValue(view('skimmed'));
    mocks.step.mockImplementation(async (_s: unknown, step: string) =>
      step === 'quiz' ? view('skimmed', { quiz_waiting: true })
        : step === 'reuse' ? view('reader_ready') : view('analyzing'));
    const started = vi.fn();
    const container = await mount('quiz', started);
    expect(container.textContent).toContain('문항을 제대로 만들지 못했어요');
    await click(button(container, '건너뛰고 분석'));
    expect(steps()).toEqual(['quiz', 'reuse', 'deep']);
    expect(started).toHaveBeenCalledOnce();
  });

  it('reuses the profile without asking for a quiz', async () => {
    mocks.create.mockResolvedValue(view('skimmed'));
    mocks.step.mockImplementation(async (_s: unknown, step: string) =>
      view(step === 'reuse' ? 'reader_ready' : 'analyzing'));
    await mount('reuse');
    expect(steps()).toEqual(['reuse', 'deep']);
  });
});
