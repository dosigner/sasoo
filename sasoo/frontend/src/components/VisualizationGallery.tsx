import { useState, useCallback, useMemo, useRef, lazy, Suspense } from 'react';
import { ApiError, getStaticUrl, repairMermaid, regenerateVisualization, reportHtmlCheck } from '@/lib/api';
import type { HtmlCheckResult, VisualizationItem, VisualizationPlan, MermaidDiagram } from '@/lib/api';
import { S } from '@/lib/strings';
import { assetExtension, downloadBlob, safeAssetFilename } from '@/lib/download';
import { AppIcon } from '@/components/icons';
import { HtmlVisualization } from './HtmlVisualization';

const MermaidRenderer = lazy(() => import('./MermaidRenderer'));

export function PaperBananaViewer({ item }: { item: VisualizationItem }) {
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState('');

  // Read inline PNGs locally and fetch library files through the backend.
  const handleDownload = useCallback(async () => {
    if (!item.image_url) return;
    setSaving(true);
    setSaveError('');
    try {
      const pngPrefix = 'data:image/png;base64,';
      let blob: Blob;
      if (item.image_url.startsWith(pngPrefix)) {
        const bytes = Uint8Array.from(atob(item.image_url.slice(pngPrefix.length)), (char) => char.charCodeAt(0));
        blob = new Blob([bytes], { type: 'image/png' });
      } else {
        const res = await fetch(getStaticUrl(item.image_url));
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        blob = await res.blob();
      }
      const base = safeAssetFilename(item.title, 'illustration');
      downloadBlob(`${base}.${assetExtension(item.image_url)}`, blob);
    } catch (err) {
      console.error('Illustration download failed:', err);
      setSaveError(S.figures.saveFailed);
    } finally {
      setSaving(false);
    }
  }, [item.image_url, item.title]);

  if (item.status === 'error') {
    return (
      <div className="flex flex-col items-center justify-center py-6 text-center">
        <AppIcon name="error" className="mb-2 h-6 w-6 text-danger" />
        <p className="text-sm text-danger">{S.mermaid.illustrationFailed}</p>
        {item.error_message && (
          <p className="text-2xs text-fg-muted mt-1">{item.error_message}</p>
        )}
      </div>
    );
  }

  if (!item.image_url) {
    return (
      <div className="flex items-center justify-center py-8" role="status" aria-busy="true">
        <AppIcon name="spinner" className="h-5 w-5 animate-spin text-accent motion-reduce:animate-none" />
      </div>
    );
  }

  return (
    <div className="group relative overflow-hidden rounded-lg border border-border">
      <img
        src={getStaticUrl(item.image_url)}
        alt={item.title}
        className="w-full h-auto object-contain bg-surface"
        loading="lazy"
      />
      <button
        onClick={handleDownload}
        disabled={saving}
        className="absolute right-2 top-2 flex items-center justify-center rounded-md border border-border/60 bg-surface/90 p-1.5 text-fg-muted opacity-0 shadow-xs backdrop-blur-sm transition hover:text-fg focus-visible:opacity-100 group-hover:opacity-100 disabled:opacity-50"
        aria-label={S.figures.saveImage}
        title={S.figures.saveImage}
      >
        {saving ? (
          <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
        ) : (
          <AppIcon name="download" className="h-4 w-4" />
        )}
      </button>
      {saveError && (
        <p className="flex items-center gap-1 border-t border-border px-2 py-1 text-2xs text-danger">
          <AppIcon name="error" className="h-3.5 w-3.5" />
          {saveError}
        </p>
      )}
    </div>
  );
}

/** 그림 속 글자의 오타를 비교할 수 있게, 이미지 모델에 요청한 이름표를 보여준다. */
export function ImageLabels({ item }: { item: VisualizationItem }) {
  if (!item.image_url || !item.image_labels) return null;
  return (
    <p className="text-xs leading-relaxed text-fg-muted">
      {item.image_labels.length > 0
        ? `${S.mermaid.imageLabels}: ${item.image_labels.join(' / ')}. ${S.mermaid.imageLabelsHint}`
        : S.mermaid.imageNoLabels}
    </p>
  );
}

// ---------------------------------------------------------------------------
// Visualization Gallery (renders multiple items)
// ---------------------------------------------------------------------------

