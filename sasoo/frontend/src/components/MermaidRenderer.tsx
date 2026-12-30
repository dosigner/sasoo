import { useState, useEffect, useRef, useCallback } from 'react';
import { AppIcon } from '@/components/icons';
import type { MermaidDiagram } from '@/lib/api';
import { S } from '@/lib/strings';
import { downloadBlob } from '@/lib/download';
import { resolveSvgPixelSize } from '@/lib/svgSize';
import {
  buildStandaloneEditorialHtml,
  renderEditorialDiagram,
  resolvePalette,
  stripMermaidFences,
  type EditorialMode,
  type EditorialPalette,
  type EditorialSkinId,
} from '@/lib/editorialDiagram';
import '@/styles/tables-figures-audit.css';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

interface MermaidRendererProps {
  diagram: MermaidDiagram | null;
  loading?: boolean;
  /** Used for download filenames and accessible SVG <title>. */
  title?: string;
  /**
   * Self-heal hook: given failing code + parser error, return repaired code
   * (or null when repair is unavailable/failed). Called at most once per
   * diagram source.
   */
  onRepair?: (code: string, errorMessage: string, source?: string) => Promise<string | null>;
  /**
   * 종합 뷰 카드용. 헤더와 설명과 코드 편집기를 숨기고 렌더 결과만 그린다.
   * 테마 재렌더와 LLM 복구는 그대로 동작한다.
   */
  compact?: boolean;
}

// ---------------------------------------------------------------------------
// Theme helper
// ---------------------------------------------------------------------------

function isDarkTheme(): boolean {
  return (
    typeof document !== 'undefined' &&
    document.documentElement.classList.contains('dark')
  );
}

function currentMode(): EditorialMode {
  return isDarkTheme() ? 'dark' : 'light';
}

function resolveThemeBgColor(): string {
  if (typeof document !== 'undefined' && typeof getComputedStyle === 'function') {
    const raw = getComputedStyle(document.documentElement).getPropertyValue('--bg').trim();
    if (raw) {
      return /^\d+\s+\d+\s+\d+$/.test(raw) ? `rgb(${raw})` : raw;
    }
  }
  return isDarkTheme() ? 'rgb(10 10 11)' : 'rgb(247 247 248)';
}

// ---------------------------------------------------------------------------
// Download & export helpers
// ---------------------------------------------------------------------------

