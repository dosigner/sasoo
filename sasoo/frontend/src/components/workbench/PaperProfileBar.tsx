import { useState, type ReactNode } from 'react';
import { AppIcon } from '@/components/icons';
import { Select } from '@/components/ui';
import {
  ApiError,
  createReadingSession,
  overrideReadingSession,
  type MethodologyKind,
  type PaperSkimView,
  type PublicationFormat,
  type ReadingSessionView,
  type ResearchType,
} from '@/lib/api';

const RESEARCH_TYPE_LABELS: Record<ResearchType, string> = {
  original: '원저 연구',
  review: '리뷰·서베이',
  tutorial: '튜토리얼',
  perspective: '관점·논평',
  unknown: '미확인',
};

const FORMAT_LABELS: Record<PublicationFormat, string> = {
  journal_article: '저널 논문',
  letter: '레터',
  conference_full: '학회 장편',
  conference_short: '학회 단편',
  preprint: '프리프린트',
  unknown: '미확인',
};

const METHODOLOGY_LABELS: Record<MethodologyKind, string> = {
  theoretical: '이론',
  experimental: '실험',
  computational: '계산·시뮬레이션',
  synthesis: '종합·비교',
};

const BROAD_DOMAIN_LABELS: Record<string, string> = {
  physics: '물리학',
  mathematics_and_statistics: '수학·통계',
  computer_science_and_ai: '컴퓨터과학·AI',
  electrical_and_electronic_engineering: '전기·전자공학',
  mechanical_engineering_and_robotics: '기계·로보틱스',
  materials_science: '재료공학',
  chemistry: '화학',
  biology_and_life_sciences: '생명과학',
  medicine_and_health: '의학·보건',
  earth_and_environmental_sciences: '지구·환경과학',
  social_sciences: '사회과학',
  humanities: '인문학',
  general_interdisciplinary: '일반·융합',
};

const SUB_DOMAIN_LABELS: Record<string, string> = {
  general: '일반',
  optics: '광학',
  machine_learning: '머신러닝',
  communication: '통신',
  control: '제어',
  electronics: '전자회로',
  life_sciences: '생명과학',
};

const RESEARCH_TYPE_OPTIONS = (Object.keys(RESEARCH_TYPE_LABELS) as ResearchType[]).map((value) => ({
  value,
  label: RESEARCH_TYPE_LABELS[value],
}));

const FORMAT_OPTIONS = (Object.keys(FORMAT_LABELS) as PublicationFormat[]).map((value) => ({
  value,
  label: FORMAT_LABELS[value],
}));

const SUB_DOMAIN_OPTIONS = Object.entries(SUB_DOMAIN_LABELS).map(([value, label]) => ({
  value,
  label,
}));

export interface PaperProfileBarProps {
  paperId: string;
  skim: PaperSkimView;
  canMutate?: boolean;
  headerAction?: ReactNode;
  onSessionUpdated?: (session: ReadingSessionView) => void;
}

export function formatDomainLabel(broadDomain: string, subDomains: string[]): string {
  const broad = BROAD_DOMAIN_LABELS[broadDomain] ?? broadDomain;
  const subs = subDomains
    .filter((id) => id && id !== 'general')
    .map((id) => SUB_DOMAIN_LABELS[id] ?? id);
  return subs.length > 0 ? `${broad} · ${subs.join(', ')}` : broad;
}