/**
 * 재생성과 복구와 ZIP 내보내기 상태. 갤러리와 종합 뷰가 같은 엔드포인트를
 * 같은 규칙으로 쓰므로 훅 하나로 공유한다.
 *
 * 상태는 분석 실행(plan.run_id)별로 저장한다. 같은 논문을 재분석해 새 실행이
 * 도착하면 이전 실행의 override, 진행 표시, 오류는 보이지 않고, 늦게 끝난
 * 이전 실행의 재생성 결과도 새 실행에 적용되지 않는다.
 */
export function useVisualizationActions(
  plan: VisualizationPlan | null,
  mode: 'legacy' | 'interactive' | 'readonly' = 'legacy',
  onSaved?: () => Promise<void>,
) {
  const runId = plan?.run_id ?? null;
  const runToken = plan?.run_token ?? null;
  // A reanalysis with the same inputs reuses the row id with a new token.
  const runKey = `${plan?.paper_id}:${runId}:${runToken ?? ''}`;
  // Locally regenerated/repaired items override the fetched plan until the
  // next reload (the backend persists them too). Keys are `${runKey}:${vizId}`.
  const [overridesByRun, setItemOverrides] = useState<Record<string, VisualizationItem>>({});
  const [regeneratingByRun, setRegeneratingIds] = useState<Record<string, boolean>>({});
  const [errorsByRun, setRegenerateErrors] = useState<Record<string, string>>({});
  const [exporting, setExporting] = useState(false);
  const [exportError, setExportError] = useState('');

  const forRun = useCallback(
    <T,>(byRun: Record<string, T>): Record<number, T> => {
      const prefix = `${runKey}:`;
      const out: Record<number, T> = {};
      for (const [key, value] of Object.entries(byRun)) {
        if (key.startsWith(prefix)) out[Number(key.slice(prefix.length))] = value;
      }
      return out;
    },
    [runKey]
  );
  const itemOverrides = useMemo(() => forRun(overridesByRun), [forRun, overridesByRun]);
  const regeneratingIds = useMemo(() => forRun(regeneratingByRun), [forRun, regeneratingByRun]);
  const regenerateErrors = useMemo(() => forRun(errorsByRun), [forRun, errorsByRun]);

  const handleExportAll = useCallback(
    async (paperId: number, items: VisualizationItem[]) => {
      setExporting(true);
      setExportError('');
      try {
        const { exportVisualizationsZip } = await import('@/lib/vizExport');
        await exportVisualizationsZip(paperId, items);
      } catch {
        setExportError(S.mermaid.exportFailed);
      } finally {
        setExporting(false);
      }
    },
    []
  );

  const interactive = mode === 'interactive' && !!runToken;
  const canRepair = mode === 'legacy' || (interactive && plan?.can_regenerate === true);
  const canRegenerate = useCallback((item: VisualizationItem) =>
    mode === 'legacy' || (interactive && (
      item.tool === 'html' ? plan?.can_edit_html === true
        : (item.tool === 'paperbanana' ? plan?.can_generate_image : plan?.can_regenerate) === true
    )), [mode, interactive, plan]);

  const handleRegenerate = useCallback(
    async (paperId: number, vizId: number) => {
      const item = plan?.items.find((it) => it.id === vizId);
      if (!item || plan?.paper_id !== paperId || !canRegenerate(item)) return;
      if (interactive && item.tool !== 'html' && !window.confirm(
        `기존 시각화를 교체하려면 ${item.tool === 'paperbanana' ? `글 모델과 ${plan.image_model || '이미지 모델'}을 각각` : 'Mermaid 생성 모델을'} 최대 1회 호출해요. 승인한 한도에서 비용이 발생할 수 있어요. 계속할까요?`,
      )) return;
      const key = `${runKey}:${vizId}`;
      setRegeneratingIds((prev) => ({ ...prev, [key]: true }));
      setRegenerateErrors((prev) => ({ ...prev, [key]: '' }));
      try {
        const updated = await regenerateVisualization(paperId, vizId, runId, runToken);
        setItemOverrides((prev) => ({ ...prev, [key]: updated }));
        if (interactive) void onSaved?.();
      } catch (err) {
        setRegenerateErrors((prev) => ({
          ...prev,
          [key]: err instanceof ApiError && err.status === 409
            ? S.mermaid.regenerateStale
            : S.mermaid.regenerateFailed,
        }));
      } finally {
        setRegeneratingIds((prev) => ({ ...prev, [key]: false }));
      }
    },
    [runId, runToken, runKey, plan, canRegenerate, interactive, onSaved]
  );

  const makeRepairHandler = useCallback(
    (paperId: number, vizId: number | null) =>
      async (code: string, errorMessage: string, sourceCode?: string): Promise<string | null> => {
        if (!canRepair || (interactive && !window.confirm(
          'Mermaid 오류를 고치려면 승인한 한도에서 모델을 최대 1회 호출해요. 비용이 발생할 수 있어요. 계속할까요?',
        ))) return null;
        try {
          const result = await repairMermaid(paperId, {
            // Rust compares the source byte for byte before it spends a model call.
            mermaid_code: interactive ? sourceCode ?? code : code,
            error_message: errorMessage,
            viz_id: vizId,
            run_id: runId,
            run_token: runToken,
          });
          if (interactive && vizId != null && result.mermaid_code) {
            const source = plan?.items.find((it) => it.id === vizId);
            if (source) setItemOverrides((prev) => ({
              ...prev, [`${runKey}:${vizId}`]: { ...source, mermaid_code: result.mermaid_code },
            }));
            void onSaved?.();
          }
          return result.mermaid_code || null;
        } catch {
          return null;
        }
      },
    [runId, runToken, canRepair, interactive, runKey, plan, onSaved]
  );

  // The in-frame execution check is stored on the item (once per run, code and
  // status) so the backend does not reuse an HTML explainer that fails to run.
  const reportedChecks = useRef(new Set<string>());
  const handleHtmlCheck = useCallback(
    async (paperId: number, item: VisualizationItem, result: HtmlCheckResult) => {
      if (!item.html_code || mode === 'readonly') return;
      if (mode === 'legacy' ? runId == null : !interactive || !plan?.can_edit_html) return;
      const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(item.html_code));
      const sha = Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, '0')).join('');
      const key = `${runKey}:${item.id}:${sha}:${result.status}`;
      if (reportedChecks.current.has(key) || item.execution_check?.status === result.status) return;
      reportedChecks.current.add(key);
      try {
        await reportHtmlCheck(paperId, item.id, {
          run_id: runId, run_token: runToken, status: result.status, issues: result.issues, html_sha256: sha,
        });
      } catch {
        reportedChecks.current.delete(key);
        // Best effort: the status shown in the frame does not depend on this write.
      }
    },
    [runId, runToken, runKey, interactive, mode, plan?.can_edit_html]
  );

  return {
    canRepair, canRegenerate,
    itemOverrides,
    regeneratingIds,
    regenerateErrors,
    exporting,
    exportError,
    handleExportAll,
    handleRegenerate,
    handleHtmlCheck,
    makeRepairHandler,
  };
}

