import {
  useState,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  type KeyboardEvent,
} from 'react';
import { Markdown, type MarkdownCitationOptions } from '@/components/Markdown';
import { officialFigureNumber, type CitationTarget } from '@/lib/citations';
import {
  type ArtifactStatus,
  type AnalysisResults,
  type AnalysisStatus,
  type StageCompletion,
  type EvidenceAnchor,
  type FigureListResponse,
  type TableListResponse,
  type Recipe,
  type MermaidDiagram,
  type VisualizationPlan,
  type SynthesisResult,
  type PhaseStatusValue,
  type AnalysisPhase,
  type Figure,
  type Table,
  type PaperSkimView,
  type ReadingSessionView,
} from '@/lib/api';
import { analysisIsActive, analysisNeedsReconciliation } from '@/lib/analysisRuntime';
import {
  artifactsUnsettled,
  buildPhaseSummary,
  buildStepSegments,
  buildWorkbenchStatusSummary,
  PHASE_LABELS,
  STAGE_LABELS,
  type StepSegmentStatus,
  type StepSegmentVM,
} from '@/lib/workbenchSummaries';
import { S } from '@/lib/strings';
import { getSummaryDisplayStatus, readInputCoverage, readSummaryExtensions } from '@/lib/summaryContent';
import { focusReadingTarget } from '@/lib/readingNavigation';
import { extractOutline } from '@/lib/mdOutline';
import { ReadingGuideContext, TerminologyContext } from '@/lib/readingGuideContext';
import SectionOutline from './SectionOutline';
import FigureGallery from './FigureGallery';
import TableGallery from './TableGallery';
import RecipeCard from './RecipeCard';
import { stripRecipeStepNumber } from '@/lib/recipeSteps';
import ExperimentPlanTab from './ExperimentPlanTab';
import ReadingGuideTab from './ReadingGuideTab';
import ReviewMapView from './ReviewMapView';
import TerminologyTab from './TerminologyTab';
import { DeepDiveSummary } from './DeepDiveSummary';
import ReportExport from './ReportExport';
import { ContentState, CopyButton } from '@/components/ui';
import { formatDeepDiveText } from '@/lib/copyFormatters';
import { AppIcon } from '@/components/icons';
import { SynthesisView } from './synthesis/SynthesisView';
import ProgressTracker from './ProgressTracker';
import AnalysisRuntimeDetails from './AnalysisRuntimeDetails';
import Modal from './ui/Modal';
import AnalysisTabs, { type AnalysisTabItem } from './workbench/AnalysisTabs';
import PaperProfileBar from './workbench/PaperProfileBar';
import ReaderPanel from './workbench/ReaderPanel';
import '@/styles/workbench-tabs-progress.css';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

type PrimaryTab = 'summary' | 'synthesis' | 'review' | 'visuals' | 'recipe' | 'reading';
type VisualsSubTab = 'figures' | 'tables';
type ReadingSubTab = 'guide' | 'terminology';

interface AnalysisPanelProps {
  status: AnalysisStatus | null;
  artifactStatus?: ArtifactStatus | null;
  results: AnalysisResults | null;
  figures: FigureListResponse | null;
  tables: TableListResponse | null;
  recipe: Recipe | null;
  mermaid: MermaidDiagram | null;
  visualizations: VisualizationPlan | null;
  synthesis?: SynthesisResult | null;
  /** 종합 뷰 만들기와 다시 만들기 뒤 훅 상태를 다시 읽는다. */
  onRefreshSynthesis?: () => Promise<void>;
  onRetryStage?: (stage: StageCompletion['stage']) => Promise<void>;
  onReconcile?: (executionId: string) => Promise<void>;
  onReextractVisuals?: () => Promise<void>;
  isRunning: boolean;
  paperId?: string;
  interactiveSupported?: boolean;
  chatModel?: string | null;
  figureModel?: string | null;
  onJumpToFigurePage?: (figure: Figure) => void;
  onJumpToTablePage?: (table: Table) => void;
  onJumpToEvidence?: (anchor: EvidenceAnchor) => void;
  /** 읽기 안내의 섹션 페이지 클릭. */
  onGuideJumpToPage?: (page: number) => void;
  /** 읽기 안내의 표기 사전 항목 클릭. page가 있으면 그 페이지부터 찾는다. */
  onGuideSearchInPdf?: (term: string, page: number | null) => void;
  citationFocus?: CitationFocus | null;
  /** 요약 탭 페이즈 본문(스크리닝·인용 분석·심층 분석)의 인용 칩 클릭. 채팅과 동일한 그림/표/페이지 이동. */
  onCitationClick?: (target: CitationTarget) => void;
  terminalState?: 'cancelled' | null;
  paperSkim?: PaperSkimView | null;
  canMutateReadingSession?: boolean;
  onReadingSessionUpdated?: (session: ReadingSessionView) => void;
  onResumeQuickCheck?: () => void;
}

/** Signal from chat citation click: switch to a gallery tab and scroll to the item. */
export interface CitationFocus {
  tab: 'figures' | 'tables';
  /** matches a `[data-citation-anchor]` value, e.g. "figure-3" / "table-2". */
  anchor: string;
  /** monotonically increasing token so repeated clicks re-trigger the effect. */
  token: number;
}

