import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { Markdown } from '../Markdown';
import {
  ApiError,
  createReadingSession,
  stepReadingSession,
  type PaperSkimView,
  type QuizAnswer,
  type ReadingSessionView,
} from '@/lib/api';

export type QuickCheckMode = 'quiz' | 'reuse';

export interface QuickCheckProps {
  paperId: string;
  skim: PaperSkimView;
  mode: QuickCheckMode;
  onSessionUpdated: (session: ReadingSessionView) => void;
  /** The Core run was accepted; the caller starts polling and closes the dialog. */
  onCoreStarted: () => void;
  onClose: () => void;
}

const INLINE = { p: ({ children }: { children?: ReactNode }) => <>{children}</> };

/** Model text with math. Glossary tooltips stay off so they cannot hint at the answer. */
function QuizText({ children }: { children: string }) {
  return <Markdown terminology={false} components={INLINE}>{children}</Markdown>;
}

const REUSABLE = ['skimmed', 'screened', 'quiz_ready', 'reader_ready'];

export function readerError(err: unknown): string {
  if (err instanceof ApiError && err.status === 409) {
    return err.message || '다른 화면에서 상태가 바뀌었어요. 닫고 다시 열어 주세요.';
  }
  return err instanceof Error ? err.message : '요청을 처리하지 못했어요.';
}

function ConceptList({ title, items }: { title: string; items: string[] }) {
  if (items.length === 0) return null;
  return (
    <div>
      <h4 className="text-2xs font-medium text-fg-muted">{title}</h4>
      <ul className="mt-0.5 list-inside list-disc text-sm text-fg">
        {items.map((item) => <li key={item}>{item}</li>)}
      </ul>
    </div>
  );
}

