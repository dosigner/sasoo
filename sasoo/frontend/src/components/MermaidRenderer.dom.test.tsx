// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import MermaidRenderer from './MermaidRenderer';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  document.documentElement.classList.remove('dark');
});

function renderComponent(props: Parameters<typeof MermaidRenderer>[0]) {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(<MermaidRenderer {...props} />);
  });
  return container;
}

describe('MermaidRenderer (diagram-design editorial engine)', () => {
  it('renders Mermaid flowchart into editorial SVG with skin switcher and HTML/SVG/PNG export controls', () => {
    const host = renderComponent({
      title: '추론 파이프라인',
      diagram: {
        paper_id: 1,
        diagram_type: 'flowchart',
        description: '입력에서 정책 출력까지의 흐름',
        mermaid_code: `flowchart LR
          A("RGB 입력") --> B["비전 인코더"]
          B ==> C(("행동 정책")):::result`,
      },
    });

    expect(host.querySelector('[data-diagram-engine="diagram-design"]')).not.toBeNull();
    const svg = host.querySelector('svg[role="img"]');
    expect(svg).not.toBeNull();
    expect(svg?.getAttribute('role')).toBe('img');
    expect(svg?.innerHTML).toContain('#683DCC'); // Sasoo light accent

    // Export buttons: HTML, SVG, PNG
    const buttons = [...host.querySelectorAll('button')].map((b) => b.textContent?.trim());
    expect(buttons).toContain('HTML');
    expect(buttons).toContain('SVG');
    expect(buttons).toContain('PNG');

    // Toggle skin to Editorial warm paper (#BF4520 burnt tangerine)
    const skinBtn = [...host.querySelectorAll('button')].find((b) => b.textContent?.includes('Sasoo'))!;
    act(() => skinBtn.click());
    expect(host.querySelector('svg[role="img"]')?.innerHTML).toContain('#BF4520');
  });

  it('repairs malformed source once via onRepair hook', async () => {
    const onRepair = vi.fn().mockResolvedValue('flowchart TD\nA["복구된 시작"] --> B["끝"]');
    const host = renderComponent({
      title: '복구 테스트',
      diagram: {
        paper_id: 2,
        diagram_type: 'flowchart',
        description: null,
        mermaid_code: 'not_a_valid_diagram_keyword foo bar',
      },
      onRepair,
    });

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(onRepair).toHaveBeenCalledTimes(1);
    expect(host.querySelector('svg[role="img"]')?.textContent).toContain('복구된 시작');
    expect(host.textContent).toContain('구문 오류를 자동으로 고쳤어요');
  });
});
