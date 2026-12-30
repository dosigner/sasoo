// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import WorkbenchHeader from './WorkbenchHeader';

const selectionIndicatorProps = vi.hoisted(() => ({ calls: [] as Array<{ id: string; instant?: boolean }> }));

vi.mock('@/components/ui/SelectionIndicator', () => ({
  default: (props: { id: string; className: string; instant?: boolean }) => {
    selectionIndicatorProps.calls.push({ id: props.id, instant: props.instant });
    return <span data-mock-indicator data-instant={String(Boolean(props.instant))} />;
  },
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  selectionIndicatorProps.calls = [];
});

function renderHeader(overrides: Partial<React.ComponentProps<typeof WorkbenchHeader>> = {}) {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  const props: React.ComponentProps<typeof WorkbenchHeader> = {
    title: 'Sample Paper',
    domain: 'ai_ml',
    pdfCollapsed: false,
    activeSplitPreset: 'center',
    statusLabel: '부분 완료',
    statusTone: 'warning',
    canStartAnalysis: true,
    isRunning: false,
    primaryActionLabel: '재분석',
    onBack: vi.fn(),
    onTogglePdf: vi.fn(),
    onSplitPresetChange: vi.fn(),
    onStartAnalysis: vi.fn(),
    onCancelAnalysis: vi.fn(),
    ...overrides,
  };
  act(() => root!.render(<WorkbenchHeader {...props} />));
  return { container, props };
}

describe('WorkbenchHeader', () => {
  it('omits redundant status badge by default and never renders an Agent dropdown', () => {
    const { container } = renderHeader();
    expect(container.querySelector('[data-header-status-badge]')).toBeNull();
    expect(container.textContent).not.toContain('부분 완료');
    expect(container.querySelector('select')).toBeNull();
    expect(container.textContent).toContain('AI·머신러닝');
  });

  it('shows status badge only when explicitly requested (e.g. status check failure)', () => {
    const { container } = renderHeader({ showStatusBadge: true, statusLabel: '상태 확인 실패', statusTone: 'danger' });
    expect(container.querySelector('[data-header-status-badge]')?.textContent).toBe('상태 확인 실패');
  });

  it('passes instant=true to SelectionIndicator on keyboard activation and false on pointer click', () => {
    const { container, props } = renderHeader();
    const presetButtons = [...container.querySelectorAll<HTMLButtonElement>('[aria-label="패널 분할 비율"] button')];
    const centerBtn = presetButtons[1];

    // Keyboard activation (detail === 0)
    act(() => {
      centerBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 0 }));
    });
    expect(props.onSplitPresetChange).toHaveBeenCalledWith('center');
    expect(container.querySelector('[data-mock-indicator]')?.getAttribute('data-instant')).toBe('true');

    // Pointer click (detail === 1)
    act(() => {
      centerBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 }));
    });
    expect(container.querySelector('[data-mock-indicator]')?.getAttribute('data-instant')).toBe('false');
  });
});