export default function QuickCheck({
  paperId,
  skim,
  mode,
  onSessionUpdated,
  onCoreStarted,
  onClose,
}: QuickCheckProps) {
  const [session, setSession] = useState<ReadingSessionView | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [index, setIndex] = useState(0);
  const [answers, setAnswers] = useState<Record<string, QuizAnswer>>({});
  const started = useRef(false);

  const run = useCallback(async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (err) {
      setError(readerError(err));
    } finally {
      setBusy(false);
    }
  }, []);

  const accept = useCallback((next: ReadingSessionView) => {
    setSession(next);
    onSessionUpdated(next);
    return next;
  }, [onSessionUpdated]);

  const startCore = useCallback(async (current: ReadingSessionView) => {
    let next = current;
    if (next.session.state !== 'reader_ready') {
      next = accept(await stepReadingSession(next, 'reuse'));
    }
    accept(await stepReadingSession(next, 'deep'));
    onCoreStarted();
  }, [accept, onCoreStarted]);

  useEffect(() => {
    if (started.current) return;
    started.current = true;
    void run(async () => {
      const latest = skim.latest_session;
      const reusable = latest
        && REUSABLE.includes(latest.session.state)
        && latest.session.document_revision === skim.document_revision
        && latest.session.provider_profile === skim.active_model.profile_key;
      const current = accept(reusable ? latest : await createReadingSession(paperId, {
        request_id: `create-${crypto.randomUUID()}`,
        bootstrap_from_legacy_screening: true,
      }));
      if (mode === 'reuse') await startCore(current);
      else if (current.session.state === 'skimmed' || current.session.state === 'screened') {
        accept(await stepReadingSession(current, 'quiz'));
      }
    });
  }, [accept, mode, paperId, run, skim, startCore]);

  const state = session?.session.state;
  const items = state === 'quiz_ready' ? session?.quiz?.items ?? [] : [];
  const item = items[index];
  const answer = item ? answers[item.item_id] : undefined;
  const answered = Boolean(
    answer && (answer.selected_index !== undefined || answer.dont_know || answer.short_answer?.trim()),
  );
  const last = index === items.length - 1;

  const patch = (change: Partial<QuizAnswer>) => {
    if (!item) return;
    setAnswers((prev) => ({
      ...prev,
      [item.item_id]: { ...prev[item.item_id], ...change, item_id: item.item_id },
    }));
  };

  const next = (event: FormEvent) => {
    event.preventDefault();
    if (!session || !answered || busy) return;
    if (!last) {
      setIndex(index + 1);
      return;
    }
    const payload = items.flatMap((entry) => {
      const given = answers[entry.item_id];
      if (!given) return [];
      const text = given.short_answer?.trim();
      return [{ ...given, short_answer: text || undefined }];
    });
    void run(async () => {
      accept(await stepReadingSession(session, 'submit', { answers: payload }));
    });
  };

  const plan = state === 'reader_ready' ? session?.reader_plan : null;
  const skippable = state === 'skimmed' || state === 'screened' || state === 'quiz_ready';

  return (
    <div data-quick-check aria-busy={busy}>
      <h3 className="mb-1 text-lg font-semibold text-fg">이해도 확인</h3>
      <p className="mb-4 text-xs text-fg-muted">
        답은 해설을 맞추는 데만 써요. 핵심 분석에는 넣지 않아요.
      </p>

      {busy && <p role="status" className="mb-3 text-sm text-fg-muted">처리하는 중이에요...</p>}
      {error && <p role="alert" className="mb-3 text-sm text-danger-fg">{error}</p>}

      {!busy && session?.quiz_waiting && (
        <p role="status" className="mb-3 text-sm text-warning-fg">
          문항을 제대로 만들지 못했어요. 다시 시도하거나 건너뛰고 분석할 수 있어요.
        </p>
      )}

      {item && (
        <form onSubmit={next} className="space-y-3">
          <p className="text-2xs font-medium tabular-nums text-fg-muted">{index + 1}/{items.length}</p>
          <fieldset key={item.item_id} disabled={busy} className="space-y-1.5">
            <legend className="mb-2 text-sm font-semibold text-fg"><QuizText>{item.prompt}</QuizText></legend>
            {[...item.choices, '모르겠어요'].map((choice, choiceIndex) => {
              const unsure = choiceIndex === item.choices.length;
              return (
                <label
                  key={choiceIndex}
                  className={`flex cursor-pointer items-start gap-2 rounded-control border border-border/65 bg-bg/70 px-3 py-2 text-sm text-fg${unsure ? ' mt-3' : ''}`}
                >
                  <input
                    type="radio"
                    name={item.item_id}
                    className="mt-1"
                    autoFocus={choiceIndex === 0}
                    checked={unsure
                      ? Boolean(answer?.dont_know)
                      : answer?.selected_index === choiceIndex}
                    onChange={() => patch(unsure
                      ? { dont_know: true, selected_index: undefined }
                      : { dont_know: false, selected_index: choiceIndex })}
                  />
                  <div className="min-w-0"><QuizText>{choice}</QuizText></div>
                </label>
              );
            })}
          </fieldset>
          {item.allow_short_answer && (
            <label className="block text-xs text-fg-muted">
              직접 설명해 보기 (선택)
              <textarea
                className="input mt-1 resize-y text-sm"
                rows={3}
                maxLength={2000}
                disabled={busy}
                value={answer?.short_answer ?? ''}
                onChange={(event) => patch({ short_answer: event.target.value })}
              />
            </label>
          )}
          <div className="flex gap-2">
            <button
              type="button"
              className="btn-ghost px-3 py-1.5 text-xs"
              disabled={busy || index === 0}
              onClick={() => setIndex(index - 1)}
            >
              이전
            </button>
            <button type="submit" className="btn-primary flex-1 py-1.5 text-sm disabled:opacity-60" disabled={busy || !answered}>
              {last ? '제출' : '다음'}
            </button>
          </div>
        </form>
      )}

      {plan && (
        <div className="space-y-3">
          {plan.source === 'profile' ? (
            <p className="text-sm text-fg">저장된 프로필 기준으로 해설을 맞춰요.</p>
          ) : (
            <>
              <ConceptList title="이미 아는 개념" items={plan.known_concepts} />
              <ConceptList title="함께 볼 개념" items={plan.focus_concepts} />
              <ConceptList title="추천 독해 순서" items={plan.reading_order} />
            </>
          )}
          <button
            type="button"
            className="btn-primary w-full py-2 text-sm disabled:opacity-60"
            disabled={busy}
            onClick={() => session && void run(() => startCore(session))}
          >
            분석 시작
          </button>
        </div>
      )}

      <div className="mt-4 flex justify-end gap-2">
        {session && skippable && !busy && (
          <>
            {session.quiz_waiting && state !== 'quiz_ready' && (
              <button
                type="button"
                className="btn-ghost px-3 py-1.5 text-xs"
                onClick={() => void run(async () => { accept(await stepReadingSession(session, 'quiz')); })}
              >
                다시 시도
              </button>
            )}
            <button
              type="button"
              data-quick-check-skip
              className="btn-ghost px-3 py-1.5 text-xs"
              onClick={() => void run(() => startCore(session))}
            >
              건너뛰고 분석
            </button>
          </>
        )}
        <button type="button" className="btn-ghost px-3 py-1.5 text-xs" onClick={onClose}>닫기</button>
      </div>
    </div>
  );
}
