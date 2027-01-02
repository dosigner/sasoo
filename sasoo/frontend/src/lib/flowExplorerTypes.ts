export type FlowEvidenceStatus = 'reported' | 'derived' | 'inferred' | 'missing';

export type FlowRegionTone =
  | 'primary'
  | 'network'
  | 'inferred'
  | 'output'
  | 'foundation'
  | 'neutral';

export type FlowAnchorSide = 'l' | 'r' | 't' | 'b';

export type FlowSchematicKind =
  | 'path'
  | 'network'
  | 'ode'
  | 'metrics'
  | 'generic';

export interface FlowSection {
  id: string;
  title: string;
  region?: FlowRegionTone;
  dashed?: boolean;
  /** Visual band (row group) for deterministic multi-section layout. */
  band: number;
  /** Column index within the same band. */
  column: number;
  /** How nodes inside this section flow. */
  layout?: 'row' | 'column' | 'grid';
  /** Number of columns when layout is 'grid'. */
  gridColumns?: number;
}

export interface FlowNode {
  id: string;
  title: string;
  subtitle?: string;
  summary: string;
  region: FlowRegionTone;
  status: FlowEvidenceStatus;
  statusLabel?: string;
  badge?: {
    label: string;
    tone: FlowRegionTone;
  };
  /** Target board ID when clicking drills into a nested map; otherwise opens details[id]. */
  targetBoardId?: string;
  /** Optional simple vector schematic shown on root overview cards. */
  schematic?: FlowSchematicKind;
  /** Parent section ID (optional on root overview). */
  sectionId?: string;
  /** Node ordering inside its section or board. */
  order?: number;
  /** Optional width hint in canvas px. */
  width?: number;
  /** Row in a top-down board. If every node has one, sections are not used. */
  layer?: number;
}

export interface FlowEdge {
  from: string;
  to: string;
  label?: string;
  dashed?: boolean;
  feedback?: boolean;
  noArrow?: boolean;
  fromSide?: FlowAnchorSide;
  toSide?: FlowAnchorSide;
  /** Extra routing clearance for same-side or feedback loops. */
  offset?: number;
  /** Label interpolation along the longest edge segment (0..1). */
  labelAt?: number;
  /** Route along the right edge of the board, in this lane. For edges that skip a row or go back. */
  detour?: number;
  /** Shift of the turn between two rows, so that lines from different cards do not merge. */
  lane?: number;
}

export interface FlowNote {
  id: string;
  title: string;
  body: string;
  tone?: 'yellow' | 'pink' | 'gray' | 'blue' | 'warn';
  /** Optional step badge (e.g. "01") for aligned root trace cards. */
  stepLabel?: string;
  /** Optional highlighted metric/equation callout inside a trace card. */
  highlight?: string;
  /** Optional region accent color matching the stage card directly above. */
  region?: FlowRegionTone;
  /** Optional dashed border flag for inferred/caveat trace steps. */
  dashed?: boolean;
  bullets?: string[];
}

export interface FlowBoard {
  id: string;
  parentId: string | null;
  title: string;
  subtitle: string;
  region: FlowRegionTone;
  kind: 'root' | 'subflow' | 'foundations';
  startCard?: {
    targetId: string;
    title: string;
    summary: string;
  };
  sections: FlowSection[];
  nodes: FlowNode[];
  edges: FlowEdge[];
  traceTitle?: string;
  traceBadge?: string;
  traceNotes?: FlowNote[];
  notes?: FlowNote[];
}

export interface FlowReference {
  location: string;
  note: string;
  page?: number;
}

export interface FlowSliderInput {
  id: string;
  label: string;
  min: number;
  max: number;
  step: number;
  defaultValue: number;
  unit?: string;
}

export type FlowFormulaPreset =
  | 'ot_interpolation'
  | 'ode_nfe_tradeoff'
  | 'cfm_velocity_loss'
  | 'pixel_bpd_shift';

export interface FlowSliderFormulaWidget {
  kind: 'slider_formula';
  tabLabel: string;
  heading: string;
  lead: string;
  preset: FlowFormulaPreset;
  inputs: FlowSliderInput[];
  footnote?: string;
}

export interface FlowStepperStep {
  label: string;
  title: string;
  description: string;
  formula?: string;
  highlightLines?: number[];
  metrics?: Array<{ label: string; value: string }>;
}

export interface FlowStepperWidget {
  kind: 'stepper';
  tabLabel: string;
  heading: string;
  lead: string;
  codeLines?: string[];
  steps: FlowStepperStep[];
}

export interface FlowQuizOption {
  label: string;
  correct: boolean;
  explanation: string;
}

export interface FlowQuizWidget {
  kind: 'quiz';
  tabLabel: string;
  heading: string;
  prompt: string;
  options: FlowQuizOption[];
}

export type FlowMiniWidget =
  | FlowSliderFormulaWidget
  | FlowStepperWidget
  | FlowQuizWidget;

export interface FlowNodeDetail {
  id: string;
  parentBoardId: string;
  title: string;
  subtitle?: string;
  oneLiner: string;
  region: FlowRegionTone;
  status: FlowEvidenceStatus;
  statusLabel?: string;
  badge?: {
    label: string;
    tone: FlowRegionTone;
  };
  io?: {
    inputTitle: string;
    inputSub: string;
    outputTitle: string;
    outputSub: string;
  };
  rows: Array<{ label: string; value: string }>;
  compareTable?: {
    title: string;
    headers: string[];
    rows: string[][];
  };
  analogy?: string;
  numericExample?: {
    title?: string;
    body: string;
    isExample?: boolean;
  };
  warnings?: string[];
  deeper?: string[];
  refs: FlowReference[];
  prerequisites?: string[];
  usedIn?: string[];
  widgets?: FlowMiniWidget[];
}

export interface FlowExplorerSpec {
  schemaVersion: '1.0';
  paperTitle: string;
  paperMeta: string;
  disclaimer: string;
  rootBoardId: string;
  foundationsBoardId?: string;
  boards: Record<string, FlowBoard>;
  details: Record<string, FlowNodeDetail>;
}

export const FLOW_STATUS_META: Record<
  FlowEvidenceStatus,
  { label: string; isDashed: boolean }
> = {
  reported: { label: '원문 확인', isDashed: false },
  derived: { label: '원문 기반 유도', isDashed: false },
  inferred: { label: '추론·예시', isDashed: true },
  missing: { label: '원문 미기재', isDashed: true },
};
