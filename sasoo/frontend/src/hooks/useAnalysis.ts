import { useState, useEffect, useCallback, useRef } from 'react';
import { S } from '@/lib/strings';
import {
  type AnalysisStatus,
  type StageCompletion,
  retryAnalysisStage,
  type AnalysisResults,
  type FigureListResponse,
  type TableListResponse,
  type Recipe,
  type MermaidDiagram,
  type VisualizationPlan,
  type SynthesisResult,
  type PhaseInfo,
  runAnalysis as apiRunAnalysis,
  getAnalysisStatus,
  getAnalysisResults,
  getFigures,
  getTables,
  getRecipe,
  getVisualizations,
  getMermaid,
  getSynthesis,
  ApiError,
} from '@/lib/api';
import { getSummaryDisplayStatus } from '@/lib/summaryContent';
import { analysisIsActive, analysisNeedsReconciliation } from '@/lib/analysisRuntime';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

interface UseAnalysisReturn {
  /** Current analysis status (phases, progress, etc.) */
  status: AnalysisStatus | null;
  /** Partial results -- each phase result appears as it completes */
  results: AnalysisResults | null;
  /** Extracted figures (available after Phase 2) */
  figures: FigureListResponse | null;
  /** Extracted tables (available after visual phase) */
  tables: TableListResponse | null;
  /** Reproducibility recipe (available after Phase 3) */
  recipe: Recipe | null;
  /** Mermaid diagram (legacy, available after Phase 4) */
  mermaid: MermaidDiagram | null;
  /** Visualization plan: up to 5 items, Mermaid + PaperBanana mix */
  visualizations: VisualizationPlan | null;
  /** Phase 5 종합 뷰 결과 (available after synthesis stage, alongside visualizations) */
  synthesis: SynthesisResult | null;
  /** Whether the analysis is currently running */
  isRunning: boolean;
  /** Whether we are polling for status */
  isPolling: boolean;
  /** Error from the last operation */
  error: string | null;
  /** True only when fetching GET /api/analysis/{id}/status failed with a non-404 error */
  statusLoadFailed: boolean;
  /** Returns the error message from the most recent failed startAnalysis() call */
  getLastStartError: () => string | null;
  /** Start analysis for the given paper */
  startAnalysis: () => Promise<boolean>;
  retryStage: (stage: StageCompletion['stage']) => Promise<boolean>;
  /** Manually refresh status & results */
  refresh: () => Promise<void>;
  /** Re-fetch synthesis only (e.g. after runSynthesis regenerates it) */
  refreshSynthesis: () => Promise<void>;
  /** Reset state (e.g., when navigating away) */
  reset: () => void;
}

// Polling intervals
const POLL_INTERVAL_ACTIVE = 2000; // 2s while actively running
const VISUAL_REFRESH_RETRY_MS = 1500;
function resultsKey(status: AnalysisStatus): string {
  return JSON.stringify([
    status.runtime_state,
    status.execution_id,
    status.visualization_execution_id,
    status.interactive_supported,
    status.overall_status === 'completed',
    status.completion_checks?.map((check) => [check.stage, check.status, check.result_id]),
    status.phases.filter((phase) => phase.status === 'completed')
      .map((phase) => [phase.phase, phase.completed_at]),
  ]);
}

function formatStartAnalysisError(err: unknown): string {
  if (err instanceof ApiError) {
    if (err.status === 402) {
      return S.error.analysisApprovalRequired;
    }
    if (typeof err.message === 'string' && err.message.trim().length > 0) {
      return err.message;
    }
  }
  return S.error.startAnalysisFailed;
}

// ---------------------------------------------------------------------------
// Hook
// ---------------------------------------------------------------------------

