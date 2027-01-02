import { analysisIsActive, runtimeStatusCopy } from './analysisRuntime';
import type {
  ArtifactStatus,
  AnalysisPhase,
  AnalysisResults,
  AnalysisStatus,
  CostSummary,
  Figure,
  Paper,
  PhaseStatusValue,
  Recipe,
  StageCompletion,
  Table,
  VisualizationPlan,
} from '@/lib/api';
import { getAgentMeta } from '@/lib/agents';
import { attachEvidence, parseRecipeParameters, summarizeAnchoredEvidence } from '@/lib/evidence';
import { S } from '@/lib/strings';

type PhaseTone = 'primary' | 'muted' | 'practical';

export interface MetaItem {
  label: string;
  value: string;
  accent?: boolean;
}

export interface PhaseSummary {
  summaryLine: string | null;
  /** visual 전용 보조 줄. 모델의 quality_summary가 개수와 모순되지 않을 때만 채워진다. */
  detailLine?: string | null;
  /** visual 전용. 그림 탭 헤더가 쓰는, 그림 개수 중심 문장. */
  figureLine?: string;
  /** visual 전용. 표 탭 헤더가 쓰는, 표 개수 중심 문장. */
  tableLine?: string;
  collapsedMeta: Array<string | { text: string; accent?: boolean }>;
  expandedMeta: string[];
  metaItems: MetaItem[];
  tone: PhaseTone;
}

// 모델이 만든 visual.quality_summary가 앱이 이미 아는 figureCount/tableCount와
// 모순되는지 판정하는 순수 함수. 개수가 1개 이상인데 서술에 부정 표현이 섞이면
// (예: "그림과 표를 추출하지 못했다") 모순으로 보고 렌더링에서 제외한다.
const QUALITY_SUMMARY_NEGATION_MARKERS = ['추출하지 못', '찾지 못', '없', 'not extracted', 'no figure', 'no table', 'not found'];

export function qualitySummaryContradictsCounts(
  qualitySummary: string,
  figureCount: number,
  tableCount: number,
): boolean {
  if (figureCount <= 0 && tableCount <= 0) return false;
  const text = qualitySummary.trim().toLowerCase();
  if (!text) return false;
  return QUALITY_SUMMARY_NEGATION_MARKERS.some((marker) => text.includes(marker.toLowerCase()));
}

// screening 메타 그리드 값 한국어 매핑. AnalysisResults.screening의 원본 필드(estimated_complexity,
// is_experimental)를 그대로 쓰지 않고 여기서 한 번 한국어 라벨로 옮긴다.
const COMPLEXITY_LABELS: Record<string, string> = {
  high: '높음',
  medium: '보통',
  low: '낮음',
};

const METHODOLOGY_LABELS = {
  experimental: '실험 논문',
  nonExperimental: '비실험 논문',
} as const;

const PAPER_TYPE_LABELS: Record<string, string> = {
  article: 'Article',
  letter: 'Letter',
  review: 'Review',
};

// M1: screening.domain 표시용 한국어 라벨. 백엔드 enum(api/analysis_routes.py의
// SCREENING 스키마 "optics"|"bio"|"ai_ml"|"ee"|"general")에 맞춘 전용 맵이다.
// S.areas(연구자 프로필 관심 분야, optics_photonics 등)는 키 체계가 달라 재사용할 수 없다.
// 맵에 없는 값(모델이 스키마 밖 값을 내보낸 경우)은 원본 문자열을 그대로 표시한다.
export const DOMAIN_LABELS: Record<string, string> = {
  optics: '광학',
  bio: '바이오',
  ai_ml: 'AI·머신러닝',
  ee: '전기·전자',
  general: '일반',
};

export function paperFieldLabel(paper: Pick<Paper, 'domain' | 'openalex_field'>): string {
  return paper.openalex_field?.trim() || DOMAIN_LABELS[paper.domain] || paper.domain || '—';
}

export type WorkbenchStatusTone = 'accent' | 'success' | 'warning' | 'danger';

export type StepSegmentStatus =
  | PhaseStatusValue
  | 'missing'
  | 'unsupported';

export interface StepSegmentVM {
  id: StageCompletion['stage'];
  group: 'core' | 'deliverable';
  label: string;
  shortLabel: string;
  status: StepSegmentStatus;
  reason: string | null;
}

export interface StepSegmentsGroup {
  core: StepSegmentVM[];
  deliverables: StepSegmentVM[];
}

