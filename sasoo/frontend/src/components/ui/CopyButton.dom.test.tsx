// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import CopyButton from './CopyButton';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe('CopyButton', () => {
  let host: HTMLDivElement;
  let root: Root;
  const writeText = vi.fn<(text: string) => Promise<void>>();

  beforeEach(() => {
    vi.useFakeTimers();
    writeText.mockReset().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('copies string and lazy text, shows status feedback, and resets to idle', async () => {
    const lazy = vi.fn(() => 'Lazy copied content');
    await act(async () => {
      root.render(<CopyButton text={lazy} label="내용 복사" textLabel="복사" />);
    });

    const btn = host.querySelector<HTMLButtonElement>('button')!;
    expect(btn.textContent).toBe('복사');

    await act(async () => {
      btn.click();
    });

    expect(lazy).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledWith('Lazy copied content');
    expect(btn.dataset.copyState).toBe('copied');
    expect(btn.textContent).toBe('복사됨');
    expect(host.querySelector('[role="status"]')?.textContent).toBe('복사됨');

    act(() => {
      vi.advanceTimersByTime(1600);
    });
    expect(btn.dataset.copyState).toBe('idle');
    expect(btn.textContent).toBe('복사');
  });

  it('stops propagation and optionally prevents default on parent click handlers', async () => {
    const parentClick = vi.fn();
    let defaultPrevented = false;

    await act(async () => {
      root.render(
        <div
          onClick={parentClick}
          onClickCapture={(event) => {
            event.preventDefault();
            defaultPrevented = event.defaultPrevented;
          }}
        >
          <CopyButton text="Inside" label="복사" preventDefault />
        </div>,
      );
    });

    const btn = host.querySelector<HTMLButtonElement>('button')!;
    await act(async () => {
      const event = new MouseEvent('click', { bubbles: true, cancelable: true });
      btn.dispatchEvent(event);
      defaultPrevented = event.defaultPrevented;
    });

    expect(parentClick).not.toHaveBeenCalled();
    expect(defaultPrevented).toBe(true);
    expect(writeText).toHaveBeenCalledWith('Inside');
  });

  it('falls back to execCommand when clipboard.writeText rejects', async () => {
    writeText.mockRejectedValueOnce(new Error('denied'));
    const execCommand = vi.fn(() => true);
    Object.defineProperty(document, 'execCommand', {
      configurable: true,
      value: execCommand,
    });

    await act(async () => {
      root.render(<CopyButton text="Fallback text" label="복사" />);
    });

    const btn = host.querySelector<HTMLButtonElement>('button')!;
    await act(async () => {
      btn.click();
    });

    expect(execCommand).toHaveBeenCalledWith('copy');
    expect(btn.dataset.copyState).toBe('copied');
    expect(host.querySelector('[role="status"]')?.textContent).toBe('복사됨');
  });

  it('reports error state when both clipboard API and fallback fail', async () => {
    writeText.mockRejectedValueOnce(new Error('denied'));
    Object.defineProperty(document, 'execCommand', {
      configurable: true,
      value: vi.fn(() => false),
    });

    await act(async () => {
      root.render(<CopyButton text="Failing text" label="복사" />);
    });

    const btn = host.querySelector<HTMLButtonElement>('button')!;
    await act(async () => {
      btn.click();
    });

    expect(btn.dataset.copyState).toBe('error');
    expect(host.querySelector('[role="status"]')?.textContent).toBe('복사하지 못했어요');
  });
});
