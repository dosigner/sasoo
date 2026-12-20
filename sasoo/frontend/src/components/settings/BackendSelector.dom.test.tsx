// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { BackendSelector } from './BackendSelector';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const preference = vi.fn();
let root: Root;
let container: HTMLDivElement;
beforeEach(() => {
  container = document.createElement('div');
  root = createRoot(container);
  preference.mockReset();
  vi.stubGlobal('electronAPI', { backendPreference: preference });
});

afterEach(() => {
  act(() => root.unmount());
  vi.unstubAllGlobals();
});

it('hides the selector when the shell does not offer a candidate backend', async () => {
  preference.mockResolvedValue(null);
  await act(async () => root.render(<BackendSelector />));
  expect(container.childElementCount).toBe(0);
});

it('keeps the active backend and saves only the next launch choice', async () => {
  preference.mockResolvedValueOnce({ active: 'rust', next: 'rust', overridden: false })
    .mockResolvedValueOnce({ active: 'rust', next: 'python', overridden: true });
  await act(async () => root.render(<BackendSelector />));
  const python = container.querySelectorAll('button')[1];
  await act(async () => python.click());
  expect(preference).toHaveBeenLastCalledWith('python');
  expect(python.getAttribute('aria-checked')).toBe('true');
  expect(container.textContent).toContain('현재 Rust');
  expect(container.textContent).toContain('SASOO_BACKEND');
});

it('keeps the previous selection if saving fails and hides raw errors', async () => {
  preference.mockResolvedValueOnce({ active: 'rust', next: 'rust', overridden: false })
    .mockRejectedValueOnce(new Error('sensitive'));
  await act(async () => root.render(<BackendSelector />));
  await act(async () => container.querySelectorAll('button')[1].click());
  expect(container.querySelector('[role=alert]')).not.toBeNull();
  expect(container.textContent).not.toContain('sensitive');
  expect(container.querySelector('button')?.getAttribute('aria-checked')).toBe('true');
});
