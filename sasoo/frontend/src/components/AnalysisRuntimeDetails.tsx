import type { AnalysisResults, AnalysisStatus, StageCompletion } from '@/lib/api';
import { analysisNeedsReconciliation } from '@/lib/analysisRuntime';
import { Markdown } from './Markdown';
import { CopyButton } from '@/components/ui';

const LABELS: Record<StageCompletion['stage'], string> = {
  screening: '스크리닝', citation: '인용 분석', visual: '시각 자료', recipe: '레시피',
  deep_dive: '심층 분석', synthesis: '종합', visualization: '시각화', review_map: '리뷰 지도',
};

export default function AnalysisRuntimeDetails({ status, results }: {
  status: AnalysisStatus | null; results: AnalysisResults | null;
}) {
  if (status?.runtime_state === undefined) return null;
  const unknown = analysisNeedsReconciliation(status) || status.usage_unknown === true || status.total_cost_usd == null
    || status.total_tokens_in == null || status.total_tokens_out == null;
  const previous = Object.entries(results?.previous_results ?? {}).filter(([, value]) => value !== null);
  return (
    <div className="mt-2 space-y-2 text-xs">
      <p className="text-fg-secondary" role="status" aria-label="분석 사용량">
        비용: {unknown ? 'Unknown' : `$${status.total_cost_usd!.toFixed(4)}`}
        {' / '}입력 토큰: {unknown ? 'Unknown' : status.total_tokens_in}
        {' / '}출력 토큰: {unknown ? 'Unknown' : status.total_tokens_out}
      </p>
      {unknown && <p className="text-fg-muted">사용량을 확인하지 못해요. 비용이 0이라는 뜻은 아니에요.</p>}
      {previous.length > 0 && (
        <details className="rounded-surface border border-border/60 px-3 py-2">
          <summary className="cursor-pointer text-fg-secondary focus-visible:outline-2 focus-visible:outline-accent">
            이전 성공 결과 ({previous.length})
          </summary>
          <p className="mt-2 text-fg-muted">이전 실행에서 보존된 결과의 발췌예요. 이번 실행의 완료 상태나 사용량에 포함하지 않아요.</p>
          <ul className="mt-2 max-h-64 space-y-3 overflow-y-auto" aria-label="이전 실행 결과" tabIndex={0}>
            {previous.map(([phase, value]) => {
              const excerpt = ['summary', 'problem_sentence', 'method_sentence', 'problem_definition', 'title', 'objective', 'quality_summary', 'field_overview']
                .map((key) => value?.[key]).filter((text): text is string => typeof text === 'string' && text.length > 0).join('\n\n');
              return <li key={phase}>
                <div className="flex items-center justify-between gap-2">
                  <p className="font-medium text-fg">{LABELS[phase as StageCompletion['stage']] ?? phase}: Previous</p>
                  {excerpt && <CopyButton text={excerpt} label="이전 결과 발췌 복사" size="xs" />}
                </div>
                {excerpt ? <Markdown>{excerpt}</Markdown> : <p className="text-fg-muted">이전 결과가 저장돼 있어요. 이 화면에서는 본문 발췌를 제공하지 않아요.</p>}
              </li>;
            })}
          </ul>
        </details>
      )}
    </div>
  );
}
