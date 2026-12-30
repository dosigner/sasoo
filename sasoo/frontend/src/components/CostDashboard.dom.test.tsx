// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { CostSummary } from '@/lib/api';

const api = vi.hoisted(() => ({ getCostSummary: vi.fn() }));
vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<object>()), ...api }));
const { default: CostDashboard } = await import('./CostDashboard');

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

function summary(unknown: number): CostSummary {
  return {
    monthly_costs: [{ month: '2026-10', total_usd: 0, unknown_cost_count: unknown, papers_analyzed: 1, tokens_in: 0, tokens_out: 0, by_model: {} }],
    per_paper_costs: [{ paper_id: 7, title: '검증 논문', total_usd: 0, unknown_cost_count: unknown, tokens_in: 0, tokens_out: 0, phases: { visualization: 0 } }],
    by_model: [{ model: 'gpt-image-2.5-flare', calls: 1, cost_usd: 0, unknown_cost_count: unknown, tokens_in: 0, tokens_out: 0 }],
    current_month: { month: '2026-10', cost_usd: 0, unknown_cost_count: unknown, tokens_in: 0, tokens_out: 0, papers_analyzed: 1 },
    totals: { total_papers: 1, total_cost_usd: 0, unknown_cost_count: unknown, avg_cost_per_paper: 0, total_tokens_in: 0, total_tokens_out: 0 },
    efficiency: { phase_call_counts: {}, estimated_cached_calls_saved: 0, estimated_cached_cost_usd_saved: 0, uncertain_table_repair_calls: 0, review_required_tables: 0 },
  };
}

async function render(data: CostSummary, props: Partial<Parameters<typeof CostDashboard>[0]> = {}) {
  api.getCostSummary.mockResolvedValue(data);
  const container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(<CostDashboard refreshKey={0} {...props} />));
  for (const details of container.querySelectorAll('details')) {
    details.open = true;
  }
  return container;
}

it('marks a total that leaves out requests with unknown usage instead of a plain $0.00', async () => {
  const container = await render(summary(2));
  expect(container.textContent).toContain('$0.00');
  expect(container.textContent).toContain('사용량을 확인하지 못한 요청 2건은 합계에서 빠졌어요');
  expect(container.textContent).toContain('미확인 2건');
  expect(container.textContent).not.toContain('Unknown');
});

it('shows no notice when every request was priced', async () => {
  const container = await render({ ...summary(0), totals: { ...summary(0).totals, total_cost_usd: 0.5 } });
  expect(container.textContent).not.toContain('미확인');
  expect(container.textContent).not.toContain('Unknown');
});

it('keeps unknown runtime token totals separate from measured zero using localized 미확인 labels', async () => {
  const base = summary(2);
  const container = await render({ ...base, efficiency: null, totals: {
    ...base.totals, total_cost_usd: null, total_tokens_in: null, total_tokens_out: null,
  } });
  expect(container.textContent).toContain('현재 실행 환경에서는 단계별 호출과 캐시 절감량을 집계하지 않아요.');
  expect(container.textContent).not.toContain('Unsupported');
  expect(container.textContent).not.toContain('Unknown');
  const cells = container.querySelectorAll('tfoot td');
  expect(cells[2]?.textContent?.trim()).toBe('미확인');
  expect(cells[3]?.textContent?.trim()).toBe('미확인');
  expect(cells[4]?.textContent).toContain('미확인');
});

it('keeps priced subtotals separate from missing costs and measured token counts', async () => {
  const base = summary(1);
  base.efficiency = null;
  base.by_model[0].cost_usd = 0.75;
  base.by_model[0].unknown_token_count = 0;
  base.by_model[0].tokens_in = 42;
  const container = await render(base);
  expect(container.querySelector('tbody')?.textContent).toContain('미확인 (확인된 금액 $0.75)');
  expect(container.querySelector('tbody')?.textContent).toContain('42');
  expect(container.textContent).not.toContain('$0.00');
  expect(container.textContent).not.toContain('Unknown');
  expect(container.querySelector('dl')?.textContent).toContain('2026-10미확인');
});

it('queries a UTC month range, shows the filtered total, then restores all months', async () => {
  const data = summary(0);
  data.totals.total_cost_usd = 2.5;
  api.getCostSummary.mockResolvedValue(data);
  const container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(<CostDashboard enablePeriodFilter />));
  const inputs = container.querySelectorAll('input');
  for (const [index, value] of ['2026-08', '2026-10'].entries()) {
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(inputs[index], value);
      inputs[index].dispatchEvent(new Event('input', { bubbles: true }));
    });
  }
  await act(async () => container.querySelector<HTMLButtonElement>('button[type=submit]')!.click());
  expect(api.getCostSummary).toHaveBeenLastCalledWith({ from: '2026-08', to: '2026-10' });
  expect(container.textContent).toContain('2026-08 ~ 2026-10 (UTC)');
  expect(container.textContent).toContain('$2.50');
  await act(async () => container.querySelector<HTMLButtonElement>('button[type=button]')!.click());
  expect(api.getCostSummary).toHaveBeenLastCalledWith(undefined);
});

