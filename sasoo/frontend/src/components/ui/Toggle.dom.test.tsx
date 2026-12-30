// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi } from 'vitest';
import Toggle from './Toggle';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe('Toggle', () => {
  it('renders a slim accessible switch and binds label clicks to toggle state', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    function Harness() {
      const [checked, setChecked] = useState(false);
      return (
        <Toggle
          id="auto-test"
          checked={checked}
          onChange={setChecked}
          label="업로드 후 자동 분석"
        />
      );
    }

    act(() => root.render(<Harness />));
    const sw = container.querySelector<HTMLButtonElement>('#auto-test[role="switch"]')!;
    const label = container.querySelector<HTMLLabelElement>('label[for="auto-test"]')!;
    expect(sw.getAttribute('aria-checked')).toBe('false');
    expect(sw.querySelector('.sasoo-toggle-track')).not.toBeNull();

    act(() => label.click());
    expect(sw.getAttribute('aria-checked')).toBe('true');

    act(() => root.unmount());
    container.remove();
  });

  it('ignores clicks when disabled', () => {
    const onChange = vi.fn();
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => root.render(<Toggle checked={false} onChange={onChange} ariaLabel="비활성" disabled />));
    const sw = container.querySelector<HTMLButtonElement>('[role="switch"]')!;
    act(() => sw.click());
    expect(onChange).not.toHaveBeenCalled();

    act(() => root.unmount());
    container.remove();
  });
});
