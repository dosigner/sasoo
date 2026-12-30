// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it } from 'vitest';
import { AreaPicker } from './AreaPicker';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe('AreaPicker', () => {
  it('tracks selection count up to max and disables remaining unselected chips', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    function Harness() {
      const [areas, setAreas] = useState<string[]>(['ai_ml']);
      return <AreaPicker value={areas} onChange={setAreas} max={3} />;
    }

    act(() => root.render(<Harness />));
    const live = container.querySelector('[aria-live="polite"]')!;
    expect(live.textContent).toContain('1/3');

    const chips = container.querySelectorAll<HTMLButtonElement>('[role="checkbox"]');
    act(() => chips[0].click());
    act(() => chips[2].click());
    expect(live.textContent).toContain('3/3');
    expect(chips[3].disabled).toBe(true);
    expect(chips[0].disabled).toBe(false);

    act(() => chips[0].click());
    expect(live.textContent).toContain('2/3');
    expect(chips[3].disabled).toBe(false);

    act(() => root.unmount());
    container.remove();
  });
});
