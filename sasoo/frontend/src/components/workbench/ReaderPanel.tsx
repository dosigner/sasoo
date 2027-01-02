import { useEffect, useState } from 'react';
import { getReadingSession, stepReadingSession, type ReadingSessionView } from '@/lib/api';
import { Markdown } from '../Markdown';
import { readerError } from './QuickCheck';

export interface ReaderPanelProps {
  session: ReadingSessionView;
  canMutate?: boolean;
  onSessionUpdated?: (session: ReadingSessionView) => void;
  /** Reopen the Quick Check dialog for an unfinished session. */
  onResume?: () => void;
}

const POLL_MS = 3000;

export default function ReaderPanel({ session, canMutate = true, onSessionUpdated, onResume }: ReaderPanelProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { state, session_id: id } = session.session;
  const explanation = session.explanation?.content;
  const waiting = state === 'analyzing' || (state === 'reader_ready' && Boolean(session.core_execution_id));

  // The server moves the session to published when it is read after the Core run ends.
  useEffect(() => {
    if (!waiting) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const next = await getReadingSession(id);
        if (cancelled) return;
        onSessionUpdated?.(next);
      } catch {
        // Keep the last known state and try again.
      }
      if (!cancelled) timer = setTimeout(poll, POLL_MS);
    };
    timer = setTimeout(poll, state === 'analyzing' ? POLL_MS : 0);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [id, onSessionUpdated, state, waiting]);

  const explain = async () => {
    setBusy(true);
    setError(null);
    try {
      // Await first: `callback?.(await ...)` would skip the call when there is no callback.
      const next = await stepReadingSession(session, 'explain');
      onSessionUpdated?.(next);
    } catch (err) {
      setError(readerError(err));
    } finally {
      setBusy(false);
    }
  };

  if (!['quiz_ready', 'reader_ready', 'analyzing', 'published'].includes(state)) return null;

  return (
    <section data-reader-panel aria-label="맞춤 해설" className="border-b border-border/45 pb-4">
      <h4 className="text-sm font-semibold tracking-tight text-fg">맞춤 해설</h4>
      {state === 'analyzing' && (
        <p role="status" className="mt-1.5 text-xs text-fg-muted">핵심 분석이 끝나면 해설을 만들 수 있어요.</p>
      )}
      {(state === 'quiz_ready' || state === 'reader_ready') && canMutate && (
        <button type="button" className="btn-ghost mt-2 px-3 py-1.5 text-xs" onClick={onResume}>
          {state === 'quiz_ready' ? '이해도 확인 이어하기' : '핵심 분석 시작'}
        </button>
      )}
      {state === 'published' && !explanation && canMutate && (
        <button
          type="button"
          data-reader-explain
          className="btn-primary mt-2 px-3 py-1.5 text-xs disabled:opacity-60"
          disabled={busy}
          onClick={() => void explain()}
        >
          {busy ? '해설을 만드는 중...' : '내 수준에 맞춘 해설 만들기'}
        </button>
      )}
      {error && <p role="alert" className="mt-2 text-xs text-danger-fg">{error}</p>}
      {explanation && (
        <div className="mt-2 space-y-2 text-sm leading-6 text-fg">
          <div className="font-semibold"><Markdown>{explanation.headline}</Markdown></div>
          <Markdown>{explanation.summary_ko}</Markdown>
          {explanation.concept_notes.length > 0 && (
            <dl className="space-y-1.5">
              {explanation.concept_notes.map((note) => (
                <div key={note.concept_id}>
                  <dt className="text-2xs font-medium text-fg-muted">{note.concept_id}</dt>
                  <dd><Markdown>{note.explanation_ko}</Markdown></dd>
                </div>
              ))}
            </dl>
          )}
          <div className="text-fg-muted"><Markdown>{explanation.next_step_ko}</Markdown></div>
        </div>
      )}
    </section>
  );
}
