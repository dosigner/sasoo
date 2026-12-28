// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Paper } from '@/lib/api';
import RecentPaperRow from './RecentPaperRow';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

vi.mock('@/lib/agents', () => ({
  getAgentMeta: (name?: string) =>
    name === 'general'
      ? { domain: 'general', domain_display: '일반', name: 'Agent General', color: '#64748b', personality: '', quote: '' }
      : name === 'ai_ml'
        ? { domain: 'ai_ml', domain_display: 'AI·머신러닝', name: 'Agent Neural', color: '#683DCC', personality: '', quote: '' }
        : null,
  getAllAgents: () => [],
}));

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
});

function makePaper(agent_used: string): Paper {
  return {
    id: 1,
    title: 'Sample Paper',
    authors: 'Author A',
    year: 2026,
    journal: 'NeurIPS',
    doi: null,
    domain: 'general',
    agent_used,
    openalex_field: 'Computer Science',
    status: 'pending',
    folder_name: 'paper_1',
    tags: null,
    notes: null,
    text_ready: true,
    visual_ready: false,
    visual_state: 'ready',
    visual_error: null,
    artifacts_ready: false,
    read_only: false,
    explanation_level: null,
    created_at: '2026-12-20T00:00:00Z',
    analyzed_at: null,
  };
}

describe('RecentPaperRow', () => {
  it.each([
    ['general', 'Agent General'],
    ['ai_ml', 'Agent Neural'],
  ])('shows the field label without rendering %s agent name (%s)', (agentUsed, englishName) => {
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => {
      root!.render(
        <RecentPaperRow
          paper={makePaper(agentUsed)}
          metaLabel="추가"
          metaValue="12월 20일"
          onOpen={vi.fn()}
        />
      );
    });
    expect(container.textContent).toContain('Computer Science');
    expect(container.textContent).not.toContain(englishName);
    expect(container.textContent).not.toContain('Agent ');
  });

  it('renders 부분 완료 instead of 오류 when runtime_state completed without visualizations', () => {
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => {
      root!.render(
        <RecentPaperRow
          paper={{ ...makePaper('general'), status: 'error', runtime_state: 'completed' }}
          metaLabel="추가됨"
          metaValue="12월 20일"
          onOpen={vi.fn()}
        />
      );
    });
    expect(container.textContent).toContain('부분 완료');
    expect(container.textContent).not.toContain('오류');
    const article = container.querySelector('article')!;
    expect(article.className).toContain('editorial-paper-row');
    expect(article.className).not.toContain('rounded-surface');
    const dot = article.querySelector('span.rounded-full.h-1\\.5')!;
    expect(dot.className).toContain('bg-warning');
  });
});