export function VisualizationGallery({
  visualizations,
  legacyMermaid,
  loading,
  actions,
}: {
  actions: ReturnType<typeof useVisualizationActions>;
  visualizations: VisualizationPlan | null;
  legacyMermaid: MermaidDiagram | null;
  loading: boolean;
}) {
  const {
    itemOverrides,
    regeneratingIds,
    regenerateErrors,
    exporting,
    exportError,
    handleExportAll,
    handleRegenerate,
    handleHtmlCheck,
    makeRepairHandler,
  } = actions;

  // If we have the new visualization plan, use it
  if (visualizations && visualizations.items.length > 0) {
    return (
      <div className="space-y-4">
        <div className="flex items-center gap-2 mb-2">
          <AppIcon name="experiment" className="w-4 h-4 text-accent" />
          <span className="text-sm font-semibold text-fg">
            {S.mermaid.visualizations}
          </span>
          <span className="badge text-2xs bg-accent/10 text-accent">
            {visualizations.items.length}
          </span>
          <button
            onClick={() =>
              handleExportAll(
                visualizations.paper_id,
                visualizations.items.map((it) => itemOverrides[it.id] ?? it)
              )
            }
            disabled={exporting}
            className="btn-ghost text-2xs px-2 py-0.5 ml-auto"
            title={S.mermaid.exportAll}
          >
            {exporting ? (
              <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin motion-reduce:animate-none" />
            ) : (
              <AppIcon name="folder-down" className="h-3.5 w-3.5" />
            )}
            {exporting ? S.mermaid.exporting : S.mermaid.exportAll}
          </button>
        </div>
        {exportError && <p className="text-2xs text-danger">{exportError}</p>}
        {visualizations.items.map((rawItem) => {
          const item = itemOverrides[rawItem.id] ?? rawItem;
          const isRegenerating = !!regeneratingIds[item.id];
          return (
          <div key={item.id} className="space-y-2">
            <div className="flex items-center gap-2">
              <span className="text-xs font-medium text-fg-secondary">
                {item.id}. {item.title}
              </span>
              <span className={`badge text-2xs ${
                item.tool === 'mermaid'
                  ? 'bg-accent/10 text-accent'
                  : 'bg-warning/10 text-warning-fg'
              }`}>
                {item.tool === 'mermaid' ? '에디토리얼 도식' : item.tool === 'html' ? 'HTML' : 'PaperBanana'}
              </span>
              {actions.canRegenerate(item) && (
                <button
                  onClick={() => handleRegenerate(visualizations.paper_id, item.id)}
                  disabled={isRegenerating}
                  className="btn-ghost text-2xs px-2 py-0.5 ml-auto"
                  title={S.mermaid.regenerate}
                >
                  <AppIcon
                    name="refresh"
                    className={`h-3.5 w-3.5 ${isRegenerating ? 'animate-spin motion-reduce:animate-none' : ''}`}
                  />
                  {isRegenerating ? S.mermaid.regenerating : S.mermaid.regenerate}
                </button>
              )}
            </div>
            {regenerateErrors[item.id] && (
              <p className="text-2xs text-danger">{regenerateErrors[item.id]}</p>
            )}
            {item.description && (
              <p className="text-xs text-fg-muted leading-relaxed">
                {item.description}
              </p>
            )}
            {item.tool === 'mermaid' && item.mermaid_code ? (
              <Suspense fallback={<div className="flex items-center gap-2 py-4 justify-center"><AppIcon name="spinner" className="h-4 w-4 animate-spin text-accent motion-reduce:animate-none" /></div>}>
                <MermaidRenderer
                  diagram={{
                    paper_id: visualizations.paper_id,
                    mermaid_code: item.mermaid_code,
                    diagram_type: item.diagram_type,
                    description: item.description,
                  }}
                  loading={false}
                  title={item.title}
                  onRepair={actions.canRepair ? makeRepairHandler(visualizations.paper_id, item.id) : undefined}
                />
              </Suspense>
            ) : item.tool === 'html' && item.html_code ? (
              <HtmlVisualization
                item={item}
                onCheck={(result) => void handleHtmlCheck(visualizations.paper_id, item, result)}
              />
            ) : item.tool === 'paperbanana' ? (
              <>
                <PaperBananaViewer item={item} />
                <ImageLabels item={item} />
              </>
            ) : item.status === 'error' ? (
              <div className="text-sm text-danger py-2">
                {item.error_message || S.mermaid.generationFailed}
              </div>
            ) : (
              <div className="flex items-center gap-2 py-4 justify-center" role="status" aria-busy="true">
                <AppIcon name="spinner" className="h-4 w-4 animate-spin text-accent motion-reduce:animate-none" />
                <span className="text-xs text-fg-muted">{S.mermaid.generating}</span>
              </div>
            )}
          </div>
          );
        })}
      </div>
    );
  }

  if (!loading && !legacyMermaid) {
    return (
      <div>
        <h3 className="text-sm font-semibold text-fg mb-3 flex items-center gap-2">
          <AppIcon name="experiment" className="w-4 h-4 text-accent" />
          {S.mermaid.visualizations}
        </h3>
        <div className="workbench-empty-state gap-2">
          <AppIcon name="experiment" className="h-6 w-6 text-accent" />
          <p className="text-sm text-fg-muted">
            {S.mermaid.notGenerated}
          </p>
        </div>
      </div>
    );
  }

  // Fallback: legacy single mermaid diagram
  return (
    <Suspense fallback={<div className="flex items-center gap-2 py-4 justify-center"><AppIcon name="spinner" className="h-4 w-4 animate-spin text-accent motion-reduce:animate-none" /></div>}>
      <MermaidRenderer
        diagram={legacyMermaid}
        loading={loading}
        onRepair={
          legacyMermaid && actions.canRepair
            ? makeRepairHandler(legacyMermaid.paper_id, null)
            : undefined
        }
      />
    </Suspense>
  );
}
