// Lucian UX/UI Prompt #454 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/#454

import { useEffect, useRef } from 'react';
import type { AnalysisPhase, PhaseInfo, StageCompletion } from '@/lib/api';
import { STAGE_LABELS, STAGE_NAMES, type StepSegmentStatus } from '@/lib/workbenchSummaries';
import { S } from '@/lib/strings';
import { AppIcon } from '@/components/icons';
import '@/styles/workbench-tabs-progress.css';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

interface ProgressTrackerProps {
  phases: PhaseInfo[];
  completionChecks?: StageCompletion[];
  /** 핵심 단계를 누르면 그 결과가 있는 섹션이나 탭으로 이동한다. 대기 중인 단계는 누를 수 없다. */
  onSelect?: (phase: AnalysisPhase) => void;
  /** 핵심 5단계 + 추가 산출물 3종을 선택할 때 사용한다. */
  onSelectStage?: (stage: StageCompletion['stage']) => void;
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

// 상태부 진행 레일(STAGE_NAMES)과 동일한 단계명을 재사용해 표기를 통일한다.
const PHASE_META: Record<AnalysisPhase, { label: string }> = {
  screening: { label: STAGE_NAMES[0] },
  citation: { label: STAGE_NAMES[1] },
  visual: { label: STAGE_NAMES[2] },
  recipe: { label: STAGE_NAMES[3] },
  deep_dive: { label: STAGE_NAMES[4] },
};

const DELIVERABLE_STAGES: ReadonlyArray<'synthesis' | 'visualization' | 'review_map'> = [
  'synthesis',
  'visualization',
  'review_map',
];

const STATUS_LABELS: Record<StepSegmentStatus, string> = {
  pending: '대기',
  running: '실행 중',
  completed: '완료',
  partial: '부분 완료',
  skipped: S.status.skipped,
  cancelled: S.status.cancelled,
  error: '실패',
  missing: '산출물 없음',
  unsupported: '미지원',
};

function StepNode({ status, justCompleted }: { status: StepSegmentStatus; justCompleted?: boolean }) {
  if (status === 'completed') {
    return (
      <AppIcon
        name="success"
        className={`h-3.5 w-3.5 shrink-0 text-success ${justCompleted ? 'motion-success' : ''}`}
      />
    );
  }
  if (status === 'error' || status === 'missing') {
    return <AppIcon name="error" className="h-3.5 w-3.5 shrink-0 text-danger" />;
  }
  if (status === 'partial') {
    return <AppIcon name="warning" className="h-3.5 w-3.5 shrink-0 text-warning" />;
  }
  if (status === 'running') {
    return <span className="phase-step-spinner" />;
  }
  return (
    <span
      className={`phase-step-dot ${
        status === 'skipped' || status === 'unsupported' ? 'phase-step-dot--skipped' : ''
      }`}
    />
  );
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

// 진행 상태 상세 패널 내부의 5+3 세로 단계 목록이다. Lucian #454의 세로 타임라인 구조를
// Sasoo 토큰으로 이식하되 데모 타이머 없이 실제 백엔드 phase + completion_checks 상태를 반영한다.
export default function ProgressTracker({
  phases,
  completionChecks,
  onSelect,
  onSelectStage,
}: ProgressTrackerProps) {
  const previousStatuses = useRef(new Map(phases.map((phase) => [phase.phase, phase.status])));

  useEffect(() => {
    previousStatuses.current = new Map(phases.map((phase) => [phase.phase, phase.status]));
  }, [phases]);

  const checkMap = new Map(completionChecks?.map((check) => [check.stage, check]) ?? []);
  const deliverableChecks = DELIVERABLE_STAGES
    .map((stage) => checkMap.get(stage))
    .filter((check): check is StageCompletion => Boolean(check));

  return (
    <div>
      <ol className="phase-steps" aria-label={S.workbench.statusRailTitle}>
        {phases.map((phase) => {
          const meta = PHASE_META[phase.phase];
          if (!meta) return null;
          const matchingCheck = checkMap.get(phase.phase);
          const resolvedStatus: StepSegmentStatus =
            phase.status === 'running'
              ? 'running'
              : matchingCheck && matchingCheck.status !== 'completed'
                ? matchingCheck.status
                : phase.status;
          const running = resolvedStatus === 'running';
          const justCompleted =
            resolvedStatus === 'completed' && previousStatuses.current.get(phase.phase) === 'running';
          const detailText = phase.error_message?.trim() || matchingCheck?.reason?.trim() || null;
          const showDetail =
            Boolean(detailText)
            && (resolvedStatus === 'error'
              || resolvedStatus === 'missing'
              || resolvedStatus === 'partial'
              || resolvedStatus === 'skipped'
              || resolvedStatus === 'unsupported');
          const canClick = Boolean((onSelectStage || onSelect) && resolvedStatus !== 'pending');

          return (
            <li key={phase.phase} className="phase-step" data-phase-status={resolvedStatus}>
              <div className="phase-step-row">
                <button
                  type="button"
                  onClick={() => {
                    if (onSelectStage) onSelectStage(phase.phase);
                    else onSelect?.(phase.phase);
                  }}
                  disabled={!canClick}
                  aria-current={running ? 'step' : undefined}
                  className="phase-step-btn"
                >
                  <span className="phase-step-node" aria-hidden="true">
                    <StepNode status={resolvedStatus} justCompleted={justCompleted} />
                  </span>
                  <span className="phase-step-label">{meta.label}</span>
                </button>
                <span className="phase-step-state" data-phase-state={resolvedStatus}>
                  {STATUS_LABELS[resolvedStatus]}
                </span>
              </div>
              {showDetail && (
                <p
                  className={`phase-step-detail ${
                    resolvedStatus === 'error' || resolvedStatus === 'missing'
                      ? 'phase-step-detail--error'
                      : resolvedStatus === 'partial'
                        ? 'phase-step-detail--warning'
                        : ''
                  }`}
                >
                  {detailText}
                </p>
              )}
            </li>
          );
        })}
      </ol>

      {deliverableChecks.length > 0 && (
        <div className="phase-deliverables-group" data-deliverables-group>
          <p className="phase-deliverables-heading">추가 산출물 ({deliverableChecks.length})</p>
          <ul className="phase-steps phase-steps--deliverables" aria-label="추가 산출물 상태">
            {deliverableChecks.map((check) => {
              const status: StepSegmentStatus = check.status;
              const label = check.label || STAGE_LABELS[check.stage];
              const reason = check.reason?.trim() || null;
              const showReason =
                Boolean(reason)
                && (status === 'error'
                  || status === 'missing'
                  || status === 'partial'
                  || status === 'skipped'
                  || status === 'unsupported');
              const canClick = Boolean(
                onSelectStage
                && (status === 'completed' || status === 'partial' || status === 'error' || status === 'missing'),
              );

              return (
                <li key={check.stage} className="phase-step" data-phase-status={status}>
                  <div className="phase-step-row">
                    <button
                      type="button"
                      onClick={() => onSelectStage?.(check.stage)}
                      disabled={!canClick}
                      className="phase-step-btn"
                    >
                      <span className="phase-step-node" aria-hidden="true">
                        <StepNode status={status} />
                      </span>
                      <span className="phase-step-label">{label}</span>
                    </button>
                    <span className="phase-step-state" data-phase-state={status}>
                      {STATUS_LABELS[status]}
                    </span>
                  </div>
                  {showReason && (
                    <p
                      className={`phase-step-detail ${
                        status === 'error' || status === 'missing'
                          ? 'phase-step-detail--error'
                          : status === 'partial'
                            ? 'phase-step-detail--warning'
                            : ''
                      }`}
                    >
                      {reason}
                    </p>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </div>
  );
}
