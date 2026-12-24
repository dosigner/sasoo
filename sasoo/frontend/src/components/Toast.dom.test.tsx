// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, expect, it } from 'vitest';
import { ToastProvider } from './Toast';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

function renderProvider(avoidCornerLauncher?: boolean) {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(
      <ToastProvider avoidCornerLauncher={avoidCornerLauncher}>
        <div>child</div>
      </ToastProvider>,
    );
  });
  return container.querySelector<HTMLElement>('[data-toast-container]')!;
}

it('positions toast container at bottom-6 right-6 by default', () => {
  const el = renderProvider();
  expect(el.className).toContain('bottom-6');
  expect(el.className).toContain('right-6');
  expect(el.className).not.toContain('bottom-20');
});

it('lifts toast container above the Workbench chat launcher when avoidCornerLauncher is true', () => {
  const el = renderProvider(true);
  expect(el.className).toContain('bottom-20');
  expect(el.className).toContain('right-4');
  expect(el.className).toContain('sm:right-5');
  expect(el.className).not.toContain('bottom-6');
});
