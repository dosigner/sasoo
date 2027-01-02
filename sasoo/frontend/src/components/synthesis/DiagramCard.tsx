import { useState, lazy, Suspense } from 'react';
import { AppIcon } from '@/components/icons';
import type { HtmlCheckResult, VisualizationItem } from '@/lib/api';
import { S } from '@/lib/strings';
import { ImageLabels, PaperBananaViewer } from '../VisualizationGallery';
import { HtmlVisualization } from '../HtmlVisualization';
import { CopyButton } from '@/components/ui';
import '@/styles/tables-figures-audit.css';

const MermaidRenderer = lazy(() => import('../MermaidRenderer'));
const T = S.synthesis;
const imageModelLabels: Record<string, string> = {
  'gemini-nano-banana-3': 'Nano Banana 3',
  'gpt-image-2.5-flare': 'Flare',
  'gpt-image-2.5-sunburst': 'Sunburst',
  'gpt-image-2.6-flare': 'Flare 2.6',
  'gpt-image-2.6-sunburst': 'Sunburst 2.6',
};

interface DiagramCardProps {
  item: VisualizationItem;
  paperId: number;
  expandAll: boolean;
  regenerating?: boolean;
  regenerateError?: string;
  onOpen: () => void;
  onRegenerate?: () => void;
  onRepair?: (code: string, errorMessage: string) => Promise<string | null>;
  onHtmlCheck?: (result: HtmlCheckResult) => void;
}

function Skeleton() {
  return (
    <div
      className="mx-4 mb-4 h-48 animate-pulse rounded-lg bg-border"
      role="status"
      aria-busy="true"
      aria-label={T.diagramGenerating}
    />
  );
}

function Failure({ message, onRegenerate, regenerating }: { message: string; onRegenerate?: () => void; regenerating?: boolean }) {
  return (
    <div className="flex flex-col items-center gap-2 px-4 py-6 text-center">
      <AppIcon name="error" className="h-5 w-5 text-danger" />
      <p className="text-xs text-danger">{message}</p>
      {onRegenerate && (
        <button className="btn-ghost text-2xs px-2 py-1" onClick={onRegenerate} disabled={regenerating}>
          <AppIcon name="refresh" className={`h-3.5 w-3.5 ${regenerating ? 'animate-spin motion-reduce:animate-none' : ''}`} />
          {T.diagramRegenerate}
        </button>
      )}
    </div>
  );
}

/** 다이어그램이 위, 설명이 아래 접힘. 클릭하면 라이트박스(스펙 §4). */
export function DiagramCard({
  item,
  paperId,
  expandAll,
  regenerating = false,
  regenerateError,
  onOpen,
  onRegenerate,
  onRepair,
  onHtmlCheck,
}: DiagramCardProps) {
  const [descOpen, setDescOpen] = useState(false);
  const isConcept = item.tool === 'paperbanana';
  const imageModel = item.model_used || item.image_model;
  const ready = isConcept ? !!item.image_url : item.tool === 'html' ? !!item.html_code : !!item.mermaid_code;
  const failed = item.status === 'error' && !ready;
  const generating = !ready && !failed;

  return (
    <article className="group card overflow-hidden p-0">
      <header className="flex items-center gap-2 px-4 pb-2 pt-3">
        <h4 className="min-w-0 flex-1 truncate text-xs font-semibold text-fg-secondary">{item.title}</h4>
        <div className="flex items-center gap-1 opacity-75 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
          {(item.mermaid_code || item.html_code || item.description) && (
            <CopyButton
              text={item.mermaid_code || item.html_code || item.description || ''}
              label={`${item.title} 복사`}
              size="xs"
            />
          )}
          {onRegenerate && (
            <button
              className="btn-ghost text-2xs px-2 py-0.5"
              onClick={onRegenerate}
              disabled={regenerating}
              aria-label={T.diagramRegenerate}
              title={T.diagramRegenerate}
            >
              <AppIcon name="refresh" className={`h-3.5 w-3.5 ${regenerating ? 'animate-spin motion-reduce:animate-none' : ''}`} />
            </button>
          )}
          {ready && (
            <button className="btn-ghost text-2xs px-2 py-0.5" onClick={onOpen} aria-label={T.expand} title={T.expand}>
              <AppIcon name="maximize" className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
      </header>
      {regenerateError && <p className="px-4 pb-2 text-2xs text-danger">{regenerateError}</p>}
      {item.scientific_validation && (
        <p className="px-4 pb-2 text-2xs text-fg-muted">생성 완료와 원문 정확성 검증은 별개입니다. 수식과 수치는 원문 및 텍스트 수식으로 확인하세요.</p>
      )}
      {(item.image_quality || item.importance != null) && (
        <p className="px-4 pb-2 text-2xs text-fg-muted">
          {item.tool === 'paperbanana' && imageModel && `${imageModelLabels[imageModel] ?? imageModel} / `}
          {item.image_quality && `이미지 품질 ${item.image_quality}`}
          {item.image_quality && item.importance != null && ' / '}
          {item.importance != null && `기획 중요도 ${item.importance}/100`}
          {item.difficulty != null && ` / 난도 ${item.difficulty}/100`}
        </p>
      )}

      {generating ? (
        <Skeleton />
      ) : failed ? (
        <Failure
          message={item.error_message || T.generationFailed}
          onRegenerate={onRegenerate}
          regenerating={regenerating}
        />
      ) : item.tool === 'html' ? (
        <div className="px-4 pb-2"><HtmlVisualization item={item} onCheck={onHtmlCheck} /></div>
      ) : (
        <div
          className="cursor-zoom-in [&_svg]:max-h-[58vh]"
          onClick={onOpen}
          role="button"
          tabIndex={0}
          aria-label={T.expand}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              onOpen();
            }
          }}
        >
          {isConcept ? (
            <div className="px-4 pb-2">
              <div className="sasoo-figure-matte overflow-hidden p-2">
                <PaperBananaViewer item={item} />
              </div>
            </div>
          ) : (
            <div className="px-4 pb-2">
              <Suspense fallback={<Skeleton />}>
                <MermaidRenderer
                  compact
                  diagram={{
                    paper_id: paperId,
                    mermaid_code: item.mermaid_code ?? '',
                    diagram_type: item.diagram_type,
                    description: item.description,
                  }}
                  title={item.title}
                  onRepair={onRepair}
                />
              </Suspense>
            </div>
          )}
        </div>
      )}

      {isConcept && <div className="px-4 pt-1"><ImageLabels item={item} /></div>}

      {item.description && (
        // 패딩은 바깥에 둔다. line-clamp 요소에 패딩이 있으면 잘린 세 번째 줄이
        // 패딩 영역으로 비쳐 보인다.
        <div className="px-4 pb-3 pt-2">
          <p
            className={`cursor-text text-xs leading-relaxed text-fg-muted ${descOpen || expandAll ? '' : 'line-clamp-2'}`}
            onClick={() => setDescOpen((v) => !v)}
          >
            {item.description}
          </p>
        </div>
      )}
    </article>
  );
}