export interface WorkbenchStatusSummary {
  runStateLabel: string;
  trustStateLabel: string;
  nextActionLabel: string;
  currentPhaseLabel: string;
  completedCount: number;
  skippedCount: number;
  totalCount: number;
  /** 완료된 phase 중 현재 설정과 다른 모델로 분석된 결과가 있으면 그 모델명(스펙 §D). */
  staleModel: string | null;
  progressRatio: number;
  // 헤더 칩·우측 패널 상태부가 실제로 보여줘야 하는 라벨/톤. trustStateLabel은
  // 항상 채워지는 폴백값이라 `trustStateLabel || runStateLabel` 식은 늘 trustStateLabel로만
  // 귀결돼 분석 전/진행 중/실패/취소가 화면에서 사라진다 — 이를 대신하는 표시용 필드다.
  displayStatusLabel: string;
  statusTone: WorkbenchStatusTone;
}

// 상태부 진행 레일에 쓰는 단계명. ProgressTracker의 단계 리스트 라벨도 이 명칭을
// 재사용해 상태부 진행 레일과 표기를 통일한다.
export const STAGE_NAMES: string[] = ['스크리닝', '인용 분석', '시각 자료', '레시피', '심층 분석'];

// I8: currentPhaseLabel(진행 중 문구용)도 STAGE_NAMES와 동일한 단계명을 쓴다.
// 예전엔 visual만 'Figure 검토'로 따로 불러 상태부·진행 레일과 표기가 어긋났다.
export const PHASE_LABELS: Record<AnalysisPhase, string> = {
  screening: STAGE_NAMES[0],
  citation: STAGE_NAMES[1],
  visual: STAGE_NAMES[2],
  recipe: STAGE_NAMES[3],
  deep_dive: STAGE_NAMES[4],
};

export const STAGE_LABELS: Record<StageCompletion['stage'], string> = {
  screening: STAGE_NAMES[0],
  citation: STAGE_NAMES[1],
  visual: STAGE_NAMES[2],
  recipe: STAGE_NAMES[3],
  deep_dive: STAGE_NAMES[4],
  synthesis: '종합',
  visualization: '시각화',
  review_map: '리뷰 지도',
};

const STAGE_SHORT_LABELS: Record<StageCompletion['stage'], string> = {
  screening: '스크리닝',
  citation: '인용',
  visual: '시각',
  recipe: '레시피',
  deep_dive: '심층',
  synthesis: '종합',
  visualization: '시각화',
  review_map: '리뷰 지도',
};

const CORE_STAGE_ORDER: ReadonlyArray<AnalysisPhase> = [
  'screening',
  'citation',
  'visual',
  'recipe',
  'deep_dive',
];

const DELIVERABLE_STAGE_ORDER: ReadonlyArray<'synthesis' | 'visualization' | 'review_map'> = [
  'synthesis',
  'visualization',
  'review_map',
];

export function buildStepSegments(status: AnalysisStatus | null): StepSegmentsGroup {
  const phaseMap = new Map(status?.phases.map((p) => [p.phase, p]) ?? []);
  const checkMap = new Map(status?.completion_checks?.map((c) => [c.stage, c]) ?? []);

  const core: StepSegmentVM[] = CORE_STAGE_ORDER.map((stage) => {
    const phase = phaseMap.get(stage);
    const check = checkMap.get(stage);
    let resolvedStatus: StepSegmentStatus = phase?.status ?? 'pending';
    if (resolvedStatus !== 'running' && check) {
      if (check.status !== 'completed' || !phase) {
        resolvedStatus = check.status;
      }
    }
    const reason = (check?.reason?.trim() || phase?.error_message?.trim() || null);
    return {
      id: stage,
      group: 'core',
      label: check?.label || STAGE_LABELS[stage],
      shortLabel: STAGE_SHORT_LABELS[stage],
      status: resolvedStatus,
      reason,
    };
  });

  const deliverables: StepSegmentVM[] = DELIVERABLE_STAGE_ORDER
    .filter((stage) => checkMap.has(stage))
    .map((stage) => {
      const check = checkMap.get(stage)!;
      return {
        id: stage,
        group: 'deliverable',
        label: check.label || STAGE_LABELS[stage],
        shortLabel: STAGE_SHORT_LABELS[stage],
        status: check.status,
        reason: check.reason?.trim() || null,
      };
    });

  return { core, deliverables };
}

function percent(value: unknown): string | null {
  if (typeof value !== 'number' || Number.isNaN(value)) return null;
  const normalized = value <= 1 ? value * 100 : value;
  return `${Math.round(normalized)}%`;
}

