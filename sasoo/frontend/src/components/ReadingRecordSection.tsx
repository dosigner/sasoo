import { useEffect, useState } from 'react';
import { Select, Toggle } from '@/components/ui';
import {
  editReadingConcept,
  getReadingRecord,
  resetReadingRecord,
  setReadingRecordEnabled,
  type ConceptMasteryState,
  type ReadingRecordView,
} from '@/lib/api';

const STATE_OPTIONS: { value: ConceptMasteryState; label: string }[] = [
  { value: 'demonstrated', label: '이해함' },
  { value: 'partial', label: '부분 이해' },
  { value: 'needs_support', label: '보충 필요' },
  { value: 'unknown', label: '미확인' },
];

/** Opt-in concept record. Saved on each change, apart from the profile form. */
export default function ReadingRecordSection() {
  const [record, setRecord] = useState<ReadingRecordView | null>(null);
  const [confirmReset, setConfirmReset] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const loaded = await getReadingRecord();
        if (!cancelled) setRecord(loaded);
      } catch {
        // Backends without the record endpoint simply do not show the section.
      }
    })();
    return () => { cancelled = true; };
  }, []);

  if (!record) return null;

  const apply = async (work: () => Promise<ReadingRecordView>) => {
    setBusy(true);
    setError(null);
    try {
      setRecord(await work());
    } catch {
      setError('학습 기록을 저장하지 못했어요.');
    } finally {
      setBusy(false);
      setConfirmReset(false);
    }
  };

  return (
    <section data-reading-record aria-label="장기 학습 기록" className="space-y-3 rounded-surface border border-border/65 bg-bg/70 p-4">
      <div className="flex items-start justify-between gap-3">
        <div>
          <h3 className="text-sm font-semibold text-fg">장기 학습 기록</h3>
          <p className="mt-0.5 text-xs text-fg-muted">
            켜면 이해도 확인에서 나온 개념별 상태만 저장해요. 직접 쓴 답은 저장하지 않아요.
          </p>
        </div>
        <Toggle
          ariaLabel="장기 학습 기록 저장"
          checked={record.enabled}
          disabled={busy}
          onChange={(enabled) => void apply(() => setReadingRecordEnabled(enabled))}
        />
      </div>
      {record.concepts.length > 0 && (
        <ul className="space-y-1.5">
          {record.concepts.map((concept) => (
            <li key={concept.concept_id} className="flex items-center justify-between gap-3 text-sm text-fg">
              <span className="min-w-0 truncate" title={concept.concept_id}>{concept.concept_id}</span>
              <span className="flex shrink-0 items-center gap-2">
                <span className="text-xs tabular-nums text-fg-muted">근거 {concept.evidence_count}</span>
                <Select
                  aria-label={`${concept.concept_id} 상태`}
                  value={concept.state}
                  options={STATE_OPTIONS}
                  disabled={busy}
                  onValueChange={(value) =>
                    void apply(() => editReadingConcept(concept.concept_id, value as ConceptMasteryState))}
                  className="text-xs"
                />
              </span>
            </li>
          ))}
        </ul>
      )}
      {error && <p role="alert" className="text-xs text-danger-fg">{error}</p>}
      {record.concepts.length > 0 && (
        <button
          type="button"
          data-reading-record-reset
          className="btn-ghost px-3 py-1.5 text-xs"
          disabled={busy}
          onClick={() => (confirmReset ? void apply(resetReadingRecord) : setConfirmReset(true))}
        >
          {confirmReset ? '정말 모두 지우기' : '전체 초기화'}
        </button>
      )}
    </section>
  );
}
