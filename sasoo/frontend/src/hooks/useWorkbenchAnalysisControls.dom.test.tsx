// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { beforeEach, expect, it, vi } from 'vitest';
import type { AnalysisStatus, Paper } from '@/lib/api';
import { useWorkbenchAnalysisControls } from './useWorkbenchAnalysisControls';

const mocks = vi.hoisted(() => ({ settings: vi.fn(), skim: vi.fn(), start: vi.fn() }));
vi.mock('@/lib/api', async (original) => ({
  ...await original<typeof import('@/lib/api')>(),
  getSettings: mocks.settings, getPaperSkim: mocks.skim,
}));

beforeEach(() => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.resetAllMocks();
  mocks.start.mockResolvedValue(true);
});

it.each([
  // mode, auto analysis, field, confirm dialog, runs
  [undefined, true, 'unfamiliar', true, 0],
  [undefined, true, 'familiar', false, 1],
  [undefined, false, 'unfamiliar', true, 0],
  ['rust', true, 'unfamiliar', true, 0],
  ['rust', true, 'familiar', false, 0],
  ['rust', true, 'profile_unset', false, 0],
  ['rust', false, 'unfamiliar', false, 0],
  ['rust-development', true, 'unfamiliar', true, 0],
])('%s, auto=%s, %s field: dialog=%s, runs=%i', async (mode, auto, familiarity, dialog, runs) => {
  mocks.settings.mockResolvedValue({ auto_analyze: auto });
  mocks.skim.mockResolvedValue({ familiarity: { familiarity } });
  const paper = { id: 7, status: 'pending', backend_mode: mode } as unknown as Paper;
  // Rust answers with a pending status for a paper that never ran; the older backend sends none.
  const status = mode
    ? { overall_status: 'pending', execution_id: null, phases: [] } as unknown as AnalysisStatus
    : null;
  let shown = false;
  function Probe() {
    shown = useWorkbenchAnalysisControls({
      paperId: '7', paper, status, isRunning: false, startAnalysis: mocks.start,
    }).showAnalysisConfirm;
    return null;
  }
  const root = createRoot(document.createElement('div'));
  await act(async () => root.render(<Probe />));
  expect(shown).toBe(dialog);
  expect(mocks.start).toHaveBeenCalledTimes(runs);
  act(() => root.unmount());
});