export function safeFilename(name: string): string {
  return (name || 'diagram').replace(/[\\/:*?"<>|\s]+/g, '_').slice(0, 60);
}

/** Ensure explicit width/height attributes for standalone SVG & PNG rasterization. */
function svgWithPixelSize(svg: string): { svg: string; width: number; height: number } {
  const doc = new DOMParser().parseFromString(svg, 'image/svg+xml');
  const el = doc.documentElement;
  const { width, height } = resolveSvgPixelSize(
    el.getAttribute('width'),
    el.getAttribute('height'),
    el.getAttribute('viewBox'),
  );
  el.setAttribute('width', String(width));
  el.setAttribute('height', String(height));
  el.removeAttribute('style');
  return { svg: new XMLSerializer().serializeToString(el), width, height };
}

function downloadSvg(svg: string, name: string) {
  const { svg: sized } = svgWithPixelSize(svg);
  downloadBlob(
    `${safeFilename(name)}.svg`,
    new Blob([sized], { type: 'image/svg+xml;charset=utf-8' }),
  );
}

function downloadEditorialHtml(
  svg: string,
  name: string,
  eyebrow: string,
  description: string | undefined,
  palette: EditorialPalette,
  minWidth: number,
) {
  const html = buildStandaloneEditorialHtml({
    svg,
    title: name,
    eyebrow,
    description,
    palette,
    minWidth,
  });
  downloadBlob(
    `${safeFilename(name)}.html`,
    new Blob([html], { type: 'text/html;charset=utf-8' }),
  );
}

export async function svgToPngBlob(
  svg: string,
  scale = 2,
  bgColor?: string,
): Promise<Blob | null> {
  const { svg: sized, width, height } = svgWithPixelSize(svg);
  const img = new Image();
  await new Promise<void>((resolve, reject) => {
    img.onload = () => resolve();
    img.onerror = () => reject(new Error('SVG image load failed'));
    img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(sized)}`;
  });
  const canvas = document.createElement('canvas');
  canvas.width = width * scale;
  canvas.height = height * scale;
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  ctx.fillStyle = bgColor ?? resolveThemeBgColor();
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.scale(scale, scale);
  ctx.drawImage(img, 0, 0, width, height);
  return new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'));
}

async function downloadPng(
  svg: string,
  name: string,
  scale = 2,
  bgColor?: string,
) {
  const blob = await svgToPngBlob(svg, scale, bgColor);
  if (!blob) throw new Error('PNG encoding failed');
  downloadBlob(`${safeFilename(name)}.png`, blob);
}

// ---------------------------------------------------------------------------
// Programmatic render API (used by vizExport.ts bulk ZIP export)
// ---------------------------------------------------------------------------

let exportRenderSeq = 0;

export async function renderMermaidSvg(
  code: string,
  options?: {
    title?: string;
    description?: string;
    skin?: EditorialSkinId;
    mode?: EditorialMode;
  },
): Promise<
  | {
      svg: string;
      html: string;
      degraded: boolean;
      paperColor: string;
    }
  | { error: string }
> {
  const sanitized = stripMermaidFences(code);
  if (!sanitized) return { error: S.mermaid.emptyCode };
  exportRenderSeq += 1;
  const skin = options?.skin ?? 'sasoo';
  const mode = options?.mode ?? currentMode();
  const outcome = renderEditorialDiagram(sanitized, {
    skin,
    mode,
    title: options?.title,
    description: options?.description,
    idPrefix: `export-${exportRenderSeq}`,
  });
  if ('error' in outcome) {
    return { error: outcome.error };
  }
  const html = buildStandaloneEditorialHtml({
    svg: outcome.svg,
    title: options?.title || S.mermaid.title,
    eyebrow: outcome.eyebrow,
    description: options?.description,
    palette: outcome.palette,
    minWidth: Math.min(960, outcome.width),
  });
  return {
    svg: outcome.svg,
    html,
    degraded: outcome.degraded,
    paperColor: outcome.palette.paper,
  };
}

// ---------------------------------------------------------------------------
// User-facing error mapping
// ---------------------------------------------------------------------------

function friendlyDiagramError(raw: string): string {
  if (/malformed|Empty|Unsupported|Not a supported|no nodes|Parse error|Syntax error/i.test(raw)) {
    return S.mermaid.errorSyntax;
  }
  return S.mermaid.renderFailed;
}

// ---------------------------------------------------------------------------
// Skeleton
// ---------------------------------------------------------------------------

function DiagramSkeleton() {
  return (
    <div className="card animate-pulse">
      <div className="mb-4 flex items-center gap-2">
        <div className="h-4 w-4 rounded-sm bg-border" />
        <div className="h-4 w-36 rounded-sm bg-border" />
      </div>
      <div className="aspect-video rounded-lg bg-border" />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

interface RenderState {
  svg: string;
  width: number;
  eyebrow: string;
  palette: EditorialPalette;
}

export default function MermaidRenderer({
  diagram,
  loading = false,
  title,
  onRepair,
  compact = false,
}: MermaidRendererProps) {
  const [showCode, setShowCode] = useState(false);
  const [editableCode, setEditableCode] = useState('');
  const [skin, setSkin] = useState<EditorialSkinId>('sasoo');
  const [mode, setMode] = useState<EditorialMode>(() => currentMode());
  const [rendered, setRendered] = useState<RenderState | null>(null);
  const [renderError, setRenderError] = useState<string | null>(null);
  const [wasRepaired, setWasRepaired] = useState(false);
  const [isRendering, setIsRendering] = useState(false);
  const [isRepairing, setIsRepairing] = useState(false);
  const [copied, setCopied] = useState(false);
  const [downloadError, setDownloadError] = useState('');
  const containerRef = useRef<HTMLDivElement>(null);
  const renderIdRef = useRef(0);
  const repairAttemptedForRef = useRef<string | null>(null);

  const onRepairRef = useRef(onRepair);
  useEffect(() => {
    onRepairRef.current = onRepair;
  }, [onRepair]);

  const titleRef = useRef(title);
  titleRef.current = title;
  const descriptionRef = useRef(diagram?.description);
  descriptionRef.current = diagram?.description;

  const renderDiagram = useCallback(
    async (code: string, targetSkin: EditorialSkinId, targetMode: EditorialMode) => {
      if (!code.trim()) return;

      setIsRendering(true);
      setRenderError(null);
      setDownloadError('');
      renderIdRef.current += 1;
      const currentRenderId = renderIdRef.current;

      const sanitized = stripMermaidFences(code);
      if (!sanitized) {
        if (currentRenderId === renderIdRef.current) {
          setRenderError(S.mermaid.emptyCode);
          setRendered(null);
          setIsRendering(false);
        }
        return;
      }

      const opts = {
        skin: targetSkin,
        mode: targetMode,
        title: titleRef.current || S.mermaid.title,
        description: descriptionRef.current || undefined,
        idPrefix: `ed-${currentRenderId}`,
      };

      let outcome = renderEditorialDiagram(sanitized, opts);
      let repaired = false;

      // Self-heal hook for genuinely malformed source (called at most once per source).
      const onRepairFn = onRepairRef.current;
      if (
        'error' in outcome &&
        currentRenderId === renderIdRef.current &&
        onRepairFn &&
        repairAttemptedForRef.current !== sanitized
      ) {
        repairAttemptedForRef.current = sanitized;
        if (currentRenderId === renderIdRef.current) setIsRepairing(true);
        try {
          const fixed = await onRepairFn(sanitized, outcome.error, code);
          const fixedSanitized = fixed ? stripMermaidFences(fixed) : '';
          if (fixedSanitized) {
            const second = renderEditorialDiagram(fixedSanitized, opts);
            if (!('error' in second)) {
              outcome = second;
              repaired = true;
              if (currentRenderId === renderIdRef.current) {
                setEditableCode(fixedSanitized);
              }
            }
          }
        } catch (err) {
          console.warn('Editorial diagram repair failed:', err);
        }
        if (currentRenderId === renderIdRef.current) setIsRepairing(false);
      }

      if (currentRenderId !== renderIdRef.current) return;

      if ('error' in outcome) {
        setWasRepaired(false);
        setRendered(null);
        console.error('Editorial diagram render failed:', outcome.error);
        setRenderError(outcome.error);
      } else {
        setRendered({
          svg: outcome.svg,
          width: outcome.width,
          eyebrow: outcome.eyebrow,
          palette: outcome.palette,
        });
        setRenderError(null);
        setWasRepaired(repaired);
      }
      setIsRendering(false);
    },
    [],
  );

  // Sync live Light / Dark theme changes from document.documentElement
  useEffect(() => {
    const observer = new MutationObserver(() => {
      const next = currentMode();
      setMode((prev) => (prev === next ? prev : next));
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['class'],
    });
    return () => observer.disconnect();
  }, []);

  const editableCodeRef = useRef(editableCode);
  editableCodeRef.current = editableCode;

  // Update editable code when diagram source changes
  useEffect(() => {
    if (diagram?.mermaid_code) {
      setEditableCode(diagram.mermaid_code);
      editableCodeRef.current = diagram.mermaid_code;
    }
  }, [diagram?.mermaid_code]);

  // Re-render when source, skin, or theme mode changes
  useEffect(() => {
    const source = editableCodeRef.current || diagram?.mermaid_code || '';
    if (source) {
      void renderDiagram(source, skin, mode);
    }
  }, [diagram?.mermaid_code, skin, mode, renderDiagram]);

  const handleRerender = useCallback(() => {
    void renderDiagram(editableCode, skin, mode);
  }, [editableCode, skin, mode, renderDiagram]);

  const handleCopyCode = useCallback(() => {
    navigator.clipboard.writeText(editableCode).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    });
  }, [editableCode]);

  const handleResetCode = useCallback(() => {
    if (diagram?.mermaid_code) {
      setEditableCode(diagram.mermaid_code);
      void renderDiagram(diagram.mermaid_code, skin, mode);
    }
  }, [diagram?.mermaid_code, skin, mode, renderDiagram]);

  const handleDownload = useCallback(
    async (format: 'html' | 'svg' | 'png') => {
      if (!rendered) return;
      setDownloadError('');
      try {
        const name = title || S.mermaid.title;
        if (format === 'html') {
          downloadEditorialHtml(
            rendered.svg,
            name,
            rendered.eyebrow,
            diagram?.description ?? undefined,
            rendered.palette,
            Math.min(960, rendered.width),
          );
        } else if (format === 'svg') {
          downloadSvg(rendered.svg, name);
        } else {
          await downloadPng(rendered.svg, name, 2, rendered.palette.paper);
        }
      } catch (err) {
        console.warn(`Diagram ${format} download failed`, err);
        setDownloadError(S.mermaid.downloadFailed);
      }
    },
    [rendered, title, diagram?.description],
  );

  if (loading) {
    return <DiagramSkeleton />;
  }

  if (!diagram) {
    return (
      <div>
        <h3 className="mb-3 flex items-center gap-2 text-sm font-semibold text-fg">
          <AppIcon name="git-branch" className="h-4 w-4 text-accent" />
          {S.mermaid.title}
        </h3>
        <div className="card flex flex-col items-center justify-center py-8 text-center">
          <AppIcon name="git-branch" className="mb-2 h-6 w-6 text-fg-muted" />
          <p className="text-sm text-fg-muted">{S.mermaid.notGenerated}</p>
        </div>
      </div>
    );
  }

  const activePalette = rendered?.palette ?? resolvePalette(skin, mode);

  return (
    <div data-diagram-engine="diagram-design" data-diagram-skin={skin}>
      {!compact && (
        <>
          {/* Header */}
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <h3 className="flex items-center gap-2 text-sm font-semibold text-fg">
              <AppIcon name="git-branch" className="h-4 w-4 text-accent" />
              {S.mermaid.title}
            </h3>
            <div className="flex flex-wrap items-center gap-1">
              <button
                type="button"
                onClick={() => setSkin((s) => (s === 'sasoo' ? 'editorial' : 'sasoo'))}
                className="btn-ghost px-2 py-1 text-2xs"
                title={skin === 'sasoo' ? '에디토리얼 페이퍼 테마로 전환' : 'Sasoo 테마로 전환'}
              >
                <AppIcon name="palette" className="h-3.5 w-3.5" />
                {skin === 'sasoo' ? 'Sasoo' : 'Editorial'}
              </button>
              <button
                type="button"
                onClick={() => setShowCode(!showCode)}
                className={`btn-ghost px-2 py-1 text-2xs ${
                  showCode ? 'bg-surface text-accent' : ''
                }`}
                title={showCode ? S.mermaid.preview : S.mermaid.code}
              >
                {showCode ? (
                  <>
                    <AppIcon name="eye" className="h-3.5 w-3.5" />
                    {S.mermaid.preview}
                  </>
                ) : (
                  <>
                    <AppIcon name="code" className="h-3.5 w-3.5" />
                    {S.mermaid.code}
                  </>
                )}
              </button>
              <button
                type="button"
                onClick={handleCopyCode}
                className="btn-ghost px-2 py-1 text-2xs"
                title={S.mermaid.copy}
              >
                {copied ? (
                  <AppIcon name="success" className="h-3.5 w-3.5 text-success" />
                ) : (
                  <AppIcon name="copy" className="h-3.5 w-3.5" />
                )}
              </button>
              {rendered && !renderError && (
                <>
                  <button
                    type="button"
                    onClick={() => {
                      void handleDownload('html');
                    }}
                    className="btn-ghost px-2 py-1 text-2xs"
                    title={`${S.mermaid.download} HTML`}
                  >
                    <AppIcon name="download" className="h-3.5 w-3.5" />
                    HTML
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      void handleDownload('svg');
                    }}
                    className="btn-ghost px-2 py-1 text-2xs"
                    title={`${S.mermaid.download} SVG`}
                  >
                    <AppIcon name="download" className="h-3.5 w-3.5" />
                    SVG
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      void handleDownload('png');
                    }}
                    className="btn-ghost px-2 py-1 text-2xs"
                    title={`${S.mermaid.download} PNG`}
                  >
                    <AppIcon name="download" className="h-3.5 w-3.5" />
                    PNG
                  </button>
                </>
              )}
            </div>
          </div>

          {/* Description */}
          {diagram.description && (
            <p className="mb-3 text-xs leading-relaxed text-fg-muted">
              {diagram.description}
            </p>
          )}

          {/* Code editor (supports Mermaid IR or direct editorial SVG/HTML) */}
          {showCode && (
            <div className="mb-3 fade-in-up">
              <div className="mb-1.5 flex items-center justify-between">
                <span className="text-xs font-medium text-fg-muted">
                  {S.mermaid.mermaidCode}
                </span>
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={handleResetCode}
                    className="btn-ghost px-2 py-0.5 text-2xs"
                    title={S.mermaid.reset}
                  >
                    {S.mermaid.reset}
                  </button>
                  <button
                    type="button"
                    onClick={handleRerender}
                    className="btn-ghost px-2 py-0.5 text-2xs"
                    title={S.mermaid.render}
                  >
                    <AppIcon name="refresh" className="h-3.5 w-3.5" />
                    {S.mermaid.render}
                  </button>
                </div>
              </div>
              <textarea
                value={editableCode}
                onChange={(e) => setEditableCode(e.target.value)}
                className="input h-40 resize-y font-mono text-xs"
                spellCheck={false}
              />
            </div>
          )}
        </>
      )}

      {/* Rendered editorial diagram */}
      <div
        className={
          compact
            ? 'sasoo-figure-matte overflow-hidden rounded-control'
            : 'sasoo-figure-matte overflow-hidden rounded-surface'
        }
        style={{ backgroundColor: activePalette.paper }}
      >
        {isRendering && (
          <div className="flex flex-col items-center justify-center gap-2 py-12">
            {isRepairing ? (
              <>
                <AppIcon name="wand" className="h-5 w-5 animate-pulse text-accent motion-reduce:animate-none" />
                <span className="text-xs text-fg-muted">{S.mermaid.repairing}</span>
              </>
            ) : (
              <AppIcon name="spinner" className="h-5 w-5 animate-spin text-accent motion-reduce:animate-none" />
            )}
          </div>
        )}

        {renderError && !isRendering && (
          <div className="flex flex-col items-center justify-center px-4 py-8 text-center">
            <AppIcon name="error" className="mb-2 h-6 w-6 text-danger" />
            <p className="mb-1 text-sm text-danger">{S.mermaid.renderFailed}</p>
            <p className="max-w-md text-2xs text-fg-muted">
              {friendlyDiagramError(renderError)}
            </p>
          </div>
        )}

        {rendered && !isRendering && !renderError && (
          <>
            {wasRepaired && (
              <p className="flex items-center gap-1 px-4 pt-3 text-2xs text-fg-muted">
                <AppIcon name="wand" className="h-3.5 w-3.5 text-accent" />
                {S.mermaid.repairedNotice}
              </p>
            )}
            {downloadError && (
              <p className="flex items-center gap-1 px-4 pt-3 text-2xs text-danger">
                <AppIcon name="error" className="h-3.5 w-3.5" />
                {downloadError}
              </p>
            )}
            <div
              ref={containerRef}
              className="overflow-x-auto p-3 [&>svg]:mx-auto [&>svg]:block [&>svg]:h-auto [&>svg]:max-w-full fade-in-up"
              dangerouslySetInnerHTML={{ __html: rendered.svg }}
            />
          </>
        )}
      </div>
    </div>
  );
}
