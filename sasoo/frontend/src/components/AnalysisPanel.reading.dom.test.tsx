// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { AnalysisResults, AnalysisStatus, ArtifactStatus, FigureListResponse, TableListResponse } from '@/lib/api';
import type { CitationTarget } from '@/lib/citations';
import AnalysisPanel, { type CitationFocus } from './AnalysisPanel';
import ReadingGuideProvider from './ReadingGuideProvider';

const { chatWithAgent, getGuide } = vi.hoisted(() => ({ chatWithAgent: vi.fn(), getGuide: vi.fn() }));
vi.mock('@/lib/api', () => ({ chatWithAgent }));
vi.mock('@/lib/guideCache', () => ({ getGuide, setGuide: vi.fn() }));
vi.mock('./FigureGallery', () => ({ default: () => <div data-citation-anchor="figure-1">검증용 그림 목록</div> }));
vi.mock('./TableGallery', () => ({ default: () => null }));
vi.mock('./RecipeCard', () => ({ default: () => null }));
vi.mock('./ExperimentPlanTab', () => ({ default: () => null }));
vi.mock('./ReportExport', () => ({ default: () => null }));
vi.mock('./synthesis/SynthesisView', () => ({ SynthesisView: () => null }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
const frames = new Map<number, FrameRequestCallback>();
const scrollIntoView = vi.fn();
const scrollTo = vi.fn(function (this: HTMLElement, options: ScrollToOptions) {
  this.scrollTop = options.top ?? this.scrollTop;
});
let nextFrame = 0;

beforeEach(() => {
  getGuide.mockResolvedValue({
    markdown: '## 섹션별 직관\n### 2. Methods (p.4)\n방법의 직관\n### 3. Results\n결과의 직관',
    createdAt: 1, level: null, costUsd: 0,
  });
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    const id = ++nextFrame;
    frames.set(id, callback);
    return id;
  });
  vi.stubGlobal('cancelAnimationFrame', (id: number) => frames.delete(id));
  Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, value: scrollIntoView });
  Object.defineProperty(HTMLElement.prototype, 'scrollTo', { configurable: true, value: scrollTo });
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  frames.clear();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

const answer = {
  section_title: '2. Methods', question: '무엇을 했나요?', answer: '검증용 짧은 답',
  explanation: '추가 설명', source_refs: ['2. Methods'],
};
const data = { problem_definition: '검증용 문제', section_answers: [answer], transfer_checks: [] };
const status: AnalysisStatus = {
  paper_id: 1, overall_status: 'completed', progress_pct: 100, current_phase: null,
  total_cost_usd: 0, total_tokens_in: 0, total_tokens_out: 0,
  phases: (['screening', 'citation', 'visual', 'recipe', 'deep_dive'] as const).map((phase) => ({
    phase, status: 'completed', started_at: null, completed_at: null, model_used: null,
    tokens_in: null, tokens_out: null, cost_usd: null, error_message: null,
  })),
};

function panel(
  payload: Record<string, unknown> = data,
  paperId = '1',
  citationFocus: CitationFocus | null = null,
  onCitationClick?: (target: CitationTarget) => void,
  options: { status?: AnalysisStatus; figures?: FigureListResponse; tables?: TableListResponse;
    artifactStatus?: ArtifactStatus; terminalState?: 'cancelled'; onRetryStage?: () => Promise<void>;
    onReextractVisuals?: () => Promise<void> } = {},
) {
  const currentStatus = options.status ?? status;
  const results: AnalysisResults = {
    paper_id: Number(paperId), status: currentStatus, screening: { summary: '스크리닝 본문' },
    citation: { total_references: 1, summary: '인용 본문\n\n### First source\n\n첫 근거\n\n### Second source\n\n둘째 근거' },
    visual: null, recipe: null, deep_dive: payload,
  };
  return <ReadingGuideProvider paperId={paperId}><AnalysisPanel status={currentStatus} results={results} paperId={paperId} figures={options.figures ?? null}
    tables={options.tables ?? null} recipe={null} mermaid={null} visualizations={null} isRunning={false}
    citationFocus={citationFocus} onCitationClick={onCitationClick}
    onRetryStage={options.onRetryStage} onReextractVisuals={options.onReextractVisuals} artifactStatus={options.artifactStatus} terminalState={options.terminalState} /></ReadingGuideProvider>;
}

async function render(payload: Record<string, unknown> = data, options: Parameters<typeof panel>[4] = {}) {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const currentRoot = createRoot(container);
  root = currentRoot;
  await act(async () => currentRoot.render(panel(payload, '1', null, undefined, options)));
  await flushFrames();
  return container;
}

async function flushFrames() {
  await act(async () => {
    const callbacks = [...frames.values()];
    frames.clear();
    callbacks.forEach((callback) => callback(0));
  });
}

function button(container: HTMLElement, text: string): HTMLButtonElement {
  const result = [...container.querySelectorAll('button')].find((element) => element.textContent === text);
  if (!result) throw new Error(`Button not found: ${text}`);
  return result;
}

function primaryTab(container: HTMLElement, key: string): HTMLButtonElement {
  const result = container.querySelector<HTMLButtonElement>(`[data-tab-key="${key}"]`);
  if (!result) throw new Error(`Primary tab not found: ${key}`);
  return result;
}