function shortText(value: unknown, fallback: string): string {
  if (typeof value !== 'string' || !value.trim()) return fallback;
  const trimmed = value.trim().replace(/\s+/g, ' ');
  return trimmed.length > 88 ? `${trimmed.slice(0, 85)}...` : trimmed;
}

function countList(value: unknown): number {
  return Array.isArray(value) ? value.length : 0;
}

export function buildPhaseSummary(
  phase: 'screening' | 'citation' | 'visual' | 'recipe' | 'deep_dive',
  results: AnalysisResults | null,
  recipe: Recipe | null,
  figures: Figure[],
  tables: Table[],
  visualizations: VisualizationPlan | null,
): PhaseSummary {
  if (!results || (phase === 'citation' && !results.citation)) {
    return {
      summaryLine: null,
      collapsedMeta: [],
      expandedMeta: [],
      metaItems: [],
      tone: phase === 'screening' ? 'primary' : phase === 'visual' || phase === 'recipe' ? 'practical' : 'muted',
    };
  }

  const screening = results.screening ?? {};
  const citation = results.citation ?? {};
  const visual = results.visual ?? {};
  const deepDive = results.deep_dive ?? {};
  const recipeResult = recipe?.recipe ?? results.recipe ?? {};

  if (phase === 'screening') {
    const domainLabel =
      typeof screening.domain === 'string' && screening.domain.trim()
        ? DOMAIN_LABELS[screening.domain.trim()] ?? screening.domain.trim()
        : null;
    const domain = domainLabel ?? '미분류';
    const relevance = percent(screening.relevance_score);
    const agent = typeof screening.agent_recommended === 'string' ? screening.agent_recommended : null;
    const rawDomain = domainLabel;
    const methodologyLabel =
      screening.is_experimental === true
        ? METHODOLOGY_LABELS.experimental
        : screening.is_experimental === false
          ? METHODOLOGY_LABELS.nonExperimental
          : null;
    // 백엔드 _paper_type과 같은 대체 규칙. 단, 과거 행을 Article로 단정하지 않는다.
    const paperType = typeof screening.paper_type === 'string'
      ? screening.paper_type
      : screening.methodology_type === 'review' ? 'review' : null;
    const paperTypeLabel = paperType ? PAPER_TYPE_LABELS[paperType] ?? null : null;
    const complexityLabel =
      typeof screening.estimated_complexity === 'string' ? COMPLEXITY_LABELS[screening.estimated_complexity] ?? null : null;
    const metaItems: MetaItem[] = [
      rawDomain ? { label: '분야', value: rawDomain } : null,
      paperTypeLabel ? { label: '유형', value: paperTypeLabel } : null,
      relevance ? { label: '관련도', value: relevance, accent: true } : null,
      methodologyLabel ? { label: '방법론', value: methodologyLabel } : null,
      complexityLabel ? { label: '복잡도', value: complexityLabel } : null,
    ].filter((item): item is MetaItem => item !== null);
    return {
      summaryLine: shortText(screening.summary, '논문의 핵심 맥락을 정리해요.'),
      collapsedMeta: ([
        domain,
        relevance ? { text: `관련도 ${relevance}`, accent: true } : null,
        agent ? `추천 ${getAgentMeta(agent)?.name ?? agent}` : null,
      ] as Array<string | { text: string; accent?: boolean } | null>).filter(
        (item): item is string | { text: string; accent?: boolean } => item !== null,
      ),
      expandedMeta: [],
      metaItems,
      tone: 'primary',
    };
  }

  if (phase === 'citation') {
    const totalRefs = typeof citation.total_references === 'number' ? citation.total_references : 0;
    const style = typeof citation.citation_style === 'string' ? citation.citation_style : '';
    const selfCount = typeof citation.self_citation_count === 'number' ? citation.self_citation_count : null;
    return {
      summaryLine: shortText(citation.summary, totalRefs > 0 ? '참고문헌 구조를 빠르게 훑어볼 수 있어요.' : '참고문헌 정보를 찾지 못했어요.'),
      collapsedMeta: [
        totalRefs > 0 ? `${totalRefs}개 참고문헌` : '참고문헌 없음',
        style,
        selfCount != null ? `자기 인용 ${selfCount}` : '',
      ].filter(Boolean),
      expandedMeta: [
        countList(citation.top_cited) > 0 ? `주요 인용 ${countList(citation.top_cited)}건` : '',
        Object.keys((citation.citation_distribution as Record<string, number> | undefined) ?? {}).length > 0 ? '섹션 분포 포함' : '',
      ].filter(Boolean),
      metaItems: [],
      tone: 'muted',
    };
  }

  if (phase === 'visual') {
    const figureCount =
      Number(visual.extracted_figure_count ?? visual.figure_count ?? figures.length);
    const tableCount =
      Number(visual.extracted_table_count ?? visual.tables_found ?? tables.length);

    // 첫 줄은 앱이 확실히 아는 사실(figureCount/tableCount)로만 만든다. 모델의
    // quality_summary는 이 개수와 모순될 수 있어(예: 실제로 뽑았는데 "추출 못함"이라고
    // 서술) 보조 문장(detailLine)으로 강등하고, 모순이면 아예 숨긴다.
    const none = results.visual ? S.workbench.visualSummary.none : S.workbench.visualSummary.pending;
    const summaryLine =
      figureCount > 0 && tableCount > 0
        ? S.workbench.visualSummary.both(figureCount, tableCount)
        : figureCount > 0
          ? S.workbench.visualSummary.figuresOnly(figureCount)
          : tableCount > 0
            ? S.workbench.visualSummary.tablesOnly(tableCount)
            : none;

    const figureLine =
      figureCount > 0
        ? S.workbench.visualSummary.figureTabCount(figureCount)
        : tableCount > 0
          ? S.workbench.visualSummary.figureTabNone
          : none;

    const tableLine =
      tableCount > 0
        ? S.workbench.visualSummary.tableTabCount(tableCount)
        : figureCount > 0
          ? S.workbench.visualSummary.tableTabNone
          : none;

    const rawQualitySummary = typeof visual.quality_summary === 'string' ? visual.quality_summary.trim() : '';
    const detailLine =
      rawQualitySummary && !qualitySummaryContradictsCounts(rawQualitySummary, figureCount, tableCount)
        ? shortText(rawQualitySummary, '')
        : null;

    return {
      summaryLine,
      detailLine,
      figureLine,
      tableLine,
      collapsedMeta: [
        `추출 그림 ${figureCount}개`,
        `추출 표 ${tableCount}개`,
        typeof visual.equations_found === 'number' ? `수식 ${visual.equations_found}` : '',
      ].filter(Boolean),
      expandedMeta: [
        '원문 전체 개수는 확인되지 않았어요.',
        countList(visual.diagram_types) > 0 ? `유형 ${countList(visual.diagram_types)}개` : '',
        countList(visual.key_findings_from_visuals) > 0 ? `핵심 발견 ${countList(visual.key_findings_from_visuals)}개` : '',
      ].filter(Boolean),
      metaItems: [],
      tone: 'practical',
    };
  }

  if (phase === 'recipe') {
    const params = Array.isArray(recipeResult.parameters) ? recipeResult.parameters.length : 0;
    const confidence = percent(recipeResult.confidence);
    const title = typeof recipeResult.title === 'string' ? recipeResult.title : '';

    // 상단 요약줄에 title을 그대로 쓰면 바로 아래 RecipeCard 본문 제목과 같은 문장이
    // 두 번 나온다(중복). 대신 파라미터 수·근거 확인 수라는 사실 요약으로 채운다.
    // RecipeCard.tsx의 evidenceCounts와 동일하게 attachEvidence(파싱→fail-closed 앵커
    // 결합)를 거쳐 계산해, 화면 표에 실제로 보이는 숫자와 어긋나지 않게 한다. recipe
    // 객체(evidence 포함) 없이 results.recipe만 있는 경우엔 근거 수를 계산할 수 없어
    // 고정 문구로 대체한다.
    const evidenceCounts = recipe
      ? summarizeAnchoredEvidence(
          attachEvidence(parseRecipeParameters(recipeResult.parameters), recipe.evidence ?? null),
        )
      : null;
    const summaryLine =
      params > 0
        ? evidenceCounts
          ? `파라미터 ${params}개, 근거 확인 ${evidenceCounts.verified}건`
          : '재현 파라미터와 근거를 정리했어요.'
        : recipe || results.recipe
          ? '레시피 정보를 더 확인해야 해요.'
          : S.recipe.pending;

    return {
      summaryLine,
      collapsedMeta: [
        title ? '레시피 추출됨' : recipe ? '레시피 준비됨' : '레시피 없음',
        params > 0 ? `파라미터 ${params}개` : '파라미터 없음',
        confidence ? `신뢰도 ${confidence}` : '',
      ].filter(Boolean),
      expandedMeta: [
        countList(recipeResult.materials) > 0 ? `재료 ${countList(recipeResult.materials)}개` : '',
        countList(recipeResult.steps) > 0 ? `절차 ${countList(recipeResult.steps)}단계` : '',
      ].filter(Boolean),
      metaItems: [],
      tone: 'practical',
    };
  }

  const strengths = countList(deepDive.strengths);
  const weaknesses = countList(deepDive.weaknesses);
  const vizCount = visualizations?.items.length ?? 0;

  return {
    // 신 스키마는 problem_definition, 구 캐시는 detailed_analysis가 요약줄이 된다.
    summaryLine: shortText(
      (typeof deepDive.problem_definition === 'string' && deepDive.problem_definition.trim())
        ? deepDive.problem_definition
        : deepDive.detailed_analysis,
      vizCount > 0 ? '심층 분석과 시각화를 준비했어요.' : '심층 분석 결과를 정리했어요.',
    ),
    collapsedMeta: [
      vizCount > 0 ? `시각화 ${vizCount}개` : '시각화 대기',
      strengths > 0 ? `강점 ${strengths}` : '',
      weaknesses > 0 ? `약점 ${weaknesses}` : '',
    ].filter(Boolean),
    expandedMeta: [
      countList(deepDive.follow_up_questions) > 0 ? `후속 질문 ${countList(deepDive.follow_up_questions)}개` : '',
      countList(deepDive.practical_applications) > 0 ? `응용 ${countList(deepDive.practical_applications)}개` : '',
    ].filter(Boolean),
    metaItems: [],
    tone: 'muted',
  };
}

