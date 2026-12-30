import { useState, useCallback } from 'react';
import type { EvidenceAnchor, EvidenceDisplayStatus, Recipe } from '@/lib/api';
import { S } from '@/lib/strings';
import { downloadBlob } from '@/lib/download';
import { AppIcon } from '@/components/icons';
import CascadeIn from '@/components/amicro/CascadeIn';
import { Badge, CopyButton, Tooltip } from '@/components/ui';
import { TableScrollContainer } from '@/components/Markdown';
import { formatRecipeParametersMarkdown, formatRecipeText } from '@/lib/copyFormatters';
import {
  attachEvidence,
  evidenceBadge,
  evidenceSummaryTone,
  evidenceTarget,
  evidenceTooltip,
  parseRecipeParameters,
  resolveDisplayStatus,
  summarizeAnchoredEvidence,
} from '@/lib/evidence';
import { generateCsvFromRecipe } from '@/lib/recipeCsv';
import { formatMetricValue } from '@/lib/synthesisBlocks';
import { stripRecipeStepNumber } from '@/lib/recipeSteps';
import '@/styles/tables-figures-audit.css';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

interface RecipeCardProps {
  recipe: Recipe | null;
  loading?: boolean;
  onJumpToEvidence?: (anchor: EvidenceAnchor) => void;
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function downloadCsv(content: string, filename: string) {
  const bom = '\uFEFF'; // UTF-8 BOM for Excel compatibility
  downloadBlob(filename, new Blob([bom + content], { type: 'text/csv;charset=utf-8;' }));
}

function statusTextClass(tone: ReturnType<typeof evidenceBadge>['tone']): string {
  switch (tone) {
    case 'success':
      return 'text-success-fg';
    case 'warning':
      return 'text-warning-fg';
    case 'danger':
      return 'text-danger-fg';
    case 'accent':
      return 'text-accent';
    default:
      return 'text-fg-muted';
  }
}

function isQuietUnverified(status: EvidenceDisplayStatus): boolean {
  return status === 'UNVERIFIED_NOT_RUN' || status === 'UNVERIFIED_NO_QUOTE' || status === 'UNVERIFIED_NO_TEXT_LAYER';
}

// ---------------------------------------------------------------------------
// Skeleton
// ---------------------------------------------------------------------------

function RecipeSkeleton() {
  return (
    <div className="card animate-pulse">
      <div className="flex items-center gap-2 mb-4">
        <div className="h-4 w-4 bg-border rounded-sm" />
        <div className="h-4 bg-border rounded-sm w-40" />
      </div>
      <div className="space-y-2">
        {[1, 2, 3, 4, 5].map((i) => (
          <div key={i} className="flex gap-4">
            <div className="h-3 bg-border rounded-sm w-24" />
            <div className="h-3 bg-border rounded-sm w-16" />
            <div className="h-3 bg-border rounded-sm w-20" />
            <div className="h-3 bg-border rounded-sm w-16" />
          </div>
        ))}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export default function RecipeCard({
  recipe,
  loading = false,
  onJumpToEvidence,
}: RecipeCardProps) {
  const [exported, setExported] = useState(false);

  const exportCsv = useCallback(() => {
    if (!recipe) return;
    const csv = generateCsvFromRecipe(recipe);
    const title = (recipe.recipe as Record<string, unknown>).title || 'recipe';
    const filename = `${String(title).replace(/[^a-zA-Z0-9]/g, '_').substring(0, 50)}.csv`;
    downloadCsv(csv, filename);
    setExported(true);
    setTimeout(() => setExported(false), 2000);
  }, [recipe]);

  if (loading) {
    return <RecipeSkeleton />;
  }

  if (!recipe) {
    return (
      <div>
        <h3 className="text-sm font-semibold text-fg mb-3 flex items-center gap-2">
          <AppIcon name="recipe" className="w-4 h-4 text-accent" />
          {S.recipe.title}
        </h3>
        <div className="workbench-empty-state">
          <AppIcon name="recipe" className="w-8 h-8 text-fg-muted mb-2" />
          <p className="text-sm text-fg-muted">
            {S.recipe.noRecipe}
          </p>
        </div>
      </div>
    );
  }

  const data = recipe.recipe as Record<string, unknown>;
  const title = (data.title as string) || 'Recipe';
  const objective = (data.objective as string) || '';
  const materials = (data.materials as string[]) || [];
  const steps = (data.steps as string[]) || [];
  const criticalNotes = (data.critical_notes as string[]) || [];
  const missingInfo = (data.missing_info as string[]) || [];
  const conditionLabels: Record<string, string> = {
    preprocessing: '전처리/정규화', sampling: '입력 분포와 sampling',
    target_loss: '학습 target/loss', evaluation: '평가식과 단위 보정', solver: 'solver와 허용오차',
  };
  const confidence = data.confidence as number | undefined;
  const reproducibilityScore = data.reproducibility_score as number | undefined;

  // 파라미터 파싱은 lib/evidence.ts로 옮겼다 — 백엔드 검증기와 규칙을 맞추고 단위 테스트를 붙이기 위해.
  const parameters = parseRecipeParameters(data.parameters);
  const anchored = attachEvidence(parameters, recipe.evidence ?? null);
  const evidenceSummary = recipe.evidence?.summary ?? null;
  // 배지는 백엔드 summary 원본이 아니라 화면에 실제 붙은 anchored 결과로 센다 —
  // fail-closed로 숨겨진 앵커가 있으면 백엔드 summary와 표 숫자가 어긋난다.
  const evidenceCounts = summarizeAnchoredEvidence(anchored);
  const foundOtherPageCount = anchored.filter(
    ({ anchor }) => resolveDisplayStatus(anchor) === 'UNVERIFIED_PAGE_MISMATCH',
  ).length;
  const notRunCount = anchored.filter(
    ({ anchor }) => resolveDisplayStatus(anchor) === 'UNVERIFIED_NOT_RUN',
  ).length;
  const allNotRun = anchored.length > 0 && notRunCount === anchored.length;
  const otherUnverifiedCount = Math.max(
    0,
    anchored.length - evidenceCounts.verified - foundOtherPageCount - notRunCount,
  );
  const allValuesCompactNumeric =
    parameters.length > 0 &&
    parameters.every((row) => {
      const formatted = formatMetricValue(row);
      return formatted.length > 0 && formatted.length <= 18 && /\d/.test(formatted);
    });

  return (
    <div>
      {/* Header */}
      <div className="flex items-center justify-between gap-2 mb-3">
        <h3 className="flex items-center gap-2 text-sm font-semibold text-fg">
          <AppIcon name="recipe" className="w-4 h-4 text-accent" />
          {title}
        </h3>
        <div className="flex items-center gap-1">
          <CopyButton
            text={() => formatRecipeText(recipe)}
            label="레시피 전체 복사"
            textLabel="복사"
          />
          <button
            type="button"
            onClick={exportCsv}
            className="btn-ghost text-xs px-2 py-1"
            title={S.recipe.exportCsv}
          >
            {exported ? (
              <>
                <AppIcon name="success" className="w-3.5 h-3.5 text-success" />
                {S.recipe.exported}
              </>
            ) : (
              <>
                <AppIcon name="download" className="w-3.5 h-3.5" />
                {S.recipe.exportCsv}
              </>
            )}
          </button>
        </div>
      </div>

      {/* Scores */}
      {(confidence !== undefined || reproducibilityScore !== undefined) && (
        <CascadeIn index={0}>
        <div className="card p-3 mb-3 flex items-center gap-4">
          {confidence !== undefined && (
            <div className="text-xs text-fg-muted">
              {S.recipe.confidence}{' '}
              <span className="text-fg font-mono font-medium tabular-nums">{(confidence * 100).toFixed(0)}%</span>
            </div>
          )}
          {reproducibilityScore !== undefined && (
            <div className="text-xs text-fg-muted">
              {S.recipe.reproducibility}{' '}
              <span className="text-fg font-mono font-medium tabular-nums">{(reproducibilityScore * 100).toFixed(0)}%</span>
            </div>
          )}
        </div>
        </CascadeIn>
      )}

      {/* Objective */}
      {objective && (
        <CascadeIn index={1}>
        <div className="card p-3 mb-3 flex items-start justify-between gap-2">
          <p className="min-w-0 flex-1 text-xs text-fg-secondary leading-relaxed">
            <span className="font-semibold text-fg">{S.recipe.objective} </span>
            {objective}
          </p>
          <CopyButton text={objective} label="목표 복사" size="xs" />
        </div>
        </CascadeIn>
      )}

      {/* Materials */}
      <details className="card p-3 mb-3">
        <summary className="text-xs font-medium">재현 조건 점검: {recipe.reproduction_check?.status === 'needs_review' ? '원문 대조 필요' : '완전성 미검증'}</summary>
        <p className="mt-2 text-xs text-fg-muted">파라미터 인용 검사와 별개입니다. 원문 조건 검색은 누락 후보를 찾으며, 검색 실패로 저자의 미보고를 확정하지 않습니다.</p>
        {recipe.reproduction_check?.items.map((item) => (
          <div key={item.topic} className="mt-2 text-xs">
            <p>{conditionLabels[item.topic] ?? item.topic}: {item.status === 'source_not_located' ? '원문 조건을 찾지 못함, 적용 여부 미검증' : item.status === 'text_present' ? '같은 텍스트 확인, 의미 미검증' : '누락 또는 미보고 충돌 후보, 대조 필요'}</p>
            {item.conflicts.map((c) => <p key={c.path} className="text-danger">{c.path}: {c.claim}</p>)}
            {item.evidence.filter((e) => e.status === 'needs_review').map((e, i) => <pre key={i} className="mt-1 whitespace-pre-wrap break-words text-fg-muted">PDF p.{e.page}: {e.quote}</pre>)}
          </div>
        ))}
      </details>
      {materials.length > 0 && (
        <CascadeIn index={2}>
        <div className="card p-3 mb-3">
          <div className="mb-2 flex items-center justify-between gap-2">
            <h4 className="text-xs font-medium text-fg-muted">{S.recipe.materials}</h4>
            <CopyButton text={materials.map((m) => `- ${m}`).join('\n')} label="재료 복사" size="xs" />
          </div>
          <ul className="space-y-1">
            {materials.map((m, i) => (
              <li key={i} className="text-xs text-fg-muted flex items-start gap-1.5">
                <span className="text-accent mt-0.5">-</span>
                {m}
              </li>
            ))}
          </ul>
        </div>
        </CascadeIn>
      )}

      {/* Parameters Table or No Parameters Warning (single CascadeIn index 3) */}
      <CascadeIn index={3}>
      {parameters.length > 0 ? (
        <div className="card p-0 overflow-hidden mb-3">
          <div className="px-3 py-2 border-b border-border bg-surface flex flex-wrap items-center justify-between gap-2">
            <h4 className="text-xs font-semibold text-fg-secondary tabular-nums">
              {S.recipe.parameters} ({parameters.length})
            </h4>
            <div className="flex flex-wrap items-center gap-1.5">
              {evidenceSummary && (
                <Badge variant={evidenceSummaryTone(evidenceCounts.verified, evidenceCounts.total)}>
                  {S.recipe.evidence.summaryBadge(evidenceCounts.verified, evidenceCounts.total)}
                </Badge>
              )}
              <CopyButton
                text={() => formatRecipeParametersMarkdown(parameters, recipe.evidence ?? null)}
                label="파라미터 Markdown 복사"
                textLabel="Markdown"
                size="xs"
              />
              <button
                type="button"
                onClick={exportCsv}
                className="btn-ghost text-2xs px-2 py-1"
                title={S.recipe.exportCsv}
              >
                {exported ? (
                  <>
                    <AppIcon name="success" className="w-3 h-3 text-success" />
                    {S.recipe.exported}
                  </>
                ) : (
                  <>
                    <AppIcon name="download" className="w-3 h-3" />
                    {S.recipe.exportCsv}
                  </>
                )}
              </button>
            </div>
          </div>

          {/* Concise top verification summary strip (avoids 30 repeated badges while keeping DEC-012 honesty) */}
          <div
            className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border/60 bg-bg/45 px-3 py-2 text-xs text-fg-muted tabular-nums"
            data-recipe-evidence-summary="true"
          >
            {allNotRun ? (
              <>
                <span className="inline-flex items-center gap-1.5 font-medium text-fg-secondary">
                  <AppIcon name="info" className="h-3.5 w-3.5 text-fg-muted" />
                  전체 {parameters.length}개 항목 · {S.recipe.evidence.status.UNVERIFIED_NOT_RUN}
                </span>
                <span className="text-2xs text-fg-muted">{S.recipe.evidence.notRunNotice}</span>
              </>
            ) : (
              <>
                <span className="inline-flex items-center gap-1.5 text-success-fg font-medium">
                  <span className="h-2 w-2 rounded-full bg-success" aria-hidden="true" />
                  {S.recipe.evidence.status.VERIFIED} {evidenceCounts.verified}건
                </span>
                {foundOtherPageCount > 0 && (
                  <span className="inline-flex items-center gap-1.5 text-warning-fg font-medium">
                    <span className="h-2 w-2 rounded-full bg-warning" aria-hidden="true" />
                    {S.recipe.evidence.status.UNVERIFIED_PAGE_MISMATCH} {foundOtherPageCount}건
                  </span>
                )}
                {otherUnverifiedCount > 0 && (
                  <span className="inline-flex items-center gap-1.5 text-fg-secondary">
                    <span className="h-2 w-2 rounded-full bg-danger" aria-hidden="true" />
                    미확인 {otherUnverifiedCount}건
                  </span>
                )}
                {notRunCount > 0 && (
                  <span className="inline-flex items-center gap-1.5 text-fg-muted">
                    <span className="h-2 w-2 rounded-full bg-border" aria-hidden="true" />
                    {S.recipe.evidence.status.UNVERIFIED_NOT_RUN} {notRunCount}건
                  </span>
                )}
              </>
            )}
          </div>

          <TableScrollContainer
            scrollKey="recipe-parameters"
            embedded
            capped={parameters.length > 8}
            ariaLabel={S.recipe.parameters}
          >
            <table className="w-full min-w-[540px] text-xs">
              <thead>
                <tr>
                  <th scope="col" className="w-10 text-right">{S.analysis.md.paramNum}</th>
                  <th scope="col">{S.analysis.md.paramName}</th>
                  <th scope="col" className={allValuesCompactNumeric ? 'text-right' : undefined}>
                    {S.analysis.md.paramValue}
                  </th>
                  <th scope="col">{S.recipe.evidence.column}</th>
                </tr>
              </thead>
              <tbody>
                {anchored.map(({ row, anchor }) => {
                  const status = resolveDisplayStatus(anchor);
                  const badge = evidenceBadge(status);
                  const target = evidenceTarget(anchor);
                  const quiet = isQuietUnverified(status);
                  return (
                    <tr key={row.index}>
                      <td className="text-right font-mono tabular-nums text-fg-muted">{row.index + 1}</td>
                      <td>
                        <div className="text-sm font-medium text-fg">{row.name || '-'}</div>
                        {row.notes && (
                          <div className="mt-0.5 text-xs leading-relaxed text-fg-muted">{row.notes}</div>
                        )}
                      </td>
                      <td
                        className={`font-mono text-sm font-medium text-fg tabular-nums ${
                          allValuesCompactNumeric ? 'text-right' : ''
                        }`}
                      >
                        {formatMetricValue(row) || '-'}
                      </td>
                      <td>
                        <div className="flex min-w-[132px] flex-col items-start gap-1 whitespace-nowrap">
                          <Tooltip
                            content={<span className="block max-w-xs whitespace-pre-wrap">{evidenceTooltip(anchor)}</span>}
                          >
                            {quiet ? (
                              <span
                                tabIndex={0}
                                aria-label={badge.label}
                                className="inline-flex cursor-help items-center gap-1.5 text-2xs text-fg-muted focus-visible:rounded-sm focus-visible:outline-2 focus-visible:outline-accent"
                              >
                                <span className="h-1.5 w-1.5 rounded-full bg-border" aria-hidden="true" />
                                {status === 'UNVERIFIED_NOT_RUN' ? '미실행' : badge.label}
                              </span>
                            ) : (
                              <span
                                tabIndex={0}
                                aria-label={badge.label}
                                className={`inline-flex cursor-help items-center gap-1 text-xs font-medium focus-visible:rounded-sm focus-visible:outline-2 focus-visible:outline-accent ${statusTextClass(badge.tone)}`}
                              >
                                <AppIcon name={badge.icon} className="w-3.5 h-3.5 shrink-0" />
                                {badge.label}
                              </span>
                            )}
                          </Tooltip>
                          {anchor && target && onJumpToEvidence && (
                            <button
                              type="button"
                              onClick={() => onJumpToEvidence(anchor)}
                              className="btn-ghost gap-1 px-1.5 py-0.5 text-2xs font-medium"
                              title={S.recipe.evidence.jump}
                            >
                              <AppIcon name="arrow-right" className="w-3 h-3 shrink-0" />
                              {S.recipe.evidence.jumpLabel}
                              {target.kind === 'confirmed'
                                ? ` ${S.recipe.evidence.confirmedPage(target.page)}`
                                : target.kind === 'found'
                                  ? S.recipe.evidence.foundPage(target.page)
                                  : S.recipe.evidence.candidatePage(target.page)}
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </TableScrollContainer>
        </div>
      ) : (
        <div className="card p-3 mb-3 border-warning/20 bg-warning/5">
          <p className="text-xs text-warning-fg">
            {S.recipe.noParams}
          </p>
        </div>
      )}
      </CascadeIn>

      {/* Steps */}
      {steps.length > 0 && (
        <CascadeIn index={4}>
        <div className="card p-3 mb-3">
          <div className="mb-2 flex items-center justify-between gap-2">
            <h4 className="text-xs font-medium text-fg-muted">{S.recipe.steps}</h4>
            <CopyButton
              text={steps.map((step, i) => `${i + 1}. ${stripRecipeStepNumber(step)}`).join('\n')}
              label="절차 복사"
              size="xs"
            />
          </div>
          <ol className="space-y-1.5">
            {steps.map((step, i) => (
              <li key={i} className="text-xs text-fg-muted leading-relaxed">
                <span className="text-accent font-medium mr-1">{i + 1}.</span>
                {stripRecipeStepNumber(step)}
              </li>
            ))}
          </ol>
        </div>
        </CascadeIn>
      )}

      {/* Critical Notes */}
      {criticalNotes.length > 0 && (
        <CascadeIn index={5}>
        <div className="mb-3">
          <div className="mb-2 flex items-center justify-between gap-2">
            <h4 className="text-xs font-medium text-fg-muted">{S.recipe.criticalNotes}</h4>
            <CopyButton
              text={criticalNotes.map((note) => `- ${note}`).join('\n')}
              label="주의사항 복사"
              size="xs"
            />
          </div>
          <div className="space-y-1.5">
            {criticalNotes.map((note, index) => (
              <div
                key={index}
                className="flex items-start gap-2 bg-warning/5 border border-warning/20 rounded-control px-3 py-2"
              >
                <AppIcon name="warning" className="w-3.5 h-3.5 text-warning mt-0.5 shrink-0" />
                <p className="text-xs text-warning-fg leading-relaxed">
                  {note}
                </p>
              </div>
            ))}
          </div>
        </div>
        </CascadeIn>
      )}

      {/* Missing Info */}
      {missingInfo.length > 0 && (
        <CascadeIn index={6}>
        <div className="card p-3 mb-3 border-danger/20 bg-danger/5">
          <div className="mb-1.5 flex items-center justify-between gap-2">
            <h4 className="text-xs font-medium text-danger-fg">{S.recipe.missingInfo}</h4>
            <CopyButton
              text={missingInfo.map((info) => `- ${info}`).join('\n')}
              label="누락 정보 복사"
              size="xs"
            />
          </div>
          <p className="mb-2 text-xs text-danger-fg">분석이 확인하지 못한 항목입니다. 저자가 보고하지 않았다는 판단은 검증되지 않았습니다.</p>
          <ul className="space-y-1">
            {missingInfo.map((info, index) => (
              <li key={index} className="text-xs text-danger-fg flex items-start gap-1.5">
                <span className="text-danger-fg mt-0.5">?</span>
                {info}
              </li>
            ))}
          </ul>
        </div>
        </CascadeIn>
      )}
    </div>
  );
}
