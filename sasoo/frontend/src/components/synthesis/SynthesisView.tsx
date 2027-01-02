import { lazy, Suspense, useCallback, useMemo, useState } from 'react';
import type { Figure, MermaidDiagram, Recipe, SynthesisResult, VisualizationItem, VisualizationPlan } from '@/lib/api';
import { generatePaperBanana, runSynthesis } from '@/lib/api';
import { assignBlocks, pickReproRows } from '@/lib/synthesisBlocks';
import { recipeFlowSpec } from '@/lib/recipeFlow';
import { S } from '@/lib/strings';
import { AppIcon } from '@/components/icons';
import { CopyButton } from '@/components/ui';
import Modal from '@/components/ui/Modal';
import {
  formatProblemBlockText,
  formatReproductionRowsText,
  formatSynthesisSummaryText,
} from '@/lib/copyFormatters';
import { VisualizationGallery, useVisualizationActions } from '../VisualizationGallery';
import { DiagramCard } from './DiagramCard';
import { DiagramLightbox, type LightboxTarget } from './DiagramLightbox';
import { EquationChain } from './EquationChain';
import { FigureStrip, resolveResultFigures } from './FigureStrip';
import { BlockSection, ProblemBlock, ReproductionBlock, SummaryBlock, problemFields } from './blocks';

const FlowExplorer = lazy(() => import('../flow/FlowExplorer'));
const T = S.synthesis;
/** The step explorer that the app itself writes. The map replaces it if the recipe has relations. */
const isStepExplorer = (item: VisualizationItem) => item.tool === 'html' && item.model_used === 'system';

interface SynthesisViewProps {
  paperId: number | null;
  synthesis: SynthesisResult | null;
  visualizations: VisualizationPlan | null;
  legacyMermaid: MermaidDiagram | null;
  deepDive: Record<string, unknown> | null;
  figures: Figure[];
  recipe: Recipe | null;
  /** The full analysis is active, including synthesis and visualization. */
  analysisRunning: boolean;
  generationSupported?: boolean;
  interactiveSupported?: boolean;
  synthesisSupported?: boolean;
  onRefreshSynthesis?: () => Promise<void>;
  onOpenFigure: (anchor: string) => void;
  onOpenRecipe: () => void;
  onJumpToPage?: (page: number) => void;
}

function SkeletonCard() {
  return (
    <div className="card p-0" role="status" aria-busy="true" aria-label={T.diagramGenerating}>
      <div className="px-4 pb-2 pt-3">
        <div className="h-3 w-40 animate-pulse rounded-sm bg-border" />
      </div>
      <div className="mx-4 mb-4 h-48 animate-pulse rounded-lg bg-border" />
    </div>
  );
}