export function buildChatStarterPrompts({
  results,
  figures,
  recipe,
}: {
  results: AnalysisResults | null;
  figures: Figure[];
  recipe: Recipe | null;
}): string[] {
  const hasAnalysis = results && [
    results.screening, results.citation, results.visual, results.recipe, results.deep_dive,
  ].some(Boolean);
  if (!hasAnalysis && !recipe) {
    return [
      '무슨 문제를 해결하는 논문이야?',
      '읽기 전에 알아야 할 개념은?',
      '어디부터 읽으면 좋을까?',
    ];
  }
  const prompts = ['이 논문의 핵심 기여는?'];

  if (figures.length > 0) {
    prompts.push('이 figure가 의미하는 바는?');
  }

  if (recipe) {
    prompts.push('실험 재현 시 위험 요소는?');
  } else if (results?.deep_dive || results?.screening) {
    prompts.push('이 연구의 약점은 무엇인가?');
  }

  return prompts.slice(0, 3);
}

// 본문·시각 artifact가 아직 정리 중이거나 일부만 준비됐는지. trustStateLabel이 '결과 준비됨'
// 계열 폴백이 아닌 경고 라벨을 고르는 조건과 같다. 라벨 문자열 비교로 판정하면 문구만 바꿔도
// 조용히 깨지므로 상태값으로 판정한다.
// 서버가 아직 준비 중인 상태. error와 partial은 다시 불러와도 스스로 바뀌지 않으므로 제외한다.
export function artifactsPending(artifactStatus?: ArtifactStatus | null): boolean {
  return artifactStatus?.text_ready === false || artifactStatus?.visual_state === 'running';
}

