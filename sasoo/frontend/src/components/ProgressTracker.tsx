// Lucian UX/UI Prompt #454 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/#454

import { useEffect, useRef } from 'react';
import type { PhaseInfo, AnalysisPhase, PhaseStatusValue } from '@/lib/api';
import { STAGE_NAMES } from '@/lib/workbenchSummaries';
import { S } from '@/lib/strings';
import AppIcon from '@/components/icons/AppIcon';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

interface ProgressTrackerProps {
  phases: PhaseInfo[];
  /** 단계를 누르면 그 결과가 있는 섹션이나 탭으로 이동한다. 대기 중인 단계는 누를 수 없다. */
  onSelect?: (phase: AnalysisPhase) => void;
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

const STATUS_LABELS: Record<PhaseStatusValue, string> = {
  pending: '대기',
  running: '실행 중',
  completed: '완료',
  partial: 'Partial',
  skipped: S.status.skipped,
  error: '실패',
};

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

// 진행 상태 상세 패널 내부의 세로 단계 목록이다. Lucian #454의 세로 타임라인 구조를
// Sasoo 토큰으로 이식하되 데모 타이머 없이 실제 백엔드 phase 상태만 반영한다.
export default function ProgressTracker({ phases, onSelect }: ProgressTrackerProps) {
  const previousStatuses = useRef(new Map(phases.map((phase) => [phase.phase, phase.status])));

  useEffect(() => {
    previousStatuses.current = new Map(phases.map((phase) => [phase.phase, phase.status]));
  }, [phases]);

  return (
    <ol className="phase-steps" aria-label={S.workbench.statusRailTitle}>
      {phases.map((phase) => {
        const meta = PHASE_META[phase.phase];
        if (!meta) return null;
        const running = phase.status === 'running';
        const justCompleted =
          phase.status === 'completed' && previousStatuses.current.get(phase.phase) === 'running';
        const showDetail =
          Boolean(phase.error_message) && (phase.status === 'error' || phase.status === 'skipped');

        return (
          <li key={phase.phase} className="phase-step" data-phase-status={phase.status}>
            <div className="phase-step-row">
              <button
                type="button"
                onClick={() => onSelect?.(phase.phase)}
                disabled={!onSelect || phase.status === 'pending'}
                aria-current={running ? 'step' : undefined}
                className="phase-step-btn"
              >
                <span className="phase-step-node" aria-hidden="true">
                  {phase.status === 'completed' ? (
                    <AppIcon
                      name="success"
                      className={`h-3.5 w-3.5 shrink-0 text-success ${justCompleted ? 'motion-success' : ''}`}
                    />
                  ) : phase.status === 'error' ? (
                    <AppIcon name="error" className="h-3.5 w-3.5 shrink-0 text-danger" />
                  ) : running ? (
                    <span className="phase-step-spinner" />
                  ) : (
                    <span
                      className={`phase-step-dot ${
                        phase.status === 'skipped' ? 'phase-step-dot--skipped' : ''
                      }`}
                    />
                  )}
                </span>
                <span className="phase-step-label">
                  {meta.label}
                  {phase.status === 'skipped'
                    ? ` (${S.status.skipped})`
                    : phase.status === 'partial'
                      ? ' (Partial)'
                      : ''}
                </span>
              </button>
              <span className="phase-step-state" data-phase-state={phase.status}>
                {STATUS_LABELS[phase.status]}
              </span>
            </div>
            {showDetail && (
              <p
                className={`phase-step-detail ${
                  phase.status === 'error' ? 'phase-step-detail--error' : ''
                }`}
              >
                {phase.error_message}
              </p>
            )}
          </li>
        );
      })}
    </ol>
  );
}