export function SynthesisView({
  paperId,
  synthesis,
  visualizations,
  legacyMermaid,
  deepDive,
  figures,
  recipe,
  analysisRunning,
  generationSupported = true,
  interactiveSupported = false,
  synthesisSupported = generationSupported,
  onRefreshSynthesis,
  onOpenFigure,
  onOpenRecipe,
  onJumpToPage,
}: SynthesisViewProps) {
  const mode = generationSupported ? 'legacy' : interactiveSupported && !analysisRunning ? 'interactive' : 'readonly';
  const actions = useVisualizationActions(visualizations, mode, onRefreshSynthesis);
  const [expandAll, setExpandAll] = useState(false);
  const [building, setBuilding] = useState(false);
  const [buildError, setBuildError] = useState('');
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);

  const pid = paperId ?? visualizations?.paper_id ?? null;
  const items = useMemo(
    () => (visualizations?.items ?? []).map((it) => actions.itemOverrides[it.id] ?? it),
    [visualizations, actions.itemOverrides]
  );
  const blocks = useMemo(() => assignBlocks(items), [items]);
  const flowSpec = useMemo(() => recipeFlowSpec(recipe), [recipe]);

  const targets = useMemo<LightboxTarget[]>(() => {
    const out: LightboxTarget[] = [];
    if (blocks.concept) out.push({ item: blocks.concept, blockLabel: T.blockTitleMethod });
    for (const it of blocks.method) out.push({ item: it, blockLabel: T.blockTitleMethod });
    for (const it of blocks.result) out.push({ item: it, blockLabel: T.blockTitleResult });
    // The map has its own full-screen view.
    return flowSpec ? out.filter((t) => !isStepExplorer(t.item)) : out;
  }, [blocks, flowSpec]);
  const openItem = useCallback(
    (item: VisualizationItem) => {
      const idx = targets.findIndex((t) => t.item.id === item.id);
      if (idx >= 0) setLightboxIndex(idx);
    },
    [targets]
  );

  const build = useCallback(async () => {
    if (!pid || !synthesisSupported || analysisRunning) return;
    setBuilding(true);
    setBuildError('');
    try {
      await runSynthesis(pid);
      await onRefreshSynthesis?.();
    } catch {
      setBuildError(T.generationFailed);
    } finally {
      setBuilding(false);
    }
  }, [pid, synthesisSupported, analysisRunning, onRefreshSynthesis]);

  const imageAction = mode === 'interactive' && visualizations?.can_generate_image && visualizations.run_token
    && !items.some((item) => item.tool === 'paperbanana')
    && pid && pid === visualizations.paper_id && onRefreshSynthesis ? (
      <GenerateImage key={visualizations.run_token} paperId={pid} runToken={visualizations.run_token}
        model={visualizations.image_model} refresh={onRefreshSynthesis} />
    ) : mode === 'interactive' && visualizations?.image_key_missing ? (
      <p className="text-xs text-fg-muted">{S.settings.imageKeyRequired}</p>
    ) : null;

  const card = (item: VisualizationItem) => flowSpec && isStepExplorer(item) ? (
    <section key={item.id} aria-label={T.flowMap}>
      <p className="mb-2 break-keep text-xs leading-relaxed text-fg-muted">{T.flowMapHelp}</p>
      <Suspense fallback={<SkeletonCard />}>
        <FlowExplorer spec={flowSpec} onJumpToPage={onJumpToPage} className="h-[680px]" />
      </Suspense>
    </section>
  ) : (
    <DiagramCard
      key={item.id}
      item={item}
      paperId={pid ?? 0}
      expandAll={expandAll}
      regenerating={!!actions.regeneratingIds[item.id]}
      regenerateError={actions.regenerateErrors[item.id]}
      onOpen={() => openItem(item)}
      onRegenerate={pid && actions.canRegenerate(item) ? () => actions.handleRegenerate(pid, item.id) : undefined}
      onRepair={pid && actions.canRepair ? actions.makeRepairHandler(pid, item.id) : undefined}
      onHtmlCheck={pid ? (result) => void actions.handleHtmlCheck(pid, item, result) : undefined}
    />
  );

  // 기존 논문: 종합 결과가 없으면 갤러리를 그대로 두고 만들기 버튼만 얹는다(스펙 §7).
  if (!synthesis) {
    return (
      <div className="space-y-4">
        <div className="workbench-tab-heading">
          <div className="min-w-0 flex-1">
            <h2 className="flex items-center gap-2 text-lg font-semibold text-fg">
              <AppIcon name="sparkles" className="h-4 w-4 text-accent" />{T.viewTitle}
            </h2>
            <p className="mt-1 break-keep text-xs leading-relaxed text-fg-muted">{analysisRunning ? T.loading : T.createGuide}</p>
          </div>
          {!analysisRunning && (
            <button className="btn-primary px-3 py-1.5 text-xs" disabled={building || !pid || !synthesisSupported || analysisRunning} onClick={() => void build()}>
              {building ? <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin motion-reduce:animate-none" /> : null}
              {building ? T.loading : T.createTitle}
            </button>
          )}
        </div>
        {!synthesisSupported && <p className="text-xs text-fg-muted">현재 실행 환경에서는 종합을 별도로 생성할 수 없어요.</p>}
        {buildError && <p className="text-2xs text-danger">{buildError}</p>}
        {imageAction}
        <VisualizationGallery actions={actions} visualizations={visualizations} legacyMermaid={legacyMermaid} loading={analysisRunning} />
      </div>
    );
  }

  const hasProblem = (() => {
    const f = problemFields(deepDive);
    return !!(f.asIs || f.toBe);
  })();
  const repro = pickReproRows(recipe?.recipe ?? null, synthesis.key_parameters);
  const diagramsPending = !visualizations && analysisRunning;
  const methodCount = blocks.method.length + (blocks.concept ? 1 : 0);
  const hasResultSection = resolveResultFigures(synthesis.result_figures, figures).length > 0
    || blocks.result.length > 0
    || diagramsPending;

  return (
    <div className="space-y-8">
      <div className="workbench-tab-heading">
        <div className="min-w-0">
          <h2 className="text-lg font-semibold text-fg">{T.viewTitle}</h2>
          <p className="mt-1 text-xs tabular-nums text-fg-muted">{T.diagramCount(items.length)}</p>
        </div>
        <div className="ml-auto flex items-center gap-1">
          <button
            className="btn-ghost text-2xs px-2 py-1"
            disabled={actions.exporting || !pid || items.length === 0}
            onClick={() => pid && void actions.handleExportAll(pid, items)}
            title={T.exportAll}
          >
            {actions.exporting ? <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin motion-reduce:animate-none" /> : <AppIcon name="folder-down" className="h-3.5 w-3.5" />}
            {T.exportAll}
          </button>
          <button className="btn-ghost text-2xs px-2 py-1" onClick={() => setExpandAll((v) => !v)} aria-pressed={expandAll}>
            {expandAll ? <AppIcon name="chevrons-down-up" className="h-3.5 w-3.5" /> : <AppIcon name="chevrons-up-down" className="h-3.5 w-3.5" />}
            {expandAll ? T.collapseAll : T.expandAll}
          </button>
          <button className="btn-ghost text-2xs px-2 py-1" disabled={building || !pid || !synthesisSupported || analysisRunning} onClick={() => setConfirmOpen(true)}>
            <AppIcon name="refresh" className={`h-3.5 w-3.5 ${building ? 'animate-spin motion-reduce:animate-none' : ''}`} />
            {T.regenerateButton}
          </button>
        </div>
      </div>
      {actions.exportError && <p className="text-2xs text-danger">{actions.exportError}</p>}
      {!synthesisSupported && <p className="text-xs text-fg-muted">현재 실행 환경에서는 종합을 별도로 생성할 수 없어요.</p>}
      {buildError && <p className="text-2xs text-danger">{buildError}</p>}

      <BlockSection
        icon={<AppIcon name="document" className="h-4 w-4 text-accent" />}
        title={T.blockTitleSummary}
        action={<CopyButton text={() => formatSynthesisSummaryText(synthesis)} label="핵심 요약 복사" size="xs" />}
      >
        <SummaryBlock synthesis={synthesis} />
      </BlockSection>

      {hasProblem && (
        <BlockSection
          icon={<AppIcon name="target" className="h-4 w-4 text-accent" />}
          title={T.blockTitleProblem}
          action={<CopyButton text={() => formatProblemBlockText(deepDive)} label="문제와 기여 복사" size="xs" />}
        >
          <ProblemBlock deepDive={deepDive} />
        </BlockSection>
      )}

      <BlockSection
        icon={<AppIcon name="git-branch" className="h-4 w-4 text-accent" />}
        title={T.blockTitleMethod}
        meta={methodCount > 0 ? T.diagramCount(methodCount) : undefined}
      >
        {imageAction}
        {!items.length && legacyMermaid && (
          <VisualizationGallery actions={actions} visualizations={visualizations} legacyMermaid={legacyMermaid} loading={analysisRunning} />
        )}
        {blocks.concept ? card(blocks.concept) : diagramsPending ? <SkeletonCard /> : null}
        <EquationChain equations={synthesis.equations} expandAll={expandAll} />
        {blocks.method.map(card)}
        {diagramsPending && <SkeletonCard />}
      </BlockSection>

      {hasResultSection && (
        <BlockSection
          icon={<AppIcon name="bar-chart" className="h-4 w-4 text-accent" />}
          title={T.blockTitleResult}
          meta={blocks.result.length > 0 ? T.diagramCount(blocks.result.length) : undefined}
        >
          <FigureStrip refs={synthesis.result_figures} figures={figures} onOpenFigure={onOpenFigure} />
          {blocks.result.map(card)}
          {diagramsPending && <SkeletonCard />}
        </BlockSection>
      )}

      <BlockSection
        icon={<AppIcon name="recipe" className="h-4 w-4 text-accent" />}
        title={T.blockTitleRepro}
        action={repro.rows.length > 0 ? (
          <CopyButton
            text={() => formatReproductionRowsText(repro.rows, repro.showNotes)}
            label="재현 핵심 표 복사"
            size="xs"
          />
        ) : undefined}
      >
        <ReproductionBlock rows={repro.rows} showNotes={repro.showNotes} onOpenRecipe={onOpenRecipe} />
      </BlockSection>

      {lightboxIndex !== null && pid && (
        <DiagramLightbox
          targets={targets}
          index={lightboxIndex}
          paperId={pid}
          onClose={() => setLightboxIndex(null)}
          onIndexChange={setLightboxIndex}
          makeRepairHandler={actions.canRepair ? actions.makeRepairHandler : undefined}
          onHtmlCheck={(item, result) => void actions.handleHtmlCheck(pid, item, result)}
        />
      )}

      <Modal open={confirmOpen} onClose={() => setConfirmOpen(false)} title={T.regenerateButton}>
        <h3 className="mb-2 text-lg font-semibold text-fg">{T.regenerateButton}</h3>
        <div className="mb-4 space-y-1 text-sm text-fg-muted">
          <p>{T.regenerateConfirmBody}</p>
          <p className="font-medium text-accent">
            {!generationSupported ? '승인한 모델 호출 한도 안에서 실행해요. 이전 시각화는 유지돼요.'
              : synthesis.cost_usd ? T.regenerateCostLast(synthesis.cost_usd.toFixed(4)) : T.regenerateCostEstimate}
          </p>
        </div>
        <div className="flex gap-2">
          <button
            className="btn-primary flex-1 py-2 text-sm"
            onClick={() => {
              setConfirmOpen(false);
              void build();
            }}
          >
            {T.regenerateConfirm}
          </button>
          <button className="btn-ghost flex-1 py-2 text-sm" onClick={() => setConfirmOpen(false)}>
            {T.regenerateCancel}
          </button>
        </div>
      </Modal>
    </div>
  );
}


function GenerateImage({ paperId, runToken, model, refresh }: {
  model?: string | null;
  paperId: number;
  runToken: string;
  refresh: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  async function generate() {
    if (busy || !window.confirm(`PaperBanana 이미지를 만들면 승인한 한도에서 글 모델과 ${model || '이미지 모델'}을 각각 최대 1회 호출해요. 비용이 발생할 수 있어요. 계속할까요?`)) return;
    setBusy(true);
    setError(false);
    try {
      await generatePaperBanana(paperId, runToken);
      await refresh();
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }
  return (
    <div>
      <button className="btn-ghost px-2 py-1 text-xs" disabled={busy} onClick={() => void generate()}>
        {busy ? <AppIcon name="spinner" className="h-3.5 w-3.5 animate-spin motion-reduce:animate-none" /> : <AppIcon name="sparkles" className="h-3.5 w-3.5" />}
        {busy ? '이미지 생성 중' : 'PaperBanana 이미지 만들기'}
      </button>
      {error && <p role="alert" className="text-xs text-danger">이미지 생성 결과를 확인할 수 없어요. 다시 요청하기 전에 분석 결과를 새로고침해 주세요.</p>}
    </div>
  );
}