export function artifactsUnsettled(artifactStatus?: ArtifactStatus | null): boolean {
  const visualState = artifactStatus?.visual_state;
  return artifactStatus?.text_ready === false
    || visualState === 'error'
    || visualState === 'running'
    || visualState === 'partial'
    || (artifactStatus?.text_ready === true && artifactStatus?.visual_ready === false);
}

// 상태부·헤더 칩이 실제로 표시할 라벨/톤을 고른다. trustStateLabel은 항상 채워지는
// 폴백값(마지막 폴백 '결과 준비됨')이라 `trustStateLabel || runStateLabel` 식은 도달
// 불가한 폴백이 된다 — pending/running/analyzing/error/cancelled는 runStateLabel(accent
// 또는 danger 톤)을, 그 외(완료·심층완료)는 trustStateLabel(success 톤)을 쓴다.
function pickDisplayStatus(
  runStateLabel: string,
  trustStateLabel: string,
  status: AnalysisStatus | null,
  terminalState?: 'cancelled' | null,
  hasIncompleteChecks = false,
): { displayStatusLabel: string; statusTone: WorkbenchStatusTone } {
  if (terminalState === 'cancelled') {
    return { displayStatusLabel: runStateLabel, statusTone: 'danger' };
  }
  if (!status || status.overall_status === 'pending') {
    return { displayStatusLabel: runStateLabel, statusTone: 'accent' };
  }
  if (status.overall_status === 'running' || status.overall_status === 'analyzing') {
    return { displayStatusLabel: runStateLabel, statusTone: 'accent' };
  }
  if (status.overall_status === 'error' || hasIncompleteChecks) {
    return {
      displayStatusLabel: runStateLabel,
      statusTone: runStateLabel === '부분 완료' ? 'warning' : 'danger',
    };
  }
  return { displayStatusLabel: trustStateLabel, statusTone: 'success' };
}