function subTab(container: HTMLElement, key: string): HTMLButtonElement {
  const result = container.querySelector<HTMLButtonElement>(`[data-subtab-key="${key}"]`);
  if (!result) throw new Error(`Sub tab not found: ${key}`);
  return result;
}

function phase(container: HTMLElement, name: string): HTMLButtonElement {
  const result = container.querySelector<HTMLButtonElement>(`[data-phase="${name}"] > button`);
  if (!result) throw new Error(`Phase not found: ${name}`);
  return result;
}

describe('AnalysisPanel visuals', () => {
  it('extracts figures and tables again only after confirmation', async () => {
    let finish = () => {};
    const onReextractVisuals = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
    const confirm = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValue(true);
    const container = await render(data, {
      onReextractVisuals, status: { ...status, runtime_state: 'completed', saved_visuals_supported: true },
    });
    await act(async () => primaryTab(container, 'visuals').click());
    const again = button(container, '그림과 표 다시 추출');
    await act(async () => again.click());
    expect(onReextractVisuals).not.toHaveBeenCalled();
    await act(async () => again.click());
    expect(onReextractVisuals).toHaveBeenCalledTimes(1);
    expect(again.disabled).toBe(true);
    expect(again.textContent).toBe('다시 추출하는 중');
    await act(async () => finish());
    expect(again.disabled).toBe(false);
    confirm.mockRestore();
  });
});

