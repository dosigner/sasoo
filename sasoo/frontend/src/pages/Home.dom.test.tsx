// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Paper } from '@/lib/api';
import Home from './Home';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({
  getPapers: vi.fn(),
  getCostSummary: vi.fn(),
}));

vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  getPapers: mocks.getPapers,
  getCostSummary: mocks.getCostSummary,
}));
vi.mock('@/components/home/UploadPanel', () => ({
  default: ({ paperCount }: { paperCount?: number }) => (
    <div data-testid="upload-panel" data-paper-count={paperCount} />
  ),
}));

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function makePaper(id: number): Paper {
  return {
    id,
    title: 'Editorial Layout Research Paper',
    authors: 'Author A',
    year: 2026,
    journal: 'ICML',
    doi: null,
    domain: 'ai_ml',
    agent_used: 'ai_ml',
    openalex_field: 'Computer Science',
    status: 'completed',
    folder_name: `paper_${id}`,
    tags: null,
    notes: null,
    text_ready: true,
    visual_ready: false,
    visual_state: 'ready',
    visual_error: null,
    artifacts_ready: false,
    read_only: false,
    explanation_level: 'masters',
    created_at: '2026-12-20T00:00:00Z',
    analyzed_at: '2026-12-21T00:00:00Z',
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

async function renderHome() {
  await act(async () => {
    root!.render(
      <MemoryRouter>
        <Home />
      </MemoryRouter>
    );
  });
  return container!;
}

describe('Home editorial layout (07:B + 08:B)', () => {
  it('renders capped editorial measure, tabular-nums metrics, and omits the blank ArcCards stack', async () => {
    mocks.getPapers.mockResolvedValue({
      papers: [makePaper(1)],
      total: 4,
      completed_count: 3,
      page: 1,
      page_size: 8,
    });
    mocks.getCostSummary.mockResolvedValue({
      current_month: {
        month: '2026-12',
        cost_usd: 2.1,
        unknown_cost_count: 0,
        tokens_in: 1000,
        tokens_out: 500,
        papers_analyzed: 3,
      },
      monthly_costs: [],
      per_paper_costs: [],
      by_model: [],
      totals: {
        total_papers: 4,
        total_cost_usd: 2.1,
        avg_cost_per_paper: 0.7,
        total_tokens_in: 1000,
        total_tokens_out: 500,
      },
      efficiency: null,
    });

    const host = await renderHome();
    expect(host.querySelector('.editorial-home-container')).not.toBeNull();
    expect(host.textContent).toContain('$2.10');
    expect(host.textContent).toContain('전체 4편 보기');
    expect(host.textContent).toContain('논문 3편 분석');
    expect(host.querySelector('.editorial-paper-row')).not.toBeNull();
    // Ensure blank ArcCards stack is gone
    expect(host.querySelector('[class*="arc-card"]')).toBeNull();
    expect(host.querySelectorAll('.tabular-nums').length).toBeGreaterThanOrEqual(2);
  });

  it('localizes unknown monthly cost as 미확인 instead of English Unknown', async () => {
    mocks.getPapers.mockResolvedValue({
      papers: [],
      total: 0,
      completed_count: 0,
      page: 1,
      page_size: 8,
    });
    mocks.getCostSummary.mockResolvedValue({
      current_month: {
        month: '2026-12',
        cost_usd: null,
        unknown_cost_count: 2,
        tokens_in: null,
        tokens_out: null,
        papers_analyzed: 0,
      },
      monthly_costs: [],
      per_paper_costs: [],
      by_model: [],
      totals: {
        total_papers: 0,
        total_cost_usd: null,
        unknown_cost_count: 2,
        avg_cost_per_paper: null,
        total_tokens_in: null,
        total_tokens_out: null,
      },
      efficiency: null,
    });

    const host = await renderHome();
    expect(host.textContent).toContain('미확인');
    expect(host.textContent).not.toContain('Unknown');
  });
});