function buildWorkbenchStatusSummaryCore({
  status,
  artifactStatus,
  figures,
  tables,
  recipe,
  visualizations,
  terminalState,
}: {
  status: AnalysisStatus | null;
  artifactStatus?: ArtifactStatus | null;
  figures: Figure[];
  tables: Table[];
  recipe: Recipe | null;
  visualizations: VisualizationPlan | null;
  terminalState?: 'cancelled' | null;
}): Omit<WorkbenchStatusSummary, 'displayStatusLabel' | 'statusTone'> {
  const completionStates = status?.completion_checks?.length ? status.completion_checks : status?.phases;
  const totalCount = completionStates?.length ?? 5;
  const completedCount = completionStates?.filter((phase) => phase.status === 'completed').length ?? 0;
  const staleModel = status?.phases.find((phase) => Boolean(phase.stale_model))?.stale_model ?? null;
  // 건너뛴 단계도 끝난 단계다. 분자에서 빼면 하나만 건너뛰어도 완료 후 막대가 80%에 멈춘다.
  const skippedCount = completionStates?.filter((phase) => phase.status === 'skipped').length ?? 0;
  const settledCount = completedCount + skippedCount;
  const progressRatio = totalCount > 0 ? settledCount / totalCount : 0;
  const isActiveRun = Boolean(status && analysisIsActive(status) && terminalState !== 'cancelled');
  const runningPhases = status?.phases.filter((phase) => phase.status === 'running') ?? [];
  const currentPhase = status?.current_phase;
  const currentPhaseLabel =
    runningPhases.length > 1
      ? runningPhases.map((phase) => PHASE_LABELS[phase.phase]).join(' · ')
      : runningPhases.length === 1
        ? PHASE_LABELS[runningPhases[0].phase]
        : currentPhase
          ? PHASE_LABELS[currentPhase]
          : isActiveRun
            ? '분석 단계 준비 중'
            : '분석 대기';
  const runningStateLabel =
    runningPhases.length > 1
      ? `${runningPhases.length}개 단계 진행 중`
      : runningPhases.length === 1 || currentPhase
        ? `${currentPhaseLabel} 진행 중`
        : '분석 단계 준비 중';
  const hasIncompleteChecks = Boolean(
    status?.completion_checks?.some(
      (check) => check.status === 'missing' || check.status === 'partial' || check.status === 'error',
    ),
  );
  const hasFigures = figures.length > 0;
  const hasTables = tables.length > 0;
  const hasRecipe = Boolean(recipe);
  const hasVisualizations = Boolean(visualizations?.items.length);
  const textReady = artifactStatus?.text_ready;
  const visualReady = artifactStatus?.visual_ready;
  const visualState = artifactStatus?.visual_state;

  const fallbackTrustState = hasVisualizations
    ? '심층 분석 완료'
    : hasRecipe
      ? '레시피 검토 가능'
      : '결과 준비됨';
  const trustStateLabel =
    textReady === false
      ? '본문 준비 중'
      : visualState === 'error'
        ? '시각 자료 동기화 오류'
        : visualState === 'running'
          ? '시각 자료 동기화 중'
          : visualState === 'partial' || (textReady === true && visualReady === false)
            ? '시각 자료 일부만 준비됨'
            : fallbackTrustState;

  if (terminalState === 'cancelled') {
    return {
      runStateLabel: '취소됨',
      trustStateLabel,
      nextActionLabel: completedCount > 0 ? '끝낸 결과를 검토하거나 다시 분석하세요.' : '준비가 되면 분석을 다시 시작하세요.',
      currentPhaseLabel,
      completedCount,
      skippedCount,
      totalCount,
      staleModel,
      progressRatio,
    };
  }

  if (!status || status.overall_status === 'pending') {
    const nextActionLabel =
      textReady === false
        ? '본문 정리가 끝나면 요약, Figure/Table, 레시피를 순서대로 준비해요.'
        : visualState === 'running'
          ? '시각 자료를 동기화하고 있어요. 잠시 후 Figure/Table 탭을 확인하세요.'
          : visualState === 'error'
            ? '시각 artifact 동기화 상태를 확인한 뒤 다시 시도하세요.'
            : '분석을 시작하면 요약, Figure/Table, 레시피 흐름을 순서대로 준비해요.';
    return {
      runStateLabel: '분석 전',
      trustStateLabel,
      nextActionLabel,
      currentPhaseLabel,
      completedCount,
      skippedCount,
      totalCount,
      staleModel,
      progressRatio,
    };
  }

  if (status.overall_status === 'running' || status.overall_status === 'analyzing') {
    if (textReady === false) {
      return {
        runStateLabel: runningStateLabel,
        trustStateLabel,
        nextActionLabel: '본문 정리가 끝나면 핵심 주장과 토의가 열려요.',
        currentPhaseLabel,
        completedCount,
        skippedCount,
        totalCount,
        staleModel,
        progressRatio,
      };
    }
    if (visualState === 'error') {
      return {
        runStateLabel: runningStateLabel,
        trustStateLabel,
        nextActionLabel: hasFigures || hasTables
          ? '사용 가능한 Figure/Table을 먼저 검토하고 시각 artifact 상태를 다시 확인하세요.'
          : '시각 artifact 동기화 상태를 확인한 뒤 다시 시도하세요.',
        currentPhaseLabel,
        completedCount,
        skippedCount,
        totalCount,
        staleModel,
        progressRatio,
      };
    }
    if (visualState === 'running') {
      return {
        runStateLabel: runningStateLabel,
        trustStateLabel,
        nextActionLabel: hasFigures || hasTables
          ? '동기화가 계속되는 동안 현재 Figure/Table 결과를 먼저 검토하세요.'
          : '시각 자료를 동기화하고 있어요. Figure/Table 탭을 순서대로 채워요.',
        currentPhaseLabel,
        completedCount,
        skippedCount,
        totalCount,
        staleModel,
        progressRatio,
      };
    }
    if (visualState === 'partial' || (textReady === true && visualReady === false)) {
      return {
        runStateLabel: runningStateLabel,
        trustStateLabel,
        nextActionLabel: hasFigures || hasTables
          ? '준비한 Figure/Table부터 검토하고 부족한 시각 자료는 다시 확인하세요.'
          : '일부 시각 자료만 준비했어요. 동기화가 끝나면 Figure/Table 탭을 다시 확인하세요.',
        currentPhaseLabel,
        completedCount,
        skippedCount,
        totalCount,
        staleModel,
        progressRatio,
      };
    }
    if (hasRecipe) {
      return {
        runStateLabel: runningStateLabel,
        trustStateLabel,
        nextActionLabel: '재현 파라미터를 먼저 확인하고 필요한 질문을 정리하세요.',
        currentPhaseLabel,
        completedCount,
        skippedCount,
        totalCount,
        staleModel,
        progressRatio,
      };
    }
    if (hasFigures || hasTables) {
      return {
        runStateLabel: runningStateLabel,
        trustStateLabel,
        nextActionLabel: hasTables && !hasFigures
          ? '검출한 Table과 구조 복구 상태를 먼저 검토하세요.'
          : '주요 Figure와 Table을 먼저 검토하세요.',
        currentPhaseLabel,
        completedCount,
        skippedCount,
        totalCount,
        staleModel,
        progressRatio,
      };
    }
    if (completedCount > 0) {
      return {
        runStateLabel: runningStateLabel,
        trustStateLabel,
        nextActionLabel: '핵심 주장과 인용 맥락을 먼저 확인하세요.',
        currentPhaseLabel,
        completedCount,
        skippedCount,
        totalCount,
        staleModel,
        progressRatio,
      };
    }

    return {
      runStateLabel: runningStateLabel,
      trustStateLabel,
      nextActionLabel: '스크리닝이 끝나면 핵심 주장과 토의가 열려요.',
      currentPhaseLabel,
      completedCount,
      skippedCount,
      totalCount,
      staleModel,
      progressRatio,
    };
  }

  if (status.overall_status === 'error' || hasIncompleteChecks) {
    return {
      runStateLabel: completedCount > 0 ? '부분 완료' : '분석 실패',
      trustStateLabel,
      nextActionLabel: status.completion_checks?.length
        ? '단계별 산출물 확인에서 부족한 결과를 확인하세요. 저장된 결과는 계속 읽을 수 있어요.'
        : completedCount > 0 ? '남아 있는 결과를 검토한 뒤 재분석하세요.' : '설정을 확인한 뒤 다시 분석을 시작하세요.',
      currentPhaseLabel,
      completedCount,
      skippedCount,
      totalCount,
      staleModel,
      progressRatio,
    };
  }

  return {
    runStateLabel: '분석 완료',
    trustStateLabel,
    nextActionLabel: hasVisualizations
      ? '핵심 주장, Figure, Table, 레시피를 교차 검토하세요.'
      : '준비한 결과를 순서대로 검토하세요.',
    currentPhaseLabel,
    completedCount,
    skippedCount,
    totalCount,
    staleModel,
    progressRatio,
  };
}

