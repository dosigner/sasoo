import { lazy, Suspense, useState, useEffect, useCallback, useRef } from 'react';
import { useNavigate, useParams } from 'react-router';
import {
  getCostSummary,
  getPaper,
  getPaperSkim,
  getPdfUrl,
  getSettings,
  parseAnalysisFocus,
  reconcileAnalysis,
  reextractVisuals,
  updatePaper,
  type CostSummary,
  type EvidenceAnchor,
  type Paper,
  type PaperSkimView,
  type PaperUpdateData,
  type PdfNavigationRequest,
  type ReadingSessionView,
  type Settings,
} from '@/lib/api';
import { evidenceTarget } from '@/lib/evidence';
import { figureCitationAnchor, officialFigureNumber } from '@/lib/citations';
import { useAnalysis } from '@/hooks/useAnalysis';
import { useToast } from '@/components/Toast';
import { S } from '@/lib/strings';
import {
  artifactsPending,
  buildAnalysisConfirmCopy,
  buildChatStarterPrompts,
  buildWorkbenchStatusSummary,
  paperFieldLabel,
} from '@/lib/workbenchSummaries';
import WorkbenchHeader from '@/components/workbench/WorkbenchHeader';
import AnalysisFocusOptions from '@/components/workbench/AnalysisFocusOptions';
import { formatDomainLabel } from '@/components/workbench/PaperProfileBar';
import QuickCheck, { type QuickCheckMode } from '@/components/workbench/QuickCheck';
import type { CitationFocus } from '@/components/AnalysisPanel';
import type { CitationTarget } from '@/components/ChatPanel';
import type { PdfSearchRequest, PdfTextSelection } from '@/components/PdfViewer';
import SelectionExplainPopover from '@/components/workbench/SelectionExplainPopover';
import { buildExplainPrompt, isSelectionTooLong, type ChatSelection } from '@/lib/selectionExplain';
import { ContentState, Modal } from '@/components/ui';
import { useWorkbenchLayout } from '@/hooks/useWorkbenchLayout';
import { useWorkbenchAnalysisControls } from '@/hooks/useWorkbenchAnalysisControls';
import { AppIcon } from '@/components/icons';
import ReadingGuideProvider from '@/components/ReadingGuideProvider';

const PdfViewer = lazy(() => import('@/components/PdfViewer'));
const AnalysisPanel = lazy(() => import('@/components/AnalysisPanel'));
const ChatPanel = lazy(() => import('@/components/ChatPanel'));

function PanelFallback({ title, description }: { title: string; description: string }) {
  return (
    <div className="flex h-full items-center justify-center p-6">
      <ContentState
        icon={(props) => <AppIcon name="spinner" {...props} />}
        title={title}
        description={description}
        loading
        tone="muted"
      />
    </div>
  );
}

