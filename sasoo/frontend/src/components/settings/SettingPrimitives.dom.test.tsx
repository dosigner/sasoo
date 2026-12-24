// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it } from 'vitest';
import { SegmentGroup } from './SettingPrimitives';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe('SegmentGroup', () => {
  it('moves one visual indicator while keeping radio and keyboard selection in sync', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    function Example() {
      const [value, setValue] = useState('one');
      return <SegmentGroup ariaLabel="선택" value={value} onChange={setValue}
        options={[{ key: 'one', label: '하나' }, { key: 'two', label: '둘' }]} />;
    }

    act(() => root.render(<Example />));
    const group = container.querySelector('[role="radiogroup"]')!;
    expect(group.querySelectorAll('[data-motion-selection]')).toHaveLength(1);
    expect(group.querySelector('[aria-checked="true"]')?.textContent).toBe('하나');

    act(() => group.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true })));
    expect(group.querySelectorAll('[data-motion-selection]')).toHaveLength(1);
    expect(group.querySelector('[aria-checked="true"]')?.textContent).toBe('둘');
    expect(document.activeElement?.textContent).toBe('둘');

    act(() => root.unmount());
    container.remove();
  });
});