export interface AnalysisConfirmCopy {
  title: string;
  providerLine: string | null;
  reanalyzeNotice: string | null;
  costLine: string | null;
  confirmLabel: string;
}

// 분석 확인 모달 문구. costSummary가 null이면 조회 전이거나 조회 실패한 것이므로
// 비용 줄은 숨긴다(추정값을 잘못 보여주는 것보다 안전) — per_paper_costs가 빈 배열로
// 정상 응답한 경우에만 "첫 분석" 추정 문구를 보여준다.
//
// avg/max는 "최근 N편"이 아니라 전체 이력 기준이다: per_paper_costs(backend
// api/settings.py)에는 날짜 필드가 없고 total_usd 내림차순으로만 정렬돼 있어 프론트에서
// 최근 순서를 재구성할 수 없다. 최근인 척하는 라벨보다 "전체 평균"이라는 정직한 라벨을 쓴다.
export function buildAnalysisConfirmCopy({
  isReanalyze,
  provider,
  costSummary,
}: {
  isReanalyze: boolean;
  provider: 'openai' | 'gemini' | 'anthropic' | null;
  costSummary: CostSummary | null;
}): AnalysisConfirmCopy {
  const providerName =
    provider === 'openai'
      ? S.workbench.analysisConfirm.providerOpenAI
      : provider === 'gemini'
        ? S.workbench.analysisConfirm.providerGemini
        : provider === 'anthropic'
          ? S.workbench.analysisConfirm.providerAnthropic
          : null;

  const hasHistory = Boolean(costSummary && costSummary.per_paper_costs.length > 0);
  const costLine = !costSummary
    ? null
    : costSummary.totals.total_cost_usd === null
      || (costSummary.totals.unknown_cost_count ?? 0) > 0
      || costSummary.per_paper_costs.some((paper) => (paper.unknown_cost_count ?? 0) > 0)
      || (hasHistory && costSummary.totals.avg_cost_per_paper === null)
    ? '비용 Unknown. 확인되지 않은 요청이 있어 평균과 최대 비용을 계산할 수 없어요.'
    : hasHistory && costSummary.totals.avg_cost_per_paper !== null
      ? S.workbench.analysisConfirm.costMeasured(
          costSummary.totals.avg_cost_per_paper.toFixed(3),
          Math.max(...costSummary.per_paper_costs.map((p) => p.total_usd)).toFixed(3),
        )
      : providerName
        ? S.workbench.analysisConfirm.costEstimate(providerName)
        : S.workbench.analysisConfirm.costEstimateGeneric;

  return {
    title: isReanalyze ? S.workbench.analysisConfirm.titleReanalyze : S.workbench.analysisConfirm.titleFirst,
    providerLine: providerName ? S.workbench.analysisConfirm.providerLine(providerName) : null,
    reanalyzeNotice: isReanalyze ? S.workbench.analysisConfirm.reanalyzeNotice : null,
    costLine,
    confirmLabel: isReanalyze
      ? S.workbench.analysisConfirm.confirmReanalyze
      : S.workbench.analysisConfirm.confirmFirst,
  };
}