export default function PaperProfileBar({
  paperId,
  skim,
  canMutate = true,
  headerAction,
  onSessionUpdated,
}: PaperProfileBarProps) {
  const effective = skim.latest_session?.effective_classification ?? null;
  const coverage = skim.source_index.coverage;

  const [editing, setEditing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [researchType, setResearchType] = useState<ResearchType>(
    effective?.research_type ?? 'original',
  );
  const [publicationFormat, setPublicationFormat] = useState<PublicationFormat>(
    effective?.publication_format ?? 'journal_article',
  );
  const [primarySubDomain, setPrimarySubDomain] = useState<string>(
    effective?.primary_sub_domain ?? skim.local_domain_hints.sub_domains[0] ?? 'general',
  );

  const openEditor = () => {
    setResearchType(effective?.research_type ?? 'original');
    setPublicationFormat(effective?.publication_format ?? 'journal_article');
    setPrimarySubDomain(
      effective?.primary_sub_domain ?? skim.local_domain_hints.sub_domains[0] ?? 'general',
    );
    setError(null);
    setEditing(true);
  };

  const handleSaveOverride = async () => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      let currentSession = skim.latest_session;
      if (!currentSession) {
        currentSession = await createReadingSession(paperId, {
          request_id: `create-override-${paperId}-${Date.now()}`,
          bootstrap_from_legacy_screening: true,
        });
      }
      const updated = await overrideReadingSession(currentSession.session.session_id, {
        request_id: `override-${paperId}-${Date.now()}`,
        expected_revision: currentSession.session.revision,
        research_type: researchType,
        publication_format: publicationFormat,
        primary_sub_domain: primarySubDomain,
        reason: '요약 탭에서 사용자가 직접 분류를 수정했어요.',
      });
      onSessionUpdated?.(updated);
      setEditing(false);
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        setError('다른 화면에서 세션 상태가 바뀌었어요. 새로고침 후 다시 저장해 주세요.');
      } else {
        setError(err instanceof Error ? err.message : '분류를 저장하지 못했어요.');
      }
    } finally {
      setSaving(false);
    }
  };

  const structureSummaryParts: string[] = [];
  if (coverage.total_pages > 0) structureSummaryParts.push(`${coverage.total_pages}쪽`);
  if (skim.source_index.section_headings.length > 0) {
    structureSummaryParts.push(`섹션 ${skim.source_index.section_headings.length}`);
  }
  if (skim.source_index.figure_captions.length > 0) {
    structureSummaryParts.push(`그림 ${skim.source_index.figure_captions.length}`);
  }
  if (skim.source_index.table_captions.length > 0) {
    structureSummaryParts.push(`표 ${skim.source_index.table_captions.length}`);
  }
  if (coverage.reference_count > 0) {
    structureSummaryParts.push(`참고문헌 ${coverage.reference_count}`);
  }

  const domainDisplay = effective
    ? formatDomainLabel(effective.broad_domain, [
        effective.primary_sub_domain,
        ...effective.secondary_sub_domains,
      ])
    : formatDomainLabel(skim.local_domain_hints.broad_domain, skim.local_domain_hints.sub_domains);

  const methodDisplay = effective && effective.methodologies.length > 0
    ? effective.methodologies.map((m) => METHODOLOGY_LABELS[m]).join(', ')
    : '미확인';

  return (
    <section
      data-paper-profile-bar
      aria-label="문서 구조와 분류"
      className="border-b border-border/45 pb-4"
    >
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1">
          <h4 className="text-sm font-semibold tracking-tight text-fg">
            {effective ? '문서 분류' : '문서 개요'}
          </h4>
          {effective?.overridden && (
            <span
              data-profile-overridden
              className="inline-flex items-center gap-1.5 text-xs text-fg-muted"
            >
              <span className="h-1.5 w-1.5 rounded-full bg-fg-secondary" aria-hidden="true" />
              직접 수정됨 · 원래 판정 보존
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {canMutate && (
            <button
              type="button"
              data-profile-override-open
              aria-expanded={editing}
              onClick={() => (editing ? setEditing(false) : openEditor())}
              className="inline-flex min-h-8 items-center rounded-control border border-border/75 bg-bg/65 px-2.5 text-xs font-medium text-fg-secondary transition-colors duration-150 hover:border-border hover:bg-surface-hover hover:text-fg active:scale-[0.96] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
            >
              {editing ? '닫기' : '분류 수정'}
            </button>
          )}
          {headerAction}
        </div>
      </div>

      {effective ? (
        <>
          <dl className="mt-3 grid grid-cols-2 gap-x-5 gap-y-2.5 sm:grid-cols-4">
            <div className="min-w-0">
              <dt className="text-2xs font-medium text-fg-muted">성격</dt>
              <dd className="mt-0.5 truncate text-sm font-semibold text-fg" title={RESEARCH_TYPE_LABELS[effective.research_type]}>
                {RESEARCH_TYPE_LABELS[effective.research_type]}
              </dd>
            </div>
            <div className="min-w-0">
              <dt className="text-2xs font-medium text-fg-muted">형식</dt>
              <dd className="mt-0.5 truncate text-sm font-semibold text-fg" title={FORMAT_LABELS[effective.publication_format]}>
                {FORMAT_LABELS[effective.publication_format]}
              </dd>
            </div>
            <div className="min-w-0">
              <dt className="text-2xs font-medium text-fg-muted">방법론</dt>
              <dd className="mt-0.5 truncate text-sm font-semibold text-fg" title={methodDisplay}>
                {methodDisplay}
              </dd>
            </div>
            <div className="min-w-0">
              <dt className="text-2xs font-medium text-fg-muted">분야</dt>
              <dd className="mt-0.5 truncate text-sm font-semibold text-fg" title={domainDisplay}>
                {domainDisplay}
              </dd>
            </div>
          </dl>

          {structureSummaryParts.length > 0 && (
            <div className="mt-3 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-fg-muted tabular-nums">
              <span className="font-medium text-fg-secondary">문서 구성</span>
              {structureSummaryParts.map((part, idx) => (
                <span key={part} className="inline-flex items-center gap-2">
                  {idx > 0 && <span className="text-fg-muted/50" aria-hidden="true">·</span>}
                  <span>{part}</span>
                </span>
              ))}
            </div>
          )}
        </>
      ) : (
        <dl className="mt-3 grid grid-cols-1 gap-x-6 gap-y-2.5 sm:grid-cols-2">
          <div className="min-w-0">
            <dt className="text-2xs font-medium text-fg-muted">예상 분야</dt>
            <dd className="mt-0.5 truncate text-sm font-semibold text-fg" title={domainDisplay}>
              {domainDisplay}
            </dd>
          </div>
          {structureSummaryParts.length > 0 && (
            <div className="min-w-0">
              <dt className="text-2xs font-medium text-fg-muted">문서 구성</dt>
              <dd className="mt-0.5 flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-sm font-medium text-fg tabular-nums">
                {structureSummaryParts.map((part, idx) => (
                  <span key={part} className="inline-flex items-center gap-1.5">
                    {idx > 0 && <span className="text-fg-muted/55" aria-hidden="true">·</span>}
                    <span>{part}</span>
                  </span>
                ))}
              </dd>
            </div>
          )}
        </dl>
      )}

      {coverage.text_deficient && (
        <p
          role="status"
          data-text-deficient-notice
          className="mt-2.5 flex items-start gap-1.5 text-xs leading-5 text-warning-fg"
        >
          <AppIcon name="warning" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warning" aria-hidden="true" />
          <span>추출된 본문 텍스트가 적어요. 스캔 PDF라면 분석 전 원문을 직접 확인해 주세요.</span>
        </p>
      )}

      {editing && (
        <div
          data-profile-override-form
          className="mt-3.5 space-y-3 rounded-surface border border-border/65 bg-bg/70 p-3.5"
        >
          <div className="grid gap-3 sm:grid-cols-3">
            <div className="space-y-1">
              <span className="block text-2xs font-medium text-fg-muted">연구 성격</span>
              <Select
                aria-label="연구 성격"
                value={researchType}
                onValueChange={(value) => setResearchType(value as ResearchType)}
                options={RESEARCH_TYPE_OPTIONS}
                disabled={saving}
                className="text-xs"
              />
            </div>

            <div className="space-y-1">
              <span className="block text-2xs font-medium text-fg-muted">출판 형식</span>
              <Select
                aria-label="출판 형식"
                value={publicationFormat}
                onValueChange={(value) => setPublicationFormat(value as PublicationFormat)}
                options={FORMAT_OPTIONS}
                disabled={saving}
                className="text-xs"
              />
            </div>

            <div className="space-y-1">
              <span className="block text-2xs font-medium text-fg-muted">세부 분야</span>
              <Select
                aria-label="세부 분야"
                value={primarySubDomain}
                onValueChange={setPrimarySubDomain}
                options={SUB_DOMAIN_OPTIONS}
                disabled={saving}
                className="text-xs"
              />
            </div>
          </div>

          {error && (
            <p role="alert" className="text-xs leading-5 text-danger-fg">
              {error}
            </p>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
            <p className="text-xs text-fg-muted">
              원래 자동 판정은 그대로 두고, 이후 분석 계획에만 반영해요.
            </p>
            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={saving}
                onClick={() => {
                  setEditing(false);
                  setError(null);
                }}
                className="btn-ghost px-3 py-1.5 text-xs"
              >
                취소
              </button>
              <button
                type="button"
                data-profile-override-save
                disabled={saving}
                onClick={() => void handleSaveOverride()}
                className="btn-primary px-3 py-1.5 text-xs disabled:opacity-60"
              >
                {saving ? '저장하는 중...' : '분류 저장'}
              </button>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