it('renders research table semantics (scope=col, scroll-fade wrapper, CSV export with accent-solid-fg) and no nested rounded-surface borders', async () => {
  const data = summary(0);
  data.totals.total_cost_usd = 1.25;
  data.by_model[0].cost_usd = 1.25;
  data.by_model[0].tokens_in = 1200;
  data.by_model[0].tokens_out = 450;

  const container = await render(data);

  const headers = [...container.querySelectorAll('thead th')];
  expect(headers).toHaveLength(5);
  for (const th of headers) {
    expect(th.getAttribute('scope')).toBe('col');
  }
  expect(container.querySelector('[data-table-scroll="cost-models"]')).not.toBeNull();
  expect(container.querySelector('.rounded-surface')).toBeNull();

  const csvBtn = container.querySelector<HTMLButtonElement>('[data-export-cost-csv]')!;
  expect(csvBtn).not.toBeNull();
  expect(csvBtn.className).toContain('accent-solid-fg');

  const createObjectURL = vi.fn(() => 'blob:cost-csv');
  const revokeObjectURL = vi.fn();
  Object.defineProperty(URL, 'createObjectURL', { value: createObjectURL, configurable: true, writable: true });
  Object.defineProperty(URL, 'revokeObjectURL', { value: revokeObjectURL, configurable: true, writable: true });
  const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});

  act(() => csvBtn.click());
  expect(createObjectURL).toHaveBeenCalledTimes(1);
  expect(clickSpy).toHaveBeenCalledTimes(1);
});

it('makes monthly sparkbar tooltips keyboard-focusable and toggleable with Escape dismissal', async () => {
  const data = summary(0);
  data.monthly_costs[0].total_usd = 2.1;
  const container = await render(data);

  const barBtn = container.querySelector<HTMLButtonElement>('button[aria-describedby]')!;
  expect(barBtn).not.toBeNull();
  const tooltipId = barBtn.getAttribute('aria-describedby')!;
  const tooltip = container.querySelector<HTMLElement>(`#${CSS.escape(tooltipId)}`)!;
  expect(tooltip.getAttribute('role')).toBe('tooltip');
  expect(tooltip.className).toContain('group-focus-within:block');

  act(() => barBtn.click());
  expect(barBtn.getAttribute('aria-expanded')).toBe('true');
  expect(tooltip.className).toContain('block');

  act(() => {
    barBtn.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
  });
  expect(barBtn.getAttribute('aria-expanded')).toBe('false');
});

it('rebinds the model-table ResizeObserver after a refresh with the same model count', async () => {
  const originalResizeObserver = globalThis.ResizeObserver;
  const instances: Array<{
    callback: () => void;
    observed: Element[];
    disconnect: ReturnType<typeof vi.fn>;
  }> = [];

  class MockResizeObserver {
    callback: () => void;
    observed: Element[] = [];
    disconnect = vi.fn();

    constructor(callback: ResizeObserverCallback) {
      this.callback = () => callback([], this as unknown as ResizeObserver);
      instances.push(this);
    }

    observe(target: Element) {
      this.observed.push(target);
    }

    unobserve() {}
  }

  Object.defineProperty(globalThis, 'ResizeObserver', {
    value: MockResizeObserver,
    configurable: true,
    writable: true,
  });

  try {
    const firstData = summary(0);
    firstData.totals.total_cost_usd = 1.0;
    firstData.by_model[0].cost_usd = 1.0;
    api.getCostSummary.mockResolvedValueOnce(firstData);

    const container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => root!.render(<CostDashboard refreshKey={0} />));

    const firstNode = container.querySelector<HTMLDivElement>('.editorial-table-scroll-inner')!;
    expect(firstNode).not.toBeNull();
    const firstObserver = instances.find((inst) => inst.observed.includes(firstNode))!;
    expect(firstObserver).toBeDefined();

    // Refresh with the exact same by_model.length (1) unmounts via loading skeleton and remounts a new node.
    const secondData = summary(0);
    secondData.totals.total_cost_usd = 2.0;
    secondData.by_model[0].cost_usd = 2.0;
    api.getCostSummary.mockResolvedValueOnce(secondData);
    await act(async () => root!.render(<CostDashboard refreshKey={1} />));

    const secondNode = container.querySelector<HTMLDivElement>('.editorial-table-scroll-inner')!;
    expect(secondNode).not.toBeNull();
    expect(secondNode).not.toBe(firstNode);
    expect(firstObserver.disconnect).toHaveBeenCalled();

    const secondObserver = instances[instances.length - 1]!;
    expect(secondObserver.observed).toContain(secondNode);

    Object.defineProperty(secondNode, 'scrollLeft', { value: 0, configurable: true });
    Object.defineProperty(secondNode, 'clientWidth', { value: 200, configurable: true });
    Object.defineProperty(secondNode, 'scrollWidth', { value: 420, configurable: true });
    act(() => secondObserver.callback());

    expect(
      container.querySelector('[data-table-scroll="cost-models"]')?.getAttribute('data-scroll-right'),
    ).toBe('true');
  } finally {
    Object.defineProperty(globalThis, 'ResizeObserver', {
      value: originalResizeObserver,
      configurable: true,
      writable: true,
    });
  }
});

it('branches honestly on Rust P1-8 when table extraction is disabled instead of unconditionally showing 표 검증 대기', async () => {
  const rustData: CostSummary = {
    ...summary(0),
    cost_basis: 'recorded_cost_or_dispatch_rate_estimate',
  };
  const container = await render(rustData, { enablePeriodFilter: true });
  expect(container.textContent).not.toContain('표 검증 대기');
  expect(container.textContent).toContain('자동 표 추출 미지원');

  // When legacy extracted tables exist in Rust DB, label them honestly as existing
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';

  const rustWithLegacyTables: CostSummary = {
    ...rustData,
    efficiency: {
      ...rustData.efficiency!,
      review_required_tables: 3,
    },
  };
  const legacyContainer = await render(rustWithLegacyTables, { enablePeriodFilter: true });
  expect(legacyContainer.textContent).toContain('기존 표 검증 대기');
  expect(legacyContainer.textContent).toContain('3건');
});
