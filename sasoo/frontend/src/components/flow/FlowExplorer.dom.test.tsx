// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { FlowExplorer } from './FlowExplorer';
import { SAMPLE_FLOW_MATCHING_SPEC } from '@/lib/flowExplorerSample';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root | null = null;

beforeEach(() => {
  // Disable drill-down animation delay in jsdom for deterministic navigation assertions
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: query.includes('prefers-reduced-motion'),
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  });
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

function mount(onJumpToPage = vi.fn()) {
  const container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(
      <FlowExplorer
        spec={SAMPLE_FLOW_MATCHING_SPEC}
        onJumpToPage={onJumpToPage}
      />,
    );
  });
  return { container, onJumpToPage };
}

it('renders root overview, drills into subflow and detail board, interacts with slider, and jumps to PDF page', () => {
  const { container, onJumpToPage } = mount();

  // Root overview cards & flowing wire toggle
  expect(container.textContent).toContain('Flow Matching은 어떻게 노이즈를 이미지로 바꿀까?');
  const dataPathBtn = container.querySelector<HTMLButtonElement>('[data-fe-go="data_path"]');
  expect(dataPathBtn).not.toBeNull();

  // Toggle animated flow dots on (reduced-motion mock defaults flowDots to false)
  const flowToggle = [...container.querySelectorAll('button')].find((b) =>
    b.textContent?.includes('흐름'),
  );
  expect(flowToggle).toBeDefined();
  act(() => flowToggle!.click());
  expect(container.querySelectorAll('animateMotion').length).toBeGreaterThan(0);

  // Drill down into "확률 경로 설계"
  act(() => dataPathBtn!.click());
  expect(container.textContent).toContain('1. 확률 경로 설계');

  // Drill down into "OT 직선 경로 (Eq. 21-23)" detail board
  const otBtn = container.querySelector<HTMLButtonElement>('[data-fe-go="dp_ot_path"]');
  expect(otBtn).not.toBeNull();
  act(() => otBtn!.click());

  expect(container.textContent).toContain('들어오는 것');
  expect(container.textContent).toContain('값과 규칙');
  expect(container.textContent).toContain('비유하면');
  expect(container.textContent).toContain('t = 0.50에서 위치 x_t');

  // Update slider value and verify live recalculation
  const rangeInput = container.querySelector<HTMLInputElement>('input[type="range"]');
  expect(rangeInput).not.toBeNull();
  const nativeSetter = Object.getOwnPropertyDescriptor(
    HTMLInputElement.prototype,
    'value',
  )?.set;
  act(() => {
    nativeSetter?.call(rangeInput, '0.8');
    rangeInput!.dispatchEvent(new Event('input', { bubbles: true }));
    rangeInput!.dispatchEvent(new Event('change', { bubbles: true }));
  });
  expect(container.textContent).toContain('t = 0.80에서 위치 x_t');

  // Click PDF page link p.5
  const pageBtn = [...container.querySelectorAll<HTMLButtonElement>('.fe-page-btn')].find(
    (b) => b.textContent === 'p.5',
  );
  expect(pageBtn).toBeDefined();
  act(() => pageBtn!.click());
  expect(onJumpToPage).toHaveBeenCalledWith(5);
});

it('supports TOC navigation, foundation quiz feedback, and breadcrumb return to root', () => {
  const { container } = mount();

  const tocBtn = [...container.querySelectorAll('button')].find((b) =>
    b.textContent?.includes('목차'),
  );
  expect(tocBtn).toBeDefined();
  act(() => tocBtn!.click());
  expect(container.querySelector('.fe-toc')).not.toBeNull();

  // Jump straight to foundation quiz node "조건부 경로와 주변 경로"
  const fPathItem = [...container.querySelectorAll<HTMLButtonElement>('.fe-toc button')].find(
    (b) => b.textContent?.includes('조건부 경로와 주변 경로'),
  );
  expect(fPathItem).toBeDefined();
  act(() => fPathItem!.click());

  expect(container.textContent).toContain('CFM 손실이 최솟값 0에 도달할 수 있을까?');

  // Pick the correct quiz option
  const correctOpt = [...container.querySelectorAll<HTMLButtonElement>('.fe-chips button')].find(
    (b) => b.textContent?.includes('0보다 큰 상수지만'),
  );
  expect(correctOpt).toBeDefined();
  act(() => correctOpt!.click());
  expect(container.textContent).toContain('맞아요');

  // Click breadcrumb "전체 지도" to return to root
  const rootCrumb = [...container.querySelectorAll<HTMLButtonElement>('.fe-crumb button')].find(
    (b) => b.textContent === '전체 지도',
  );
  expect(rootCrumb).toBeDefined();
  act(() => rootCrumb!.click());
  expect(container.textContent).toContain('Flow Matching은 어떻게 노이즈를 이미지로 바꿀까?');
});
