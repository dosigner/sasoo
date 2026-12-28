import { describe, expect, it } from 'vitest';
import type { Recipe, SynthesisResult, Table } from '@/lib/api';
import type { DiscussionItem } from '@/hooks/useDiscussion';
import type { TerminologyEntry } from '@/lib/readingGuide';
import {
  formatChatTranscriptText,
  formatDeepDiveText,
  formatPaperCitation,
  formatRecipeParametersMarkdown,
  formatRecipeText,
  formatSynthesisSummaryText,
  formatTableCardText,
  formatTerminologyComparisonText,
  formatTerminologyListText,
} from './copyFormatters';

describe('copyFormatters', () => {
  it('formats paper citations without empty metadata lines', () => {
    expect(
      formatPaperCitation({
        title: 'Attention Is All You Need',
        authors: 'Vaswani et al.',
        year: 2017,
        journal: 'NeurIPS',
        doi: '10.1000/test',
      }),
    ).toBe('Attention Is All You Need\nVaswani et al.\nNeurIPS 2017\nDOI: 10.1000/test');

    expect(
      formatPaperCitation({
        title: 'Solo Paper',
        authors: null,
        year: null,
        journal: null,
        doi: null,
      }),
    ).toBe('Solo Paper');
  });

  it('formats recipe markdown with escaped parameter cells', () => {
    const recipe: Recipe = {
      paper_id: 1,
      model_used: 'test',
      created_at: null,
      recipe: {
        title: 'Train Policy',
        objective: 'Reproduce baseline',
        materials: ['Dataset A'],
        parameters: [{ name: 'LR | base', value: '1e-4', unit: '', notes: 'cosine' }],
        steps: ['1. Prepare data'],
      },
    };
    const text = formatRecipeText(recipe);
    expect(text).toContain('## Train Policy');
    expect(text).toContain('| # | 파라미터 | 값 | 비고 | 근거 |');
    expect(text).toContain('| 1 | LR \\| base | 1e-4 | cosine | 검증 미실행 |');
    expect(text).toContain('1. Prepare data');
  });

  it('includes DEC-012 verification status in formatRecipeParametersMarkdown', () => {
    const md = formatRecipeParametersMarkdown(
      [
        { index: 0, name: 'LR', value: '1e-4', unit: '', notes: 'AdamW' },
        { index: 1, name: 'Batch', value: '64', unit: '', notes: '' },
      ],
      {
        verifier_version: '1.0',
        normalizer_version: '1.0',
        summary: {
          total: 2,
          verified: 1,
          by_display_status: { VERIFIED: 1, UNVERIFIED_PAGE_MISMATCH: 1 },
        },
        anchors: [
          {
            target_index: 0,
            target_key: 'LR',
            target_label: 'LR',
            source_tag: null,
            display_status: 'VERIFIED',
            quote_status: 'matched',
            page_status: 'matched',
            value_status: 'matched',
            matched_page: 4,
            claimed_page: 4,
            matched_quote: '1e-4',
            claimed_quote: '1e-4',
            match_method: 'exact',
            match_ratio: 1,
            bbox: null,
            corpus: 'pdf',
            failure_detail: null,
            verifier_version: '1.0',
            normalizer_version: '1.0',
          },
          {
            target_index: 1,
            target_key: 'Batch',
            target_label: 'Batch',
            source_tag: null,
            display_status: 'UNVERIFIED_PAGE_MISMATCH',
            quote_status: 'matched',
            page_status: 'mismatch',
            value_status: 'matched',
            matched_page: 5,
            claimed_page: 4,
            matched_quote: '64',
            claimed_quote: '64',
            match_method: 'exact',
            match_ratio: 1,
            bbox: null,
            corpus: 'pdf',
            failure_detail: null,
            verifier_version: '1.0',
            normalizer_version: '1.0',
          },
        ],
      },
    );
    expect(md).toContain('| 1 | LR | 1e-4 | AdamW | 원문 확인 (p.4) |');
    expect(md).toContain('| 2 | Batch | 64 |  | 다른 페이지에서 발견 (p.5) |');
  });

  it('formats synthesis summary metrics and table cards', () => {
    const synthesis: SynthesisResult = {
      paper_id: 1,
      problem_sentence: 'Problem text.',
      method_sentence: 'Method text.',
      key_metrics: [{ label: 'Acc', value: '95', unit: '%', evidence: 'Table 1' }],
      equations: [],
      result_figures: [],
      key_parameters: [],
      equation_count: 0,
      dropped: {},
      model_used: null,
      cost_usd: null,
      created_at: null,
    };
    expect(formatSynthesisSummaryText(synthesis)).toContain('**Acc:** 95%');

    const table: Table = {
      id: 1,
      paper_id: 1,
      table_num: 'Table 2',
      page_number: 4,
      caption: 'Ablation results',
      markdown_text: '| A | B |\n|---|---|\n| 1 | 2 |',
    };
    expect(formatTableCardText(table)).toBe(
      'Table 2 (p.4)\n\nAblation results\n\n| A | B |\n|---|---|\n| 1 | 2 |',
    );
  });

  it('formats terminology list and comparison table', () => {
    const terms: TerminologyEntry[] = [
      { term: 'VLA', korean: '시각-언어-행동', definition: 'Unified policy', scope: 'paper', page: 2 },
      { term: 'RL', korean: '강화학습', definition: 'Reward optimization', scope: 'field', page: null },
    ];
    expect(formatTerminologyListText(terms)).toContain('VLA (시각-언어-행동): Unified policy [이 논문 · p.2]');
    const cmp = formatTerminologyComparisonText(terms);
    expect(cmp).toContain('| 항목 | VLA | RL |');
    expect(cmp).toContain('| 원문 | p.2 | 페이지 미확인 |');
  });

  it('formats chat transcripts skipping reset markers and blank items', () => {
    const items: DiscussionItem[] = [
      { id: '1', kind: 'user', content: '이 논문의 핵심은?', status: 'complete' },
      { id: '2', kind: 'reset', content: '', status: 'complete', resetReason: 'manual' },
      { id: '3', kind: 'sasoo', content: '핵심은 **X**예요.', status: 'complete' },
      { id: '4', kind: 'sasoo', content: '   ', status: 'streaming' },
    ];
    expect(formatChatTranscriptText(items)).toBe('사용자: 이 논문의 핵심은?\n\n사수: 핵심은 **X**예요.');
  });

  it('strips ==highlight== and ++underline++ syntax including single plus signs while keeping C++ and inline code intact', () => {
    const exported = formatDeepDiveText({
      solution: '이 구조는 ==추론 비용을 줄여요==. ++a + b 조건++에서 C++과 G++ 및 `==keep==` `++code++`를 그대로 둬요.',
    });
    expect(exported).toContain('이 구조는 추론 비용을 줄여요.');
    expect(exported).toContain('a + b 조건에서 C++과 G++');
    expect(exported).not.toContain('==추론 비용을 줄여요==');
    expect(exported).not.toContain('++a + b 조건++');
    expect(exported).toContain('`==keep==`');
    expect(exported).toContain('`++code++`');
  });
});
