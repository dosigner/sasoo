import { createRoot } from 'react-dom/client';
import AnalysisPanel from '../../src/components/AnalysisPanel';
import ReadingGuideProvider from '../../src/components/ReadingGuideProvider';
import { useAnalysis } from '../../src/hooks/useAnalysis';
import { analysisNeedsReconciliation } from '../../src/lib/analysisRuntime';
import '../../src/index.css';

function Validation() {
  const analysis = useAnalysis('1');
  const blocked = analysis.status && analysisNeedsReconciliation(analysis.status);
  return <main className="mx-auto flex h-screen max-w-5xl flex-col bg-surface text-fg">
    <header className="flex flex-wrap items-center justify-between gap-3 border-b border-border p-4">
      <div><h1 className="font-semibold">Sasoo Rust 격리 검증</h1>
        <p className="text-xs text-fg-muted">합성 응답 / 실제 Rust HTTP와 DB / 제품 분석 패널</p></div>
      <div className="flex gap-2">
        <button className="btn-secondary" onClick={() => void analysis.refresh()}>상태 새로고침</button>
        <button className="btn-primary" disabled={analysis.isRunning || Boolean(blocked) || !analysis.status}
          onClick={() => void analysis.startAnalysis()}>합성 분석 실행</button>
      </div>
    </header>
    {analysis.error && <p role="alert" className="p-3 text-danger-fg">{analysis.error}</p>}
    <div className="min-h-0 flex-1">
      <ReadingGuideProvider paperId={null}>
        <AnalysisPanel {...analysis} paperId="1" onRefreshSynthesis={analysis.refreshSynthesis} />
      </ReadingGuideProvider>
    </div>
  </main>;
}

createRoot(document.getElementById('root')!).render(<Validation />);
