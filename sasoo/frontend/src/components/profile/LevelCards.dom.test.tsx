// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it } from 'vitest';
import { LEVEL_ORDER, type LevelKey } from '@/components/LevelSlider';
import { LevelCards } from './LevelCards';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe('LevelCards', () => {
  it('renders a 3x2 compact radiogroup with a live description panel and arrow-key focus movement', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    function Harness() {
      const [level, setLevel] = useState<LevelKey>('masters');
      return <LevelCards value={level} onChange={setLevel} />;
    }

    act(() => root.render(<Harness />));
    const group = container.querySelector('[role="radiogroup"]')!;
    expect(group.className).toContain('grid-cols-2');
    expect(group.className).toContain('sm:grid-cols-3');

    const radios = group.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    expect(radios).toHaveLength(LEVEL_ORDER.length);
    expect(radios[4].getAttribute('aria-checked')).toBe('true');

    const live = container.querySelector('[aria-live="polite"]')!;
    expect(live.textContent).toContain('석사생');

    radios[4].focus();
    act(() => {
      radios[4].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    });
    expect(radios[5].getAttribute('aria-checked')).toBe('true');
    expect(document.activeElement).toBe(radios[5]);
    expect(live.textContent).toContain('박사생');

    act(() => root.unmount());
    container.remove();
  });
});
