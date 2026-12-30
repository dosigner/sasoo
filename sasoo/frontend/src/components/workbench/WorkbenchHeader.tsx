import { useState, type MouseEvent as ReactMouseEvent } from 'react';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import SelectionIndicator from '@/components/ui/SelectionIndicator';
import type { WorkbenchSplitPreset } from '@/hooks/useWorkbenchLayout';
import { S } from '@/lib/strings';
import { DOMAIN_LABELS, type WorkbenchStatusTone } from '@/lib/workbenchSummaries';
import '@/styles/workbench-tabs-progress.css';

const STATUS_TONE_CLASS: Record<WorkbenchStatusTone, string> = {
  accent: 'chip-tint',
  success: 'chip-tint chip-tint-success',
  warning: 'chip-tint border-warning/25 bg-warning/10 text-warning-fg',
  danger: 'chip-tint chip-tint-danger',
};

interface WorkbenchHeaderProps {
  title: string;
  domain?: string | null;
  pdfCollapsed: boolean;
  activeSplitPreset: WorkbenchSplitPreset | null;
  statusLabel: string;
  statusTone: WorkbenchStatusTone;
  /** 분석 패널 진행바와 상태 중복을 막기 위해, 상태 패널이 없거나 취소 중일 때만 배지를 표시한다. */
  showStatusBadge?: boolean;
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
  showStatusBadge = false,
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
  const [instantSplit, setInstantSplit] = useState(false);

  const splitPresets: Array<{ label: string; value: WorkbenchSplitPreset }> = [
    { label: '1:2', value: '1:2' },
    { label: '중앙', value: 'center' },
    { label: '2:1', value: '2:1' },
  ];

  return (
    <div className="wb-header relative z-40 shrink-0 border-b border-border/55 bg-surface/95 backdrop-blur-sm">
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <button
            type="button"
            onClick={onBack}
            title="라이브러리"
            aria-label="라이브러리"
            className="btn-icon-subtle wb-header-control-sm"
          >
            <AppIcon name="back" className="h-4 w-4" />
          </button>
          <button
            type="button"
            onClick={onTogglePdf}
            title={pdfCollapsed ? 'PDF 표시' : 'PDF 숨기기'}
            aria-label={pdfCollapsed ? 'PDF 표시' : 'PDF 숨기기'}
            className="btn-icon-subtle wb-header-control-sm"
          >
            {pdfCollapsed ? (
              <AppIcon name="panel-open" className="h-4 w-4" />
            ) : (
              <AppIcon name="panel-close" className="h-4 w-4" />
            )}
          </button>

          <div className="flex min-w-0 flex-1 items-center gap-1.5">
            <h1 className="select-text truncate text-sm font-semibold text-fg tracking-apple-body" title={title}>
              {title}
            </h1>
            <CopyButton text={title} label="논문 제목 복사" size="xs" className="shrink-0" />
            {domain && (
              <span className="chip-tint hidden shrink-0 sm:inline-flex">
                {DOMAIN_LABELS[domain] ?? domain}
              </span>
            )}
            {showStatusBadge && (
              <span className={`${STATUS_TONE_CLASS[statusTone]} shrink-0`} data-header-status-badge>
                {statusLabel}
              </span>
            )}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <div className="liquid-glass-lens-group wb-split-group" role="group" aria-label="패널 분할 비율">
            {splitPresets.map((preset) => {
              const isActive = activeSplitPreset === preset.value;
              return (
                <button
                  key={preset.value}
                  type="button"
                  onClick={(event) => {
                    setInstantSplit(event.detail === 0);
                    onSplitPresetChange(preset.value);
                  }}
                  disabled={pdfCollapsed}
                  aria-pressed={isActive}
                  className={`wb-split-btn relative rounded-full text-2xs font-medium transition-colors ${
                    isActive
                      ? 'font-semibold text-fg'
                      : 'text-fg-muted hover:text-fg'
                  } disabled:cursor-not-allowed disabled:opacity-40`}
                >
                  {isActive && (
                    <SelectionIndicator
                      id="workbench-split-lens"
                      className="liquid-glass-lens-pill"
                      instant={instantSplit}
                    />
                  )}
                  <span className="relative z-10">{preset.label}</span>
                </button>
              );
            })}
          </div>

          {canStartAnalysis && staleModel && (
            <span
              className="status-pill wb-header-control-sm border-warning/20 bg-warning/10 text-warning-fg"
              title={S.workbench.staleModelHint}
            >
              <AppIcon name="warning" className="h-3 w-3" />
              {S.workbench.staleModelBadge(staleModel)}
            </span>
          )}

          {canStartAnalysis && (
            <button
              type="button"
              onClick={onStartAnalysis}
              className="btn-primary wb-header-control-md px-3.5 text-xs shadow-none"
            >
              <AppIcon name="play" className="h-3.5 w-3.5" />
              {primaryActionLabel}
            </button>
          )}

          {isRunning && canCancelAnalysis && (
            <button
              type="button"
              onClick={onCancelAnalysis}
              className="btn-secondary wb-header-control-md border-danger/20 px-3 text-xs text-danger-fg hover:bg-danger/10"
              title="분석 취소"
            >
              <AppIcon name="stop" className="h-3 w-3" />
              취소
            </button>
          )}

          {isRunning && (
            <span className="flex items-center gap-1 text-xs text-accent">
              <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
              실행 중
            </span>
          )}
        </div>
      </div>
      {analysisError && (
        <p role="alert" className="mt-1.5 flex max-h-20 items-start gap-1 overflow-y-auto wrap-anywhere text-xs text-danger-fg">
          <AppIcon name="error" className="mt-0.5 h-3 w-3 shrink-0" />
          {analysisError}
        </p>
      )}
    </div>
  );
}