export default function Workbench() {
  const { id } = useParams<{ id: string }>();
  const navigate = useNavigate();
  const { toast } = useToast();

  const [paper, setPaper] = useState<Paper | null>(null);
  const [paperLoading, setPaperLoading] = useState(true);
  const [paperError, setPaperError] = useState<string | null>(null);
  const [navigationRequest, setNavigationRequest] = useState<PdfNavigationRequest | null>(null);
  const [searchRequest, setSearchRequest] = useState<PdfSearchRequest | null>(null);
  const [citationFocus, setCitationFocus] = useState<CitationFocus | null>(null);
  const [selection, setSelection] = useState<PdfTextSelection | null>(null);
  const [animatePdfToggle, setAnimatePdfToggle] = useState(false);
  const pdfAreaRef = useRef<HTMLDivElement>(null);
  const [chatOpen, setChatOpen] = useState(false);
  const [chatDraft, setChatDraft] = useState('');
  const [chatSelection, setChatSelection] = useState<ChatSelection | undefined>();
  const [confirmSettings, setConfirmSettings] = useState<Settings | null>(null);
  const [confirmCostSummary, setConfirmCostSummary] = useState<CostSummary | null>(null);
  const [paperSkim, setPaperSkim] = useState<PaperSkimView | null>(null);
  const [focusChips, setFocusChips] = useState<string[]>([]);
  const [focusNote, setFocusNote] = useState('');
  const [levelOverride, setLevelOverride] = useState<string | null>(null);
  const [savingFocus, setSavingFocus] = useState(false);
  const [quickCheck, setQuickCheck] = useState<QuickCheckMode | null>(null);

  const {
    status,
    results,
    figures,
    tables,
    recipe,
    mermaid,
    visualizations,
    synthesis,
    refreshSynthesis,
    refresh,
    isRunning,
    error: analysisError,
    statusLoadFailed,
    getLastStartError,
    startAnalysis,
    retryStage,
  } = useAnalysis(id);

  const {
    containerRef,
    splitPosition,
    activePreset,
    isResizing,
    pdfCollapsed,
    isSnapping,
    handleMouseDown,
    handleDoubleClick,
    handleKeyDown,
    togglePdf,
    setSplitPreset,
  } = useWorkbenchLayout();

  useEffect(() => {
    if (!animatePdfToggle) return;
    const timer = window.setTimeout(() => setAnimatePdfToggle(false), 200);
    return () => window.clearTimeout(timer);
  }, [animatePdfToggle, pdfCollapsed]);

  const {
    showAnalysisConfirm,
    setShowAnalysisConfirm,
    openAnalysisConfirm,
    handleStartAnalysis,
    handleCancelAnalysis,
    canStartAnalysis,
    terminalState,
    setTerminalState,
    cancelPending,
  } = useWorkbenchAnalysisControls({
    paperId: id,
    paper,
    status,
    isRunning,
    startAnalysis,
  });

  useEffect(() => {
    if (!id) return;

    let cancelled = false;

    async function loadPaper() {
      setPaperLoading(true);
      setPaperError(null);
      try {
        const loadedPaper = await getPaper(id!);
        if (!cancelled) setPaper(loadedPaper);
      } catch (err) {
        if (!cancelled) {
          if (err instanceof Error) console.warn('[workbench] load error:', err.message);
          setPaperError(S.workbench.loadFailed);
        }
      } finally {
        if (!cancelled) setPaperLoading(false);
      }
    }

    loadPaper();
    return () => {
      cancelled = true;
    };
  }, [id]);

  useEffect(() => {
    // 본문 준비 중이거나 시각 자료 동기화 중이면 끝날 때까지 다시 불러온다.
    if (!id || paper?.id !== Number(id) || !artifactsPending(paper)) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    const pollArtifacts = async () => {
      let pending = true;
      try {
        const updated = await getPaper(id);
        if (cancelled) return;
        setPaper(updated);
        pending = artifactsPending(updated);
      } catch {
        // Keep the last known state and retry while artifacts are being prepared.
      }
      if (!cancelled && pending) timer = setTimeout(pollArtifacts, 1500);
    };
    timer = setTimeout(pollArtifacts, 1500);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [id, paper?.id, paper?.text_ready, paper?.visual_state]);

  // 분석 확인 모달에 실제 공급사·실측 비용을 보여주기 위해 모달을 열 때 한 번 조회한다.
  // 실패해도 상태를 덮어쓰지 않아 이전에 불러온 값이 있으면 그대로 유지되고, 없으면
  // buildAnalysisConfirmCopy가 null을 받아 해당 줄을 조용히 숨긴다.
  useEffect(() => {
    if (!showAnalysisConfirm) return;
    let cancelled = false;
    const saved = parseAnalysisFocus(paper?.analysis_focus);
    setFocusChips(saved.chips);
    setFocusNote(saved.note);
    setLevelOverride(null);
    getSettings().then((s) => { if (!cancelled) setConfirmSettings(s); }).catch(() => {});
    getCostSummary().then((c) => { if (!cancelled) setConfirmCostSummary(c); }).catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [showAnalysisConfirm, paper]);

  useEffect(() => {
    if (status?.overall_status === 'completed' || status?.overall_status === 'error') {
      setTerminalState(null);
    }
  }, [setTerminalState, status?.overall_status]);

  useEffect(() => {
    setChatOpen(false);
    setChatDraft('');
    setChatSelection(undefined);
    setCitationFocus(null);
    setSearchRequest(null);
    setNavigationRequest(null);
    setSelection(null);
    setPaperSkim(null);
    setQuickCheck(null);
  }, [id]);

  // 비용 0원의 로컬 훑어보기(Skim)와 프로필 익숙도 힌트를 조용히 불러온다.
  // 레거시 서버 등 미지원 환경에서는 오류를 숨기고 기존 화면을 그대로 유지한다.
  useEffect(() => {
    if (!id || !paper || String(paper.id) !== id) return;
    let cancelled = false;
    getPaperSkim(id)
      .then((skim) => {
        if (!cancelled) setPaperSkim(skim);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [id, paper?.id, paper?.text_ready, showAnalysisConfirm]);

  const handleReadingSessionUpdated = useCallback((updated: ReadingSessionView) => {
    setPaperSkim((prev) =>
      prev
        ? {
            ...prev,
            familiarity: updated.familiarity,
            active_model: updated.active_model,
            latest_session: updated,
          }
        : prev,
    );
  }, []);

  // 선택 팝오버의 "이 부분 설명": 채팅 패널의 draft만 채우고 연다. ChatPanel의 보내기
  // 버튼(handleSend → enqueue)을 사용자가 직접 눌러야 실제 전송(비용 발생)이 나간다.
  const handleExplainSelection = useCallback(() => {
    if (!selection || isSelectionTooLong(selection.text)) return;
    setChatDraft(buildExplainPrompt(selection.page, selection.text, paper?.explanation_level, selection.endPage));
    setChatSelection({ text: selection.rawText.length <= 2000 ? selection.rawText : selection.text,
      page: selection.page, end_page: selection.endPage });
    setChatOpen(true);
    setSelection(null);
    window.getSelection()?.removeAllRanges();
  }, [paper?.explanation_level, selection]);

  // 읽기 안내: 섹션 페이지 클릭은 페이지 이동, 표기 사전 항목 클릭은 본문 검색.
  const handleGuideJumpToPage = useCallback((page: number) => {
    setNavigationRequest({
      page,
      requestId: `guide-p${page}-${Date.now()}`,
      source: 'guide',
    });
  }, []);

  const handleGuideSearch = useCallback((term: string, page: number | null) => {
    setSearchRequest({ term, page, requestId: `guide-s${page ?? 'x'}-${Date.now()}` });
  }, []);

  // Chat citation click-back → jump the PDF and/or focus a gallery item.
  const handleCitationClick = useCallback((target: CitationTarget) => {
    const stamp = Date.now();

    if (target.type === 'page') {
      setNavigationRequest({
        page: target.n,
        requestId: `cite-p${target.n}-${stamp}`,
        source: 'citation',
      });
      return;
    }

    if (target.type === 'figure') {
      const match = (figures?.figures ?? []).find(
        (f) => officialFigureNumber(f.figure_num) === target.n,
      );
      const anchor = match
        ? (figureCitationAnchor(match.figure_num) ?? `figure-${target.n}`)
        : `figure-${target.n}`;
      setCitationFocus({ tab: 'figures', anchor, token: stamp });
      if (match && typeof match.page_number === 'number') {
        setNavigationRequest({
          page: match.page_number,
          requestId: `cite-f${target.n}-${stamp}`,
          source: 'citation',
        });
      }
      return;
    }

    // table
    const match = (tables?.tables ?? []).find(
      (t) => t.table_num?.match(/\d+/)?.[0] === String(target.n),
    );
    setCitationFocus({ tab: 'tables', anchor: `table-${target.n}`, token: stamp });
    if (match && typeof match.page_number === 'number') {
      setNavigationRequest({
        page: match.page_number,
        requestId: `cite-t${target.n}-${stamp}`,
        source: 'citation',
      });
    }
  }, [figures, tables]);

  const onConfirmAnalysis = useCallback(async (readerMode?: QuickCheckMode) => {
    if (savingFocus) return;
    const canEditOptions =
      paper !== null &&
      paper.backend_mode !== 'rust-synthetic' &&
      paper.mutation_supported !== false;
    if (canEditOptions && paper) {
      const savedFocus = parseAnalysisFocus(paper.analysis_focus);
      const trimmedNote = focusNote.trim();
      const baseLevel =
        paper.explanation_level ?? confirmSettings?.default_explanation_level ?? 'masters';
      const updates: PaperUpdateData = {};
      if (
        JSON.stringify(focusChips) !== JSON.stringify(savedFocus.chips) ||
        trimmedNote !== savedFocus.note.trim()
      ) {
        updates.analysis_focus = { chips: focusChips, note: trimmedNote };
      }
      if (levelOverride !== null && levelOverride !== baseLevel) {
        updates.explanation_level = levelOverride;
      }
      if (Object.keys(updates).length > 0) {
        setSavingFocus(true);
        try {
          const updated = await updatePaper(paper.id, updates);
          setPaper(updated);
        } catch {
          toast.error(S.toast.settingsFailed);
          return;
        } finally {
          setSavingFocus(false);
        }
      }
    }
    if (readerMode) {
      setShowAnalysisConfirm(false);
      setQuickCheck(readerMode);
      return;
    }
    const started = await handleStartAnalysis();
    if (started) {
      toast.success(S.toast.analysisStarted);
    } else {
      toast.error(getLastStartError?.() ?? S.error.startAnalysisFailed);
    }
  }, [
    confirmSettings?.default_explanation_level,
    focusChips,
    focusNote,
    getLastStartError,
    handleStartAnalysis,
    levelOverride,
    paper,
    savingFocus,
    setShowAnalysisConfirm,
    toast,
  ]);

  const closeQuickCheck = useCallback(() => setQuickCheck(null), []);
  const handleCoreStarted = useCallback(() => {
    setQuickCheck(null);
    toast.success(S.toast.analysisStarted);
    void refresh();
  }, [refresh, toast]);

  const onCancelCurrentAnalysis = useCallback(async () => {
    try {
      await handleCancelAnalysis();
      toast.info(paper?.backend_mode === 'rust-synthetic' ? '취소 요청을 보냈어요.' : S.toast.analysisCancelled);
    } catch {
      toast.error(S.toast.analysisError);
    }
  }, [handleCancelAnalysis, paper?.backend_mode, toast]);

  if (paperLoading || (paper && String(paper.id) !== id)) {
    return (
      <div className="flex h-full items-center justify-center p-6">
        <ContentState
          icon={(props) => <AppIcon name="spinner" {...props} />}
          title={S.workbench.loading}
          description="논문 메타데이터와 분석 워크벤치를 준비하고 있어요."
          loading
          tone="muted"
        />
      </div>
    );
  }

  if (paperError || !paper) {
    return (
      <div className="flex h-full items-center justify-center p-6">
        <ContentState
          icon={(props) => <AppIcon name="error" {...props} />}
          title={S.workbench.loadFailed}
          description={paperError || S.workbench.notFound}
          tone="error"
        />
      </div>
    );
  }

  const pdfUrl = getPdfUrl(String(paper.id));
  const paperId = id ?? String(paper.id);
  const artifactStatus = {
    text_ready: paper.text_ready,
    visual_ready: paper.visual_ready,
    visual_state: paper.visual_state,
  };
  // Legacy Python responses predate capability flags. Rust must explicitly opt in.
  const interactiveCapability = paper.generation_supported === false
    ? false : paper.interactive_supported ?? (paper.backend_mode ? false : undefined);
  const interactiveSupported = interactiveCapability !== false;
  const chatStarters = buildChatStarterPrompts({
    results,
    figures: figures?.figures ?? [],
    recipe,
  });
  const statusSummary = buildWorkbenchStatusSummary({
    status,
    artifactStatus,
    figures: figures?.figures ?? [],
    tables: tables?.tables ?? [],
    recipe,
    visualizations,
    terminalState,
  });
  const isReanalyze = Boolean(
    paper.status === 'completed'
    || status?.analysis_core_status === 'completed'
    || status?.runtime_state === 'completed'
    || status?.phases.some((phase) => phase.status === 'completed')
    || results?.screening
    || results?.deep_dive,
  );
  const primaryActionLabel = isReanalyze ? '재분석' : '분석 시작';
  const analysisConfirmCopy = buildAnalysisConfirmCopy({
    isReanalyze,
    provider: confirmSettings?.active_provider ?? confirmSettings?.ai_provider ?? null,
    costSummary: confirmCostSummary,
  });

  const savedPaperFocus = parseAnalysisFocus(paper.analysis_focus);
  const canEditAnalysisOptions =
    paper.backend_mode !== 'rust-synthetic' && paper.mutation_supported !== false;
  const statusUnavailable = Boolean(analysisError && !status && statusLoadFailed !== false);
  const offerQuickCheck =
    canEditAnalysisOptions && paperSkim?.familiarity.recommended_quick_check === true;
  const hasReaderProfile = paperSkim?.familiarity.familiarity !== 'profile_unset';

  return (
    <ReadingGuideProvider key={paperId} paperId={paperId} level={paper.explanation_level} field={paper.openalex_field}>
    <div className="flex h-full flex-col">
      <Modal
        open={showAnalysisConfirm}
        onClose={() => setShowAnalysisConfirm(false)}
        title={paper.backend_mode === 'rust-synthetic' ? '합성 분석 실행 확인' : analysisConfirmCopy.title}
        maxWidth={canEditAnalysisOptions ? 'max-w-lg' : 'max-w-md'}
      >
        <h3 className="mb-2 text-lg font-semibold text-fg">{paper.backend_mode === 'rust-synthetic' ? '합성 분석 실행 확인' : analysisConfirmCopy.title}</h3>
        <div className="mb-4 space-y-1 text-sm text-fg-muted">
          {paper.backend_mode === 'rust-synthetic' ? <p>Rust synthetic execution입니다. 실제 공급사 호출과 비용 청구는 없어요.</p>
            : paperSkim?.active_model ? (
              <p>
                현재 설정 모델: <span className="font-medium text-fg">{paperSkim.active_model.display_name}</span>
                {' · '}
                <button
                  type="button"
                  onClick={() => {
                    setShowAnalysisConfirm(false);
                    navigate('/settings');
                  }}
                  className="text-xs text-fg-muted underline underline-offset-2 hover:text-fg"
                >
                  설정에서 변경
                </button>
              </p>
            ) : analysisConfirmCopy.providerLine && <p>{analysisConfirmCopy.providerLine}</p>}
          {analysisConfirmCopy.reanalyzeNotice && <p>{analysisConfirmCopy.reanalyzeNotice}</p>}
          {paper.backend_mode !== 'rust-synthetic' && analysisConfirmCopy.costLine && (
            <p className="font-medium text-accent">{analysisConfirmCopy.costLine}</p>
          )}
        </div>
        {paperSkim && (
          <div
            data-confirm-local-skim
            className="mb-4 space-y-1.5 rounded-surface border border-border/60 bg-surface px-3.5 py-2.5 text-xs text-fg-secondary"
          >
            <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
              <span className="font-medium text-fg">로컬 사전 확인 (무료)</span>
              <span className="text-border" aria-hidden="true">·</span>
              <span>
                {formatDomainLabel(
                  paperSkim.local_domain_hints.broad_domain,
                  paperSkim.local_domain_hints.sub_domains,
                )}
              </span>
              {paperSkim.source_index.coverage.total_pages > 0 && (
                <>
                  <span className="text-border" aria-hidden="true">·</span>
                  <span className="tabular-nums text-fg-muted">
                    {paperSkim.source_index.coverage.total_pages}쪽
                    {paperSkim.source_index.figure_captions.length > 0
                      ? ` · 그림 ${paperSkim.source_index.figure_captions.length}`
                      : ''}
                    {paperSkim.source_index.table_captions.length > 0
                      ? ` · 표 ${paperSkim.source_index.table_captions.length}`
                      : ''}
                    {paperSkim.source_index.coverage.reference_count > 0
                      ? ` · 참고문헌 ${paperSkim.source_index.coverage.reference_count}`
                      : ''}
                  </span>
                </>
              )}
            </div>
            {paperSkim.source_index.coverage.text_deficient && (
              <p className="text-warning-fg">
                추출된 본문 텍스트가 적어요. 스캔 PDF라면 분석 전 원문을 먼저 확인해 주세요.
              </p>
            )}
            <p className="text-fg-muted">
              {paperSkim.familiarity.familiarity === 'familiar'
                ? '프로필에 등록된 연구 분야와 맞아요. 저장된 프로필 기준으로 바로 분석해요.'
                : paperSkim.familiarity.familiarity === 'profile_unset'
                  ? '연구자 프로필 분야가 아직 비어 있어요. 프로필을 채워 두면 분야에 맞춰 더 정확히 안내해요.'
                  : '프로필에 없는 새 분야로 보여요. 아래 분석 관점이나 설명 수준을 조정하면 더 편하게 읽을 수 있어요.'}
            </p>
          </div>
        )}
        {canEditAnalysisOptions && (
          <div className="mb-4">
            <AnalysisFocusOptions
              chips={focusChips}
              note={focusNote}
              level={levelOverride ?? paper.explanation_level ?? confirmSettings?.default_explanation_level ?? 'masters'}
              onChipsChange={setFocusChips}
              onNoteChange={setFocusNote}
              onLevelChange={setLevelOverride}
              defaultOpen={savedPaperFocus.chips.length > 0 || savedPaperFocus.note.trim().length > 0}
              disabled={savingFocus}
            />
          </div>
        )}
        {offerQuickCheck && (
          <div data-quick-check-offer className="mb-3 space-y-2">
            <p className="text-xs leading-5 text-fg-muted">
              {hasReaderProfile ? '이해도 확인과 기존 프로필 사용은' : '이해도 확인은'} 핵심 분석에 프로필을 넣지 않고 해설에서 수준을 맞춰요.
              위의 분석 관점은 바로 분석에만 적용돼요.
            </p>
            <button
              type="button"
              onClick={() => void onConfirmAnalysis('quiz')}
              disabled={savingFocus}
              className="btn-primary w-full py-2 text-sm disabled:opacity-60"
            >
              이해도 확인 후 분석 (추천)
            </button>
            {hasReaderProfile && (
              <button
                type="button"
                onClick={() => void onConfirmAnalysis('reuse')}
                disabled={savingFocus}
                className="btn-ghost w-full py-2 text-sm"
              >
                기존 프로필 사용
              </button>
            )}
          </div>
        )}
        <div className="flex gap-2">
          <button
            onClick={() => void onConfirmAnalysis()}
            disabled={savingFocus}
            className={`${offerQuickCheck ? 'btn-ghost' : 'btn-primary'} flex-1 py-2 text-sm disabled:opacity-60`}
          >
            <AppIcon name="play" className="mr-1 h-4 w-4" />
            {offerQuickCheck ? '바로 분석' : analysisConfirmCopy.confirmLabel}
          </button>
          <button
            onClick={() => setShowAnalysisConfirm(false)}
            disabled={savingFocus}
            className="btn-ghost flex-1 py-2 text-sm"
          >
            닫기
          </button>
        </div>
      </Modal>

      <Modal open={quickCheck !== null} onClose={closeQuickCheck} title="이해도 확인" maxWidth="max-w-lg">
        {quickCheck && paperSkim && (
          <QuickCheck
            paperId={paperId}
            skim={paperSkim}
            mode={quickCheck}
            onSessionUpdated={handleReadingSessionUpdated}
            onCoreStarted={handleCoreStarted}
            onClose={closeQuickCheck}
          />
        )}
      </Modal>

      <WorkbenchHeader
        title={paper.title}
        domain={paperFieldLabel(paper)}
        pdfCollapsed={pdfCollapsed}
        activeSplitPreset={activePreset}
        statusLabel={cancelPending ? '취소 중' : statusUnavailable ? '상태 확인 실패' : statusSummary.displayStatusLabel}
        statusTone={statusUnavailable ? 'danger' : statusSummary.statusTone}
        showStatusBadge={statusUnavailable || cancelPending}
        analysisError={analysisError}
        canStartAnalysis={canStartAnalysis && !statusUnavailable}
        isRunning={isRunning && terminalState !== 'cancelled'}
        canCancelAnalysis={!cancelPending}
        primaryActionLabel={primaryActionLabel}
        staleModel={statusSummary.staleModel}
        onBack={() => navigate('/library')}
        onTogglePdf={(event) => { setAnimatePdfToggle(event.detail !== 0); togglePdf(); }}
        onSplitPresetChange={(preset) => { setAnimatePdfToggle(false); setSplitPreset(preset); }}
        onStartAnalysis={openAnalysisConfirm}
        onCancelAnalysis={() => void onCancelCurrentAnalysis()}
      />

      <div ref={containerRef} className="flex flex-1 min-h-0">
          <div
            ref={pdfAreaRef}
            className={`relative h-full overflow-hidden ${animatePdfToggle && !isResizing && !isSnapping ? 'workbench-pane-transition' : ''}`}
            style={{ width: pdfCollapsed ? '0%' : `${splitPosition}%` }}
            aria-hidden={pdfCollapsed}
            inert={pdfCollapsed}
          >
            <Suspense
              fallback={
                <PanelFallback
                  title={S.pdf.loading}
                  description="문서 뷰어를 준비하고 있어요."
                />
              }
            >
              <PdfViewer
                key={pdfUrl}
                pdfUrl={pdfUrl}
                title={paper.title}
                navigationRequest={navigationRequest}
                searchRequest={searchRequest}
                onTextSelected={setSelection}
              />
            </Suspense>
            {interactiveSupported && <SelectionExplainPopover
              selection={selection}
              containerRef={pdfAreaRef}
              onExplain={handleExplainSelection}
              onSearch={handleGuideSearch}
              onDismiss={() => setSelection(null)}
              tooLong={selection !== null && isSelectionTooLong(selection.text)}
            />}
            {isResizing && (
              <div className="absolute inset-0 z-10" />
            )}
          </div>

        {!pdfCollapsed && (
          <div
            role="separator"
            tabIndex={0}
            aria-valuenow={Math.round(splitPosition)}
            aria-valuemin={20}
            aria-valuemax={80}
            aria-label={S.workbench.panelResize}
            onMouseDown={(event) => { setAnimatePdfToggle(false); handleMouseDown(event); }}
            onDoubleClick={() => { setAnimatePdfToggle(false); handleDoubleClick(); }}
            onKeyDown={(event) => { setAnimatePdfToggle(false); handleKeyDown(event); }}
            className={`resize-handle ${isResizing ? 'active' : ''} ${isSnapping ? 'snapping' : ''}`}
          />
        )}

        <div
          className={`flex h-full overflow-hidden bg-bg ${animatePdfToggle && !isResizing && !isSnapping ? 'workbench-pane-transition' : ''}`}
          style={{ width: pdfCollapsed ? '100%' : `${100 - splitPosition}%` }}
        >
          <div className="min-w-0 flex-1">
            {statusUnavailable ? (
              <div className="flex h-full items-center justify-center p-6">
                <ContentState icon={(props) => <AppIcon name="error" {...props} />} title={analysisError ?? S.error.getStatusFailed}
                  description="분석 상태를 확인하지 못했어요. PDF는 계속 읽을 수 있어요."
                  actionLabel="다시 시도" onAction={() => void refresh()} tone="error" />
              </div>
            ) : <Suspense
              fallback={
                <PanelFallback
                  title={S.analysis.loadingResults}
                  description="분석 패널을 준비하고 있어요."
                />
              }
            >
              <AnalysisPanel
                interactiveSupported={interactiveCapability}
                chatModel={paper.chat_model}
                figureModel={paper.figure_model}
                status={status}
                artifactStatus={artifactStatus}
                results={results}
                figures={figures}
                tables={tables}
                recipe={recipe}
                mermaid={mermaid}
                visualizations={visualizations}
                synthesis={synthesis}
                onRefreshSynthesis={refreshSynthesis}
                onRetryStage={async (stage) => {
                  if (!await retryStage(stage)) toast.error('재시도를 시작하지 못했어요. 실행 상태와 호출 승인을 확인해 주세요.');
                }}
                onReconcile={async (executionId) => {
                  if (!id) return;
                  try {
                    await reconcileAnalysis(id, executionId);
                    await refresh();
                    const updated = await getPaper(id);
                    setPaper(updated);
                    toast.info('미확인 상태를 정리하고 잠금을 해제했어요.');
                  } catch (err) {
                    toast.error(err instanceof Error ? err.message : '미확인 상태를 정리하지 못했어요.');
                  }
                }}
                onReextractVisuals={async () => {
                  if (!id) return;
                  try {
                    await reextractVisuals(id);
                    await refresh();
                    toast.success('그림과 표를 다시 추출했어요.');
                  } catch (err) {
                    toast.error(err instanceof Error ? err.message : '그림과 표를 다시 추출하지 못했어요.');
                  }
                }}
                isRunning={isRunning}
                paperId={paperId}
                terminalState={terminalState}
                paperSkim={paperSkim}
                canMutateReadingSession={canEditAnalysisOptions}
                onReadingSessionUpdated={handleReadingSessionUpdated}
                onResumeQuickCheck={() => setQuickCheck('quiz')}
                citationFocus={citationFocus}
                onCitationClick={handleCitationClick}
                onGuideJumpToPage={handleGuideJumpToPage}
                onGuideSearchInPdf={handleGuideSearch}
                onJumpToFigurePage={(figure) => {
                  if (typeof figure.page_number !== 'number') return;
                  setNavigationRequest({
                    page: figure.page_number,
                    requestId: `${figure.id ?? figure.figure_num ?? 'figure'}-${Date.now()}`,
                    source: 'figure',
                  });
                }}
                onJumpToTablePage={(table) => {
                  if (typeof table.page_number !== 'number') return;
                  setNavigationRequest({
                    page: table.page_number,
                    requestId: `${table.id ?? table.table_num ?? 'table'}-${Date.now()}`,
                    source: 'table',
                  });
                }}
                onJumpToEvidence={(anchor: EvidenceAnchor) => {
                  const target = evidenceTarget(anchor);
                  if (!target) return;
                  setNavigationRequest({
                    page: target.page,
                    requestId: `evidence-${anchor.target_key}-${Date.now()}`,
                    source: 'recipe',
                    highlight: anchor.bbox ? { bbox: anchor.bbox } : null,
                  });
                }}
              />
            </Suspense>}
          </div>
        </div>
      </div>

      <Suspense
        fallback={
          <PanelFallback
            title="채팅 불러오고 있어요..."
            description="토의 카드를 준비하고 있어요."
          />
        }
      >
        <ChatPanel
          key={paperId}
          paperId={paperId}
          selection={chatSelection}
          agentName={paper.agent_used}
          // 전문 사수가 없는 분야(일반 에이전트)는 OpenAlex 대분야명을 보인다.
          fieldLabel={paper.agent_used === 'general' ? paper.openalex_field ?? undefined : undefined}
          open={chatOpen}
          ready={paper.text_ready}
          readyMessage={!interactiveSupported ? '현재 실행 환경에서는 새 질문을 보낼 수 없어요.' : S.workbench.assistantWaiting}
          generationSupported={interactiveSupported}
          chatModel={paper.chat_model}
          draft={chatDraft}
          starters={chatStarters}
          onToggleOpen={() => setChatOpen((prev) => !prev)}
          onDraftChange={(value) => {
            setChatDraft(value);
            if (!value || (chatSelection && !value.includes(chatSelection.text.replace(/\s+/g, ' ').trim()))) {
              setChatSelection(undefined);
            }
          }}
          onCitationClick={handleCitationClick}
        />
      </Suspense>
    </div>
    </ReadingGuideProvider>
  );
}