describe('AnalysisPanel summary reading', () => {
  it('confirms only the failed Rust stage before retry', async () => {
    const onRetryStage = vi.fn(async () => {});
    const container = await render(data, { onRetryStage, status: {
      ...status, runtime_state: 'failed', overall_status: 'error', execution_id: 'observed', retryable_stage: 'recipe',
      completion_checks: [
        { stage: 'recipe', label: '레시피', status: 'error', reason: '저장 실패', required: [], result_id: null },
        { stage: 'screening', label: '스크리닝', status: 'completed', reason: '완료', required: [], result_id: 12 },
        { stage: 'review_map', label: '리뷰 지도', status: 'skipped', reason: '대상 아님', required: [], result_id: null },
      ],
    } });
    expect(container.textContent).not.toContain('스크리닝만 다시 시도');
    expect(container.textContent).toContain('1/3, 건너뜀 1');
    expect(container.textContent).toContain('단계별 산출물 확인 (완료 1 · 건너뜀 1 / 3)');
    await act(async () => button(container, '레시피만 다시 시도').click());
    expect(onRetryStage).not.toHaveBeenCalled();
    await act(async () => button(document.body, '다시 시도').click());
    expect(onRetryStage).toHaveBeenCalledWith('recipe');
  });

  it('shows saved deliverables and failure reasons without claiming scientific validation', async () => {
    const container = await render(data, { status: {
      ...status, overall_status: 'error', progress_pct: 500 / 7,
      completion_checks: [
        { stage: 'synthesis', label: '종합', status: 'missing', reason: '저장된 산출물이 없습니다.', required: [], result_id: null },
        { stage: 'visualization', label: '시각화', status: 'partial', reason: '성공한 결과는 보존됩니다.', required: [], result_id: 9 },
      ],
    } });
    expect(container.querySelector('[data-status-compact]')).toBeNull();
    const details = [...container.querySelectorAll('details')].find((node) => node.textContent?.includes('단계별 산출물 확인'));
    expect(details?.textContent).toContain('종합: 산출물 없음');
    expect(details?.textContent).toContain('시각화: 일부만 준비됨');
    expect(details?.textContent).toContain('과학적 정확성은 원문과 별도로');
    expect(details?.textContent).toContain('성공한 결과는 보존됩니다.');
  });

  it('shows a single compact status for a complete analysis', async () => {
    const container = await render();
    expect(container.querySelector('[data-status-compact]')?.textContent).toContain('완료 5');
    expect(container.textContent).not.toContain('준비한 결과를 순서대로 검토하세요.');
    expect(container.querySelector('[data-summary-panel]')?.textContent).toContain('스크리닝 본문');
  });

  it('keeps skipped phase reasons available in the compact status', async () => {
    const skipped: AnalysisStatus = {
      ...status,
      phases: status.phases.map((phase) => phase.phase === 'recipe'
        ? { ...phase, status: 'skipped', error_message: '원문에 재현 조건 없음' } : phase),
    };
    const container = await render(data, { status: skipped });
    expect(container.querySelector('[data-status-compact]')?.textContent).toContain('완료 4, 건너뜀 1');
    expect(container.querySelector('[data-status-compact] details')?.textContent).toContain('원문에 재현 조건 없음');
    expect(container.querySelector('[data-summary-panel]')?.textContent).not.toContain('레시피 (건너뜀)');
  });

  it.each([
    ['running', { ...status, overall_status: 'running' }, data, undefined, undefined],
    ['error', { ...status, overall_status: 'error' }, data, undefined, undefined],
    ['cancelled', status, data, undefined, 'cancelled' as const],
    ['partial input', status, { ...data, _input_coverage: { mode: 'text', status: 'partial', missing: [], pdf_sha256: null } }, undefined, undefined],
    ['invalid result', status, { ...data, transfer_checks: null }, undefined, undefined],
    ['partial visual', status, data, { text_ready: true, visual_ready: false, visual_state: 'partial' } satisfies ArtifactStatus, undefined],
  ])('keeps detailed status for %s', async (_label, currentStatus, payload, artifactStatus, terminalState) => {
    const container = await render(payload, { status: currentStatus, artifactStatus, terminalState });
    expect(container.querySelector('[data-status-compact]')).toBeNull();
    expect(container.textContent).toContain('분석 상태');
  });

  it('returns from a summary figure citation to the saved reading position', async () => {
    const figures: FigureListResponse = {
      figures: [{ id: 1, paper_id: 1, figure_num: 'Figure 1', page_number: 3,
        caption: '검증 그림', file_path: null, ai_analysis: null, quality: null, detailed_explanation: null }],
      total: 1, visual_state: 'ready', artifacts_ready: true,
    };
    const payload = { ...data, section_answers: [{ ...answer, source_refs: ['Fig. 1'] }] };
    const onCitationClick = vi.fn();
    const container = await render(payload, { figures });
    await act(async () => root?.render(panel(payload, '1', null, onCitationClick, { figures })));
    const scroller = container.querySelector<HTMLElement>('[data-analysis-scroll]');
    if (!scroller) throw new Error('Reading panel not found');
    scroller.scrollTop = 900;
    act(() => scroller.dispatchEvent(new Event('scroll')));
    act(() => container.querySelector<HTMLButtonElement>('[data-summary-answer] summary')?.click());
    act(() => container.querySelector<HTMLButtonElement>('[data-summary-answer] .citation-chip')?.click());
    expect(onCitationClick).toHaveBeenCalledWith({ type: 'figure', n: 1 });
    await act(async () => root?.render(panel(payload, '1', { tab: 'figures', anchor: 'figure-1', token: 1 }, onCitationClick, { figures })));
    expect(button(container, '요약으로 돌아가기')).toBeTruthy();
    scroller.scrollTop = 100;
    act(() => button(container, '요약으로 돌아가기').click());
    await flushFrames();
    expect(scroller.scrollTop).toBe(900);
    expect(container.querySelector('[data-summary-answer]')?.textContent).toContain('검증용 짧은 답');
  });

  it('does not offer a summary return for a chat citation', async () => {
    const container = await render();
    await act(async () => root?.render(panel(data, '1', { tab: 'figures', anchor: 'figure-1', token: 1 })));
    expect(container.textContent).not.toContain('요약으로 돌아가기');
  });

  it('returns from an available table reference without exposing an unavailable reference', async () => {
    const tables: TableListResponse = {
      tables: [{ id: 1, paper_id: 1, table_num: 'Table 1', caption: '검증 표' }],
      total: 1, visual_state: 'ready', artifacts_ready: true,
    };
    const payload = { ...data, section_answers: [{ ...answer, source_refs: ['Table 1', 'Table 9'] }] };
    const onCitationClick = vi.fn();
    const container = await render(payload, { tables });
    await act(async () => root?.render(panel(payload, '1', null, onCitationClick, { tables })));
    const chips = container.querySelectorAll<HTMLButtonElement>('[data-summary-answer] .citation-chip');
    expect([...chips].map((chip) => chip.textContent)).toEqual(['Table 1']);
    act(() => container.querySelector<HTMLButtonElement>('[data-summary-answer] summary')?.click());
    act(() => chips[0]?.click());
    await act(async () => root?.render(panel(payload, '1', { tab: 'tables', anchor: 'table-1', token: 1 }, onCitationClick, { tables })));
    expect(button(container, '요약으로 돌아가기')).toBeTruthy();
    act(() => button(container, '요약으로 돌아가기').click());
    await flushFrames();
    expect(container.querySelector('[data-summary-answer]')?.textContent).toContain('검증용 짧은 답');
  });
  it('defaults to open screening/deep dive and closed citation, preserving user changes across tabs', async () => {
    const container = await render();
    expect([...container.querySelectorAll('[data-phase]')].map((node) => node.getAttribute('data-phase')))
      .toEqual(['screening', 'deep_dive', 'citation']);
    expect(phase(container, 'screening').getAttribute('aria-expanded')).toBe('true');
    expect(phase(container, 'deep_dive').getAttribute('aria-expanded')).toBe('true');
    expect(phase(container, 'citation').getAttribute('aria-expanded')).toBe('false');
    const details = container.querySelector<HTMLDetailsElement>('[data-summary-answer] details');
    if (details) details.open = true;
    act(() => {
      phase(container, 'screening').click();
      phase(container, 'deep_dive').click();
      phase(container, 'citation').click();
      primaryTab(container, 'reading').click();
    });
    act(() => primaryTab(container, 'summary').click());
    await flushFrames();
    expect(phase(container, 'screening').getAttribute('aria-expanded')).toBe('false');
    expect(phase(container, 'deep_dive').getAttribute('aria-expanded')).toBe('false');
    expect(phase(container, 'citation').getAttribute('aria-expanded')).toBe('true');
    act(() => phase(container, 'deep_dive').click());
    expect(container.querySelector<HTMLDetailsElement>('[data-summary-answer] details')?.open).toBe(true);
    expect(chatWithAgent).not.toHaveBeenCalled();
  });

  it('collapses phase steps by default and opens the clicked phase result when expanded', async () => {
    const statuses = ['completed', 'completed', 'running', 'pending', 'pending'] as const;
    const running: AnalysisStatus = {
      ...status, overall_status: 'running', progress_pct: 40, current_phase: 'visual',
      phases: status.phases.map((item, i) => ({ ...item, status: statuses[i] })),
    };
    const container = await render(data, { status: running });
    expect(container.querySelectorAll('ol')).toHaveLength(0);
    const toggle = container.querySelector<HTMLButtonElement>('[data-status-steps-toggle]');
    expect(toggle?.getAttribute('aria-expanded')).toBe('false');
    expect(container.querySelector('[data-status-current-work]')?.textContent).toBe('시각 자료');

    act(() => toggle?.click());
    expect(toggle?.getAttribute('aria-expanded')).toBe('true');
    const lists = container.querySelectorAll('ol');
    expect(lists).toHaveLength(1);
    expect(lists[0].closest('[data-summary-panel]')).toBeNull();
    const step = (label: string) => {
      const result = [...container.querySelectorAll<HTMLButtonElement>('ol.phase-steps button')].find((element) => element.textContent === label);
      if (!result) throw new Error(`Step not found: ${label}`);
      return result;
    };
    expect(step('레시피').disabled).toBe(true);
    expect(step('시각 자료').getAttribute('aria-current')).toBe('step');

    expect(phase(container, 'citation').getAttribute('aria-expanded')).toBe('false');
    act(() => step('인용 분석').click());
    await flushFrames();
    expect(phase(container, 'citation').getAttribute('aria-expanded')).toBe('true');
    expect(document.activeElement).toBe(phase(container, 'citation'));

    expect(toggle?.getAttribute('aria-expanded')).toBe('false');
    expect(container.querySelector('[data-status-steps-panel]')).toBeNull();
    act(() => toggle?.click());
    act(() => step('시각 자료').click());
    expect(toggle?.getAttribute('aria-expanded')).toBe('false');
    expect(document.activeElement).toBe(toggle);
    expect(container.textContent).toContain('검증용 그림 목록');
    expect(chatWithAgent).not.toHaveBeenCalled();
  });

  it('reports concurrent running phases honestly without pretending only one phase is running', async () => {
    const statuses = ['completed', 'running', 'running', 'pending', 'pending'] as const;
    const concurrent: AnalysisStatus = {
      ...status, overall_status: 'running', progress_pct: 20, current_phase: 'citation',
      phases: status.phases.map((item, i) => ({ ...item, status: statuses[i] })),
    };
    const container = await render(data, { status: concurrent });
    const currentWork = container.querySelector('[data-status-current-work]')?.textContent ?? '';
    expect(currentWork).toContain('인용 분석');
    expect(currentWork).toContain('시각 자료');
    expect(currentWork).toContain('2개 동시');
    const progress = container.querySelector('[role="progressbar"]');
    expect(progress?.getAttribute('aria-valuenow')).toBe('1');
    expect(progress?.getAttribute('aria-valuemax')).toBe('5');
  });

  it('keeps failure details and next action visible even while phase steps are collapsed', async () => {
    const statuses = ['completed', 'completed', 'error', 'pending', 'pending'] as const;
    const failed: AnalysisStatus = {
      ...status, overall_status: 'error', progress_pct: 40, current_phase: 'visual',
      phases: status.phases.map((item, i) => ({
        ...item,
        status: statuses[i],
        error_message: item.phase === 'visual' ? '시각 자료 응답 시간 초과' : null,
      })),
    };
    const container = await render(data, { status: failed });
    expect(container.querySelectorAll('ol')).toHaveLength(0);
    expect(container.querySelector('[data-status-failure]')?.textContent).toContain('시각 자료 응답 시간 초과');
    expect(container.querySelector('[data-status-next-action]')?.textContent).toContain('재분석');
  });

  it('never renders a missing deliverable as a completed compact success', async () => {
    const missingCompleted: AnalysisStatus = {
      ...status,
      overall_status: 'completed',
      completion_checks: [
        { stage: 'screening', label: '스크리닝', status: 'completed', reason: '확인됨', required: [], result_id: 1 },
        { stage: 'synthesis', label: '종합', status: 'missing', reason: '저장된 종합 산출물이 없습니다.', required: [], result_id: null },
      ],
    };
    const container = await render(data, { status: missingCompleted });
    expect(container.querySelector('[data-status-compact]')).toBeNull();
    expect(container.textContent).not.toContain('분석 완료');
    expect(container.textContent).toContain('부분 완료');
  });

  it('collapses runtime details by default behind the 1-line status bar and expands on toggle', async () => {
    const partialRuntime: AnalysisStatus = {
      ...status,
      runtime_state: 'completed',
      overall_status: 'error',
      analysis_core_status: 'completed',
      usage_unknown: false,
      total_cost_usd: 0.8868,
      total_tokens_in: 1000,
      total_tokens_out: 200,
      completion_checks: [
        { stage: 'screening', label: '스크리닝', status: 'completed', reason: '확인됨', required: [], result_id: 1 },
        { stage: 'visualization', label: '시각화', status: 'unsupported', reason: '미지원', required: [], result_id: null },
      ],
    };
    const container = await render(data, { status: partialRuntime });
    const panel = container.querySelector<HTMLElement>('[data-status-details-panel]');
    const toggle = container.querySelector<HTMLButtonElement>('[data-status-details-toggle]');
    expect(panel?.hidden).toBe(true);
    expect(toggle?.getAttribute('aria-expanded')).toBe('false');
    expect(container.querySelector('.analysis-status-bar')?.textContent).toContain('$0.8868');
    // Partial next-action guidance is surfaced inline even while details are collapsed (Axis 13:B)
    expect(container.querySelector('[data-status-next-action]')?.textContent).toContain('핵심 분석은 완료됐어요');
    expect(container.querySelector('.analysis-status-bar')?.getAttribute('data-status-tone')).toBe('warning');

    act(() => toggle?.click());
    expect(panel?.hidden).toBe(false);
    expect(toggle?.getAttribute('aria-expanded')).toBe('true');
    expect(panel?.textContent).toContain('단계별 산출물 확인');
  });

  it('shows pending status cleanly without step toggle and resets expanded steps on paper switch', async () => {
    const pending: AnalysisStatus = {
      ...status,
      overall_status: 'pending',
      progress_pct: 0,
      phases: status.phases.map((item) => ({ ...item, status: 'pending' as const })),
    };
    const pendingContainer = await render(data, { status: pending });
    expect(pendingContainer.textContent).toContain('분석 전');
    expect(pendingContainer.textContent).toContain('0/5');
    expect(pendingContainer.querySelector('[data-status-steps-toggle]')).toBeNull();
    expect(pendingContainer.querySelector('[data-status-next-action]')?.textContent).toContain('분석을 시작하면');

    act(() => root?.unmount());
    document.body.innerHTML = '';

    const running: AnalysisStatus = {
      ...status,
      overall_status: 'running',
      current_phase: 'visual',
      phases: status.phases.map((item, i) => ({
        ...item,
        status: (['completed', 'completed', 'running', 'pending', 'pending'] as const)[i],
      })),
    };
    const container = await render(data, { status: running });
    act(() => container.querySelector<HTMLButtonElement>('[data-status-steps-toggle]')?.click());
    expect(container.querySelectorAll('ol')).toHaveLength(1);
    await act(async () => root?.render(panel(data, '2', null, undefined, { status: running })));
    expect(container.querySelectorAll('ol')).toHaveLength(0);
  });

  it('opens a collapsed summary and focuses the matching answer on every explicit request', async () => {
    const container = await render();
    act(() => {
      phase(container, 'deep_dive').click();
      primaryTab(container, 'reading').click();
    });
    const unrelated = document.createElement('h4');
    unrelated.dataset.summaryAnswer = '0';
    document.body.prepend(unrelated);
    act(() => button(container, '요약의 답변 보기').click());
    await flushFrames();
    expect(phase(container, 'deep_dive').getAttribute('aria-expanded')).toBe('true');
    expect(document.activeElement).toBe(container.querySelector('[data-summary-answer="0"] h4'));
    expect(scrollTo).toHaveBeenLastCalledWith({ behavior: 'auto', top: 0 });
    expect(scrollIntoView).not.toHaveBeenCalled();
    const count = scrollTo.mock.calls.length;
    act(() => primaryTab(container, 'reading').click());
    act(() => button(container, '요약의 답변 보기').click());
    await flushFrames();
    expect(scrollTo).toHaveBeenCalledTimes(count + 1);
    expect(chatWithAgent).not.toHaveBeenCalled();
  });

  it('restores summary scroll but lets an explicit answer request take priority', async () => {
    const container = await render();
    const scroller = container.querySelector<HTMLElement>('[data-analysis-scroll]');
    if (!scroller) throw new Error('Scroll container not found');
    scroller.scrollTop = 420;
    act(() => scroller.dispatchEvent(new Event('scroll')));
    act(() => primaryTab(container, 'visuals').click());
    expect(scroller.scrollTop).toBe(0);
    scroller.scrollTop = 25;
    act(() => primaryTab(container, 'summary').click());
    await flushFrames();
    expect(scroller.scrollTop).toBe(420);
    act(() => primaryTab(container, 'reading').click());
    const heading = container.querySelector<HTMLElement>('[data-summary-answer="0"] h4');
    if (!heading) throw new Error('Answer heading not found');
    vi.spyOn(heading, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 340, 300, 24));
    act(() => button(container, '요약의 답변 보기').click());
    await flushFrames();
    expect(scroller.scrollTop).toBe(760);
  });

  it('preserves the reading position and existing text nodes when a citation opens a gallery', async () => {
    const container = await render();
    const onCitationClick = vi.fn();
    await act(async () => root?.render(panel(data, '1', null, onCitationClick)));
    const scroller = container.querySelector<HTMLElement>('[data-analysis-scroll]');
    const paragraph = container.querySelector('[data-summary-anchor="main"] p');
    const question = container.querySelector('[data-summary-answer] p');
    if (!scroller || !paragraph) throw new Error('Summary text not found');
    scroller.scrollTop = 1792;
    act(() => scroller.dispatchEvent(new Event('scroll')));
    const removeChild = Node.prototype.removeChild;
    const removal = vi.spyOn(Node.prototype, 'removeChild').mockImplementation(function <T extends Node>(this: Node, child: T): T {
      const result = removeChild.call(this, child) as T;
      if (paragraph.isSameNode(child)) {
        // jsdom has no layout. Model Chrome's observed scroll anchoring after text replacement.
        scroller.scrollTop = 344;
        scroller.dispatchEvent(new Event('scroll'));
      }
      return result;
    });
    try {
      await act(async () => root?.render(panel(data, '1', { tab: 'figures', anchor: 'figure-1', token: 1 }, onCitationClick)));
      act(() => button(container, '요약').click());
      await flushFrames();
      expect(scroller.scrollTop).toBe(1792);
      expect(container.querySelector('[data-summary-anchor="main"] p')).toBe(paragraph);
      expect(container.querySelector('[data-summary-answer] p')).toBe(question);
    } finally {
      removal.mockRestore();
    }
  });

  it('keeps selected answer text through an unrelated parent render', async () => {
    const container = await render();
    const onCitationClick = vi.fn();
    await act(async () => root?.render(panel(data, '1', null, onCitationClick)));
    const question = container.querySelector('[data-summary-answer] p');
    if (!question) throw new Error('Answer question not found');
    const selection = window.getSelection();
    const range = document.createRange();
    range.selectNodeContents(question);
    selection?.removeAllRanges();
    selection?.addRange(range);
    await act(async () => root?.render(panel(data, '1', null, onCitationClick)));
    expect(selection?.toString()).toBe(answer.question);
  });

  it('focuses a cited gallery card only inside its reading panel without motion', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('matchMedia', () => ({ matches: true }));
    try {
      const container = await render();
      const scroller = container.querySelector<HTMLElement>('[data-analysis-scroll]');
      if (!scroller) throw new Error('Reading panel not found');
      const outside = document.createElement('div');
      outside.dataset.citationAnchor = 'figure-1';
      document.body.prepend(outside);
      await act(async () => root?.render(panel(data, '1', { tab: 'figures', anchor: 'figure-1', token: 1 })));
      const card = container.querySelector<HTMLElement>('[data-citation-anchor="figure-1"]');
      if (!card) throw new Error('Figure card not found');
      vi.spyOn(scroller, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 240, 560, 660));
      vi.spyOn(card, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 640, 520, 400));
      act(() => vi.advanceTimersByTime(80));
      expect(scrollTo).toHaveBeenLastCalledWith({ behavior: 'auto', top: 400 });
      expect(document.activeElement).toBe(card);
      expect(scrollIntoView).not.toHaveBeenCalled();
      expect(container.scrollTop).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it('resets disclosure and scroll state for another paper', async () => {
    const container = await render();
    const scroller = container.querySelector<HTMLElement>('[data-analysis-scroll]');
    if (scroller) scroller.scrollTop = 320;
    act(() => {
      phase(container, 'screening').click();
      phase(container, 'deep_dive').click();
      phase(container, 'citation').click();
      primaryTab(container, 'reading').click();
    });
    await act(async () => root?.render(panel(data, '2')));
    await flushFrames();
    expect(phase(container, 'screening').getAttribute('aria-expanded')).toBe('true');
    expect(phase(container, 'deep_dive').getAttribute('aria-expanded')).toBe('true');
    expect(phase(container, 'citation').getAttribute('aria-expanded')).toBe('false');
    expect(scroller?.scrollTop).toBe(0);
    expect(chatWithAgent).not.toHaveBeenCalled();
  });

  it.each([{ detailed_analysis: '구형 장문' }, { ...data, section_answers: [answer, answer] }])(
    'uses whole-summary links for legacy and ambiguous titles without generation', async (payload) => {
      const container = await render(payload);
      act(() => primaryTab(container, 'reading').click());
      expect(container.textContent).not.toContain('요약의 답변 보기');
      expect([...container.querySelectorAll('button')].filter((item) => item.textContent === '요약 전체 보기')).toHaveLength(2);
      expect(chatWithAgent).not.toHaveBeenCalled();
    },
  );

  it('marks malformed stored extensions as a phase error rather than a successful empty result', async () => {
    const container = await render({ problem_definition: '기존 본문', section_answers: [] });
    expect(phase(container, 'deep_dive').textContent).toContain('형식이 올바르지 않아요');
    expect(phase(container, 'deep_dive').textContent).not.toContain('완료');
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    expect(container.textContent).not.toContain('분석 완료');
  });

  it('uses immediate heading jumps for keyboard and reduced motion in the existing phase outline', async () => {
    const container = await render();
    vi.stubGlobal('matchMedia', () => ({ matches: false }));
    act(() => phase(container, 'citation').click());
    const outline = container.querySelector<HTMLButtonElement>('[data-phase="citation"] nav button');
    act(() => outline?.click());
    expect(scrollTo).toHaveBeenLastCalledWith({ behavior: 'auto', top: 0 });
    expect(document.activeElement?.textContent).toBe('First source');
    act(() => outline?.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 })));
    expect(scrollTo).toHaveBeenLastCalledWith({ behavior: 'smooth', top: 0 });
    vi.stubGlobal('matchMedia', () => ({ matches: true }));
    act(() => outline?.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 })));
    expect(scrollTo).toHaveBeenLastCalledWith({ behavior: 'auto', top: 0 });
    expect(outline?.classList.contains('min-h-8')).toBe(true);
  });

  it('moves only the reading panel and preserves overflow-hidden ancestors', async () => {
    const container = await render();
    const scroller = container.querySelector<HTMLElement>('[data-analysis-scroll]');
    const heading = container.querySelector<HTMLElement>('[data-summary-answer="0"] h4');
    if (!scroller || !heading) throw new Error('Reading target not found');
    vi.spyOn(scroller, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 240, 560, 660));
    vi.spyOn(heading, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 800, 520, 24));
    heading.style.scrollMarginTop = '20px';
    scrollIntoView.mockImplementation(() => { container.scrollTop = 240; });
    act(() => primaryTab(container, 'reading').click());
    act(() => button(container, '요약의 답변 보기').click());
    await flushFrames();
    expect(container.scrollTop).toBe(0);
    expect(scroller.scrollTop).toBe(540);
    expect(document.activeElement).toBe(heading);
    scrollIntoView.mockReset();
  });

  it('renders 2-tier core 5-tab IA with honest Rust table cue and clears summary return on manual sub-tab switch', async () => {
    const figures: FigureListResponse = {
      figures: [{ id: 1, paper_id: 1, figure_num: 'Figure 1', page_number: 3,
        caption: '검증 그림', file_path: null, ai_analysis: null, quality: null, detailed_explanation: null }],
      total: 1, visual_state: 'ready', artifacts_ready: true,
    };
    const rustStatus: AnalysisStatus = {
      ...status,
      runtime_state: 'completed',
      overall_status: 'error',
      analysis_core_status: 'completed',
      completion_checks: [
        ...status.phases.map((p) => ({ stage: p.phase, label: p.phase, status: 'completed' as const, reason: '확인', required: [], result_id: 1 })),
        { stage: 'synthesis', label: '종합', status: 'completed', reason: '확인', required: [], result_id: 6 },
        { stage: 'visualization', label: '시각화', status: 'partial', reason: '일부 도표 미완성', required: [], result_id: 7 },
        { stage: 'review_map', label: '리뷰 지도', status: 'skipped', reason: '일반 논문 대상 아님', required: [], result_id: null },
      ],
    };
    const payload = { ...data, section_answers: [{ ...answer, source_refs: ['Fig. 1'] }] };
    const onCitationClick = vi.fn();
    const container = await render(payload, { figures, status: rustStatus });
    await act(async () => root?.render(panel(payload, '1', null, onCitationClick, { figures, status: rustStatus })));

    // 5 primary tabs in exact order
    const tabKeys = [...container.querySelectorAll<HTMLButtonElement>('[data-tab-key]')].map((b) => b.dataset.tabKey);
    expect(tabKeys).toEqual(['summary', 'synthesis', 'visuals', 'recipe', 'reading']);

    // 5+3 mini stepper renders 5 core + separator + 3 deliverable segments with GPU-safe scaleX fill
    expect(container.querySelectorAll('[data-stepper-group="core"] [data-stepper-segment]')).toHaveLength(5);
    expect(container.querySelector('[data-stepper-separator]')).not.toBeNull();
    expect(container.querySelectorAll('[data-stepper-group="deliverables"] [data-stepper-segment]')).toHaveLength(3);
    const highlights = container.querySelector('[data-stepper-highlights]')?.textContent ?? '';
    expect(highlights).toContain('시각화: 부분 완료');
    expect(highlights).toContain('리뷰 지도: 건너뜀');

    // Jump from summary citation into 시각자료 > 그림, then manually switch to 표 -> clears return button and says no table was extracted
    act(() => container.querySelector<HTMLButtonElement>('[data-summary-answer] summary')?.click());
    act(() => container.querySelector<HTMLButtonElement>('[data-summary-answer] .citation-chip')?.click());
    const tables: TableListResponse = { tables: [], total: 0, visual_state: 'ready', artifacts_ready: true };
    await act(async () => root?.render(panel(payload, '1', { tab: 'figures', anchor: 'figure-1', token: 1 }, onCitationClick, { figures, tables, status: rustStatus })));
    expect(button(container, '요약으로 돌아가기')).toBeTruthy();

    act(() => subTab(container, 'tables').click());
    expect(container.textContent).not.toContain('요약으로 돌아가기');
    expect(subTab(container, 'tables').textContent).toBe('표0');
    expect(container.textContent).toContain('추출한 표가 없어요');
  });

  // The server reports every stage without a saved result as "missing", whatever the state of the run.
  it.each([
    ['pending', 'pending', 'pending', '분석 전'],
    ['running', 'running', 'pending', '분석 중'],
    ['cancelled', 'cancelled', 'cancelled', '취소됨'],
    [undefined, 'cancelled', 'cancelled', '취소됨'], // the Python server sends no runtime_state
    ['recovery_pending', 'unknown', 'pending', '복구 필요'],
    ['needs_reconciliation', 'unknown', 'pending', '상태 확인 필요'],
    ['failed', 'error', 'missing', '분석 실패'],
  ])('shows a missing stage by the state of the run: %s, %s', async (runtime_state, overall_status, shown, title) => {
    const stages = ['screening', 'citation', 'visual', 'recipe', 'deep_dive', 'synthesis', 'visualization', 'review_map'];
    const response = {
      ...status, runtime_state, overall_status, progress_pct: 0,
      phases: status.phases.map((item) => ({ ...item, status: 'pending' })),
      completion_checks: stages.map((stage) => ({
        stage, label: stage, status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null,
      })),
    };
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(response), { headers: { 'content-type': 'application/json' } })));
    const { getAnalysisStatus } = await vi.importActual<typeof import('@/lib/api')>('@/lib/api');
    const container = await render(data, { status: await getAnalysisStatus('1') });

    const segments = [...container.querySelectorAll<HTMLElement>('[data-stepper-segment]')];
    expect(segments.map((segment) => segment.dataset.segStatus)).toEqual(stages.map(() => shown));
    expect(container.querySelector('[data-status-failure]') !== null).toBe(shown === 'missing');
    expect(container.textContent?.includes('산출물 없음')).toBe(shown === 'missing');
    expect(container.querySelector('.analysis-status-bar h3')?.textContent).toBe(title);
    expect(phase(container, 'citation').textContent).toContain(shown === 'cancelled' ? '취소됨' : '대기');
    expect(container.querySelector('[data-stepper-highlights]')?.textContent?.includes('screening: 취소됨') ?? false).toBe(shown === 'cancelled');
  });

  it('surfaces deliverable failures in inline alert and explains disabled reading tools in plain Korean', async () => {
    const failedDeliverable: AnalysisStatus = {
      ...status,
      runtime_state: 'failed',
      overall_status: 'error',
      interactive_supported: false,
      completion_checks: [
        { stage: 'screening', label: '스크리닝', status: 'completed', reason: '확인', required: [], result_id: 1 },
        { stage: 'synthesis', label: '종합', status: 'missing', reason: '종합 산출물이 누락됐어요', required: [], result_id: null },
      ],
    };
    const container = await render(data, { status: failedDeliverable });
    expect(container.querySelector('[data-status-failure]')?.textContent).toContain('종합 산출물이 누락됐어요');

    act(() => primaryTab(container, 'reading').click());
    const genBtn = [...container.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.textContent === '다시 만들기' || b.textContent === '읽기 안내 만들기');
    expect(genBtn?.disabled).toBe(true);
    const reasonId = genBtn?.getAttribute('aria-describedby');
    expect(reasonId).toBeTruthy();
    expect(document.getElementById(reasonId!)?.textContent).toContain('현재 실행 환경에서는 생성 기능을 지원하지 않아');
  });

  it('deduplicates repeated missing artifact reasons and keeps legend free of red spam', async () => {
    const partialMissing: AnalysisStatus = {
      ...status,
      runtime_state: 'partial',
      overall_status: 'completed',
      phases: status.phases.map((p) => ({
        ...p,
        status: p.phase === 'screening' ? 'partial' : 'pending',
      })),
      completion_checks: [
        { stage: 'screening', label: '스크리닝', status: 'partial', reason: '산출물이 일부만 준비됐어요.', required: [], result_id: 1 },
        { stage: 'citation', label: '인용 분석', status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null },
        { stage: 'visual', label: '시각 자료', status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null },
        { stage: 'recipe', label: '레시피', status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null },
        { stage: 'deep_dive', label: '심층 분석', status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null },
        { stage: 'synthesis', label: '종합', status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null },
        { stage: 'visualization', label: '시각화', status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null },
        { stage: 'review_map', label: '리뷰 지도', status: 'missing', reason: '저장된 산출물이 없어요.', required: [], result_id: null },
      ],
    };
    const container = await render(data, { status: partialMissing });
    const highlights = container.querySelector('[data-stepper-highlights]')?.textContent ?? '';
    expect(highlights).toContain('스크리닝: 부분 완료');
    expect(highlights).not.toContain('산출물 없음');

    const failure = container.querySelector('[data-status-failure]')!;
    expect(failure.getAttribute('data-failure-kind')).toBe('missing');
    const text = failure.textContent ?? '';
    expect(text).toContain('산출물 없음:');
    expect(text).toContain('인용 분석 외 6개 단계 — 저장된 산출물이 없어요.');
    expect(text.match(/저장된 산출물이 없어요\./g)).toHaveLength(1);
    expect(text).not.toContain('.,');
  });

  it('does not enable Fig. 1 citation chip for raw Image 1 alone, and enables it when official Fig. 1 exists', async () => {
    const payload = { ...data, section_answers: [{ ...answer, source_refs: ['Fig. 1'] }] };
    const onCitationClick = vi.fn();
    const rawOnly: FigureListResponse = {
      figures: [{
        id: 1, paper_id: 1, figure_num: 'Image 1', page_number: 2,
        caption: null, file_path: null, ai_analysis: null, quality: null, detailed_explanation: null,
      }],
      total: 1, visual_state: 'ready', artifacts_ready: true,
    };
    const container = await render(payload, { figures: rawOnly });
    await act(async () => root?.render(panel(payload, '1', null, onCitationClick, { figures: rawOnly })));
    expect(container.querySelectorAll('[data-summary-answer] .citation-chip')).toHaveLength(0);

    const mixed: FigureListResponse = {
      figures: [
        ...rawOnly.figures,
        {
          id: 2, paper_id: 1, figure_num: 'Fig. 1', page_number: 4,
          caption: '공식 그림', file_path: null, ai_analysis: null, quality: null, detailed_explanation: null,
        },
      ],
      total: 2, visual_state: 'ready', artifacts_ready: true,
    };
    await act(async () => root?.render(panel(payload, '1', null, onCitationClick, { figures: mixed })));
    const chips = container.querySelectorAll<HTMLButtonElement>('[data-summary-answer] .citation-chip');
    expect([...chips].map((chip) => chip.textContent)).toEqual(['Fig. 1']);
    act(() => chips[0]?.click());
    expect(onCitationClick).toHaveBeenCalledWith({ type: 'figure', n: 1 });
  });
});
