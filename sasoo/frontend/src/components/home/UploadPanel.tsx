// Lucian UX/UI Prompt #032 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/#032

import { useState, useCallback, useRef, useEffect, type CSSProperties } from 'react';
import { useNavigate } from 'react-router';
import { BorderBeam } from 'border-beam';
import { useLongWaitBeam } from '@/hooks/useLongWaitBeam';
import {
  ApiError,
  getSettings,
  runAnalysis,
  uploadPaper,
  updatePaper,
  type PaperUpdateData,
  type Settings,
  type UploadResponse,
} from '@/lib/api';
import { getAgentMeta, getAllAgents } from '@/lib/agents';
import { useToast } from '@/components/Toast';
import { S } from '@/lib/strings';
import { AppIcon } from '@/components/icons';
import { Select } from '@/components/ui';
import LevelSlider from '@/components/LevelSlider';

const MAX_FILE_SIZE = 50 * 1024 * 1024;
const ACCEPTED_TYPES = ['application/pdf'];

// 분석 초점 칩 — 다중 선택. key는 백엔드 analysis_focus.chips로 전달된다.
const FOCUS_CHIPS = [
  { key: 'reproduction', label: '재현 방법' },
  { key: 'contribution', label: '핵심 기여' },
  { key: 'limitations', label: '한계·후속 연구' },
  { key: 'theory', label: '수식·이론' },
  { key: 'related_work', label: '선행연구 대비' },
] as const;

function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

type UploadStage = 'idle' | 'uploading' | 'parsing' | 'classified' | 'error';

interface UploadPanelProps {
  /** 보관함에 이미 있는 논문 수. 0이면 첫 업로드 안내를, 1편 이상이면 컴팩트 재방문 레이아웃을 쓴다. */
  paperCount?: number;
}

