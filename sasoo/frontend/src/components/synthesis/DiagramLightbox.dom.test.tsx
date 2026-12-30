// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { VisualizationItem } from '@/lib/api';
import { DiagramLightbox, type LightboxTarget } from './DiagramLightbox';

// React 19: act() 경고를 끄고 갱신을 동기적으로 흘려보낸다.
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

// 개념도(이미지) 항목만 쓴다. Mermaid 항목은 렌더러를 lazy import해 jsdom에서 돌리기 무겁다.
const concept = (id: number): VisualizationItem => ({
  id,
  title: `개념도 ${id}`,
  tool: 'paperbanana',
  diagram_type: 'flowchart',
  description: '',
  category: '',
  mermaid_code: null,
  image_url: `/static/library/p/paperbanana/${id}.png`,
  image_path: null,
  status: 'completed',
  error_message: null,
  block: 'concept',
});
const targets: LightboxTarget[] = [
  { item: concept(1), blockLabel: '방법 흐름' },
  { item: { ...concept(2), tool: 'mermaid' }, blockLabel: '방법 흐름' },
];

const mounted: { root: Root; container: HTMLElement }[] = [];
let resize: () => void;
function mount(index: number, onClose = vi.fn(), onIndexChange = vi.fn()) {
  vi.stubGlobal('ResizeObserver', class {
    constructor(callback: () => void) { resize = callback; }
    observe() {}
    disconnect() {}
  });
  const container = document.createElement('div');
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <DiagramLightbox
        targets={targets}
        index={index}
        paperId={7}
        onClose={onClose}
        onIndexChange={onIndexChange}
        makeRepairHandler={() => async () => null}
      />
    );
  });
  mounted.push({ root, container });
  return { root, onClose, onIndexChange };
}
const keydown = (target: EventTarget, key: string) =>
  act(() => {
    target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));
  });

afterEach(() => {
  for (const { root, container } of mounted.splice(0)) {
    act(() => root.unmount());
    container.remove();
  }
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
});

describe('DiagramLightbox 키보드와 포커스(스펙 §4)', () => {
  it('ESC로 닫히고, 닫히면 포커스가 열기 전 요소로 돌아간다', () => {
    const trigger = document.createElement('button');
    document.body.appendChild(trigger);
    trigger.focus();
    expect(document.activeElement).toBe(trigger);

    const { root, onClose } = mount(0);
    const dialog = document.querySelector('[role="dialog"][aria-modal="true"]');
    expect(dialog).not.toBeNull();
    // 포커스 트랩이 모달 안 첫 버튼으로 포커스를 옮긴다.
    expect(dialog!.contains(document.activeElement)).toBe(true);

    keydown(document, 'Escape');
    expect(onClose).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
    mounted.pop();
    expect(document.activeElement).toBe(trigger);
  });

  it('방향키로 이웃 다이어그램으로 옮기고 범위 밖에서는 멈춘다', () => {
    const { onIndexChange } = mount(0);
    expect(document.body.textContent).toContain('방법 흐름 1/2');

    keydown(window, 'ArrowLeft');
    expect(onIndexChange).not.toHaveBeenCalled();

    keydown(window, 'ArrowRight');
    expect(onIndexChange).toHaveBeenCalledWith(1);
  });

  it.each([0, 1])('이미지와 Mermaid 확대창의 닫기 버튼이 동작한다 (%i)', (index) => {
    const { onClose } = mount(index);
    const close = document.querySelector<HTMLButtonElement>('[role="dialog"] button[aria-label="닫기"]');
    expect(close).not.toBeNull();
    act(() => close!.click());
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('Electron에서는 확대창을 타이틀바 아래에 배치한다', () => {
    vi.stubGlobal('electronAPI', {});
    mount(0);
    const portalRoot = document.querySelector('[role="dialog"]')!.parentElement!;
    expect(portalRoot.className).toContain('top-8');
    expect(portalRoot.style.top).toBe('var(--titlebar-height, 2rem)');
  });

  it('입력 요소에 포커스가 있을 때는 방향키로 다이어그램을 넘기지 않는다', () => {
    const { onIndexChange } = mount(0);
    const input = document.createElement('textarea');
    document.body.appendChild(input);
    input.focus();
    keydown(input, 'ArrowRight');
    expect(onIndexChange).not.toHaveBeenCalled();
  });

  it('긴 다이어그램을 화면에 맞추고 사용자가 확대하면 자동 맞춤을 멈춘다', () => {
    mount(1);
    const viewport = document.querySelector<HTMLElement>('.cursor-grab')!;
    const content = viewport.firstElementChild as HTMLElement;
    Object.defineProperties(viewport, { clientWidth: { value: 800 }, clientHeight: { value: 600 } });
    Object.defineProperties(content, { offsetWidth: { value: 1000 }, offsetHeight: { value: 1200 } });
    act(() => resize());
    expect(content.style.transform).toBe('translate(150px, 0px) scale(0.5)');
    act(() => document.querySelector<HTMLButtonElement>('button[aria-label="확대"]')!.click());
    act(() => resize());
    expect(content.style.transform).toContain('scale(0.625)');
  });

  it('빈 배경 클릭은 닫고 드래그는 닫지 않는다', () => {
    const { onClose } = mount(0);
    const viewport = document.querySelector<HTMLElement>('.cursor-grab')!;
    viewport.setPointerCapture = vi.fn();
    const pointer = (type: string, x: number) => viewport.dispatchEvent(
      new MouseEvent(type, { bubbles: true, button: 0, clientX: x }),
    );

    act(() => { pointer('pointerdown', 10); pointer('pointerup', 10); viewport.click(); });
    expect(onClose).toHaveBeenCalledTimes(1);
    act(() => { pointer('pointerdown', 10); pointer('pointermove', 30); pointer('pointerup', 30); viewport.click(); });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
