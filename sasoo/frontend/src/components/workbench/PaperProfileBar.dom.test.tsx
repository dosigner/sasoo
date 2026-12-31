// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import {
  ApiError,
  type PaperSkimView,
  type ReadingSessionView,
} from '@/lib/api';
import PaperProfileBar from './PaperProfileBar';

const mocks = vi.hoisted(() => ({
  createReadingSession: vi.fn(),
  overrideReadingSession: vi.fn(),
}));

vi.mock('@/lib/api', async (actual) => ({
  ...(await actual<typeof import('@/lib/api')>()),
  createReadingSession: mocks.createReadingSession,
  overrideReadingSession: mocks.overrideReadingSession,
}));

// Keep Radix Select interactions deterministic in jsdom while exercising real props/options.
vi.mock('@/components/ui', async (actual) => {
  const real = await actual<typeof import('@/components/ui')>();
  return {
    ...real,
    Select: ({
      value,
      onValueChange,
      options,
      disabled,
      'aria-label': ariaLabel,
    }: {
      value: string;
      onValueChange: (v: string) => void;
      options: Array<{ value: string; label: string }>;
      disabled?: boolean;
      'aria-label'?: string;
    }) => (
      <select
        aria-label={ariaLabel}
        value={value}
        disabled={disabled}
        onChange={(e) => onValueChange(e.target.value)}
      >
        {options.map((opt) => (
          <option key={opt.value} value={opt.value}>
            {opt.label}
          </option>
        ))}
      </select>
    ),
  };
});

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

function baseSkim(overrides: Partial<PaperSkimView> = {}): PaperSkimView {
  return {
    paper_id: 8,
    document_revision: 'v1:abc123',
    source_index: {
      title: 'Wavefront Reconstruction with Diffractive Networks',
      venue: 'Nature Photonics',
      doi: '10.1000/optics',
      first_page_label: null,
      abstract_text: 'Abstract text',
      section_headings: ['Introduction', 'Methods', 'Results'],
      figure_captions: ['Figure 1. Setup', 'Figure 2. Results'],
      table_captions: ['Table 1. RMSE'],
      coverage: {
        total_pages: 10,
        extracted_chars: 28000,
        missing_sections: [],
        used_fallback_excerpts: false,
        text_deficient: false,
        reference_count: 34,
      },
    },
    local_domain_hints: {
      broad_domain: 'physics',
      sub_domains: ['optics'],
      source: 'local_skim',
    },
    familiarity: {
      familiarity: 'unfamiliar',
      recommended_quick_check: true,
      matched_areas: [],
      matched_topics: [],
      detected_broad_domain: 'physics',
      detected_sub_domains: ['optics'],
    },
    active_model: {
      provider: 'gemini',
      model: 'gemini-helium',
      display_name: 'Gemini Helium',
      profile_key: 'gemini:gemini-helium',
      has_api_key: true,
    },
    latest_session: null,
    ...overrides,
  };
}

function renderBar(props: React.ComponentProps<typeof PaperProfileBar>): HTMLElement {
  const container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(<PaperProfileBar {...props} />);
  });
  return container;
}

