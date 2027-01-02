import { useCallback, useEffect, useRef, useState } from 'react';
import { cancelAnalysis, getSettings, type AnalysisStatus, type Paper } from '@/lib/api';
import { analysisNeedsReconciliation } from '@/lib/analysisRuntime';
import { shouldAskBeforeAnalysis } from '@/lib/quickCheckOffer';

type AnalysisTerminalState = 'cancelled' | null;

interface UseWorkbenchAnalysisControlsArgs {
  paperId?: string;
  paper: Paper | null;
  status: AnalysisStatus | null;
  isRunning: boolean;
  startAnalysis: () => Promise<boolean>;
}

export function useWorkbenchAnalysisControls({
  paperId,
  paper,
  status,
  isRunning,
  startAnalysis,
}: UseWorkbenchAnalysisControlsArgs) {
  const autoStartedRef = useRef(false);
  const paperIdRef = useRef(paperId);
  paperIdRef.current = paperId;
  const [showAnalysisConfirm, setShowAnalysisConfirm] = useState(false);
  const [terminalState, setTerminalState] = useState<AnalysisTerminalState>(null);
  const [cancelPendingExecution, setCancelPendingExecution] = useState<string | null>(null);
  const cancelPending = cancelPendingExecution !== null
    && status?.execution_id === cancelPendingExecution
    && ['queued', 'claimed', 'running', 'cancelling'].includes(status?.runtime_state ?? '');

  const openAnalysisConfirm = useCallback(() => {
    setShowAnalysisConfirm(true);
  }, []);

  const handleStartAnalysis = useCallback(async (): Promise<boolean> => {
    if (status && analysisNeedsReconciliation(status)) return false;
    setTerminalState(null);
    setCancelPendingExecution(null);
    setShowAnalysisConfirm(false);
    return startAnalysis();
  }, [startAnalysis, status]);

  const handleCancelAnalysis = useCallback(async () => {
    if (!paperId) return;
    if (status?.runtime_state !== undefined) {
      if (!status.execution_id) throw new Error('취소할 실행 ID를 확인할 수 없어요. 상태를 새로고침해 주세요.');
      const executionId = status.execution_id;
      setCancelPendingExecution(executionId);
      try {
        await cancelAnalysis(paperId, executionId);
      } catch (error) {
        setCancelPendingExecution((pending) => pending === executionId ? null : pending);
        throw error;
      }
    } else {
      await cancelAnalysis(paperId);
      setTerminalState('cancelled');
    }
  }, [paperId, status]);

  useEffect(() => {
    if (status?.runtime_state && !['queued', 'claimed', 'running', 'cancelling'].includes(status.runtime_state)) {
      setCancelPendingExecution(null);
    }
  }, [status?.runtime_state]);

  // 백엔드는 completed/error/cancelled 상태 모두 재분석을 허용한다(run이 terminal이면
  // upsert_queued가 원자적으로 queued 리셋을 허용) — cancelled를 빠뜨리면 취소된 논문을
  // 프론트에서 재분석할 방법이 없어진다.
  const canStartAnalysis =
    !isRunning && paper?.read_only !== true &&
    !(status && analysisNeedsReconciliation(status)) &&
    (paper?.status === 'pending' ||
      paper?.status === 'completed' ||
      paper?.status === 'error' ||
      paper?.status === 'cancelled');

  useEffect(() => {
    // Rust reports a pending status even before the first run. Its upload panel already applied
    // the auto-analysis setting, so this screen only asks and never starts a run by itself.
    const uploadDecided = Boolean(paper?.backend_mode);
    const notStarted = !status
      || (uploadDecided && status.overall_status === 'pending' && !status.execution_id);
    if (
      paper &&
      !paper.read_only &&
      paper.status === 'pending' &&
      !isRunning &&
      notStarted &&
      !autoStartedRef.current
    ) {
      autoStartedRef.current = true;
      const openedId = String(paper.id);
      const decide = async () => {
        let autoStart = false;
        let ask = false;
        try {
          autoStart = Boolean((await getSettings()).auto_analyze);
          ask = autoStart && paper.backend_mode !== 'rust-synthetic'
            && await shouldAskBeforeAnalysis(openedId);
        } catch {
          // Without settings, let the user decide.
        }
        if (paperIdRef.current !== openedId) return;
        if (ask) {
          openAnalysisConfirm();
        } else if (!uploadDecided) {
          if (autoStart) {
            setTerminalState(null);
            void startAnalysis();
          } else {
            openAnalysisConfirm();
          }
        }
      };
      void decide();
    }
  }, [paper, isRunning, openAnalysisConfirm, startAnalysis, status]);

  useEffect(() => {
    autoStartedRef.current = false;
    setShowAnalysisConfirm(false);
    setTerminalState(null);
    setCancelPendingExecution(null);
  }, [paperId]);

  return {
    showAnalysisConfirm,
    setShowAnalysisConfirm,
    openAnalysisConfirm,
    handleStartAnalysis,
    handleCancelAnalysis,
    canStartAnalysis,
    terminalState,
    cancelPending,
    setTerminalState,
  };
}
