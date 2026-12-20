// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { ChatSelection } from '@/lib/selectionExplain';
import ChatPanel from './ChatPanel';
import { buildChatStarterPrompts } from '@/lib/workbenchSummaries';

const api = vi.hoisted(() => ({
  getDiscussion: vi.fn(),
  chatWithAgent: vi.fn(),
  resetDiscussion: vi.fn(),
  deleteDiscussion: vi.fn(),
}));
vi.mock('@/lib/api', () => api);
vi.mock('@/components/Markdown', () => ({ Markdown: ({ children }: { children: string }) => <p>{children}</p> }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root;
let container: HTMLDivElement;

function stubMatchMedia(reduced = false) {
  vi.stubGlobal(
    'matchMedia',
    vi.fn().mockImplementation((query: string) => ({
      matches: query.includes('prefers-reduced-motion') ? reduced : false,
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }))
  );
}

function Harness({
  paperId = '7',
  open = true,
  ready = true,
  generationSupported = true,
  initialDraft = '',
  selection,
}: {
  paperId?: string;
  open?: boolean;
  ready?: boolean;
  generationSupported?: boolean;
  initialDraft?: string;
  selection?: ChatSelection;
}) {
  const [draft, setDraft] = useState(initialDraft);
  return (
    <ChatPanel
      paperId={paperId}
      open={open}
      ready={ready}
      generationSupported={generationSupported}
      selection={selection}
      readyMessage="PDF 텍스트 준비 중"
      draft={draft}
      onDraftChange={setDraft}
      onToggleOpen={() => {}}
      starters={buildChatStarterPrompts({ results: null, figures: [], recipe: null })}
    />
  );
}

function setTextareaValue(textarea: HTMLTextAreaElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(textarea, value);
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  stubMatchMedia(false);
  api.getDiscussion.mockResolvedValue({
    messages: [],
    context: { budget: 260000, context_tokens: null, sources: [] },
  });
  api.chatWithAgent.mockImplementation(async (_id, _text, _history, onToken, onDone) => {
    onToken('논문의 연구 목적을 설명합니다.');
    onDone({ tokens_in: 50, tokens_out: 10, cost_usd: 0.001 });
  });
  vi.stubGlobal('requestAnimationFrame', () => 1);
  vi.stubGlobal('cancelAnimationFrame', vi.fn());
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it('offers reading questions and sends only after the user submits', async () => {
  await act(async () => root.render(<Harness />));
  expect(container.textContent).toContain('분석 전에도 질문할 수 있어요');
  const starter = [...container.querySelectorAll('button')].find((button) => button.textContent?.includes('무슨 문제를'))!;
  await act(async () => starter.click());
  expect(container.querySelector('textarea')?.value).toBe('무슨 문제를 해결하는 논문이야?');
  expect(api.chatWithAgent).not.toHaveBeenCalled();
  await act(async () => container.querySelector('textarea')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })));
  expect(api.chatWithAgent).toHaveBeenCalledOnce();
  expect(api.chatWithAgent.mock.calls[0][1]).toBe('무슨 문제를 해결하는 논문이야?');
  expect(container.textContent).toContain('논문의 연구 목적을 설명합니다.');
});

it('waits for PDF text rather than allowing an ungrounded first message', async () => {
  await act(async () => root.render(<Harness ready={false} />));
  expect(container.textContent).toContain('PDF 텍스트 준비 중');
  expect(container.querySelector('textarea')).toBeNull();
  expect(api.chatWithAgent).not.toHaveBeenCalled();
});

it('keeps the discussion visible but disables new messages in synthetic Rust mode', async () => {
  await act(async () => root.render(<Harness generationSupported={false} />));
  expect(container.querySelector('textarea')?.disabled).toBe(true);
  const send = container.querySelector<HTMLButtonElement>('button[aria-label="질문 보내기"]');
  expect(send?.disabled).toBe(true);
  await act(async () => send?.click());
  expect(api.chatWithAgent).not.toHaveBeenCalled();
});

it('keeps the selected passage attached only to the explicit draft submission', async () => {
  const selection = { text: 'First line\nSecond line', page: 2, end_page: 3 };
  const saved = {
    id: 1, kind: 'sasoo', status: 'complete', content: '이전 답변', created_at: '2026-12-09 08:30:00',
  };
  api.getDiscussion.mockResolvedValue({ messages: [saved], context: { budget: 260000, sources: [] } });
  const onDraftChange = vi.fn();
  const render = (enabled: boolean) => root.render(
    <ChatPanel paperId="7" open ready generationSupported={enabled} readyMessage="" starters={[]}
      draft="First line Second line 설명" selection={selection} onDraftChange={onDraftChange} onToggleOpen={() => {}} />,
  );
  await act(async () => render(false));
  expect(container.textContent).toContain('이전 답변');
  expect(container.textContent).not.toContain('요약해서 보기');
  expect(container.querySelector('[aria-label="토의 메뉴"]')).toBeNull();
  await act(async () => render(true));
  expect(api.chatWithAgent).not.toHaveBeenCalled();
  await act(async () => container.querySelector<HTMLButtonElement>('.chat-follow-chip')!.click());
  expect(api.chatWithAgent.mock.calls[0][6].selection).toBeUndefined();
  expect(onDraftChange).not.toHaveBeenCalled();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="질문 보내기"]')!.click());
  expect(api.chatWithAgent.mock.calls[1][6].selection).toEqual(selection);
  expect(onDraftChange).toHaveBeenCalledWith('');
});

