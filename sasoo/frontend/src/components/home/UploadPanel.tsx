// Lucian UX/UI Prompt #032 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/#032

import { useState, useCallback, useRef, useEffect } from 'react';
import { useNavigate } from 'react-router';
import { BorderBeam } from 'border-beam';
import { useLongWaitBeam } from '@/hooks/useLongWaitBeam';
import {
  ApiError,
  getSettings,
  runAnalysis,
  uploadPaper,
  type Settings,
  type UploadResponse,
} from '@/lib/api';
import { useToast } from '@/components/Toast';
import { shouldAskBeforeAnalysis } from '@/lib/quickCheckOffer';
import { S } from '@/lib/strings';
import { AppIcon } from '@/components/icons';
import '@/styles/pages-editorial.css';

const MAX_FILE_SIZE = 50 * 1024 * 1024;
const ACCEPTED_TYPES = ['application/pdf'];

function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

type UploadStage = 'idle' | 'uploading' | 'parsing' | 'error';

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
    && (settingsSnapshot.backend_mode === 'rust-synthetic' || settingsSnapshot.auto_analyze === true);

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
      if (settingsSnapshot?.upload_analysis_supported && uploadAndAnalyze) {
        try {
          // The workbench asks first when the field is new to the reader.
          const ask = settingsSnapshot.backend_mode !== 'rust-synthetic'
            && await shouldAskBeforeAnalysis(String(result.id));
          if (!ask) await runAnalysis(String(result.id));
        } catch (err) {
          if (!(err instanceof ApiError && err.status === 402)) throw err;
          // The upload is durable even when the analysis budget is blocked.
          toast.error('PDF는 저장했어요. 분석을 시작하려면 비용 한도와 승인 상태를 확인해 주세요.');
        }
      } else if (!settingsSnapshot?.upload_analysis_supported) {
        toast.success(S.toast.uploadSuccess);
      }
      setStage('idle');
      navigate(`/workbench/${result.id}`);
      return;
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
  }, [selectedFile, uploadResult, toast, settingsSnapshot?.upload_analysis_supported, settingsSnapshot?.backend_mode, uploadAndAnalyze, navigate]);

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
    return <section className="editorial-surface px-5 py-4 text-sm text-fg-muted" role="status">업로드 설정을 확인하고 있어요. 설정을 불러오지 못하면 페이지를 다시 열어 주세요.</section>;
  }

  if (settingsSnapshot.mutation_supported === false && !settingsSnapshot.upload_analysis_supported) {
    return <section className="editorial-surface px-5 py-4" aria-label="논문 업로드">
      <h2 className="text-base font-semibold text-fg">논문 업로드</h2>
      <p className="mt-1.5 text-sm text-fg-muted">현재 읽기 전용 실행 환경에서는 새 논문을 업로드할 수 없어요. 저장된 논문은 보관함에서 읽을 수 있어요.</p>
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
      data-selected={selectedFile ? 'true' : undefined}
      data-dragging={isDragging ? 'true' : undefined}
      className={`editorial-upload-shell upload-panel-shell relative overflow-hidden ${
        isDragging ? 'is-over' : ''
      }`}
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
          <div className="flex items-center gap-3 border-b border-border/50 pb-4">
            <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-control bg-accent/10">
              <AppIcon name="document" className="h-5 w-5 text-accent" />
            </div>
            <div className="min-w-0 flex-1">
              <div className="line-clamp-2 wrap-anywhere text-sm font-semibold text-fg" title={selectedFile.name}>
                {selectedFile.name}
              </div>
              <div className="mt-0.5 text-xs text-fg-muted tabular-nums">{formatFileSize(selectedFile.size)}</div>
            </div>
            {stage === 'idle' && (
              <button
                type="button"
                onClick={clearFile}
                className="inline-flex h-8 shrink-0 items-center rounded-full border border-border px-3 text-xs font-medium text-fg-secondary transition-colors hover:border-fg-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-accent"
              >
                {S.upload.clear}
              </button>
            )}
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