describe('PaperProfileBar', () => {
  it('renders flush editorial skim overview and honest text-deficient warning without card or glass chrome', () => {
    const skim = baseSkim({
      source_index: {
        ...baseSkim().source_index,
        coverage: {
          ...baseSkim().source_index.coverage,
          text_deficient: true,
        },
      },
    });
    const el = renderBar({ paperId: '8', skim });
    const bar = el.querySelector('[data-paper-profile-bar]')!;
    expect(bar.textContent).toContain('문서 개요');
    expect(bar.textContent).toContain('물리학 · 광학');
    expect(bar.textContent).toContain('10쪽');
    expect(bar.textContent).toContain('그림 2');
    expect(bar.textContent).toContain('표 1');
    expect(bar.textContent).toContain('참고문헌 34');
    expect(el.querySelector('[data-text-deficient-notice]')?.textContent).toContain('스캔 PDF');
    // PR #199 + Impeccable: flush divider layout (no floating card box, no blur/glass).
    expect(bar.className).not.toContain('backdrop-blur');
    expect(bar.className).not.toContain('glass');
    expect(bar.className).not.toContain('rounded-surface');
  });

  it('creates a session when absent and submits a classification override preserving original decision', async () => {
    const skim = baseSkim();
    const createdSession: ReadingSessionView = {
      session: {
        session_id: '11111111-1111-4111-8111-111111111111',
        owner: 'local',
        paper_id: 8,
        provider_profile: 'gemini:gemini-helium',
        policy_version: 'reading-policy-v1',
        document_revision: 'v1:abc123',
        state: 'skimmed',
        revision: 1,
        usage_unknown: false,
        last_error: null,
        created_at_ms: 1,
        updated_at_ms: 1,
      },
      active_model: skim.active_model,
      source_index: skim.source_index,
      local_domain_hints: skim.local_domain_hints,
      familiarity: skim.familiarity,
      paper_profile: null,
      effective_classification: null,
    };
    const updatedSession: ReadingSessionView = {
      ...createdSession,
      session: { ...createdSession.session, revision: 2 },
      effective_classification: {
        research_type: 'review',
        publication_format: 'conference_short',
        methodologies: ['synthesis'],
        broad_domain: 'physics',
        primary_sub_domain: 'optics',
        secondary_sub_domains: [],
        legacy_paper_type: 'review',
        overridden: true,
        plan_invalidated: true,
        needs_resolve: false,
        use_general_strategy: false,
      },
    };
    mocks.createReadingSession.mockResolvedValue(createdSession);
    mocks.overrideReadingSession.mockResolvedValue(updatedSession);
    const onSessionUpdated = vi.fn();

    const el = renderBar({ paperId: '8', skim, onSessionUpdated });

    act(() => {
      el.querySelector<HTMLButtonElement>('[data-profile-override-open]')!.click();
    });
    const typeSelect = el.querySelector<HTMLSelectElement>('select[aria-label="연구 성격"]')!;
    const formatSelect = el.querySelector<HTMLSelectElement>('select[aria-label="출판 형식"]')!;

    await act(async () => {
      typeSelect.value = 'review';
      typeSelect.dispatchEvent(new Event('change', { bubbles: true }));
      formatSelect.value = 'conference_short';
      formatSelect.dispatchEvent(new Event('change', { bubbles: true }));
    });

    await act(async () => {
      el.querySelector<HTMLButtonElement>('[data-profile-override-save]')!.click();
    });

    expect(mocks.createReadingSession).toHaveBeenCalledTimes(1);
    expect(mocks.overrideReadingSession).toHaveBeenCalledWith(
      '11111111-1111-4111-8111-111111111111',
      expect.objectContaining({
        expected_revision: 1,
        research_type: 'review',
        publication_format: 'conference_short',
        primary_sub_domain: 'optics',
      }),
    );
    expect(onSessionUpdated).toHaveBeenCalledWith(updatedSession);
  });

  it('renders structured 4-column classification metadata and handles 409 stale revision calmly', async () => {
    const base = baseSkim();
    const skim = baseSkim({
      latest_session: {
        session: {
          session_id: '22222222-2222-4222-8222-222222222222',
          owner: 'local',
          paper_id: 8,
          provider_profile: 'gemini:gemini-helium',
          policy_version: 'reading-policy-v1',
          document_revision: 'v1:abc123',
          state: 'screened',
          revision: 2,
          usage_unknown: false,
          last_error: null,
          created_at_ms: 1,
          updated_at_ms: 2,
        },
        active_model: base.active_model,
        source_index: base.source_index,
        local_domain_hints: base.local_domain_hints,
        familiarity: base.familiarity,
        paper_profile: null,
        effective_classification: {
          research_type: 'original',
          publication_format: 'letter',
          methodologies: ['theoretical'],
          broad_domain: 'physics',
          primary_sub_domain: 'optics',
          secondary_sub_domains: [],
          legacy_paper_type: 'letter',
          overridden: true,
          plan_invalidated: true,
          needs_resolve: false,
          use_general_strategy: false,
        },
      },
    });
    mocks.overrideReadingSession.mockRejectedValue(new ApiError(409, 'Stale revision'));

    const el = renderBar({ paperId: '8', skim });
    expect(el.textContent).toContain('문서 분류');
    expect(el.textContent).toContain('원저 연구');
    expect(el.textContent).toContain('레터');
    expect(el.textContent).toContain('이론');
    expect(el.querySelector('[data-profile-overridden]')?.className).not.toContain('text-accent');

    act(() => {
      el.querySelector<HTMLButtonElement>('[data-profile-override-open]')!.click();
    });
    await act(async () => {
      el.querySelector<HTMLButtonElement>('[data-profile-override-save]')!.click();
    });

    expect(el.querySelector('[role="alert"]')?.textContent).toContain('다른 화면에서 세션 상태가 바뀌었어요');
  });
});