export function useAnalysis(paperId: string | undefined): UseAnalysisReturn {
  const [status, setStatus] = useState<AnalysisStatus | null>(null);
  const [results, setResults] = useState<AnalysisResults | null>(null);
  const [figures, setFigures] = useState<FigureListResponse | null>(null);
  const [tables, setTables] = useState<TableListResponse | null>(null);
  const [recipe, setRecipe] = useState<Recipe | null>(null);
  const [mermaid, setMermaid] = useState<MermaidDiagram | null>(null);
  const [visualizations, setVisualizations] = useState<VisualizationPlan | null>(null);
  const [synthesis, setSynthesis] = useState<SynthesisResult | null>(null);
  const [isRunning, setIsRunning] = useState(false);
  const [isPolling, setIsPolling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [statusLoadFailed, setStatusLoadFailed] = useState(false);

  // Track which phases we already fetched sub-resources for
  const fetchedPhases = useRef<Set<string>>(new Set());
  const pollingRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const visualRetryRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);
  const resourceLoadRef = useRef<Promise<void> | null>(null);
  const fetchedResultsKey = useRef<string | null>(null);
  const statusRequestRef = useRef(0);
  const analysisSessionRef = useRef(0);
  const statusRef = useRef<AnalysisStatus | null>(null);
  const startingSessionRef = useRef<number | null>(null);
  const startErrorRef = useRef<string | null>(null);

  const applyStatus = useCallback((next: AnalysisStatus | null) => {
    statusRef.current = next;
    setStatus(next);
  }, []);

  const clearPolling = useCallback(() => {
    if (pollingRef.current) {
      clearInterval(pollingRef.current);
      pollingRef.current = null;
    }
  }, []);

  const clearVisualRetry = useCallback(() => {
    if (visualRetryRef.current) {
      clearTimeout(visualRetryRef.current);
      visualRetryRef.current = null;
    }
  }, []);

  const isSessionActive = useCallback((sessionId: number) => {
    return mountedRef.current && analysisSessionRef.current === sessionId;
  }, []);

  const clearAnalysisState = useCallback(() => {
    applyStatus(null);
    setResults(null);
    setFigures(null);
    setTables(null);
    setRecipe(null);
    setVisualizations(null);
    setMermaid(null);
    setSynthesis(null);
    setIsRunning(false);
    setIsPolling(false);
    setError(null);
    setStatusLoadFailed(false);
    startErrorRef.current = null;
    fetchedPhases.current.clear();
    fetchedResultsKey.current = null;
    statusRequestRef.current += 1;
    resourceLoadRef.current = null;
    clearPolling();
    clearVisualRetry();
  }, [applyStatus, clearPolling, clearVisualRetry]);

  const beginNewSession = useCallback(() => {
    const sessionId = analysisSessionRef.current + 1;
    analysisSessionRef.current = sessionId;
    clearAnalysisState();
    return sessionId;
  }, [clearAnalysisState]);

  // Cleanup on unmount
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearPolling();
      clearVisualRetry();
    };
  }, [clearPolling, clearVisualRetry]);

  // -----------------------------------------------------------------------
  // Fetch sub-resources when phases complete
  // -----------------------------------------------------------------------
  const fetchExistingVisualAssets = useCallback(
    async (targetPaperId: string, sessionId: number) => {
      const [figuresResult, tablesResult] = await Promise.allSettled([
        getFigures(targetPaperId),
        getTables(targetPaperId),
      ]);

      if (!isSessionActive(sessionId)) return;

      if (figuresResult.status === 'fulfilled') {
        setFigures(figuresResult.value);
      } else {
        console.warn('[useAnalysis] Failed to prefetch figures:', figuresResult.reason);
      }

      if (tablesResult.status === 'fulfilled') {
        setTables(tablesResult.value);
      } else {
        console.warn('[useAnalysis] Failed to prefetch tables:', tablesResult.reason);
      }

      const figuresReady =
        figuresResult.status === 'fulfilled'
          ? figuresResult.value.visual_state !== 'running'
          : true;
      const tablesReady =
        tablesResult.status === 'fulfilled'
          ? tablesResult.value.visual_state !== 'running'
          : true;

      if (figuresReady && tablesReady) {
        clearVisualRetry();
      }
    },
    [clearVisualRetry, isSessionActive]
  );

  const fetchPhaseResources = useCallback(
    async (phaseStatus: AnalysisStatus, targetPaperId: string, sessionId: number) => {
      while (resourceLoadRef.current) await resourceLoadRef.current;
      if (!isSessionActive(sessionId)) return;
      const load = (async () => {
        const completedPhases = phaseStatus.phases
          .filter((p) => p.status === 'completed' || phaseStatus.completion_checks?.some(
            (check) => check.stage === p.phase && check.status === 'partial' && check.result_id !== null,
          ))
          .map((p) => p.phase);

        // Record only successful loads so the next poll retries failures.
        const key = resultsKey(phaseStatus);
        if (fetchedResultsKey.current !== key) {
          // Rust figures and tables are not in the results payload, so reload them for every new snapshot.
          if (phaseStatus.runtime_state !== undefined && phaseStatus.saved_visuals_supported) {
            await fetchExistingVisualAssets(targetPaperId, sessionId);
            if (!isSessionActive(sessionId)) return;
          }
          try {
            const res = await getAnalysisResults(targetPaperId);
            if (!isSessionActive(sessionId)) return;
            // Rust keeps prior published results separate from this execution's checkpoints.
            setResults(res.current_results ? { ...res, ...res.current_results } : res);
            if (phaseStatus.runtime_state !== undefined) {
              const current = res.current_results;
              const recipePhase = phaseStatus.phases.find((phase) => phase.phase === 'recipe');
              setRecipe(current?.recipe && current.recipe.skipped !== true ? {
                paper_id: res.paper_id, recipe: current.recipe,
                model_used: recipePhase?.model_used ?? null, created_at: recipePhase?.completed_at ?? null,
              } : null);
              setSynthesis(current?.synthesis ? {
                ...current.synthesis, paper_id: res.paper_id,
                model_used: null, cost_usd: null, created_at: null,
              } : null);
              const diagram = current?.visualization;
              const token = res.status.visualization_execution_id ?? (
                res.status.analysis_core_status === 'completed' ? res.status.execution_id : null
              );
              let plan: VisualizationPlan | null = token && diagram?.items.length ? {
                ...diagram, paper_id: res.paper_id, run_token: token,
                model_used: 'system', planned_at: null,
              } : null;
              let fallback: MermaidDiagram | null = null;
              if (token && phaseStatus.interactive_supported && !analysisIsActive(phaseStatus)) {
                // Interactive edits are saved separately from the analysis snapshot.
                const saved = await getVisualizations(targetPaperId).catch(() => null);
                if (!isSessionActive(sessionId)) return;
                if (saved?.paper_id === res.paper_id && saved.run_token === token) {
                  plan = saved;
                }
                if (!plan?.items.length) {
                  const diagram = await getMermaid(targetPaperId).catch(() => null);
                  if (!isSessionActive(sessionId)) return;
                  if (diagram?.run_token === token) fallback = diagram;
                }
              } else if (res.status.validation_state === 'legacy_unverified') {
                const saved = await getVisualizations(targetPaperId).catch(() => null);
                if (!isSessionActive(sessionId)) return;
                if (saved?.paper_id === res.paper_id && saved.items?.length) {
                  plan = saved;
                } else if (diagram?.items?.length) {
                  plan = {
                    ...diagram,
                    paper_id: res.paper_id,
                    run_token: 'legacy',
                    model_used: '',
                    planned_at: null,
                    can_edit_html: false,
                    can_regenerate: false,
                    can_generate_image: false,
                  };
                }
              }
              setVisualizations(plan);
              setMermaid(fallback?.paper_id === res.paper_id ? fallback : null);
            }
            fetchedResultsKey.current = key;
          } catch (err) {
            console.warn('[useAnalysis] Failed to fetch results:', err);
          }
        }

        // Rust snapshots carry the results for this exact execution.
        if (phaseStatus.runtime_state !== undefined) return;

        // Fetch figures after visual phase completes
        if (
          completedPhases.includes('visual') &&
          !fetchedPhases.current.has('visual')
        ) {
          if (!isSessionActive(sessionId)) return;
          fetchedPhases.current.add('visual');
          try {
            await fetchExistingVisualAssets(targetPaperId, sessionId);
          } catch (err) {
            console.warn('[useAnalysis] Failed to fetch visual artifacts:', err);
          }
        }

        // Fetch recipe after recipe phase completes
        if (
          completedPhases.includes('recipe') &&
          !fetchedPhases.current.has('recipe')
        ) {
          if (!isSessionActive(sessionId)) return;
          try {
            const rec = await getRecipe(targetPaperId);
            if (!isSessionActive(sessionId)) return;
            setRecipe(rec);
            fetchedPhases.current.add('recipe');
          } catch (err) {
            console.warn('[useAnalysis] Failed to fetch recipe:', err);
          }
        }

        // Fetch deep_dive results (text only) when deep_dive completes
        if (
          completedPhases.includes('deep_dive') &&
          !fetchedPhases.current.has('deep_dive')
        ) {
          if (!isSessionActive(sessionId)) return;
          fetchedPhases.current.add('deep_dive');
        }

        // 종합은 시각화보다 먼저 읽는다. 아래 시각화 블록은 항목을 받으면 return으로
        // 빠져나가므로 뒤에 두면 저장된 종합이 있어도 영영 읽히지 않는다.
        if (
          (completedPhases.includes('deep_dive') || phaseStatus.completion_checks?.some((check) => check.stage === 'synthesis' && check.result_id !== null)) &&
          !fetchedPhases.current.has('synthesis')
        ) {
          try {
            const syn = await getSynthesis(targetPaperId);
            if (!isSessionActive(sessionId)) return;
            if (syn) {
              setSynthesis(syn);
              fetchedPhases.current.add('synthesis');
            }
          } catch (err) {
            console.warn('[useAnalysis] Failed to fetch synthesis:', err);
          }
        }

        // Fetch visualizations after deep_dive completes (they generate in parallel)
        if (completedPhases.includes('deep_dive') || phaseStatus.completion_checks?.some((check) => check.stage === 'visualization' && check.result_id !== null)) {
          try {
            const viz = await getVisualizations(targetPaperId);
            if (!isSessionActive(sessionId)) return;
            if (viz.items.length > 0) {
              setVisualizations(viz);
              fetchedPhases.current.add('visualizations');
              return;
            }
          } catch (err) {
            console.warn('[useAnalysis] Failed to fetch visualizations:', err);
          }
        }

      })();
      resourceLoadRef.current = load;
      try {
        await load;
      } finally {
        if (resourceLoadRef.current === load) resourceLoadRef.current = null;
      }
    },
    [fetchExistingVisualAssets, isSessionActive]
  );

  useEffect(() => {
    const needsRetry =
      figures?.visual_state === 'running' || tables?.visual_state === 'running';

    if (!paperId || !needsRetry) {
      clearVisualRetry();
      return;
    }

    const sessionId = analysisSessionRef.current;
    clearVisualRetry();
    visualRetryRef.current = setTimeout(() => {
      void fetchExistingVisualAssets(paperId, sessionId);
    }, VISUAL_REFRESH_RETRY_MS);

    return clearVisualRetry;
  }, [paperId, figures, tables, clearVisualRetry, fetchExistingVisualAssets]);

  // -----------------------------------------------------------------------
  // Poll for status
  // -----------------------------------------------------------------------
  const pollStatus = useCallback(async (targetPaperId?: string, sessionId?: number) => {
    const activePaperId = targetPaperId ?? paperId;
    const activeSessionId = sessionId ?? analysisSessionRef.current;
    if (!activePaperId) return;
    const requestId = ++statusRequestRef.current;

    try {
      const s = await getAnalysisStatus(activePaperId);
      if (!isSessionActive(activeSessionId) || requestId !== statusRequestRef.current) return;

      applyStatus(s);
      setStatusLoadFailed(false);
      startErrorRef.current = null;
      const running = analysisIsActive(s);
      setIsRunning(running);

      // Fetch sub-resources for completed phases
      await fetchPhaseResources(s, activePaperId, activeSessionId);
      if (!isSessionActive(activeSessionId) || requestId !== statusRequestRef.current) return;

      // Stop polling when done or errored
      if ((s.runtime_state !== undefined ? !running : ['completed', 'error', 'cancelled', 'partial'].includes(s.overall_status))
          && fetchedResultsKey.current === resultsKey(s)) {
        clearPolling();
        setIsPolling(false);
      }

      if (s.overall_status === 'error') {
        const errorPhase = s.phases.find(
          (p: PhaseInfo) => p.status === 'error'
        );
        const blockingChecks = (s.completion_checks ?? []).filter(
          (check) => !['completed', 'skipped'].includes(check.status)
        );
        if (
          !errorPhase &&
          s.analysis_core_status === 'completed' &&
          blockingChecks.length > 0 &&
          blockingChecks.every(
            (check) =>
              check.stage === 'visualization' &&
              (check.status === 'missing' || check.status === 'unsupported')
          )
        ) {
          setError(null);
        } else {
          setError(
            errorPhase?.error_message || blockingChecks[0]?.reason || S.error.occurred
          );
        }
      } else {
        setError(null);
      }
      return s;
    } catch (err) {
      if (!isSessionActive(activeSessionId) || requestId !== statusRequestRef.current) return;
      if (err instanceof ApiError && err.status === 404) {
        // No analysis exists yet, that's fine
        setStatusLoadFailed(false);
        return;
      }
      if (err instanceof Error) console.warn('[analysis] status error:', err.message);
      setStatusLoadFailed(true);
      setError(S.error.getStatusFailed);
    }
  }, [paperId, applyStatus, clearPolling, fetchPhaseResources, isSessionActive]);

  // Start polling
  const startPolling = useCallback(
    (targetPaperId: string, sessionId: number, interval: number = POLL_INTERVAL_ACTIVE) => {
      clearPolling();
      if (!isSessionActive(sessionId)) return;
      setIsPolling(true);
      pollingRef.current = setInterval(() => {
        void pollStatus(targetPaperId, sessionId);
      }, interval);
    },
    [clearPolling, isSessionActive, pollStatus]
  );

  // -----------------------------------------------------------------------
  // Public methods
  // -----------------------------------------------------------------------

  const startAnalysis = useCallback(async (): Promise<boolean> => {
    if (!paperId) return false;
    const currentStatus = statusRef.current;
    if (currentStatus?.runtime_state !== undefined && (analysisIsActive(currentStatus) || analysisNeedsReconciliation(currentStatus))) return false;
    const startSessionId = analysisSessionRef.current;
    if (startingSessionRef.current === startSessionId) return false;
    startingSessionRef.current = startSessionId;
    startErrorRef.current = null;
    setError(null);
    setIsRunning(true);

    try {
      await apiRunAnalysis(paperId);
      if (!isSessionActive(startSessionId)) return true;
      const sessionId = beginNewSession();
      if (!isSessionActive(sessionId)) return true;
      setIsRunning(true);
      // Don't set the /run response as status (it's not an AnalysisStatus).
      // Instead, poll immediately to get the real status.
      startPolling(paperId, sessionId, POLL_INTERVAL_ACTIVE);
      await pollStatus(paperId, sessionId);
      return true;
    } catch (err) {
      if (!isSessionActive(startSessionId)) return false;
      setIsRunning(statusRef.current ? analysisIsActive(statusRef.current) : false);
      if (err instanceof Error) console.warn('[analysis] start error:', err.message);
      const message = formatStartAnalysisError(err);
      startErrorRef.current = message;
      setError(message);
      return false;
    } finally {
      if (startingSessionRef.current === startSessionId) {
        startingSessionRef.current = null;
      }
    }
  }, [paperId, beginNewSession, isSessionActive, pollStatus, startPolling]);

  const getLastStartError = useCallback(() => startErrorRef.current, []);

  const retryStage = useCallback(async (stage: StageCompletion['stage']) => {
    if (!paperId || !status?.runtime_state || !status.execution_id || status.retryable_stage !== stage
        || isRunning || analysisIsActive(status) || analysisNeedsReconciliation(status)) return false;
    const session = analysisSessionRef.current;
    setIsRunning(true);
    try {
      await retryAnalysisStage(paperId, stage, status.execution_id);
      if (isSessionActive(session)) {
        startPolling(paperId, session);
        await pollStatus(paperId, session);
      }
      return true;
    } catch (err) {
      if (isSessionActive(session)) {
        setIsRunning(false);
        setError(err instanceof ApiError ? err.message : S.error.startAnalysisFailed);
      }
      return false;
    }
  }, [paperId, status, isRunning, isSessionActive, startPolling, pollStatus]);

  const refresh = useCallback(async () => {
    const sessionId = analysisSessionRef.current;
    await resourceLoadRef.current;
    if (!isSessionActive(sessionId)) return;
    fetchedResultsKey.current = null;
    fetchedPhases.current.clear();
    const refreshed = await pollStatus();
    if (paperId && refreshed && isSessionActive(sessionId)
        && (analysisIsActive(refreshed) || fetchedResultsKey.current !== resultsKey(refreshed))) {
      startPolling(paperId, sessionId);
    }
  }, [isSessionActive, paperId, pollStatus, startPolling]);

  const refreshSynthesis = useCallback(async () => {
    if (!paperId) return;
    if (status?.runtime_state !== undefined) { await refresh(); return; }
    const sessionId = analysisSessionRef.current;
    try {
      const syn = await getSynthesis(paperId);
      if (!isSessionActive(sessionId)) return;
      setSynthesis(syn);
    } catch (err) {
      console.warn('[useAnalysis] Failed to refresh synthesis:', err);
    }
  }, [paperId, status, refresh, isSessionActive]);

  const reset = useCallback(() => {
    beginNewSession();
  }, [beginNewSession]);

  // -----------------------------------------------------------------------
  // Initial load: check if analysis already exists
  // -----------------------------------------------------------------------
  useEffect(() => {
    const sessionId = beginNewSession();

    if (!paperId) {
      return;
    }
    const targetPaperId = paperId;

    let cancelled = false;

    async function init() {
      try {
        const s = await getAnalysisStatus(targetPaperId);
        if (cancelled || !isSessionActive(sessionId)) return;
        applyStatus(s);
        setStatusLoadFailed(false);
        setIsRunning(analysisIsActive(s));
        if (s.runtime_state === undefined) await fetchExistingVisualAssets(targetPaperId, sessionId);
        if (cancelled || !isSessionActive(sessionId)) return;
        await fetchPhaseResources(s, targetPaperId, sessionId);
        if (cancelled || !isSessionActive(sessionId)) return;

        if (analysisIsActive(s)) {
          setIsRunning(true);
          startPolling(targetPaperId, sessionId, POLL_INTERVAL_ACTIVE);
        } else if (s.runtime_state !== undefined || s.overall_status === 'completed') {
          setIsRunning(false);
          if (fetchedResultsKey.current !== resultsKey(s)) {
            startPolling(targetPaperId, sessionId, POLL_INTERVAL_ACTIVE);
          }
          // Completed papers stop polling after a successful result load.
        }
      } catch (err) {
        if (cancelled || !isSessionActive(sessionId)) return;
        if (err instanceof ApiError && err.status === 404) {
          // No analysis yet -- normal state
          setStatusLoadFailed(false);
          return;
        }
        if (err instanceof Error) console.warn('[analysis] load error:', err.message);
        setStatusLoadFailed(true);
        setError(S.error.loadAnalysisFailed);
      }
    }

    init();

    return () => {
      cancelled = true;
      if (analysisSessionRef.current === sessionId) {
        clearPolling();
        clearVisualRetry();
        resourceLoadRef.current = null;
      }
    };
  }, [paperId, applyStatus, beginNewSession, clearPolling, clearVisualRetry, fetchExistingVisualAssets, fetchPhaseResources, isSessionActive, startPolling]);

  return {
    status: getSummaryDisplayStatus(status, results?.deep_dive ?? null),
    results,
    figures,
    tables,
    recipe,
    mermaid,
    visualizations,
    synthesis,
    isRunning,
    isPolling,
    error,
    statusLoadFailed,
    getLastStartError,
    startAnalysis,
    retryStage,
    refresh,
    refreshSynthesis,
    reset,
  };
}