export default function UploadPanel({ paperCount = 0 }: UploadPanelProps) {
  const navigate = useNavigate();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const dropzoneRef = useRef<HTMLButtonElement>(null);
  const dragDepthRef = useRef(0);
  const { toast } = useToast();

  const [stage, setStage] = useState<UploadStage>('idle');
  const [selectedFile, setSelectedFile] = useState<File | null>(null);
  const [uploadProgress, setUploadProgress] = useState(0);
  const [uploadResult, setUploadResult] = useState<UploadResponse | null>(null);
  const [domainOverride, setDomainOverride] = useState<string>('');
  const [focusChips, setFocusChips] = useState<string[]>([]);
  const [focusNote, setFocusNote] = useState('');
  const [levelOverride, setLevelOverride] = useState<string | null>(null); // null = 설정 기본값 사용
  const [analysisOptionsOpen, setAnalysisOptionsOpen] = useState(false);
  const [settingsSnapshot, setSettingsSnapshot] = useState<Settings | null>(null);
  const [settingsLoaded, setSettingsLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [isDragging, setIsDragging] = useState(false);

  const isReturning = paperCount > 0;
  const isBusy = stage === 'uploading' || stage === 'parsing';
  // 업로드 100% 이후 실제 진행률을 알 수 없는 긴 파싱(>3초)에서만 하단 라인 Beam을 켠다.
  const fileKey = selectedFile ? `${selectedFile.name}:${selectedFile.size}:${selectedFile.lastModified}` : null;
  const {
    showBeam: showParsingBeam,
    resolvedTheme,
    beamStrength,
  } = useLongWaitBeam({
    active: stage === 'parsing' && !error,
    resetKey: fileKey,
  });

  // 기본 설명 수준(연구자 프로필)을 슬라이더 초기값으로 쓰기 위해 설정을 미리 읽어둔다.
  useEffect(() => {
    let cancelled = false;
    getSettings()
      .then((data) => {
        if (!cancelled) setSettingsSnapshot(data);
      })
      .catch(() => {})
      .finally(() => { if (!cancelled) setSettingsLoaded(true); });
    return () => {
      cancelled = true;
    };
  }, []);

  const toggleFocusChip = useCallback((key: string) => {
    setFocusChips((prev) =>
      prev.includes(key) ? prev.filter((k) => k !== key) : [...prev, key]
    );
  }, []);

  const validateFile = useCallback((file: File): string | null => {
    if (!ACCEPTED_TYPES.includes(file.type) && !file.name.toLowerCase().endsWith('.pdf')) {
      return S.upload.onlyPdf;
    }
    if (file.size > MAX_FILE_SIZE) {
      return S.upload.fileTooLarge(formatFileSize(MAX_FILE_SIZE));
    }
    if (file.size === 0) {
      return S.upload.fileEmpty;
    }
    return null;
  }, []);

  const handleFileSelect = useCallback(
    (file: File) => {
      if (isBusy) return;
      const validationError = validateFile(file);
      if (validationError) {
        setError(validationError);
        return;
      }
      setSelectedFile(file);
      setError(null);
      setStage('idle');
      setUploadResult(null);
    },
    [isBusy, validateFile]
  );

  const uploadAndAnalyze = settingsSnapshot?.upload_analysis_supported
    && (settingsSnapshot.backend_mode !== 'rust-development' || settingsSnapshot.auto_analyze === true);

  const openFilePicker = useCallback(() => {
    if (isBusy) return;
    fileInputRef.current?.click();
  }, [isBusy]);

  const handleUpload = useCallback(async () => {
    if (!selectedFile) return;

    setError(null);
    setStage('uploading');
    setUploadProgress(0);

    try {
      const result = uploadResult ?? await uploadPaper(selectedFile, (progress) => {
        setUploadProgress(progress);
        if (progress >= 100) setStage('parsing');
      });

      setUploadResult(result);
      if (settingsSnapshot?.upload_analysis_supported) {
        if (uploadAndAnalyze) {
          try {
            await runAnalysis(String(result.id));
          } catch (err) {
            if (!(err instanceof ApiError && err.status === 402)) throw err;
            // The upload is durable even when the analysis budget is blocked.
            toast.error('PDF는 저장했어요. 분석을 시작하려면 비용 한도와 승인 상태를 확인해 주세요.');
          }
        }
        navigate(`/workbench/${result.id}`);
        return;
      }
      setDomainOverride(result.domain);
      setStage('classified');
      toast.success(S.toast.uploadSuccess);
    } catch (err) {
      const message =
        err instanceof ApiError
          ? err.message
          : err instanceof Error && err.message
            ? err.message
            : S.upload.uploadFailed;
      setStage('error');
      setError(message);
      if (err instanceof Error) console.warn('[upload] error:', err.message);
      toast.error(message);
    }
  }, [selectedFile, uploadResult, toast, settingsSnapshot?.upload_analysis_supported, uploadAndAnalyze, navigate]);

  const handleStartAnalysis = useCallback(async () => {
    if (!uploadResult) return;
    try {
      const updates: PaperUpdateData = {};
      if (domainOverride && domainOverride !== uploadResult.domain) {
        updates.domain = domainOverride;
      }
      if (levelOverride) {
        updates.explanation_level = levelOverride;
      }
      if (focusChips.length > 0 || focusNote.trim()) {
        updates.analysis_focus = { chips: focusChips, note: focusNote.trim() };
      }
      if (Object.keys(updates).length > 0) {
        await updatePaper(uploadResult.id, updates);
      }
      navigate(`/workbench/${uploadResult.id}`);
    } catch {
      navigate(`/workbench/${uploadResult.id}`);
    }
  }, [navigate, uploadResult, domainOverride, levelOverride, focusChips, focusNote]);

  const handleDragEnter = useCallback(
    (e: React.DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (isBusy) return;
      dragDepthRef.current += 1;
      setIsDragging(true);
    },
    [isBusy]
  );

  const handleDragLeave = useCallback((e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) setIsDragging(false);
  }, []);

  const handleDragOver = useCallback((e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
  }, []);

  const handleDrop = useCallback(
    (e: React.DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      dragDepthRef.current = 0;
      setIsDragging(false);
      if (isBusy) return;

      const files = Array.from(e.dataTransfer.files);
      if (files.length > 0) handleFileSelect(files[0]);
    },
    [handleFileSelect, isBusy]
  );

  const clearFile = useCallback(() => {
    setSelectedFile(null);
    setUploadResult(null);
    setStage('idle');
    setError(null);
    setUploadProgress(0);
    if (fileInputRef.current) fileInputRef.current.value = '';
    requestAnimationFrame(() => dropzoneRef.current?.focus());
  }, []);

  if (!settingsLoaded || !settingsSnapshot) {
    return <section className="archive-panel p-6" role="status">업로드 설정을 확인하고 있어요. 설정을 불러오지 못하면 페이지를 다시 열어 주세요.</section>;
  }

  if (settingsSnapshot.mutation_supported === false && !settingsSnapshot.upload_analysis_supported) {
    return <section className="archive-panel p-6" aria-label="논문 업로드">
      <h2 className="text-lg font-semibold text-fg">논문 업로드</h2>
      <p className="mt-2 text-sm text-fg-muted">Unsupported: 이 격리 Rust 실행 모드에서는 새 논문을 업로드할 수 없어요. 저장된 논문은 보관함에서 읽을 수 있어요.</p>
    </section>;
  }

  return (
    <section
      aria-label={S.upload.surfaceTitle}
      onDragEnter={handleDragEnter}
      onDragLeave={handleDragLeave}
      onDragOver={handleDragOver}
      onDrop={handleDrop}
      data-upload-stage={stage}
      data-upload-density={isReturning ? 'returning' : 'first'}
      data-dragging={isDragging ? 'true' : undefined}
      className={`archive-panel upload-panel-shell relative overflow-hidden ${
        selectedFile ? 'panel-compact' : isReturning ? 'p-3' : 'p-4'
      } ${isDragging ? 'is-over' : ''}`}
    >
      <input
        ref={fileInputRef}
        type="file"
        accept=".pdf,application/pdf"
        className="sr-only"
        tabIndex={-1}
        aria-hidden="true"
        onChange={(e) => {
          const file = e.target.files?.[0];
          e.currentTarget.value = '';
          if (file) handleFileSelect(file);
        }}
      />

      {!selectedFile && (
        <button
          ref={dropzoneRef}
          type="button"
          data-upload-dropzone
          onClick={openFilePicker}
          className={`upload-dropzone ${isReturning ? 'upload-dropzone--returning' : 'upload-dropzone--first'} ${
            isDragging ? 'is-over' : ''
          }`}
        >
          <svg className="upload-dropzone-dash" aria-hidden="true">
            <rect width="100%" height="100%" rx="11" ry="11" />
          </svg>

          <span className="upload-dropzone-main">
            <span className="upload-dropzone-icon" aria-hidden="true">
              <AppIcon name="upload" className={isReturning ? 'h-4 w-4' : 'h-5 w-5'} />
            </span>
            <span className="upload-dropzone-copy">
              <span className="upload-dropzone-title">
                {isDragging ? S.upload.dragDrop : 'PDF를 놓거나 파일 선택'}
              </span>
              {!isReturning ? (
                <span className="upload-dropzone-meta">
                  <span>{S.upload.pdfOnly}</span>
                  <span className="upload-dropzone-sep" aria-hidden="true">·</span>
                  <span>{S.upload.maxSize(formatFileSize(MAX_FILE_SIZE))}</span>
                </span>
              ) : (
                <span className="upload-dropzone-hint">
                  PDF · {S.upload.maxSize(formatFileSize(MAX_FILE_SIZE))}
                </span>
              )}
            </span>
          </span>

          <span className="upload-dropzone-cta">
            <AppIcon name="upload" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>PDF 선택</span>
          </span>
        </button>
      )}

      {selectedFile && (
        <div className="space-y-4">
          <div className="rounded-surface border border-border bg-surface/60 p-4">
            <div className="flex items-start gap-3">
              <div className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl border border-border bg-surface">
                <AppIcon name="document" className="h-5 w-5 text-accent" />
              </div>
              <div className="min-w-0 flex-1">
                <div className="line-clamp-2 wrap-anywhere text-sm font-semibold text-fg" title={selectedFile.name}>
                  {selectedFile.name}
                </div>
                <div className="mt-1 text-[13px] text-fg-muted">{formatFileSize(selectedFile.size)}</div>
              </div>
              {stage === 'idle' && (
                <button
                  type="button"
                  onClick={clearFile}
                  className="shrink-0 rounded-full border border-border px-3 py-1.5 text-[13px] text-fg-secondary transition-colors hover:border-fg-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
                >
                  {S.upload.clear}
                </button>
              )}
            </div>
          </div>

          {isBusy && (
            <div
              className="upload-status-shell"
              data-parsing-beam-active={showParsingBeam ? 'true' : undefined}
            >
              <BorderBeam
                size="line"
                colorVariant="ocean"
                strength={beamStrength}
                theme={resolvedTheme}
                active={showParsingBeam}
                borderRadius={11}
              >
                <div role="status" aria-live="polite" className="upload-status-card">
                  {stage === 'uploading' ? (
                    <>
                      <div
                        className="h-2 overflow-hidden rounded-full bg-border/60"
                        role="progressbar"
                        aria-label={S.upload.uploading(uploadProgress)}
                        aria-valuemin={0}
                        aria-valuemax={100}
                        aria-valuenow={uploadProgress}
                      >
                        <div
                          className="h-full w-full bg-accent transition-transform duration-300 ease-out motion-reduce:transition-none"
                          style={{
                            transformOrigin: 'left',
                            transform: `scaleX(${uploadProgress / 100})`,
                          }}
                        />
                      </div>
                      <div className="mt-3 text-sm text-fg-muted tabular-nums">
                        {S.upload.uploading(uploadProgress)}
                      </div>
                    </>
                  ) : (
                    <div className="flex items-center gap-2 text-sm text-fg-secondary">
                      <AppIcon name="spinner" className="h-4 w-4 shrink-0 animate-spin text-accent motion-reduce:animate-none" aria-hidden="true" />
                      <span>{S.upload.parsing}</span>
                    </div>
                  )}
                </div>
              </BorderBeam>
            </div>
          )}

          {stage === 'classified' && uploadResult && (
            <div className="space-y-4 fade-in-up">
              <div className="archive-inline-status archive-inline-status-success">
                <AppIcon name="success" className="h-4 w-4" />
                {S.upload.handoffTitle}
              </div>

              <div className="rounded-surface border border-border bg-surface/60 p-4">
                <div className="text-2xs uppercase tracking-[0.22em] text-fg-muted">
                  {S.upload.titleLabel}
                </div>
                <p className="mt-2 text-sm leading-6 text-fg">{uploadResult.title}</p>

                {(() => {
                  const agent = getAgentMeta(uploadResult.agent_used);
                  const displayName = agent ? agent.name : S.agent.unknownAgent;
                  const displayPersonality = agent ? agent.personality : S.agent.unknownDomain;
                  const displayQuote = agent ? agent.quote : S.agent.fallbackQuote;
                  const displayColor = agent ? agent.color : '#6b7280';

                  return (
                    <div
                      className="agent-tinted mt-5 rounded-surface border p-3"
                      style={{ '--agent-color': displayColor } as CSSProperties}
                    >
                      <div className="flex items-center gap-3">
                        <div className="flex h-12 w-12 items-center justify-center rounded-2xl bg-surface/80">
                          <AppIcon name="agents" className="h-5 w-5 text-fg-muted" />
                        </div>
                        <div className="min-w-0">
                          <div className="flex items-center gap-2 text-sm font-semibold text-fg">
                            <span className="agent-dot" aria-hidden="true" />
                            {displayName}
                          </div>
                          <div className="mt-1 text-xs text-fg-muted">{displayPersonality}</div>
                          <p className="mt-2 text-xs italic text-fg-secondary">"{displayQuote}"</p>
                        </div>
                      </div>
                    </div>
                  );
                })()}

                <div className="mt-5">
                  <label className="text-2xs uppercase tracking-[0.22em] text-fg-muted">
                    {S.upload.domainConfirm}
                  </label>
                  <Select
                    value={domainOverride}
                    onValueChange={setDomainOverride}
                    className="mt-2"
                    aria-label={S.upload.domainConfirm}
                    options={getAllAgents().map((agent) => ({
                      value: agent.domain,
                      label: `${agent.domain_display}${agent.domain === uploadResult.domain ? ` ${S.upload.detected}` : ''}`,
                    }))}
                  />
                  <p className="mt-2 text-xs leading-6 text-fg-muted">
                    {S.upload.domainConfirmHelp}
                  </p>
                </div>
              </div>

              <div className="rounded-surface border border-border bg-surface/60">
                <button
                  type="button"
                  onClick={() => setAnalysisOptionsOpen((open) => !open)}
                  aria-expanded={analysisOptionsOpen}
                  aria-label={
                    analysisOptionsOpen
                      ? S.upload.analysisOptionsCloseLabel
                      : S.upload.analysisOptionsOpenLabel
                  }
                  className="flex w-full items-center justify-between gap-3 px-4 py-3.5 text-left"
                >
                  <div>
                    <div className="text-sm font-medium text-fg">
                      {S.upload.analysisOptionsTitle}
                    </div>
                    {!analysisOptionsOpen && (
                      <p className="mt-1 text-xs leading-5 text-fg-muted">
                        {S.upload.analysisOptionsHint}
                      </p>
                    )}
                  </div>
                  <AppIcon
                    name="chevron-down"
                    className={`h-4 w-4 shrink-0 text-fg-muted transition-transform duration-200 ${
                      analysisOptionsOpen ? 'rotate-180' : ''
                    }`}
                  />
                </button>

                <div
                  className={`analysis-options ${analysisOptionsOpen ? 'is-open' : ''}`}
                  aria-hidden={!analysisOptionsOpen}
                  inert={!analysisOptionsOpen}
                >
                  <div>
                    <div className="space-y-5 border-t border-border/70 px-4 pb-4 pt-4">
                      <div>
                        <label className="text-2xs uppercase tracking-[0.22em] text-fg-muted">
                          {S.upload.focusChipsLabel}
                        </label>
                        <p className="mt-1 text-xs leading-5 text-fg-muted">
                          {S.upload.focusChipsHelp}
                        </p>
                        <div className="mt-3 flex flex-wrap gap-2">
                          {FOCUS_CHIPS.map((chip) => {
                            const selected = focusChips.includes(chip.key);
                            return (
                              <button
                                key={chip.key}
                                type="button"
                                aria-pressed={selected}
                                onClick={() => toggleFocusChip(chip.key)}
                                className={`inline-flex items-center gap-1.5 rounded-full border px-4 py-2 text-sm transition-colors ${
                                  selected
                                    ? 'border-accent bg-accent font-semibold accent-solid-fg'
                                    : 'border-border bg-surface font-normal text-fg-secondary hover:border-accent/50 hover:text-fg'
                                }`}
                              >
                                {selected && <AppIcon name="success" className="h-3.5 w-3.5" />}
                                {chip.label}
                              </button>
                            );
                          })}
                        </div>
                      </div>

                      <div>
                        <label
                          htmlFor="focus-note"
                          className="text-2xs uppercase tracking-[0.22em] text-fg-muted"
                        >
                          {S.upload.focusNoteLabel}
                        </label>
                        <textarea
                          id="focus-note"
                          value={focusNote}
                          onChange={(e) => setFocusNote(e.target.value)}
                          placeholder={S.upload.focusNotePlaceholder}
                          rows={2}
                          className="input mt-2 resize-none"
                        />
                        <p className="mt-2 text-xs leading-6 text-fg-muted">
                          {S.upload.focusNoteHelper}
                        </p>
                      </div>

                      <div>
                        <label className="text-2xs uppercase tracking-[0.22em] text-fg-muted">
                          {S.explanationLevel.title}
                        </label>
                        <div className="mt-3">
                          <LevelSlider
                            value={levelOverride ?? settingsSnapshot?.default_explanation_level ?? 'masters'}
                            onChange={setLevelOverride}
                            compact
                          />
                        </div>
                      </div>
                    </div>
                  </div>
                </div>
              </div>

              <button type="button" onClick={handleStartAnalysis} className="btn-primary w-full justify-center py-3 text-sm">
                {S.upload.openWorkbench}
                <AppIcon name="arrow-right" className="h-4 w-4" />
              </button>
            </div>
          )}

          {stage === 'error' && (
            <div className="space-y-4">
              <div role="alert" data-upload-error className="archive-inline-status archive-inline-status-error">
                <AppIcon name="warning" className="h-4 w-4 shrink-0" />
                {error}
              </div>
              <div className="flex gap-2">
                <button type="button" onClick={handleUpload} className="btn-primary flex-1 justify-center">
                  {S.upload.retry}
                </button>
                <button type="button" onClick={clearFile} className="btn-secondary">
                  {S.upload.clear}
                </button>
              </div>
            </div>
          )}

          {stage === 'idle' && (
            <button type="button" onClick={handleUpload} className="btn-primary w-full justify-center py-3 text-sm">
              <AppIcon name="upload" className="h-4 w-4" />
              {uploadAndAnalyze ? 'PDF 업로드 후 분석' : S.upload.uploadBtn}
            </button>
          )}
        </div>
      )}

      {error && stage === 'idle' && (
        <div role="alert" data-upload-error className="mt-3 archive-inline-status archive-inline-status-error">
          <AppIcon name="warning" className="h-4 w-4 shrink-0" />
          {error}
        </div>
      )}
    </section>
  );
}
