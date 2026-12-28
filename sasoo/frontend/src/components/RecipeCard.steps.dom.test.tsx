// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { act, type ReactNode } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import RecipeCard from './RecipeCard';
import { TooltipProvider } from '@/components/ui/Tooltip';

vi.mock('./amicro/CascadeIn', () => ({ default: ({ children }: { children: ReactNode }) => children }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

it('renders ten experimental steps with one number each and preserves their content', () => {
  const text = [
    'CIFAR-10과 ImageNet을 32×32, 64×64, 128×128로 준비해.',
    '픽셀을 [-1,1]로 변환하고 ϕ(y)=2^7(y+1) 보정을 적용해.',
    '5-layer, 512-neuron MLP와 UNet을 구성해.',
    't를 U[0,1]에서 샘플링해.',
    '식 21의 x1−(1−σmin)x0 target을 계산해.',
    '같은 architecture와 epoch 수로 CFM loss를 최적화해.',
    'βmin=0.1, βmax=20으로 설정해.',
    'Adam을 β1=0.9, β2=0.999, ε=1e-8로 설정해.',
    '32-bit와 16-bit mixed precision을 적용해.',
    't∈[0,1]에서 ODE를 적분해 φ1(x0)를 얻어.',
  ];
  const container = document.createElement('div');
  document.body.appendChild(container);
  const mounted = createRoot(container);
  root = mounted;
  act(() => mounted.render(<RecipeCard recipe={{
    paper_id: 1, model_used: null, created_at: null,
    recipe: { title: 'Flow Matching', steps: text.map((step, index) => `${index + 1}. ${step}`) },
  }} />));
  const items = [...container.querySelectorAll('ol > li')];
  expect(items).toHaveLength(10);
  expect(items.map((item) => item.textContent)).toEqual(text.map((step, index) => `${index + 1}.${step}`));
  expect(items[0].textContent).not.toContain('1.1.');
  expect(items[9].textContent).not.toContain('10.10.');
});

it('uses Korean headers, collapses repeated unverified pills into a summary strip, and preserves DEC-012 honesty', () => {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const mounted = createRoot(container);
  root = mounted;

  const parameters = Array.from({ length: 12 }, (_, idx) => ({
    name: `Param ${idx + 1}`,
    value: `${idx + 1}0`,
    unit: 'ms',
    notes: '',
  }));

  act(() =>
    mounted.render(
      <TooltipProvider>
        <RecipeCard
          recipe={{
            paper_id: 1,
            model_used: 'test',
            created_at: null,
            recipe: { title: 'Interactive Recipe', parameters },
            evidence: null,
          }}
        />
      </TooltipProvider>,
    ),
  );

  // No AI-slop 3px accent bar on heading
  expect(container.querySelector('h3')?.className).not.toContain('border-l-[3px]');

  // Korean headers (no English Parameter/Value)
  const headers = [...container.querySelectorAll('thead th')].map((th) => th.textContent?.trim());
  expect(headers).toEqual(['#', '파라미터', '값', '근거']);

  // Scroll container present and capped for >8 rows
  const scrollWrap = container.querySelector('[data-table-scroll="recipe-parameters"]');
  expect(scrollWrap).not.toBeNull();
  expect(scrollWrap?.className).toContain('sasoo-table-scroll--capped');

  // Top summary strip summarizes all-unverified instead of 12 repeated badges
  const summaryStrip = container.querySelector('[data-recipe-evidence-summary="true"]');
  expect(summaryStrip?.textContent).toContain('전체 12개 항목 · 검증 미실행');
  expect(container.querySelectorAll('tbody .badge')).toHaveLength(0);
  // Every row still has honest aria-label="검증 미실행"
  expect(container.querySelectorAll('tbody [aria-label="검증 미실행"]')).toHaveLength(12);

  // Markdown copy + CSV export are both present in parameter toolbar
  expect(container.textContent).toContain('Markdown');
  expect(container.textContent).toContain('CSV');
});

it('keeps confirmed vs other-page-found distinct in summary strip and rows (DEC-012)', () => {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const mounted = createRoot(container);
  root = mounted;

  act(() =>
    mounted.render(
      <TooltipProvider>
        <RecipeCard
          recipe={{
            paper_id: 1,
            model_used: 'test',
            created_at: null,
            recipe: {
              title: 'Anchored Recipe',
              parameters: [
                { name: 'LR', value: '1e-4', unit: '' },
                { name: 'Batch', value: '64', unit: '' },
              ],
            },
            evidence: {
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
                  matched_quote: 'learning rate 1e-4',
                  claimed_quote: 'learning rate 1e-4',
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
                  matched_page: 6,
                  claimed_page: 4,
                  matched_quote: 'batch size 64',
                  claimed_quote: 'batch size 64',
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
          }}
        />
      </TooltipProvider>,
    ),
  );

  const summary = container.querySelector('[data-recipe-evidence-summary="true"]')?.textContent ?? '';
  expect(summary).toContain('원문 확인 1건');
  expect(summary).toContain('다른 페이지에서 발견 1건');
});