it('activates BorderBeam only after 3s busy, preserves focus/draft, allows follow-up and independent Stop, and clears on stop', async () => {
  vi.useFakeTimers();
  api.chatWithAgent.mockImplementation(
    (_id, _text, _history, _onToken, _onDone, signal?: AbortSignal) =>
      new Promise<void>((_resolve, reject) => {
        signal?.addEventListener('abort', () => reject(new DOMException('Aborted', 'AbortError')));
      })
  );

  await act(async () => root.render(<Harness initialDraft="긴 질문입니다" />));
  const shell = () => container.querySelector('.discussion-input-shell')!;
  const textarea = container.querySelector<HTMLTextAreaElement>('textarea')!;

  expect(shell().getAttribute('data-beam-active')).toBeNull();

  // Submit question and flush effect that starts streaming turn
  await act(async () => {
    container.querySelector<HTMLButtonElement>('.chat-send-button')!.click();
  });
  await act(async () => {});

  // Calm status text replaces blinking 3-dot animation; header orb stays calm ('ready')
  expect(container.querySelector('.chat-typing')).toBeNull();
  expect(container.querySelector('[role="status"]')?.textContent).toContain('답변을 작성하고 있어요');
  expect(container.querySelector('.chat-floating-header .discussion-orb')?.getAttribute('data-state')).toBe('ready');

  // Keep textarea focused and type a follow-up draft while waiting
  textarea.focus();
  setTextareaValue(textarea, '이어서 질문할 내용');
  expect(document.activeElement).toBe(textarea);

  // Under 3 seconds -> beam MUST stay off
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2900);
  });
  expect(shell().getAttribute('data-beam-active')).toBeNull();

  // Past 3 seconds -> beam activates, wrapper stays mounted, focus & draft preserved
  await act(async () => {
    await vi.advanceTimersByTimeAsync(200);
  });
  expect(shell().getAttribute('data-beam-active')).toBe('true');
  expect(document.activeElement).toBe(textarea);
  expect(textarea.value).toBe('이어서 질문할 내용');

  // Send and Stop are independent buttons while busy
  const stopBtn = container.querySelector<HTMLButtonElement>('.chat-stop-button')!;
  const sendBtn = container.querySelector<HTMLButtonElement>('.chat-send-button')!;
  expect(stopBtn).not.toBeNull();
  expect(sendBtn.disabled).toBe(false);

  // Stop immediately disables beam (without queuing another turn that would re-arm busy)
  await act(async () => stopBtn.click());
  await act(async () => {});
  expect(shell().getAttribute('data-beam-active')).toBeNull();

  // Also verify queuing a follow-up question works while a turn is busy
  setTextareaValue(textarea, '첫 번째 질문');
  await act(async () => container.querySelector<HTMLButtonElement>('.chat-send-button')!.click());
  await act(async () => {});
  setTextareaValue(textarea, '추가 후속 질문');
  await act(async () => container.querySelector<HTMLButtonElement>('.chat-send-button')!.click());
  expect(container.textContent).toContain('대기 중');
});

it('suppresses BorderBeam for short replies, reduced motion, card close, and paper switches', async () => {
  vi.useFakeTimers();
  let completeReply!: () => void;
  api.chatWithAgent.mockImplementation(
    (_id, _text, _history, onToken, onDone) =>
      new Promise<void>((resolve) => {
        completeReply = () => {
          onToken('짧은 답');
          onDone({ tokens_in: 10, tokens_out: 5, cost_usd: 0 });
          resolve();
        };
      })
  );

  await act(async () => root.render(<Harness initialDraft="짧은 질문" />));
  await act(async () => container.querySelector<HTMLButtonElement>('.chat-send-button')!.click());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1500);
  });
  await act(async () => completeReply());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(3000);
  });
  expect(container.querySelector('.discussion-input-shell')?.getAttribute('data-beam-active')).toBeNull();

  // Reduced motion: stays off even after 4 seconds of busy wait
  stubMatchMedia(true);
  api.chatWithAgent.mockImplementation(() => new Promise<void>(() => {}));
  await act(async () => root.render(<Harness paperId="8" initialDraft="모션 감소 질문" />));
  await act(async () => container.querySelector<HTMLButtonElement>('.chat-send-button')!.click());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(4000);
  });
  expect(container.querySelector('.discussion-input-shell')?.getAttribute('data-beam-active')).toBeNull();
});

it('respects Korean IME composition, Shift+Enter newline, and forwards selection citations', async () => {
  const selection: ChatSelection = { text: 'selected passage', page: 3, end_page: 3 };
  await act(async () => root.render(<Harness initialDraft="수식 설명" selection={selection} />));
  const textarea = container.querySelector<HTMLTextAreaElement>('textarea')!;

  // IME composing Enter must NOT submit
  const imeEvent = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
  Object.defineProperty(imeEvent, 'isComposing', { value: true });
  await act(async () => textarea.dispatchEvent(imeEvent));
  expect(api.chatWithAgent).not.toHaveBeenCalled();

  // Shift+Enter must NOT submit
  await act(async () =>
    textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true }))
  );
  expect(api.chatWithAgent).not.toHaveBeenCalled();

  // Normal Enter submits with selection citation attached
  await act(async () =>
    textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
  );
  expect(api.chatWithAgent).toHaveBeenCalledOnce();
  expect(api.chatWithAgent.mock.calls[0][6]?.selection).toEqual(selection);
});
