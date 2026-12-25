import type { MouseEvent as ReactMouseEvent } from 'react';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import SelectionIndicator from '@/components/ui/SelectionIndicator';
import type { WorkbenchSplitPreset } from '@/hooks/useWorkbenchLayout';
import { S } from '@/lib/strings';
import { DOMAIN_LABELS, type WorkbenchStatusTone } from '@/lib/workbenchSummaries';

const STATUS_TONE_CLASS: Record<WorkbenchStatusTone, string> = {
  accent: 'chip-tint',
  success: 'chip-tint chip-tint-success',
  danger: 'chip-tint chip-tint-danger',
};

interface WorkbenchHeaderProps {
  title: string;
  domain?: string | null;
  pdfCollapsed: boolean;
  activeSplitPreset: WorkbenchSplitPreset | null;
  statusLabel: string;
  statusTone: WorkbenchStatusTone;
  analysisError?: string | null;
  canStartAnalysis: boolean;
  isRunning: boolean;
  canCancelAnalysis?: boolean;
  primaryActionLabel: string;
  /** 완료된 phase 결과가 현재 설정과 다른 모델로 만들어졌으면 그 모델명(스펙 §D). */
  staleModel?: string | null;
  onBack: () => void;
  onTogglePdf: (event: ReactMouseEvent<HTMLButtonElement>) => void;
  onSplitPresetChange: (preset: WorkbenchSplitPreset) => void;
  onStartAnalysis: () => void;
  onCancelAnalysis: () => void;
}

export default function WorkbenchHeader({
  title,
  domain,
  pdfCollapsed,
  activeSplitPreset,
  statusLabel,
  statusTone,
  analysisError,
  canStartAnalysis,
  isRunning,
  canCancelAnalysis = true,
  primaryActionLabel,
  staleModel,
  onBack,
  onTogglePdf,
  onSplitPresetChange,
  onStartAnalysis,
  onCancelAnalysis,
}: WorkbenchHeaderProps) {
  const splitPresets: Array<{ label: string; value: WorkbenchSplitPreset }> = [
    { label: '1:2', value: '1:2' },
    { label: '중앙', value: 'center' },
    { label: '2:1', value: '2:1' },
  ];

  return (
    <div className="relative z-40 shrink-0 border-b border-border/45 bg-surface/95 px-4 py-3 backdrop-blur-sm">
      <div className="flex items-start justify-between gap-4">
        <div className="flex min-w-0 flex-1 items-start gap-2.5">
          <button
            type="button"
            onClick={onBack}
            title="라이브러리"
            aria-label="라이브러리"
            className="btn-icon-subtle mt-0.5"
          >
            <AppIcon name="back" className="w-4 h-4" />
          </button>
          <button
            type="button"
            onClick={onTogglePdf}
            title={pdfCollapsed ? 'PDF 표시' : 'PDF 숨기기'}
            aria-label={pdfCollapsed ? 'PDF 표시' : 'PDF 숨기기'}
            className="btn-icon-subtle mt-0.5"
          >
            {pdfCollapsed ? (
              <AppIcon name="panel-open" className="w-4 h-4" />
            ) : (
              <AppIcon name="panel-close" className="w-4 h-4" />
            )}
          </button>

          <div className="min-w-0 flex-1">
            <div className="flex min-w-0 items-center gap-1">
              <h1 className="select-text truncate text-sm font-semibold text-fg tracking-apple-body" title={title}>
                {title}
              </h1>
              <CopyButton text={title} label="논문 제목 복사" size="xs" className="shrink-0" />
            </div>
            <div className="mt-1 flex flex-wrap items-center gap-1.5 text-2xs text-fg-muted">
              {domain && <span className="chip-tint">{DOMAIN_LABELS[domain] ?? domain}</span>}
              <span className={STATUS_TONE_CLASS[statusTone]}>
                {statusLabel}
              </span>
            </div>
          </div>
        </div>

        <div className="flex shrink-0 items-start gap-2">
          <div className="flex items-center gap-2">
            <div className="liquid-glass-lens-group" role="group" aria-label="패널 분할 비율">
              {splitPresets.map((preset) => {
                const isActive = activeSplitPreset === preset.value;
                return (
                  <button
                    key={preset.value}
                    type="button"
                    onClick={() => onSplitPresetChange(preset.value)}
                    disabled={pdfCollapsed}
                    aria-pressed={isActive}
                    className={`relative rounded-full px-3 py-1.5 text-2xs font-medium transition-colors ${
                      isActive
                        ? 'text-fg font-semibold'
                        : 'text-fg-muted hover:text-fg'
                    } disabled:cursor-not-allowed disabled:opacity-40`}
                  >
                    {isActive && (
                      <SelectionIndicator
                        id="workbench-split-lens"
                        className="liquid-glass-lens-pill"
                      />
                    )}
                    <span className="relative z-10">{preset.label}</span>
                  </button>
                );
              })}
            </div>

            {canStartAnalysis && staleModel && (
              <span
                className="status-pill border-warning/20 bg-warning/10 text-warning-fg"
                title={S.workbench.staleModelHint}
              >
                <AppIcon name="warning" className="w-3 h-3" />
                {S.workbench.staleModelBadge(staleModel)}
              </span>
            )}

            {canStartAnalysis && (
              <button
                onClick={onStartAnalysis}
                className="btn-primary px-4 py-2 text-xs shadow-none"
              >
                <AppIcon name="play" className="w-3.5 h-3.5" />
                {primaryActionLabel}
              </button>
            )}

            {isRunning && canCancelAnalysis && (
              <button
                onClick={onCancelAnalysis}
                className="btn-secondary border-danger/20 px-3 py-2 text-xs text-danger-fg hover:bg-danger/10"
                title="분석 취소"
              >
                <AppIcon name="stop" className="w-3 h-3" />
                취소
              </button>
            )}

            {isRunning && (
              <span className="flex items-center gap-1 text-xs text-accent">
                <AppIcon name="spinner" className="w-4 h-4 animate-spin" />
                실행 중
              </span>
            )}
          </div>
        </div>
      </div>
      {analysisError && (
        <p role="alert" className="mt-2 flex max-h-20 items-start gap-1 overflow-y-auto wrap-anywhere text-xs text-danger-fg">
          <AppIcon name="error" className="mt-0.5 h-3 w-3 shrink-0" />
          {analysisError}
        </p>
      )}
    </div>
  );
}
