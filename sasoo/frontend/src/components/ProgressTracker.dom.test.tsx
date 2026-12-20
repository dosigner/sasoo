// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PhaseInfo, PhaseStatusValue } from '@/lib/api';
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

  it('renders vertical phase rows for all statuses with error/skip notes and disables pending steps only', () => {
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
      '스크리닝', '인용 분석', '시각 자료', '레시피 (건너뜀)', '심층 분석',
    ]);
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
});