/** 탭 전환 뒤 카드가 그려질 시간을 주고 스크롤한다. 정리 함수를 돌려준다. */
function scrollToCitationAnchor(panel: HTMLElement | null, anchor: string): () => void {
  const timer = window.setTimeout(() => {
    const el = panel?.querySelector<HTMLElement>(`[data-citation-anchor="${anchor}"]`);
    if (el) focusReadingTarget(el);
  }, 80);
  return () => window.clearTimeout(timer);
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const PHASE_META: Record<string, {
  icon: React.ComponentType<{ className?: string }>;
  label: string;
  description: string;
  number: number;
}> = {
  screening: {
    icon: (props) => <AppIcon name="summary" {...props} />,
    label: S.deepDive.screening,
    description: S.deepDive.screeningDescription,
    number: 1,
  },
  citation: {
    icon: (props) => <AppIcon name="library" {...props} />,
    label: S.analysis.phase2,
    description: S.analysis.phase2Desc,
    number: 2,
  },
  visual: {
    icon: (props) => <AppIcon name="figures" {...props} />,
    label: S.analysis.phase3,
    description: S.analysis.phase3Desc,
    number: 3,
  },
  recipe: {
    icon: (props) => <AppIcon name="recipe" {...props} />,
    label: S.analysis.phase4,
    description: S.analysis.phase4Desc,
    number: 4,
  },
  deep_dive: {
    icon: (props) => <AppIcon name="git-branch" {...props} />,
    label: S.deepDive.title,
    description: S.deepDive.description,
    number: 5,
  },
};

const SEGMENT_STATUS_LABELS: Record<StepSegmentStatus, string> = {
  pending: '대기',
  running: '실행 중',
  completed: '완료',
  partial: '부분 완료',
  skipped: S.status.skipped,
  cancelled: S.status.cancelled,
  error: '실패',
  missing: '산출물 없음',
  unsupported: '미지원',
};

function segmentScale(status: StepSegmentStatus): number {
  switch (status) {
    case 'completed':
    case 'error':
      return 1;
    case 'running':
    case 'partial':
      return 0.55;
    case 'missing':
    case 'skipped':
    case 'cancelled':
    case 'unsupported':
    case 'pending':
    default:
      return 0;
  }
}

interface FailureItem {
  label: string;
  reason: string | null;
  kind: 'error' | 'missing';
}

interface HighlightSummary {
  key: string;
  status: StepSegmentStatus;
  text: string;
}

function summarizeHighlights(segments: StepSegmentVM[]): HighlightSummary[] {
  // error와 missing은 바로 아래 요약 줄에서 이유와 함께 정리하므로 여기서 중복 나열하지 않는다.
  const grouped = new Map<StepSegmentStatus, StepSegmentVM[]>();
  for (const seg of segments) {
    if (
      seg.status !== 'partial'
      && seg.status !== 'skipped'
      && seg.status !== 'cancelled'
      && seg.status !== 'unsupported'
    ) {
      continue;
    }
    const list = grouped.get(seg.status);
    if (list) list.push(seg);
    else grouped.set(seg.status, [seg]);
  }
  const result: HighlightSummary[] = [];
  for (const [status, items] of grouped) {
    const statusLabel = SEGMENT_STATUS_LABELS[status];
    const first = items[0];
    const text = items.length === 1
      ? `${first.label}: ${statusLabel}`
      : `${first.label}: ${statusLabel} 외 ${items.length - 1}단계`;
    result.push({ key: `${status}-${first.id}`, status, text });
  }
  return result;
}

function summarizeFailureGroups(items: FailureItem[]): string {
  const byReason = new Map<string, string[]>();
  for (const item of items) {
    const key = item.reason?.trim() ?? '';
    const labels = byReason.get(key);
    if (labels) labels.push(item.label);
    else byReason.set(key, [item.label]);
  }
  const parts: string[] = [];
  for (const [reason, labels] of byReason) {
    const subject = labels.length === 1
      ? labels[0]
      : labels.length === 2
        ? `${labels[0]}, ${labels[1]}`
        : `${labels[0]} 외 ${labels.length - 1}개 단계`;
    parts.push(reason ? `${subject} — ${reason}` : subject);
  }
  return parts.join(' · ');
}

function segmentTitle(seg: StepSegmentVM): string {
  const statusLabel = SEGMENT_STATUS_LABELS[seg.status];
  return seg.reason ? `${seg.label}: ${statusLabel} — ${seg.reason}` : `${seg.label}: ${statusLabel}`;
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

// 배경 있는 뱃지가 아니라 색점/아이콘 + muted 텍스트 문법 — 완료·진행 상태는
// 정보 표시이지 조작 대상이 아니라 칩으로 강조하지 않는다.
function getPhaseStatusInfo(phaseStatus: PhaseStatusValue): {
  icon: React.ReactNode;
  label: string;
  labelClass?: string;
} {
  switch (phaseStatus) {
    case 'partial':
      return {
        icon: <AppIcon name="warning" className="h-3.5 w-3.5 text-warning" />,
        label: '부분 완료',
        labelClass: 'text-warning-fg',
      };
    case 'skipped':
      return { icon: <AppIcon name="circle" className="h-3.5 w-3.5 text-fg-muted" />, label: S.status.skipped };
    case 'cancelled':
      return { icon: <AppIcon name="circle" className="h-3.5 w-3.5 text-fg-muted" />, label: S.status.cancelled };
    case 'completed':
      return {
        icon: <span className="h-1.5 w-1.5 rounded-full bg-success" aria-hidden="true" />,
        label: S.status.complete,
      };
    case 'running':
      return {
        icon: <span className="h-2 w-2 rounded-full bg-accent animate-pulse-subtle" aria-hidden="true" />,
        label: S.status.running,
      };
    case 'error':
      return {
        icon: <AppIcon name="error" className="h-3.5 w-3.5 text-danger" />,
        label: S.status.error,
        labelClass: 'text-danger-fg',
      };
    case 'pending':
    default:
      return {
        icon: <AppIcon name="circle" className="h-3.5 w-3.5 text-fg-muted" />,
        label: S.status.pending,
      };
  }
}

// ---------------------------------------------------------------------------
// Phase Section Component
// ---------------------------------------------------------------------------

interface PhaseSectionProps {
  phaseName: AnalysisPhase;
  phaseStatus: PhaseStatusValue;
  errorMessage?: string | null;
  content: string | null;
  defaultExpanded: boolean;
  expanded?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  summaryLine?: string | null;
  collapsedMeta?: Array<string | { text: string; accent?: boolean }>;
  expandedMeta?: string[];
  metaItems?: { label: string; value: string; accent?: boolean }[];
  tone?: 'primary' | 'muted' | 'practical';
  children?: React.ReactNode;
  /** 있으면 본문 마크다운의 "Fig. 3" 같은 참조를 인용 칩으로 치환한다. */
  citations?: MarkdownCitationOptions;
  copyText?: string | (() => string);
}

function PhaseSection({
  phaseName,
  phaseStatus,
  errorMessage,
  content,
  defaultExpanded,
  expanded: controlledExpanded,
  onExpandedChange,
  summaryLine,
  collapsedMeta = [],
  expandedMeta = [],
  metaItems = [],
  tone = 'muted',
  children,
  citations,
  copyText,
}: PhaseSectionProps) {
  const [internalExpanded, setInternalExpanded] = useState(defaultExpanded);
  const expanded = controlledExpanded ?? internalExpanded;
  const outline = useMemo(() => (content ? extractOutline(content) : []), [content]);
  const contentRef = useRef<HTMLDivElement>(null);
  const meta = PHASE_META[phaseName];
  const statusInfo = getPhaseStatusInfo(phaseStatus);
  const isActive = phaseStatus === 'running';

  // Allow expanding if: there's content, children, currently running, OR already completed
  const hasContent = !!(content) || !!children || phaseStatus === 'running' || phaseStatus === 'completed';

  const toggleExpanded = useCallback(() => {
    if (!hasContent) return;
    if (controlledExpanded === undefined) setInternalExpanded(!expanded);
    onExpandedChange?.(!expanded);
  }, [hasContent, controlledExpanded, expanded, onExpandedChange]);

  if (!meta) return null;

  const Icon = meta.icon;
  const toneClasses =
    tone === 'primary'
      ? 'text-fg'
      : tone === 'practical'
        ? 'text-fg'
        : 'text-fg-secondary';

  return (
    <div
      data-phase={phaseName}
      className={`phase-section relative border-b last:border-b-0 ${
        phaseStatus === 'running'
          ? 'border-accent/16'
          : phaseStatus === 'completed'
            ? 'border-border/38'
            : phaseStatus === 'error'
              ? 'border-danger/16'
              : phaseStatus === 'partial'
                ? 'border-warning/25'
                : 'border-border/32'
      }`}
    >
      <button
        type="button"
        onClick={toggleExpanded}
        className={`flex w-full flex-col gap-2 px-0 py-3.5 text-left transition-colors focus-visible:outline-2 focus-visible:outline-accent ${
          hasContent
            ? 'cursor-pointer hover:text-fg'
            : 'cursor-default opacity-60'
        }`}
        disabled={!hasContent}
        aria-expanded={expanded}
        aria-label={`${meta.label} ${expanded ? '닫기' : '열기'}`}
      >
        <div className={`flex min-h-8 w-full items-center gap-3 ${copyText && hasContent ? 'pr-9' : ''}`}>
          <div className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-full border ${
            isActive
              ? 'border-accent/20 bg-accent/8'
              : phaseStatus === 'error'
                ? 'border-danger/20 bg-danger/8'
                : phaseStatus === 'partial'
                  ? 'border-warning/25 bg-warning/10'
                  : 'border-border/45 bg-bg/75'
          }`}>
            <Icon className={`h-4 w-4 ${
              isActive
                ? 'text-accent'
                : phaseStatus === 'error'
                  ? 'text-danger'
                  : phaseStatus === 'partial'
                    ? 'text-warning'
                    : 'text-fg-muted'
            }`} />
          </div>

          <div className="min-w-0 flex-1">
            <div className={`text-sm font-semibold leading-5 ${toneClasses}`}>
              {meta.label}
            </div>
            <div className="mt-0.5 break-keep text-2xs leading-4 text-fg-muted">
              {expanded ? meta.description : statusInfo.label}
            </div>
          </div>

          <span className="inline-flex shrink-0 items-center gap-1.5 text-2xs">
            {statusInfo.icon}
            <span className={`hidden font-normal sm:inline ${statusInfo.labelClass ?? 'text-fg-muted'}`}>
              {statusInfo.label}
            </span>
          </span>

          <span className="shrink-0 text-fg-muted">
            <AppIcon
              name="chevron-down"
              className={`h-4 w-4 transition-transform duration-150 ease-out ${expanded ? 'rotate-180' : ''}`}
            />
          </span>
        </div>

        {phaseStatus === 'error' && errorMessage && hasContent && (
          <div className="pl-11 break-keep text-sm leading-5 text-danger-fg">{errorMessage}</div>
        )}

        {!expanded && collapsedMeta.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 pl-11">
            {collapsedMeta.map((item) => {
              const text = typeof item === 'string' ? item : item.text;
              const accent = typeof item !== 'string' && item.accent;
              return (
                <span key={text} className={accent ? 'chip-tint tabular-nums' : 'chip-soft'}>
                  {text}
                </span>
              );
            })}
          </div>
        )}

        {expanded && metaItems.length > 0 && (
          <div className="screening-meta-grid pt-1" data-screening-meta>
            {metaItems.map((m) => (
              <div key={m.label} className="min-w-0">
                <div className="text-2xs font-medium text-fg-muted">{m.label}</div>
                <div className={`mt-0.5 truncate text-sm font-semibold tabular-nums ${m.accent ? 'text-accent' : 'text-fg'}`} title={m.value}>
                  {m.value}
                </div>
              </div>
            ))}
          </div>
        )}

        {expanded && metaItems.length === 0 && expandedMeta.length > 0 && (
          <div className="pl-11 text-xs font-normal text-fg-muted">
            {expandedMeta.join(', ')}
          </div>
        )}

        {!expanded && summaryLine && (
          <div className="pl-11 line-clamp-2 text-xs leading-relaxed text-fg-muted">
            {summaryLine}
          </div>
        )}
      </button>

      {copyText && hasContent && (
        <div className="absolute right-0 top-3.5 flex h-8 items-center">
          <CopyButton
            text={copyText}
            label={`${meta.label} 복사`}
            size="xs"
          />
        </div>
      )}

      {phaseStatus === 'error' && errorMessage && !hasContent && (
        <p role="alert" className="mb-3 break-keep text-sm leading-5 text-danger-fg">{errorMessage}</p>
      )}

      {hasContent && (
        // hidden이 풀리는 순간 CSS 애니메이션이 다시 시작되므로, 펼칠 때마다 짧게 나타난다.
        <div className="phase-section-body pb-6" hidden={!expanded}>
          {phaseStatus === 'running' && !content && (
            <div className="flex items-center gap-2 py-4" role="status" aria-busy="true">
              <AppIcon name="spinner" className="h-4 w-4 animate-spin text-accent motion-reduce:animate-none" />
              <span className="text-xs text-fg-muted">
                {S.analysis.analyzingDots}
              </span>
            </div>
          )}

          {phaseStatus === 'completed' && !content && !children && (
            <div className="flex items-center gap-2 py-4" role="status" aria-busy="true">
              <AppIcon name="spinner" className="h-4 w-4 animate-spin text-fg-muted motion-reduce:animate-none" />
              <span className="text-xs text-fg-muted">
                {S.analysis.loadingResults}
              </span>
            </div>
          )}

          {content && (
            <div className="mt-2">
              {outline.length >= 2 && (
                <SectionOutline outline={outline} scopeRef={contentRef} />
              )}
              <div className="reading-prose" ref={contentRef}>
                <Markdown headingAnchors codeTools citations={citations}>{content}</Markdown>
              </div>
            </div>
          )}

          {children && (
            <div className="mt-4 space-y-5">
              {children}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Markdown Formatter
// ---------------------------------------------------------------------------

/** Pretty-print a snake_case key into a human-readable label */
function prettyKey(key: string): string {
  return key
    .replace(/_/g, ' ')
    .replace(/\b\w/g, (c) => c.toUpperCase());
}

/** Try to strip markdown code fences and parse JSON from raw text */
function tryParseJson(text: string): Record<string, unknown> | null {
  let cleaned = text.trim();
  // Strip ```json ... ``` fences
  if (cleaned.startsWith('```')) {
    const lines = cleaned.split('\n');
    const start = lines.findIndex((l) => l.trim().startsWith('```'));
    let end = -1;
    for (let i = lines.length - 1; i >= 0; i--) {
      if (lines[i].trim() === '```') { end = i; break; }
    }
    if (start >= 0 && end > start) {
      cleaned = lines.slice(start + 1, end).join('\n').trim();
    }
  }
  try {
    const parsed = JSON.parse(cleaned);
    if (typeof parsed === 'object' && parsed !== null) return parsed;
  } catch { /* not JSON */ }
  return null;
}

/** Format a single value (string, number, boolean, array, object) into markdown */
function formatValue(value: unknown, indent = 0): string {
  if (value == null) return '_N/A_';
  if (typeof value === 'boolean') return value ? S.analysis.md.yes : S.analysis.md.no;
  if (typeof value === 'number') return String(value);
  if (typeof value === 'string') return value;
  if (Array.isArray(value)) {
    if (value.length === 0) return '_N/A_';
    return '\n' + value.map((item) => {
      if (typeof item === 'object' && item !== null) {
        // Object in array: show key-value pairs inline
        const parts = Object.entries(item as Record<string, unknown>)
          .filter(([, v]) => v != null && v !== '')
          .map(([k, v]) => `**${prettyKey(k)}:** ${v}`);
        return `${'  '.repeat(indent)}- ${parts.join(' · ')}`;
      }
      return `${'  '.repeat(indent)}- ${String(item)}`;
    }).join('\n');
  }
  if (typeof value === 'object') {
    return '\n' + Object.entries(value as Record<string, unknown>)
      .filter(([, v]) => v != null && v !== '')
      .map(([k, v]) => `${'  '.repeat(indent)}- **${prettyKey(k)}:** ${formatValue(v, indent + 1)}`)
      .join('\n');
  }
  return String(value);
}

/** Universal auto-formatter: turn any key-value data into readable markdown */
function autoFormatAsMarkdown(data: Record<string, unknown>): string {
  const lines: string[] = [];

  // Prioritize long text fields first (summary, detailed_analysis, etc.)
  const longTextKeys = ['summary', 'detailed_analysis', 'objective', 'quality_summary', 'description'];
  for (const key of longTextKeys) {
    if (data[key] && typeof data[key] === 'string' && (data[key] as string).length > 50) {
      lines.push(`${data[key]}\n`);
    }
  }

  // Then format all other fields
  for (const [key, value] of Object.entries(data)) {
    if (value == null || value === '') continue;
    // Skip keys already rendered as long text
    if (longTextKeys.includes(key) && typeof value === 'string' && value.length > 50) continue;
    // Skip internal keys
    if (key === 'raw_text' || key === 'raw') continue;

    const label = prettyKey(key);

    if (Array.isArray(value)) {
      if (value.length === 0) continue;
      lines.push(`\n**${label}:**`);
      value.forEach((item, i) => {
        if (typeof item === 'object' && item !== null) {
          const parts = Object.entries(item as Record<string, unknown>)
            .filter(([, v]) => v != null && v !== '')
            .map(([k, v]) => `**${prettyKey(k)}:** ${v}`);
          lines.push(`${i + 1}. ${parts.join(' · ')}`);
        } else {
          lines.push(`- ${String(item)}`);
        }
      });
    } else if (typeof value === 'object') {
      lines.push(`\n**${label}:**`);
      for (const [subKey, subVal] of Object.entries(value as Record<string, unknown>)) {
        if (subVal != null && subVal !== '') {
          lines.push(`- **${prettyKey(subKey)}:** ${formatValue(subVal)}`);
        }
      }
    } else if (typeof value === 'number' && key.includes('score')) {
      // Scores (0-1) → show as percentage
      const pct = value <= 1 ? (value * 100).toFixed(0) : String(value);
      lines.push(`**${label}:** ${pct}%`);
    } else if (typeof value === 'boolean') {
      lines.push(`**${label}:** ${value ? 'Yes' : 'No'}`);
    } else {
      lines.push(`**${label}:** ${value}`);
    }
  }

  return lines.join('\n');
}

function formatPhaseAsMarkdown(phase: AnalysisPhase, data: Record<string, unknown>): string {
  // If data has raw_text or raw, try to parse it as JSON first
  const rawText = (data.raw_text ?? data.raw) as string | undefined;
  if (rawText && typeof rawText === 'string' && Object.keys(data).length <= 2) {
    const parsed = tryParseJson(rawText);
    if (parsed) {
      return formatPhaseAsMarkdown(phase, parsed);
    }
    // Not JSON — return the raw text directly as markdown
    return rawText;
  }

  // Phase-specific enhanced formatting
  const lines: string[] = [];

  const md = S.analysis.md;

  if (phase === 'screening') {
    // C1: 분야/관련도/방법론/복잡도/실험적/그림 포함/에이전트 key-value 평문은 삭제.
    // 메타 그리드(buildPhaseSummary의 metaItems)가 이미 같은 정보를 표시한다.
    if (data.summary) lines.push(`${data.summary}\n`);
    const topics = data.key_topics as string[] | undefined;
    if (topics?.length) {
      lines.push(`\n**${md.keyTopics}:**`);
      topics.forEach(t => lines.push(`- ${t}`));
    }
  } else if (phase === 'citation') {
    const totalRefs = Number(data.total_references ?? 0);
    if (totalRefs === 0) {
      lines.push('PDF에서 참고문헌 섹션을 찾을 수 없습니다.');
    } else {
      if (data.summary) lines.push(`${data.summary}\n`);
      lines.push(`**참고문헌 수:** ${totalRefs}`);
      if (data.citation_style) lines.push(`**인용 스타일:** ${data.citation_style}`);
      if (data.self_citation_count != null) {
        const ratio = data.self_citation_ratio != null ? ` (${(Number(data.self_citation_ratio) * 100).toFixed(1)}%)` : '';
        lines.push(`**자기 인용:** ${data.self_citation_count}건${ratio}`);
      }
      const topCited = data.top_cited as Array<Record<string, unknown>> | undefined;
      if (topCited?.length) {
        lines.push(`\n#### 가장 많이 인용된 참고문헌\n`);
        lines.push('| # | Ref | 저자 | 연도 | 인용 수 | 역할 |');
        lines.push('|---|-----|------|------|---------|------|');
        topCited.slice(0, 10).forEach((ref, i) => {
          const refId = String(ref.ref_id || '');
          const authors = String(ref.authors || '').slice(0, 30);
          const year = ref.year != null ? String(ref.year) : '';
          const count = ref.cite_count != null ? String(ref.cite_count) : '0';
          const role = String(ref.citation_role || '');
          lines.push(`| ${i + 1} | ${refId} | ${authors} | ${year} | ${count} | ${role} |`);
        });
        lines.push('');
        // Why cited
        const hasWhy = topCited.slice(0, 10).some(r => r.why_cited);
        if (hasWhy) {
          lines.push('#### 인용 역할 분석\n');
          topCited.slice(0, 10).forEach(ref => {
            if (ref.why_cited) {
              lines.push(`- **${ref.ref_id}**: ${ref.why_cited}`);
            }
          });
          lines.push('');
        }
      }
      const dist = data.citation_distribution as Record<string, number> | undefined;
      if (dist && Object.keys(dist).length > 0) {
        lines.push('#### 섹션별 인용 분포\n');
        Object.entries(dist)
          .sort(([, a], [, b]) => (b as number) - (a as number))
          .forEach(([sec, count]) => lines.push(`- **${sec}**: ${count}건`));
        lines.push('');
      }
    }
  } else if (phase === 'visual') {
    if (data.quality_summary) lines.push(`${data.quality_summary}\n`);
    if (data.figure_count != null) lines.push(`**추출 그림 수:** ${data.extracted_figure_count ?? data.figure_count}`);
    if (data.tables_found != null) lines.push(`**추출 표 수:** ${data.extracted_table_count ?? data.tables_found}`);
    lines.push('원문 전체 그림/표 개수는 확인되지 않았습니다.');
    if (data.equations_found != null) lines.push(`**${md.equations}:** ${data.equations_found}`);
    const types = data.diagram_types as string[] | undefined;
    if (types?.length) lines.push(`**${md.diagramTypes}:** ${types.join(', ')}`);
    const findings = data.key_findings_from_visuals as string[] | undefined;
    if (findings?.length) {
      lines.push(`\n**${md.keyFindings}:**`);
      findings.forEach(f => lines.push(`- ${f}`));
    }

    // Statistical Red Flags
    const redFlags = data.statistical_red_flags as Array<Record<string, string>> | undefined;
    if (redFlags?.length) {
      const severityEmoji: Record<string, string> = { high: '🔴', medium: '🟡', low: '🟢' };
      const severityLabel = md.redFlagSeverity as unknown as Record<string, string>;
      const flagTypeLabel = md.redFlagTypes as unknown as Record<string, string>;
      lines.push(`\n---\n\n**${md.statisticalRedFlags}:**\n`);
      lines.push(`| ${severityEmoji['high']} | 대상 | 유형 | 설명 |`);
      lines.push('|---|------|------|------|');
      redFlags.forEach((flag) => {
        const emoji = severityEmoji[flag.severity] || '🟡';
        const sLabel = severityLabel?.[flag.severity] || flag.severity;
        const tLabel = flagTypeLabel?.[flag.flag_type] || flag.flag_type;
        lines.push(`| ${emoji} ${sLabel} | ${flag.target || '-'} | ${tLabel} | ${flag.description || '-'} |`);
      });
      lines.push('');
    }
  } else if (phase === 'recipe') {
    if (data.title) lines.push(`### ${data.title}\n`);
    if (data.objective) lines.push(`${data.objective}\n`);

    // Scores as inline badges
    const scoreParts: string[] = [];
    if (data.confidence != null) scoreParts.push(`**${md.confidence}:** ${(Number(data.confidence) * 100).toFixed(0)}%`);
    if (data.reproducibility_score != null) scoreParts.push(`**${md.reproducibility}:** ${(Number(data.reproducibility_score) * 100).toFixed(0)}%`);
    if (scoreParts.length > 0) lines.push(scoreParts.join(' · ') + '\n');

    // ── Parameters as Markdown Table ──
    const params = data.parameters as Array<Record<string, unknown>> | undefined;
    if (params?.length) {
      lines.push(`#### ${md.parameters}\n`);
      lines.push(`| ${md.paramNum} | ${md.paramName} | ${md.paramValue} | ${md.paramUnit} | ${md.paramNotes} |`);
      lines.push('|---|-----------|-------|------|-------|');
      params.forEach((p, i) => {
        if (typeof p === 'object' && p !== null) {
          const name = String(p.name || p.Name || p.parameter || '-');
          const value = String(p.value || p.Value || '-');
          const unit = String(p.unit || p.Unit || '-');
          const notes = String(p.notes || p.Notes || p.note || '-');
          lines.push(`| ${i + 1} | ${name} | ${value} | ${unit} | ${notes} |`);
        } else {
          lines.push(`| ${i + 1} | ${String(p)} | - | - | - |`);
        }
      });
      lines.push('');
    }

    // ── Materials ──
    const materials = data.materials as string[] | undefined;
    if (materials?.length) {
      lines.push(`#### ${md.materials}\n`);
      materials.forEach(m => lines.push(`- ${m}`));
      lines.push('');
    }

    // ── Equipment ──
    const equipment = data.equipment as string[] | undefined;
    if (equipment?.length) {
      lines.push(`#### ${md.equipment}\n`);
      equipment.forEach(e => lines.push(`- ${e}`));
      lines.push('');
    }

    // ── Steps ──
    const steps = data.steps as string[] | undefined;
    if (steps?.length) {
      lines.push(`#### ${md.experimentalSteps}\n`);
      steps.forEach((s, i) => lines.push(`${i + 1}. ${stripRecipeStepNumber(s)}`));
      lines.push('');
    }

    // ── Critical Notes ──
    const notes = data.critical_notes as string[] | undefined;
    if (notes?.length) {
      lines.push(`#### ${md.criticalNotes}\n`);
      notes.forEach(n => lines.push(`- ${n}`));
      lines.push('');
    }

    // ── Missing Info ──
    const missing = data.missing_info as string[] | undefined;
    if (missing?.length) {
      lines.push(`#### ${md.missingInfo}\n`);
      missing.forEach(m => lines.push(`- ${m}`));
      lines.push('');
    }

    if (data.expected_results) lines.push(`**${md.expectedResults}:** ${data.expected_results}\n`);
    if (data.safety_notes) lines.push(`**${md.safetyNotes}:** ${data.safety_notes}\n`);
  }

  // If phase-specific formatting produced results, return them
  if (lines.length > 0) {
    return lines.join('\n');
  }

  // Universal fallback: auto-format all key-value pairs as markdown
  return autoFormatAsMarkdown(data);
}

// ---------------------------------------------------------------------------
// 2nd-Tier Quiet Pill Sub-Tabs Helper
// ---------------------------------------------------------------------------

interface SubTabItem<K extends string> {
  key: K;
  label: string;
  cue?: string;
}

function QuietSubTabs<K extends string>({
  items,
  activeKey,
  onSelect,
  ariaLabel,
  rightSlot,
}: {
  items: ReadonlyArray<SubTabItem<K>>;
  activeKey: K;
  onSelect: (key: K) => void;
  ariaLabel: string;
  rightSlot?: React.ReactNode;
}) {
  const buttonRefs = useRef(new Map<K, HTMLButtonElement>());

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, currentKey: K) => {
    const idx = items.findIndex((item) => item.key === currentKey);
    if (idx === -1 || items.length <= 1) return;
    let nextIdx: number | null = null;
    if (event.key === 'ArrowRight') nextIdx = (idx + 1) % items.length;
    else if (event.key === 'ArrowLeft') nextIdx = (idx - 1 + items.length) % items.length;
    else if (event.key === 'Home') nextIdx = 0;
    else if (event.key === 'End') nextIdx = items.length - 1;
    if (nextIdx === null) return;
    event.preventDefault();
    const target = items[nextIdx];
    buttonRefs.current.get(target.key)?.focus();
    onSelect(target.key);
  };

  return (
    <div className="editorial-subtabs-bar" data-subtabs-bar>
      <div role="tablist" aria-label={ariaLabel} aria-orientation="horizontal" className="editorial-subtabs">
        {items.map((item) => {
          const isActive = item.key === activeKey;
          return (
            <button
              key={item.key}
              ref={(node) => {
                if (node) buttonRefs.current.set(item.key, node);
                else buttonRefs.current.delete(item.key);
              }}
              type="button"
              role="tab"
              aria-selected={isActive}
              tabIndex={isActive ? 0 : -1}
              data-subtab-key={item.key}
              className="editorial-subtab"
              onClick={() => onSelect(item.key)}
              onKeyDown={(event) => handleKeyDown(event, item.key)}
            >
              <span>{item.label}</span>
              {item.cue && <span className="editorial-subtab-cue">{item.cue}</span>}
            </button>
          );
        })}
      </div>
      {rightSlot && <div className="flex shrink-0 items-center gap-2">{rightSlot}</div>}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Main Component
// ---------------------------------------------------------------------------

export default function AnalysisPanel({
  status: backendStatus,
  artifactStatus,
  results,
  figures,
  tables,
  recipe,
  mermaid: mermaidDiagram,
  visualizations,
  synthesis,
  onRefreshSynthesis,
  onRetryStage,
  onReconcile,
  onReextractVisuals,
  isRunning,
  paperId,
  interactiveSupported,
  chatModel,
  figureModel,
  onJumpToFigurePage,
  onJumpToTablePage,
  onJumpToEvidence,
  onGuideJumpToPage,
  onGuideSearchInPdf,
  citationFocus,
  onCitationClick,
  terminalState,
  paperSkim = null,
  canMutateReadingSession = true,
  onReadingSessionUpdated,
  onResumeQuickCheck,
}: AnalysisPanelProps) {
  const stepsRegionId = useId();
  const detailsRegionId = useId();
  const tabsBaseId = useId();
  const stepsToggle = useRef<HTMLButtonElement>(null);
  const [stepsExpanded, setStepsExpanded] = useState(false);
  const [detailsExpanded, setDetailsExpanded] = useState(false);
  const [reconcileModalOpen, setReconcileModalOpen] = useState(false);
  const [activeTab, setActiveTab] = useState<PrimaryTab>('summary');
  const [visualsSubTab, setVisualsSubTab] = useState<VisualsSubTab>('figures');
  const [readingSubTab, setReadingSubTab] = useState<ReadingSubTab>('guide');
  const [deepDiveExpanded, setDeepDiveExpanded] = useState(true);
  const [screeningExpanded, setScreeningExpanded] = useState(true);
  const [citationExpanded, setCitationExpanded] = useState(false);
  const [summaryFocus, setSummaryFocus] = useState<{ index: number | null; token: number; selector?: string } | null>(null);
  const [returnFromSummary, setReturnFromSummary] = useState<'figures' | 'tables' | 'synthesis' | null>(null);
  const pendingSummaryCitation = useRef<string | null>(null);
  const activeTabRef = useRef(activeTab);
  activeTabRef.current = activeTab;
  const scrollRef = useRef<HTMLDivElement>(null);
  const summaryRef = useRef<HTMLDivElement>(null);
  const summaryScrollTop = useRef(0);
  const summaryRequestToken = useRef(0);
  const handledSummaryToken = useRef(0);

  const sharedGuide = useContext(ReadingGuideContext);
  const sharedTerms = useContext(TerminologyContext);

  const deepDiveData = useMemo(() => {
    const data = results?.deep_dive;
    if (!data) return null;
    const raw = data.raw_text ?? data.raw;
    return typeof raw === 'string' && Object.keys(data).length <= 2
      ? tryParseJson(raw) ?? { detailed_analysis: raw }
      : data;
  }, [results?.deep_dive]);
  const extensions = deepDiveData ? readSummaryExtensions(deepDiveData) : null;
  const status = getSummaryDisplayStatus(backendStatus, deepDiveData);
  const [retryId, setRetryId] = useState<string | null>(null);
  const [reextracting, setReextracting] = useState(false);
  const reextractVisuals = async () => {
    if (!onReextractVisuals || !window.confirm(
      'PDF에서 그림과 표를 다시 추출할까요? 지금 목록은 새 목록으로 바뀌어요. 번호가 같은 그림의 설명은 그대로 남아요. 분석 결과는 바뀌지 않고 비용도 들지 않아요.',
    )) return;
    setReextracting(true);
    try { await onReextractVisuals(); } finally { setReextracting(false); }
  };
  const canInteract = interactiveSupported ?? status?.interactive_supported ?? (status?.runtime_state === undefined);
  const generationSupported = canInteract && chatModel !== null;
  const generationUnavailableReason = !canInteract
    ? '현재 실행 환경에서는 생성 기능을 지원하지 않아 버튼이 비활성화되어 있어요. 저장된 결과가 있으면 그대로 볼 수 있어요.'
    : chatModel === null
      ? '설정에 연결된 AI 모델이 없어 생성 버튼이 비활성화되어 있어요. 설정에서 API 키와 모델을 확인해 주세요.'
      : undefined;

  const retry = status?.runtime_state && status.execution_id && onRetryStage && !isRunning
    ? status.completion_checks?.find((check) => check.stage === status.retryable_stage
      && ['error', 'missing', 'partial'].includes(check.status))
    : undefined;
  const summaryCitations = useMemo<MarkdownCitationOptions | undefined>(() => {
    if (!onCitationClick) return undefined;
    const extractCitationNum = (label: string | null | undefined): number | null => {
      const match = label?.match(/\d+/)?.[0];
      return match ? parseInt(match, 10) : null;
    };
    const figureNumbers = new Set(
      (figures?.figures ?? []).map((f) => officialFigureNumber(f.figure_num)).filter((n): n is number => n !== null),
    );
    const tableNumbers = new Set(
      (tables?.tables ?? []).map((t) => extractCitationNum(t.table_num)).filter((n): n is number => n !== null),
    );
    return {
      onClick: (target: CitationTarget) => {
        if (activeTabRef.current === 'summary' && target.type !== 'page') {
          pendingSummaryCitation.current = `${target.type === 'figure' ? 'figures' : 'tables'}:${target.type}-${target.n}`;
          if (scrollRef.current) summaryScrollTop.current = scrollRef.current.scrollTop;
        }
        onCitationClick(target);
      },
      isAllowed: (target: CitationTarget) =>
        target.type === 'page' ||
        (target.type === 'figure' && figureNumbers.has(target.n)) ||
        (target.type === 'table' && tableNumbers.has(target.n)),
    };
  }, [onCitationClick, figures?.figures, tables?.tables]);

  // 결과가 논문 전환보다 늦게 오므로, 논문마다 한 번만 리뷰 지도 탭을 연다.
  const reviewOpenedFor = useRef<string | null>(null);
  useLayoutEffect(() => {
    setActiveTab('summary');
    setVisualsSubTab('figures');
    setReadingSubTab('guide');
    setStepsExpanded(false);
    setDetailsExpanded(false);
    // 리셋이 자동 열림보다 늦게 와도 리뷰 지도 탭을 다시 열 수 있게 기록을 지운다.
    reviewOpenedFor.current = null;
    setDeepDiveExpanded(true);
    setScreeningExpanded(true);
    setCitationExpanded(false);
    setSummaryFocus(null);
    setReturnFromSummary(null);
    pendingSummaryCitation.current = null;
    summaryScrollTop.current = 0;
    handledSummaryToken.current = 0;
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [paperId]);

  // Review 논문은 deep_dive skip 이유로 판정한다(백엔드 REVIEW_SKIP_REASON). 리뷰 지도 실패도 탭에서 알린다.
  const isReview = results?.deep_dive?.reason === 'review_paper';
  const reviewMap = results?.review_map && Array.isArray(results.review_map.parts) && results.review_map.parts.length > 0
    ? results.review_map
    : null;
  useEffect(() => {
    // results가 이전 논문 것이면 열지 않는다.
    if (!reviewMap || !paperId || String(results?.paper_id) !== String(paperId)) return;
    if (reviewOpenedFor.current === String(paperId)) return;
    reviewOpenedFor.current = String(paperId);
    setActiveTab('review');
  }, [paperId, reviewMap, results?.paper_id]);

  const selectTab = useCallback((tab: PrimaryTab) => {
    if (activeTab === 'summary' && scrollRef.current) summaryScrollTop.current = scrollRef.current.scrollTop;
    setReturnFromSummary(null);
    setActiveTab(tab);
  }, [activeTab]);

  const selectVisualsSubTab = useCallback((subTab: VisualsSubTab) => {
    setReturnFromSummary(null);
    setVisualsSubTab(subTab);
  }, []);

  const selectReadingSubTab = useCallback((subTab: ReadingSubTab) => {
    setReturnFromSummary(null);
    setReadingSubTab(subTab);
  }, []);

  const openSummary = useCallback((index: number | null) => {
    selectTab('summary');
    setDeepDiveExpanded(true);
    setSummaryFocus({ index, token: ++summaryRequestToken.current });
  }, [selectTab]);

  // 상태부 단계 목록·5+3 미니 스테퍼에서 누른 단계의 결과로 이동한다.
  const openStage = useCallback((stage: StageCompletion['stage'], restoreToggleFocus = false) => {
    setStepsExpanded(false);
    if (restoreToggleFocus) {
      stepsToggle.current?.focus({ preventScroll: true });
    }
    if (stage === 'visual') {
      selectTab('visuals');
      setVisualsSubTab('figures');
      return;
    }
    if (stage === 'recipe') {
      selectTab('recipe');
      return;
    }
    if (stage === 'synthesis' || stage === 'visualization') {
      selectTab(isReview ? 'review' : 'synthesis');
      return;
    }
    if (stage === 'review_map') {
      if (isReview) {
        selectTab('review');
      } else {
        setDetailsExpanded(true);
      }
      return;
    }
    selectTab('summary');
    if (stage === 'screening') setScreeningExpanded(true);
    else if (stage === 'citation') setCitationExpanded(true);
    else setDeepDiveExpanded(true);
    setSummaryFocus({
      index: null,
      token: ++summaryRequestToken.current,
      selector: `[data-phase="${stage}"] > button`,
    });
  }, [isReview, selectTab]);

  useLayoutEffect(() => {
    if (activeTab !== 'summary') {
      if (scrollRef.current) scrollRef.current.scrollTop = 0;
      return;
    }
    if (scrollRef.current) scrollRef.current.scrollTop = summaryScrollTop.current;
    if (!summaryFocus || handledSummaryToken.current === summaryFocus.token) {
      return;
    }
    const frame = requestAnimationFrame(() => {
      const selector = summaryFocus.selector ?? (summaryFocus.index === null
        ? '[data-summary-anchor="main"]'
        : `[data-summary-answer="${summaryFocus.index}"] h4`);
      const target = summaryRef.current?.querySelector<HTMLElement>(selector)
        ?? summaryRef.current?.querySelector<HTMLElement>('[data-phase="deep_dive"] > button');
      if (target) focusReadingTarget(target);
      handledSummaryToken.current = summaryFocus.token;
      if (scrollRef.current) summaryScrollTop.current = scrollRef.current.scrollTop;
    });
    return () => cancelAnimationFrame(frame);
  }, [activeTab, paperId, summaryFocus]);

  // Chat or summary citation click-back: activate 시각자료 + matching sub-tab, then scroll to card.
  useEffect(() => {
    if (!citationFocus) return;
    const key = `${citationFocus.tab}:${citationFocus.anchor}`;
    const fromSummary = pendingSummaryCitation.current === key;
    pendingSummaryCitation.current = null;
    if (activeTabRef.current === 'summary' && scrollRef.current) {
      summaryScrollTop.current = scrollRef.current.scrollTop;
    }
    setActiveTab('visuals');
    setVisualsSubTab(citationFocus.tab);
    setReturnFromSummary(fromSummary ? citationFocus.tab : null);
    return scrollToCitationAnchor(scrollRef.current, citationFocus.anchor);
  }, [citationFocus]);

  // 종합 뷰의 그림 참조 클릭. 채팅 인용 칩과 같은 경로로 시각자료 > 그림 카드로 간다.
  const openFigureFromSynthesis = useCallback((anchor: string) => {
    setReturnFromSummary(null);
    setActiveTab('visuals');
    setVisualsSubTab('figures');
    scrollToCitationAnchor(scrollRef.current, anchor);
  }, []);

  // Determine phase statuses
  const getPhaseStatus = (phaseName: AnalysisPhase): PhaseStatusValue => {
    if (!status) return 'pending';
    const phase = status.phases.find((p) => p.phase === phaseName);
    return phase?.status || 'pending';
  };

  const getPhaseErrorMessage = (phaseName: AnalysisPhase): string | null => {
    if (!status) return null;
    const phase = status.phases.find((p) => p.phase === phaseName);
    return phase?.error_message ?? null;
  };

  // Get phase content as formatted markdown
  const getPhaseContent = (phaseName: AnalysisPhase): string | null => {
    if (!results) return null;
    const data = results[phaseName] as Record<string, unknown> | null;
    if (!data) return null;
    const formatted = formatPhaseAsMarkdown(phaseName, data);
    // Return null instead of empty string so hasContent logic works correctly
    return formatted.trim() || null;
  };

  // No analysis yet
  if (!status && !isRunning) {
    return (
      <div className="px-5 py-6">
        <ContentState
          icon={(props) => <AppIcon name="summary" {...props} />}
          title={S.analysis.noResults}
          description={S.analysis.noResultsDesc}
          tone="muted"
        />
      </div>
    );
  }

  const figureList = figures?.figures ?? [];
  const tableList = tables?.tables ?? [];

  const screeningSummary = buildPhaseSummary('screening', results, recipe, figureList, tableList, visualizations);
  const citationSummary = buildPhaseSummary('citation', results, recipe, figureList, tableList, visualizations);
  const visualResults = status?.interactive_supported && results?.visual && figures && tables
    ? { ...results, visual: { ...results.visual, extracted_figure_count: figureList.length, extracted_table_count: tableList.length } }
    : results;
  const visualSummary = buildPhaseSummary('visual', visualResults, recipe, figureList, tableList, visualizations);
  const recipeSummary = buildPhaseSummary('recipe', results, recipe, figureList, tableList, visualizations);
  const deepDiveSummary = buildPhaseSummary('deep_dive', results, recipe, figureList, tableList, visualizations);
  const recipeReady = getPhaseStatus('recipe') === 'completed' && Boolean(paperId);
  const recipeParams = (recipe?.recipe ?? results?.recipe)?.parameters;
  const recipeParamCount = Array.isArray(recipeParams) ? recipeParams.length : 0;
  // 분석하면 레시피가 생길 논문이다. 실행 환경이 막힌 것처럼 말하지 않는다.
  const awaitingRecipe = !recipe && !recipeReady && !isReview && status?.interactive_supported !== false;
  const workbenchStatus = buildWorkbenchStatusSummary({
    status,
    artifactStatus,
    figures: figureList,
    tables: tableList,
    recipe,
    visualizations,
    terminalState,
  });
  const stepSegments = buildStepSegments(status);
  const skippedPhases = status?.phases.filter((phase) => phase.status === 'skipped') ?? [];
  const runningPhases = status?.phases.filter((phase) => phase.status === 'running') ?? [];

  // Reconcile failures across both core phases and deliverable completion_checks
  const failedItemsMap = new Map<StageCompletion['stage'], FailureItem>();
  for (const phase of status?.phases ?? []) {
    if (phase.status === 'error') {
      failedItemsMap.set(phase.phase, {
        label: PHASE_LABELS[phase.phase],
        reason: phase.error_message?.trim() || null,
        kind: 'error',
      });
    }
  }
  for (const check of status?.completion_checks ?? []) {
    if (check.status === 'error' || check.status === 'missing') {
      const existing = failedItemsMap.get(check.stage);
      failedItemsMap.set(check.stage, {
        label: check.label || STAGE_LABELS[check.stage],
        reason: existing?.reason || check.reason?.trim() || null,
        kind: existing?.kind === 'error' || check.status === 'error' ? 'error' : 'missing',
      });
    }
  }
  const failedItems = [...failedItemsMap.values()];
  const hasActualError = failedItems.some((item) => item.kind === 'error');
  const failurePrefix = hasActualError ? '실패' : '산출물 없음';
  const failedPhasesText = summarizeFailureGroups(failedItems);
  const failedPhasesCopyText = failedItems
    .map((item) => (item.reason ? `${item.label}: ${item.reason}` : item.label))
    .join('\n');

  // Non-completed highlights surfaced cleanly under the 5+3 mini stepper (grouped, never duplicating missing/error)
  const allSegments = [...stepSegments.core, ...stepSegments.deliverables];
  const highlightSummaries = summarizeHighlights(allSegments);

  const screeningContent = getPhaseContent('screening');
  const citationContent = getPhaseContent('citation');
  const deepDiveCopyText = deepDiveData ? () => formatDeepDiveText(deepDiveData) : undefined;
  const hasAnySummaryCopy = Boolean(screeningContent || deepDiveData || citationContent);
  const buildFullSummaryCopyText = () => {
    const sections: string[] = [];
    if (screeningContent) sections.push(`## ${PHASE_META.screening.label}\n\n${screeningContent}`);
    if (deepDiveData) {
      const dd = formatDeepDiveText(deepDiveData);
      if (dd) sections.push(`## ${PHASE_META.deep_dive.label}\n\n${dd}`);
    }
    if (citationContent) sections.push(`## ${PHASE_META.citation.label}\n\n${citationContent}`);
    return sections.join('\n\n');
  };
  const hasIncompleteChecks = Boolean(
    status?.completion_checks?.some(
      (check) => check.status === 'missing' || check.status === 'partial' || check.status === 'error',
    ),
  );
  const coverageKind = deepDiveData ? readInputCoverage(deepDiveData).kind : null;
  const compactCompleted = status?.overall_status === 'completed'
    && Boolean(results?.screening && deepDiveData)
    && terminalState !== 'cancelled'
    && status.phases.length > 0
    && status.phases.every((phase) => phase.status === 'completed' || phase.status === 'skipped')
    && !hasIncompleteChecks
    && extensions?.kind !== 'invalid'
    && coverageKind !== 'partial' && coverageKind !== 'unknown'
    && !artifactsUnsettled(artifactStatus)
    && ![figures?.visual_state, tables?.visual_state].some((value) => value === 'partial' || value === 'running' || value === 'error')
    && ![figures?.artifacts_ready, tables?.artifacts_ready].includes(false);
  const isActiveRun = Boolean(status && analysisIsActive(status) && terminalState !== 'cancelled');
  const isPartialState =
    status?.runtime_state === 'partial'
    || (status?.runtime_state === 'completed' && status.overall_status !== 'completed')
    || Boolean(status?.phases.some((phase) => phase.status === 'partial'));
  const needsReconcileOrRecovery = Boolean(
    status && (analysisNeedsReconciliation(status) || status.runtime_state === 'recovery_pending'),
  );
  const isCancelledState = terminalState === 'cancelled' || status?.overall_status === 'cancelled' || status?.runtime_state === 'cancelled';
  const showInlineNextAction =
    isActiveRun
    || failedItems.length > 0
    || status?.overall_status === 'pending'
    || needsReconcileOrRecovery
    || isPartialState
    || isCancelledState
    || hasIncompleteChecks;
  const hasRuntimeDetails = Boolean(
    status?.runtime_state !== undefined
    || status?.completion_checks?.length
    || !showInlineNextAction,
  );
  const inlineUsageUnknown = status?.runtime_state !== undefined && (
    analysisNeedsReconciliation(status)
    || status.usage_unknown === true
    || status.total_cost_usd == null
    || status.total_tokens_in == null
    || status.total_tokens_out == null
  );
  const inlineCostSummary = status?.runtime_state !== undefined
    ? inlineUsageUnknown ? '비용 미확인' : `$${status.total_cost_usd!.toFixed(4)}`
    : null;
  const hasPhaseSteps = Boolean(status && status.overall_status !== 'pending' && status.phases.length > 0);
  const activeWorkLabel = runningPhases.length > 1
    ? `${runningPhases.map((phase) => PHASE_LABELS[phase.phase]).join(' · ')} (${runningPhases.length}개 동시)`
    : runningPhases.length === 1
      ? PHASE_LABELS[runningPhases[0].phase]
      : status?.current_phase
        ? PHASE_LABELS[status.current_phase]
        : workbenchStatus.currentPhaseLabel;

  // Core 5-Tab IA (09:B): 요약 · 종합(또는 리뷰 지도) · 시각자료 · 레시피 · 읽기 도구
  const tabs: ReadonlyArray<AnalysisTabItem<PrimaryTab>> = [
    {
      key: 'summary',
      label: S.workbench.summaryTab,
      id: `${tabsBaseId}-tab-summary`,
      panelId: `${tabsBaseId}-panel-summary`,
    },
    isReview
      ? {
          key: 'review',
          label: S.reviewMap.tabLabel,
          id: `${tabsBaseId}-tab-review`,
          panelId: `${tabsBaseId}-panel-review`,
        }
      : {
          key: 'synthesis',
          label: S.synthesis.tabLabel,
          id: `${tabsBaseId}-tab-synthesis`,
          panelId: `${tabsBaseId}-panel-synthesis`,
        },
    {
      key: 'visuals',
      label: '시각자료',
      count: figureList.length + tableList.length > 0 ? figureList.length + tableList.length : undefined,
      id: `${tabsBaseId}-tab-visuals`,
      panelId: `${tabsBaseId}-panel-visuals`,
    },
    {
      key: 'recipe',
      label: S.workbench.recipeTab,
      count: recipeParamCount > 0 ? recipeParamCount : undefined,
      id: `${tabsBaseId}-tab-recipe`,
      panelId: `${tabsBaseId}-panel-recipe`,
    },
    {
      key: 'reading',
      label: '읽기 도구',
      count: sharedTerms.length > 0 ? sharedTerms.length : undefined,
      hasCue: sharedTerms.length === 0 && Boolean(sharedGuide?.guide),
      id: `${tabsBaseId}-tab-reading`,
      panelId: `${tabsBaseId}-panel-reading`,
    },
  ];

  const visualsSubTabs: ReadonlyArray<SubTabItem<VisualsSubTab>> = [
    {
      key: 'figures',
      label: S.workbench.figuresTab,
      cue: figureList.length > 0 ? String(figureList.length) : undefined,
    },
    {
      key: 'tables',
      label: S.workbench.tablesTab,
      cue: tableList.length > 0
        ? String(tableList.length)
        : tables?.visual_state === 'ready'
          ? '0'
          : undefined,
    },
  ];

  const readingSubTabs: ReadonlyArray<SubTabItem<ReadingSubTab>> = [
    {
      key: 'guide',
      label: S.workbench.guideTab,
      cue: sharedGuide?.guide ? '저장됨' : undefined,
    },
    {
      key: 'terminology',
      label: '용어 사전',
      cue: sharedTerms.length > 0 ? String(sharedTerms.length) : undefined,
    },
  ];

  const showReturnToSummaryInVisuals =
    (visualsSubTab === 'figures' && returnFromSummary === 'figures')
    || (visualsSubTab === 'tables' && returnFromSummary === 'tables');

  return (
    <div className="wb-analysis-panel flex h-full min-h-0 flex-col bg-surface">
      <div className="sticky top-0 z-20 flex max-h-[55%] flex-col border-b border-border/70 bg-bg">
        <div className="wb-analysis-gutter min-h-0 overflow-y-auto overscroll-contain">
          {compactCompleted ? (
            <div data-status-compact className="wb-status-band wb-status-band--compact">
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-xs text-fg-secondary">
                <div className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1">
                  <AppIcon name="success" className="motion-success h-3.5 w-3.5 text-success" />
                  <span className="font-semibold text-fg">{workbenchStatus.runStateLabel}</span>
                  <span className="tabular-nums">완료 {workbenchStatus.completedCount}{skippedPhases.length > 0 ? `, 건너뜀 ${skippedPhases.length}` : ''}</span>
                  {inlineCostSummary && (
                    <>
                      <span className="text-border" aria-hidden="true">·</span>
                      <span className="tabular-nums text-fg-muted">{inlineCostSummary}</span>
                    </>
                  )}
                  {skippedPhases.length > 0 && (
                    <details className="relative text-fg-muted">
                      <summary className="cursor-pointer focus-visible:outline-2 focus-visible:outline-accent">건너뛴 단계 보기</summary>
                      <ul className="mt-1 break-words rounded-surface border border-border bg-surface p-3">
                        {skippedPhases.map((phase) => (
                          <li key={phase.phase}>{PHASE_META[phase.phase].label}: {phase.error_message || S.status.skipped}</li>
                        ))}
                      </ul>
                    </details>
                  )}
                </div>
                {hasRuntimeDetails && (status?.runtime_state !== undefined || status?.completion_checks?.length) && (
                  <button
                    type="button"
                    data-status-details-toggle
                    aria-expanded={detailsExpanded}
                    aria-controls={detailsRegionId}
                    onClick={() => setDetailsExpanded((prev) => !prev)}
                    className="analysis-status-toggle"
                  >
                    <span>{detailsExpanded ? '상세 접기' : '상세'}</span>
                    <AppIcon
                      name="chevron-down"
                      className={`h-3 w-3 transition-transform duration-150 ${detailsExpanded ? 'rotate-180' : ''}`}
                      aria-hidden="true"
                    />
                  </button>
                )}
              </div>
            </div>
          ) : (
            <div className="analysis-status-bar wb-status-band" data-status-tone={workbenchStatus.statusTone}>
              <span className="sr-only">{S.workbench.statusRailTitle}</span>
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
                <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1">
                  {isActiveRun ? (
                    <span className="analysis-status-pulse" aria-hidden="true" />
                  ) : workbenchStatus.statusTone === 'danger' ? (
                    <AppIcon name="error" className="h-3.5 w-3.5 shrink-0 text-danger" />
                  ) : workbenchStatus.statusTone === 'warning' ? (
                    <AppIcon name="warning" className="h-3.5 w-3.5 shrink-0 text-warning" />
                  ) : workbenchStatus.statusTone === 'success' ? (
                    <AppIcon name="success" className="h-3.5 w-3.5 shrink-0 text-success" />
                  ) : (
                    <span className="h-2 w-2 shrink-0 rounded-full bg-accent" aria-hidden="true" />
                  )}
                  <h3 className={`whitespace-nowrap text-sm font-semibold ${
                    workbenchStatus.statusTone === 'warning'
                      ? 'text-warning-fg'
                      : workbenchStatus.statusTone === 'danger'
                        ? 'text-danger-fg'
                        : 'text-fg'
                  }`}>
                    {isActiveRun ? '분석 중' : workbenchStatus.displayStatusLabel}
                  </h3>
                  {workbenchStatus.totalCount > 0 && (
                    <span className="text-xs text-fg-secondary tabular-nums">
                      {workbenchStatus.completedCount}/{workbenchStatus.totalCount}
                      {workbenchStatus.skippedCount > 0 ? `, 건너뜀 ${workbenchStatus.skippedCount}` : ''}
                    </span>
                  )}
                  {isActiveRun && (
                    <span
                      data-status-current-work
                      className="min-w-0 truncate text-xs text-fg-secondary"
                    >
                      {activeWorkLabel}
                    </span>
                  )}
                  {inlineCostSummary && (
                    <>
                      <span className="text-border" aria-hidden="true">·</span>
                      <span className="text-xs text-fg-muted tabular-nums">{inlineCostSummary}</span>
                    </>
                  )}
                </div>

                <div className="flex shrink-0 items-center gap-1.5">
                  {status && analysisNeedsReconciliation(status) && status.execution_id && onReconcile && (
                    <button
                      className="btn-secondary inline-flex h-8 items-center gap-1 px-2.5 text-xs font-medium text-danger-fg"
                      type="button"
                      data-reconcile-trigger
                      onClick={() => setReconcileModalOpen(true)}
                    >
                      미확인 상태 정리
                    </button>
                  )}
                  {retry && status?.execution_id && (
                    <button
                      className="btn-secondary inline-flex h-8 items-center gap-1 px-2.5 text-xs font-medium"
                      type="button"
                      onClick={() => setRetryId(status.execution_id ?? null)}
                    >
                      {retry.label}만 다시 시도
                    </button>
                  )}
                  {hasRuntimeDetails && (
                    <button
                      type="button"
                      data-status-details-toggle
                      aria-expanded={detailsExpanded}
                      aria-controls={detailsRegionId}
                      onClick={() => setDetailsExpanded((prev) => !prev)}
                      className="analysis-status-toggle"
                    >
                      <span>{detailsExpanded ? '상세 접기' : '상세'}</span>
                      <AppIcon
                        name="chevron-down"
                        className={`h-3 w-3 transition-transform duration-150 ${detailsExpanded ? 'rotate-180' : ''}`}
                        aria-hidden="true"
                      />
                    </button>
                  )}
                  {hasPhaseSteps && (
                    <button
                      type="button"
                      ref={stepsToggle}
                      data-status-steps-toggle
                      aria-expanded={stepsExpanded}
                      aria-controls={stepsExpanded ? stepsRegionId : undefined}
                      onClick={() => setStepsExpanded((prev) => !prev)}
                      className="analysis-status-toggle"
                    >
                      <span>{stepsExpanded ? '단계 접기' : '단계 보기'}</span>
                      <AppIcon
                        name="chevron-down"
                        className={`h-3 w-3 transition-transform duration-150 ${stepsExpanded ? 'rotate-180' : ''}`}
                        aria-hidden="true"
                      />
                    </button>
                  )}
                </div>
              </div>

              {/* 1-Line 5+3 Mini Stepper Progress Bar (Axis 13:B, GPU-safe scaleX fill) */}
              <div className="mini-stepper-row" data-mini-stepper>
                <div
                  role="progressbar"
                  aria-label={S.workbench.statusRailTitle}
                  aria-valuemin={0}
                  aria-valuemax={Math.max(workbenchStatus.totalCount, 1)}
                  aria-valuenow={Math.round(workbenchStatus.progressRatio * workbenchStatus.totalCount)}
                  className="sr-only"
                />
                <div className="mini-stepper" role="group" aria-label="분석 단계 진행 현황">
                  <div className="mini-stepper-group mini-stepper-group--core" data-stepper-group="core">
                    {stepSegments.core.map((seg) => (
                      <button
                        key={seg.id}
                        type="button"
                        data-stepper-segment={seg.id}
                        data-seg-status={seg.status}
                        disabled={seg.status === 'pending'}
                        title={segmentTitle(seg)}
                        aria-label={segmentTitle(seg)}
                        onClick={() => openStage(seg.id)}
                        className="mini-stepper-seg"
                      >
                        <span className="mini-stepper-track">
                          <span
                            className="mini-stepper-fill"
                            style={{ transform: `scaleX(${segmentScale(seg.status)})` }}
                          />
                        </span>
                      </button>
                    ))}
                  </div>
                  {stepSegments.deliverables.length > 0 && (
                    <>
                      <span className="mini-stepper-sep" aria-hidden="true" data-stepper-separator />
                      <div
                        className="mini-stepper-group mini-stepper-group--deliverables"
                        data-stepper-group="deliverables"
                      >
                        {stepSegments.deliverables.map((seg) => (
                          <button
                            key={seg.id}
                            type="button"
                            data-stepper-segment={seg.id}
                            data-seg-status={seg.status}
                            disabled={seg.status === 'pending' || seg.status === 'cancelled' || seg.status === 'skipped' || seg.status === 'unsupported'}
                            title={segmentTitle(seg)}
                            aria-label={segmentTitle(seg)}
                            onClick={() => openStage(seg.id)}
                            className="mini-stepper-seg"
                          >
                            <span className="mini-stepper-track">
                              <span
                                className="mini-stepper-fill"
                                style={{ transform: `scaleX(${segmentScale(seg.status)})` }}
                              />
                            </span>
                          </button>
                        ))}
                      </div>
                    </>
                  )}
                </div>
              </div>

              {highlightSummaries.length > 0 && (
                <div className="mini-stepper-legend" data-stepper-highlights>
                  {highlightSummaries.map((item, idx) => (
                    <span key={item.key} className="inline-flex items-center gap-2">
                      {idx > 0 && <span className="text-border" aria-hidden="true">·</span>}
                      <span
                        className={
                          item.status === 'partial'
                            ? 'text-warning-fg'
                            : 'text-fg-muted'
                        }
                      >
                        {item.text}
                      </span>
                    </span>
                  ))}
                </div>
              )}

              {failedItems.length > 0 && (
                <div
                  role={hasActualError ? 'alert' : 'status'}
                  data-status-failure
                  data-failure-kind={hasActualError ? 'error' : 'missing'}
                  className={`mt-1 flex items-center gap-1.5 text-xs leading-snug ${
                    hasActualError ? 'text-danger-fg' : 'text-fg-secondary'
                  }`}
                >
                  <AppIcon
                    name={hasActualError ? 'error' : 'warning'}
                    className={`h-3.5 w-3.5 shrink-0 ${
                      hasActualError ? 'text-danger' : 'text-warning'
                    }`}
                    aria-hidden="true"
                  />
                  <span className="min-w-0 flex-1 break-words">
                    <span className={hasActualError ? 'font-medium' : 'font-medium text-fg'}>
                      {failurePrefix}:
                    </span>{' '}
                    {failedPhasesText}
                  </span>
                  <CopyButton
                    text={`${failurePrefix}:\n${failedPhasesCopyText}`}
                    label="오류 메시지 복사"
                    size="xs"
                  />
                </div>
              )}

              {showInlineNextAction && (
                <p
                  data-status-next-action
                  className="mt-1 text-xs leading-snug text-fg-muted"
                >
                  {workbenchStatus.nextActionLabel}
                </p>
              )}

              {hasPhaseSteps && stepsExpanded && status && (
                <div id={stepsRegionId} data-status-steps-panel className="analysis-status-steps-panel">
                  <ProgressTracker
                    phases={status.phases}
                    completionChecks={status.completion_checks}
                    onSelectStage={(stage) => openStage(stage, true)}
                  />
                </div>
              )}
            </div>
          )}

          {retry && status?.execution_id && (
            <Modal open={retryId === status.execution_id} onClose={() => setRetryId(null)} title={`${retry.label} 재시도`}>
              <p className="mb-4 text-sm text-fg-secondary">{retry.label} 단계만 실행해요. 성공한 다른 결과는 유지돼요. 모델 호출 비용이 발생할 수 있어요.</p>
              <div className="flex gap-2">
                <button type="button" className="btn-primary flex-1 py-2 text-sm" onClick={() => {
                  setRetryId(null);
                  void onRetryStage?.(retry.stage);
                }}>다시 시도</button>
                <button type="button" className="btn-ghost flex-1 py-2 text-sm" onClick={() => setRetryId(null)}>취소</button>
              </div>
            </Modal>
          )}

          {status && analysisNeedsReconciliation(status) && status.execution_id && onReconcile && (
            <Modal open={reconcileModalOpen} onClose={() => setReconcileModalOpen(false)} title="미확인 상태 정리">
              <p className="mb-4 text-sm leading-relaxed text-fg-secondary">
                중단된 요청의 원격 응답을 확인할 수 없어요. 공급사에 비용이 이미 청구되었을 수 있으며, 자동으로 다시 요청하지 않아요. 잠금을 해제하면 예약 금액 전액이 비용 추정치에 반영되고 다시 분석할 수 있어요.
              </p>
              <div className="flex gap-2">
                <button
                  type="button"
                  className="btn-primary flex-1 py-2 text-sm"
                  data-reconcile-confirm
                  onClick={() => {
                    const execId = status.execution_id!;
                    setReconcileModalOpen(false);
                    void onReconcile(execId);
                  }}
                >
                  잠금 해제 및 정산
                </button>
                <button type="button" className="btn-ghost flex-1 py-2 text-sm" onClick={() => setReconcileModalOpen(false)}>취소</button>
              </div>
            </Modal>
          )}

          {hasRuntimeDetails && (
            <div
              id={detailsRegionId}
              data-status-details-panel
              hidden={!detailsExpanded}
              className="mt-2.5 mb-2 space-y-2.5 rounded-surface border border-border/60 bg-surface px-4 py-3"
            >
              {!compactCompleted && !showInlineNextAction && (
                <p data-status-next-action className="text-xs leading-relaxed text-fg-secondary">
                  {workbenchStatus.nextActionLabel}
                </p>
              )}
              <AnalysisRuntimeDetails status={status} results={results} />
              {Boolean(status?.completion_checks?.length) && (
                <details className="completion-checks rounded-surface border border-border/60 px-3 py-2 text-xs">
                  <summary className="cursor-pointer text-fg-secondary focus-visible:outline-2 focus-visible:outline-accent">
                    {(() => {
                      const checks = status?.completion_checks ?? [];
                      const completedChecks = checks.filter((check) => check.status === 'completed').length;
                      const skippedChecks = checks.filter((check) => check.status === 'skipped').length;
                      return skippedChecks > 0
                        ? `단계별 산출물 확인 (완료 ${completedChecks} · 건너뜀 ${skippedChecks} / ${checks.length})`
                        : `단계별 산출물 확인 (${completedChecks}/${checks.length})`;
                    })()}
                  </summary>
                  <div className="completion-check-content">
                    <p className="mt-2 text-fg-muted">저장된 결과의 필수 항목과 파일을 확인해요. 과학적 정확성은 원문과 별도로 검토해 주세요.</p>
                    <ul className="mt-2 max-h-64 space-y-2 overflow-y-auto overscroll-contain focus-visible:outline-2 focus-visible:outline-accent" aria-label="단계별 산출물 상태" tabIndex={0}>
                      {status?.completion_checks?.map((check) => (
                        <li key={check.stage} className="min-w-0 break-words">
                          <span className="font-medium text-fg">{check.label}: {({ pending: '대기', cancelled: S.status.cancelled, completed: '산출물 확인됨', skipped: '건너뜀', partial: '일부만 준비됨', missing: '산출물 없음', error: '검증 실패', unsupported: '미지원' })[check.status]}</span>
                          <p className="mt-0.5 text-fg-muted">{check.reason}</p>
                        </li>
                      ))}
                    </ul>
                  </div>
                </details>
              )}
            </div>
          )}
        </div>
        <div className="wb-analysis-gutter shrink-0">
          <AnalysisTabs tabs={tabs} activeKey={activeTab} onSelect={selectTab} />
        </div>
      </div>

      <div
        ref={scrollRef}
        data-analysis-scroll
        className="reading-panel min-h-0 flex-1 overflow-y-auto bg-surface scroll-stable"
        onScroll={(event) => {
          if (activeTab === 'summary') summaryScrollTop.current = event.currentTarget.scrollTop;
        }}
      >
        {/* 1. 요약 */}
        <div
          key={paperId}
          ref={summaryRef}
          id={`${tabsBaseId}-panel-summary`}
          role="tabpanel"
          aria-labelledby={`${tabsBaseId}-tab-summary`}
          data-summary-panel
          hidden={activeTab !== 'summary'}
          className="reading-panel-content space-y-5"
        >
          {paperSkim && paperId ? (
            <PaperProfileBar
              paperId={paperId}
              skim={paperSkim}
              canMutate={canMutateReadingSession}
              onSessionUpdated={onReadingSessionUpdated}
              headerAction={
                hasAnySummaryCopy ? (
                  <CopyButton
                    text={buildFullSummaryCopyText}
                    label="요약 전체 복사"
                    textLabel="전체 복사"
                  />
                ) : undefined
              }
            />
          ) : hasAnySummaryCopy ? (
            <div className="flex items-center justify-end">
              <CopyButton
                text={buildFullSummaryCopyText}
                label="요약 전체 복사"
                textLabel="전체 복사"
              />
            </div>
          ) : null}
          {paperSkim?.latest_session && (
            <ReaderPanel
              session={paperSkim.latest_session}
              canMutate={canMutateReadingSession}
              onSessionUpdated={onReadingSessionUpdated}
              onResume={onResumeQuickCheck}
            />
          )}

          <div className="space-y-1">
            <PhaseSection
              phaseName="screening"
              phaseStatus={getPhaseStatus('screening')}
              errorMessage={getPhaseErrorMessage('screening')}
              content={screeningContent}
              defaultExpanded={true}
              expanded={screeningExpanded}
              onExpandedChange={setScreeningExpanded}
              summaryLine={screeningSummary.summaryLine}
              collapsedMeta={screeningSummary.collapsedMeta}
              expandedMeta={screeningSummary.expandedMeta}
              metaItems={screeningSummary.metaItems}
              tone={screeningSummary.tone}
              citations={summaryCitations}
              copyText={screeningContent ?? undefined}
            />

            <PhaseSection
              phaseName="deep_dive"
              phaseStatus={getPhaseStatus('deep_dive')}
              errorMessage={getPhaseErrorMessage('deep_dive')}
              content={null}
              defaultExpanded={true}
              expanded={deepDiveExpanded}
              onExpandedChange={setDeepDiveExpanded}
              summaryLine={deepDiveSummary.summaryLine}
              collapsedMeta={deepDiveSummary.collapsedMeta}
              expandedMeta={deepDiveSummary.expandedMeta}
              tone={deepDiveSummary.tone}
              citations={summaryCitations}
              copyText={deepDiveCopyText}
            >
              {deepDiveData && <DeepDiveSummary data={deepDiveData} citations={summaryCitations} />}
            </PhaseSection>

            <PhaseSection
              phaseName="citation"
              phaseStatus={getPhaseStatus('citation')}
              errorMessage={getPhaseErrorMessage('citation')}
              content={citationContent}
              defaultExpanded={false}
              expanded={citationExpanded}
              onExpandedChange={setCitationExpanded}
              summaryLine={citationSummary.summaryLine}
              collapsedMeta={citationSummary.collapsedMeta}
              expandedMeta={citationSummary.expandedMeta}
              tone={citationSummary.tone}
              citations={summaryCitations}
              copyText={citationContent ?? undefined}
            />
          </div>
          {paperId && results && <ReportExport key={paperId} paperId={paperId} supported={canInteract} />}
        </div>

        {/* 2. 종합 */}
        {activeTab === 'synthesis' && (
          <div
            id={`${tabsBaseId}-panel-synthesis`}
            role="tabpanel"
            aria-labelledby={`${tabsBaseId}-tab-synthesis`}
            className="reading-panel-content space-y-5"
          >
            {returnFromSummary === 'synthesis' && (
              <div className="flex justify-end">
                <button
                  type="button"
                  className="btn-ghost shrink-0 px-2.5 py-1 text-xs"
                  onClick={() => selectTab('summary')}
                >
                  요약으로 돌아가기
                </button>
              </div>
            )}
            <SynthesisView
              paperId={paperId ? Number(paperId) : null}
              synthesis={synthesis ?? null}
              visualizations={visualizations}
              legacyMermaid={mermaidDiagram}
              deepDive={(results?.deep_dive as Record<string, unknown> | null) ?? null}
              figures={figureList}
              recipe={recipe}
              analysisRunning={isRunning}
              generationSupported={status?.runtime_state === undefined}
              interactiveSupported={status?.interactive_supported === true}
              synthesisSupported={status?.runtime_state === undefined || status?.synthesis_supported === true}
              onRefreshSynthesis={onRefreshSynthesis}
              onOpenFigure={openFigureFromSynthesis}
              onOpenRecipe={() => selectTab('recipe')}
              onJumpToPage={onGuideJumpToPage}
            />
          </div>
        )}

        {/* 2 (Review). 리뷰 지도 */}
        {activeTab === 'review' && isReview && (
          <div
            id={`${tabsBaseId}-panel-review`}
            role="tabpanel"
            aria-labelledby={`${tabsBaseId}-tab-review`}
            className="reading-panel-content"
          >
            {reviewMap
              ? <ReviewMapView reviewMap={reviewMap} onJumpToPage={onGuideJumpToPage} />
              : <p className="text-sm text-fg-muted">{S.reviewMap.unavailable}</p>}
          </div>
        )}

        {/* 3. 시각자료 (2nd-tier: 그림 / 표) */}
        {activeTab === 'visuals' && (
          <div
            id={`${tabsBaseId}-panel-visuals`}
            role="tabpanel"
            aria-labelledby={`${tabsBaseId}-tab-visuals`}
            className="reading-panel-content space-y-5"
          >
            <QuietSubTabs
              items={visualsSubTabs}
              activeKey={visualsSubTab}
              onSelect={selectVisualsSubTab}
              ariaLabel="시각자료 하위 탭"
              rightSlot={<>
                {onReextractVisuals && status?.saved_visuals_supported && (
                  <button
                    type="button"
                    className="btn-ghost shrink-0 px-2.5 py-1 text-xs"
                    disabled={isRunning || reextracting}
                    onClick={() => void reextractVisuals()}
                  >
                    {reextracting ? '다시 추출하는 중' : '그림과 표 다시 추출'}
                  </button>
                )}
                {showReturnToSummaryInVisuals && (
                  <button
                    type="button"
                    className="btn-ghost shrink-0 px-2.5 py-1 text-xs"
                    onClick={() => selectTab('summary')}
                  >
                    요약으로 돌아가기
                  </button>
                )}
              </>}
            />

            {visualsSubTab === 'figures' ? (
              <div className="space-y-4">
                <div className="min-w-0">
                  <p className="text-xs leading-relaxed text-fg-secondary">
                    {visualSummary.figureLine || '시각 검증 결과와 그림을 한곳에서 확인할 수 있어요.'}
                  </p>
                  {visualSummary.detailLine && (
                    <p className="mt-1 text-2xs text-fg-muted">{visualSummary.detailLine}</p>
                  )}
                </div>

                <FigureGallery
                  figures={figureList}
                  paperId={paperId ?? ''}
                  generationSupported={canInteract && figureModel !== null}
                  cancelSupported={(interactiveSupported ?? status?.interactive_supported) === true}
                  loading={getPhaseStatus('visual') === 'running'}
                  visualState={figures?.visual_state}
                  visualError={figures?.visual_error}
                  artifactsReady={figures?.artifacts_ready}
                  artifactsError={figures?.artifacts_error}
                  onJumpToFigurePage={onJumpToFigurePage}
                />
              </div>
            ) : (
              <div className="space-y-4">
                <div className="min-w-0">
                  <p className="text-xs leading-relaxed text-fg-secondary">
                    {visualSummary.tableLine || '복구한 표 구조와 저장한 CSV/HTML 자산을 한곳에서 확인할 수 있어요.'}
                  </p>
                  {visualSummary.detailLine && (
                    <p className="mt-1 text-2xs text-fg-muted">{visualSummary.detailLine}</p>
                  )}
                </div>

                <TableGallery
                  tables={tableList}
                  loading={getPhaseStatus('visual') === 'running'}
                  visualState={tables?.visual_state}
                  visualError={tables?.visual_error}
                  artifactsReady={tables?.artifacts_ready}
                  artifactsError={tables?.artifacts_error}
                  onJumpToTablePage={onJumpToTablePage}
                />
              </div>
            )}
          </div>
        )}

        {/* 4. 레시피 */}
        {activeTab === 'recipe' && (
          <div
            id={`${tabsBaseId}-panel-recipe`}
            role="tabpanel"
            aria-labelledby={`${tabsBaseId}-tab-recipe`}
            className="reading-panel-content space-y-5"
          >
            <div className="workbench-tab-heading">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <AppIcon name="recipe" className="h-4 w-4 text-accent" />
                  <h3 className="text-lg font-semibold text-fg">
                    {S.workbench.recipeTab}
                  </h3>
                </div>
                <p className="mt-1 text-xs leading-relaxed text-fg-muted">
                  {recipeSummary.summaryLine || '재현 파라미터와 핵심 실험 정보를 먼저 검토하세요.'}
                </p>
              </div>
            </div>

            <RecipeCard
              recipe={recipe}
              loading={getPhaseStatus('recipe') === 'running'}
              onJumpToEvidence={onJumpToEvidence}
            />

            {/* 실험 계획은 레시피에서 파생되므로 별도 탭이 아니라 이 탭의 하위 섹션이다. */}
            <div className="border-t border-border/45 pt-5">
              <div className="mb-3 flex items-center gap-2">
                <AppIcon name="experiment" className="h-4 w-4 text-accent" />
                <h3 className="text-sm font-semibold text-fg">{S.workbench.experimentTab}</h3>
              </div>
              {status?.runtime_state !== undefined && !status.local_experiment_plan && !awaitingRecipe ? (
                <p className="text-sm text-fg-muted">현재 실행 환경에서는 실험 계획서를 별도로 생성할 수 없어요.</p>
              ) : recipeReady && paperId ? (
                <ExperimentPlanTab key={paperId} paperId={paperId} recipeAvailable={recipeReady} localRecipe={status?.local_experiment_plan} />
              ) : (
                <ContentState
                  icon={(props) => <AppIcon name="experiment" {...props} />}
                  title={S.workbench.experimentTab}
                  description={S.workbench.experimentPending}
                  tone="muted"
                  compact
                />
              )}
            </div>
          </div>
        )}

        {/* 5. 읽기 도구 (2nd-tier: 읽기 안내 / 용어 사전 — 둘 다 마운트 유지해 검색·비교 상태 보존) */}
        <div
          id={`${tabsBaseId}-panel-reading`}
          role="tabpanel"
          aria-labelledby={`${tabsBaseId}-tab-reading`}
          hidden={activeTab !== 'reading'}
          className="reading-panel-content space-y-5"
        >
          <QuietSubTabs
            items={readingSubTabs}
            activeKey={readingSubTab}
            onSelect={selectReadingSubTab}
            ariaLabel="읽기 도구 하위 탭"
          />

          <div hidden={readingSubTab !== 'guide'}>
            <ReadingGuideTab
              key={paperId}
              paperId={paperId ?? null}
              generationSupported={generationSupported}
              generationUnavailableReason={generationUnavailableReason}
              onJumpToPage={onGuideJumpToPage}
              onSearchInPdf={onGuideSearchInPdf}
              sectionAnswers={extensions?.kind === 'current' ? extensions.sectionAnswers : undefined}
              onOpenSummary={openSummary}
            />
          </div>

          <div hidden={readingSubTab !== 'terminology'}>
            <TerminologyTab
              key={paperId}
              paperId={paperId ?? null}
              generationSupported={generationSupported}
              generationUnavailableReason={generationUnavailableReason}
              onSearchInPdf={onGuideSearchInPdf}
            />
          </div>
        </div>
      </div>
    </div>
  );
}