export function buildWorkbenchStatusSummary(params: {
  status: AnalysisStatus | null;
  artifactStatus?: ArtifactStatus | null;
  figures: Figure[];
  tables: Table[];
  recipe: Recipe | null;
  visualizations: VisualizationPlan | null;
  terminalState?: 'cancelled' | null;
}): WorkbenchStatusSummary {
  if (params.status?.overall_status === 'cancelled') params = { ...params, terminalState: 'cancelled' };
  const core = buildWorkbenchStatusSummaryCore(params);
  const runtime = runtimeStatusCopy(params.status);
  if (runtime) {
    const resolvedTone: WorkbenchStatusTone =
      runtime.label === '부분 완료' ? 'warning' : runtime.tone;
    return {
      ...core, runStateLabel: runtime.label, displayStatusLabel: runtime.label,
      nextActionLabel: runtime.description, statusTone: resolvedTone,
    };
  }
  const hasIncompleteChecks = Boolean(
    params.status?.completion_checks?.some(
      (check) => check.status === 'missing' || check.status === 'partial' || check.status === 'error',
    ),
  );
  const { displayStatusLabel, statusTone } = pickDisplayStatus(
    core.runStateLabel,
    core.trustStateLabel,
    params.status,
    params.terminalState,
    hasIncompleteChecks,
  );
  return { ...core, displayStatusLabel, statusTone };
}
