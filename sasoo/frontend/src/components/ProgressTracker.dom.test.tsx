// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PhaseInfo, PhaseStatusValue, StageCompletion } from '@/lib/api';
import ProgressTracker from './ProgressTracker';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function phase(status: PhaseStatusValue): PhaseInfo {
  return {
    phase: 'screening', status, started_at: null, completed_at: null,
    model_used: null, tokens_in: null, tokens_out: null, cost_usd: null,
    error_message: null,
  };
}

const container = document.createElement('div');
let root: Root;

beforeEach(() => {
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
});

describe('ProgressTracker completion feedback', () => {
  it('animates only a running phase that actually completed', () => {
    const onSelect = vi.fn();
    act(() => root.render(<ProgressTracker phases={[phase('running')]} onSelect={onSelect} />));
    expect(container.querySelector('[aria-current="step"]')).not.toBeNull();
    expect(container.querySelector('.motion-success')).toBeNull();

    act(() => root.render(<ProgressTracker phases={[phase('completed')]} onSelect={onSelect} />));
    expect(container.querySelector('.motion-success')).not.toBeNull();
    expect(container.querySelector('[aria-current="step"]')).toBeNull();
    act(() => container.querySelector('button')?.click());
    expect(onSelect).toHaveBeenCalledWith('screening');
  });

  it('does not animate an existing completion or an error as a new success', () => {
    act(() => root.render(<ProgressTracker phases={[phase('completed')]} />));
    expect(container.querySelector('.motion-success')).toBeNull();
    act(() => root.render(<ProgressTracker phases={[phase('error')]} />));
    expect(container.querySelector('.motion-success')).toBeNull();
  });

  it('renders vertical phase rows without duplicate status suffixes and disables pending steps only', () => {
    const onSelect = vi.fn();
    const phases: PhaseInfo[] = [
      { ...phase('completed'), phase: 'screening' },
      { ...phase('running'), phase: 'citation' },
      { ...phase('error'), phase: 'visual', error_message: '그림 추출 실패' },
      { ...phase('skipped'), phase: 'recipe', error_message: '재현 조건 없음' },
      { ...phase('pending'), phase: 'deep_dive' },
    ];
    act(() => root.render(<ProgressTracker phases={phases} onSelect={onSelect} />));
    const list = container.querySelector('ol.phase-steps');
    expect(list).not.toBeNull();
    const buttons = [...container.querySelectorAll<HTMLButtonElement>('ol button')];
    expect(buttons.map((b) => b.textContent)).toEqual([
      '스크리닝', '인용 분석', '시각 자료', '레시피', '심층 분석',
    ]);
    const states = [...container.querySelectorAll<HTMLElement>('ol .phase-step-state')].map((s) => s.textContent);
    expect(states).toEqual(['완료', '실행 중', '실패', '건너뜀', '대기']);
    expect(buttons[0].disabled).toBe(false);
    expect(buttons[1].getAttribute('aria-current')).toBe('step');
    expect(buttons[2].disabled).toBe(false);
    expect(buttons[3].disabled).toBe(false);
    expect(buttons[4].disabled).toBe(true);
    expect(container.textContent).toContain('그림 추출 실패');
    expect(container.textContent).toContain('재현 조건 없음');
    act(() => buttons[2].click());
    expect(onSelect).toHaveBeenCalledWith('visual');
  });

  it('renders 5+3 deliverables group reconciling partial and skipped output checks', () => {
    const onSelectStage = vi.fn();
    const phases: PhaseInfo[] = [
      { ...phase('completed'), phase: 'screening' },
      { ...phase('completed'), phase: 'citation' },
      { ...phase('completed'), phase: 'visual' },
      { ...phase('completed'), phase: 'recipe' },
      { ...phase('completed'), phase: 'deep_dive' },
    ];
    const checks: StageCompletion[] = [
      { stage: 'synthesis', label: '종합', status: 'completed', reason: '확인됨', required: [], result_id: 1 },
      { stage: 'visualization', label: '시각화', status: 'partial', reason: '일부 도표 미완성', required: [], result_id: 2 },
      { stage: 'review_map', label: '리뷰 지도', status: 'skipped', reason: '일반 논문 대상 아님', required: [], result_id: null },
    ];
    act(() => root.render(
      <ProgressTracker phases={phases} completionChecks={checks} onSelectStage={onSelectStage} />,
    ));
    const deliverables = container.querySelector('[data-deliverables-group]');
    expect(deliverables).not.toBeNull();
    expect(deliverables?.textContent).toContain('추가 산출물 (3)');
    expect(deliverables?.textContent).toContain('시각화');
    expect(deliverables?.textContent).toContain('부분 완료');
    expect(deliverables?.textContent).toContain('일부 도표 미완성');
    expect(deliverables?.textContent).toContain('리뷰 지도');
    expect(deliverables?.textContent).toContain('일반 논문 대상 아님');

    const deliverableButtons = [...deliverables!.querySelectorAll<HTMLButtonElement>('button')];
    expect(deliverableButtons[0].disabled).toBe(false);
    expect(deliverableButtons[1].disabled).toBe(false);
    expect(deliverableButtons[2].disabled).toBe(true);
    act(() => deliverableButtons[1].click());
    expect(onSelectStage).toHaveBeenCalledWith('visualization');
  });
});
