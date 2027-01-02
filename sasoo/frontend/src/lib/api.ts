import { markUnreachedStages } from '@/lib/analysisRuntime';
import type { ChatSelection } from '@/lib/selectionExplain';
// Sasoo API Client
// Communicates with the local backend server

const BACKEND_PORT = 8000;
const NETWORK_RETRY_DELAYS_MS = [300, 900, 1800];
const ELECTRON_NETWORK_RETRY_DELAYS_MS = [500, 1000, 2000, 4000, 8000];

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

export interface AnalysisFocus {
  chips: string[];
  note: string;
}

export function parseAnalysisFocus(raw: Paper['analysis_focus']): AnalysisFocus {
  if (!raw) return { chips: [], note: '' };
  let value: unknown = raw;
  if (typeof raw === 'string') {
    try {
      value = JSON.parse(raw);
    } catch {
      return { chips: [], note: '' };
    }
  }
  if (!value || typeof value !== 'object') return { chips: [], note: '' };
  const record = value as Record<string, unknown>;
  const chips = Array.isArray(record.chips)
    ? record.chips.filter((c): c is string => typeof c === 'string' && c.trim().length > 0)
    : [];
  const note = typeof record.note === 'string' ? record.note : '';
  return { chips, note };
}

export interface Paper {
  id: number;
  title: string;
  authors: string | null;
  year: number | null;
  journal: string | null;
  doi: string | null;
  domain: string;
  agent_used: string;
  explanation_level?: string | null;
  analysis_focus?: string | AnalysisFocus | null;
  folder_name: string;
  tags: string | null;
  status: PaperStatus;
  runtime_state?: string;
  analyzed_at: string | null;
  notes: string | null;
  created_at: string | null;
  text_ready: boolean;
  visual_ready: boolean;
  visual_state: VisualState;
  visual_error: string | null;
  artifacts_ready: boolean;
  backend_mode?: string;
  generation_supported?: boolean;
  interactive_supported?: boolean;
  chat_model?: string | null;
  figure_model?: string | null;
  mutation_supported?: boolean;
  read_only?: boolean;
  /** OpenAlex primary_topic 소분야 ID. DOI가 없거나 조회하지 못한 논문은 null. */
  openalex_subfield_id?: number | null;
  /** 소분야의 영문 대분야명(예: "Materials Science"). */
  openalex_field?: string | null;
}

export type ArtifactStatus = Pick<Paper, 'text_ready' | 'visual_ready' | 'visual_state'>;

export type PaperStatus =
  | 'pending'
  | 'analyzing'
  | 'completed'
  | 'error'
  | 'cancelled'
  | 'partial'
  | 'unknown';

export interface PaperFilters {
  domain?: string;
  year?: number;
  tags?: string[];
  status?: PaperStatus;
  search?: string;
  sort_by?: 'created_at' | 'title' | 'year' | 'analyzed_at';
  sort_order?: 'asc' | 'desc';
  page?: number;
  page_size?: number;
}

export interface PaperUpdateData {
  title?: string;
  tags?: string;
  domain?: string;
  notes?: string;
  explanation_level?: string;
  analysis_focus?: AnalysisFocus;
}

interface PaginatedResponse {
  completed_count?: number;
  papers: Paper[];
  total: number;
  page: number;
  page_size: number;
}

// UploadResponse is the same as Paper (backend returns PaperResponse)
export type UploadResponse = Paper;

// Analysis types
export type AnalysisPhase = 'screening' | 'citation' | 'visual' | 'recipe' | 'deep_dive';
export type PhaseStatusValue = 'pending' | 'running' | 'completed' | 'error' | 'skipped' | 'partial' | 'cancelled';
export type VisualState = 'ready' | 'running' | 'error' | 'partial';
export interface PhaseInfo {
  phase: AnalysisPhase;
  status: PhaseStatusValue;
  started_at: string | null;
  completed_at: string | null;
  model_used: string | null;
  tokens_in: number | null;
  tokens_out: number | null;
  cost_usd: number | null;
  error_message: string | null;
  /** 이 phase의 최신 결과가 현재 설정과 다른 (provider, model, effort)로 만들어졌으면 그 모델명. */
  stale_model?: string | null;
}

export interface StageCompletion {
  stage: AnalysisPhase | 'synthesis' | 'visualization' | 'review_map';
  label: string;
  /** markUnreachedStages sets 'pending' and 'cancelled'. The server sends 'missing' instead. */
  status: 'pending' | 'cancelled' | 'completed' | 'skipped' | 'partial' | 'missing' | 'error' | 'unsupported';
  reason: string;
  required: string[];
  result_id: number | null;
}

export interface AnalysisStatus {
  paper_id: number;
  overall_status: string; // pending | running | completed | error
  phases: PhaseInfo[];
  completion_checks?: StageCompletion[];
  progress_pct: number; // 0-100
  current_phase: AnalysisPhase | null;
  total_cost_usd: number | null;
  total_tokens_in: number | null;
  total_tokens_out: number | null;
  runtime_state?: string;
  validation_state?: string | null;
  interactive_supported?: boolean;
  local_experiment_plan?: boolean;
  execution_id?: string | null;
  saved_visuals_supported?: boolean;
  visualization_execution_id?: string | null;
  synthesis_supported?: boolean;
  retryable_stage?: StageCompletion['stage'] | null;
  retry_stage?: StageCompletion['stage'] | null;
  analysis_core_status?: 'completed' | 'incomplete';
  completion_scope?: 'analysis_core' | null;
  usage_unknown?: boolean;
}

export type AnalysisStageResults = Partial<Record<StageCompletion['stage'], Record<string, unknown> | null>> & {
  synthesis?: Omit<SynthesisResult, 'paper_id' | 'model_used' | 'cost_usd' | 'created_at'> | null;
  review_map?: ReviewMap | null;
  visualization?: Pick<VisualizationPlan, 'items' | 'total_count'> | null;
};

export interface AnalysisResults {
  paper_id: number;
  status: AnalysisStatus;
  screening: Record<string, unknown> | null;
  citation: Record<string, unknown> | null;
  visual: Record<string, unknown> | null;
  recipe: Record<string, unknown> | null;
  deep_dive: Record<string, unknown> | null;
  /** Review 논문만. deep_dive를 대신한다. 과거 백엔드 응답에는 키가 없다. */
  review_map?: ReviewMap | null;
  current_results?: AnalysisStageResults;
  previous_results?: AnalysisStageResults;
}

export interface ReviewMapPart {
  title: string;
  page?: number | null;
  subfield: string;
  summary: string;
  development: string;
  takeaway: string;
}

export interface ReviewMap {
  field_overview: string;
  parts: ReviewMapPart[];
  future_directions: Array<{ need: string; research: string }>;
  reading_paths: Array<{ goal: string; order: string[] }>;
}

// Figure types
export interface Figure {
  id: number | null;
  paper_id: number;
  figure_num: string | null;
  page_number?: number | null;
  bbox?: [number, number, number, number] | null;
  caption: string | null;
  file_path: string | null;
  ai_analysis: string | null;
  quality: string | null;
  detailed_explanation: string | null;
  extraction_engine?: 'odl-java' | 'odl-hybrid' | null;
  confidence?: number | null;
  classifier_label?: string | null;
  classifier_model?: string | null;
  parent_figure_id?: number | null;
  is_composite?: boolean | null;
  resolver_version?: string | null;
  extraction_status?: string | null;
}

export interface PdfNavigationRequest {
  page: number;
  requestId: string;
  source: 'figure' | 'table' | 'citation' | 'recipe' | 'guide';
  /** 선택 — bbox는 PDF 포인트·좌하단 원점. 없으면 페이지 이동만 한다. */
  highlight?: { bbox: [number, number, number, number] } | null;
}

export interface FigureListResponse {
  figures: Figure[];
  total: number;
  visual_state: VisualState;
  visual_error?: string | null;
  artifacts_ready: boolean;
  artifacts_error?: string | null;
}

export interface Table {
  id: number | null;
  paper_id: number;
  table_num: string | null;
  caption: string | null;
  page_number?: number | null;
  bbox?: [number, number, number, number] | null;
  csv_path?: string | null;
  html_path?: string | null;
  /** The table as printed. Only the Rust importer provides it. */
  image_path?: string | null;
  markdown_text?: string | null;
  confidence?: number | null;
  parse_method?: 'odl' | 'pdfplumber' | 'hybrid' | 'vlm_repaired' | 'xberg-native' | null;
  classifier_model?: string | null;
  resolver_version?: string | null;
  extraction_status?: string | null;
  repair_attempted?: boolean;
  repair_reason?: string | null;
  repair_confidence?: number | null;
  review_required?: boolean;
}

export interface EfficiencyMetrics {
  phase_call_counts: Record<string, number>;
  estimated_cached_calls_saved: number;
  estimated_cached_cost_usd_saved: number;
  uncertain_table_repair_calls: number;
  review_required_tables: number;
}

export interface TableListResponse {
  tables: Table[];
  total: number;
  visual_state: VisualState;
  visual_error?: string | null;
  artifacts_ready: boolean;
  artifacts_error?: string | null;
}

export interface FigureExplanationResponse {
  figure_id: number;
  paper_id: number;
  figure_num: string | null;
  caption: string | null;
  explanation: string;
  model_used: string;
  tokens_in: number;
  tokens_out: number;
  cost_usd: number;
  tokens_cached?: number | null;
  tokens_cache_write?: number | null;
}

// Recipe types
export type EvidenceDisplayStatus =
  | 'VERIFIED'
  | 'UNVERIFIED_PAGE_MISMATCH'
  | 'UNVERIFIED_VALUE_MISMATCH'
  | 'UNVERIFIED_INFERRED'
  | 'UNVERIFIED_PARTIAL'
  | 'UNVERIFIED_AMBIGUOUS'
  | 'UNVERIFIED_NOT_FOUND'
  | 'UNVERIFIED_NO_QUOTE'
  | 'UNVERIFIED_NO_TEXT_LAYER'
  | 'UNVERIFIED_STALE_SOURCE'
  | 'UNVERIFIED_ERROR'
  /** 앵커 자체가 없는 경우. 백엔드는 이 값을 저장하지 않고 프론트가 합성한다. */
  | 'UNVERIFIED_NOT_RUN';

/** 결정론적 검증기(evidence-verifier)가 만든 파라미터별 근거 앵커. LLM 출력이 아니다. */
export interface EvidenceAnchor {
  target_index: number;
  target_key: string;
  target_label: string;
  source_tag: string | null;
  /** LLM이 주장한 인용 — 확인되지 않았을 수 있다. */
  claimed_quote: string | null;
  claimed_page: number | null;
  quote_status: string;
  page_status: string;
  value_status: string;
  display_status: EvidenceDisplayStatus;
  match_method: string | null;
  match_ratio: number | null;
  /** 원문에서 실제로 확인된 span. 확인 실패 시 null. */
  matched_quote: string | null;
  matched_page: number | null;
  /** [x0, y_bottom, x1, y_top] PDF 포인트, 좌하단 원점. */
  bbox: [number, number, number, number] | null;
  corpus: string;
  failure_detail: string | null;
  verifier_version: string;
  normalizer_version: string;
}

export interface RecipeEvidence {
  verifier_version: string;
  normalizer_version: string;
  summary: {
    total: number;
    verified: number;
    by_display_status: Record<string, number>;
  };
  anchors: EvidenceAnchor[];
}

export interface Recipe {
  paper_id: number;
  recipe: Record<string, unknown>;
  model_used: string | null;
  created_at: string | null;
  /** null이면 "검증 기록 없음"이지 "검증됨"이 아니다. */
  evidence?: RecipeEvidence | null;
  reproduction_check?: {
    status: string;
    scope?: string;
    items: { topic: string; status: string; evidence: { page: number; quote: string; status: string }[];
      conflicts: { path: string; claim: string; status: string }[] }[];
  };
}

// Mermaid diagram types
export interface MermaidDiagram {
  run_token?: string | null;
  paper_id: number;
  mermaid_code: string;
  diagram_type: string;
  description: string | null;
}

// Mixed image, Mermaid, and HTML visualizations.
export interface VisualizationItem {
  id: number;
  title: string;
  tool: 'mermaid' | 'paperbanana' | 'html';
  diagram_type: string;
  description: string;
  category: string;
  mermaid_code: string | null;
  image_url: string | null;
  image_path: string | null;
  html_code?: string | null;
  importance?: number | null;
  image_quality?: string | null;
  image_model?: string | null;
  /** 이미지 모델에 요청한 이름표. 이 필드가 생기기 전 그림에는 없다. */
  image_labels?: string[] | null;
  difficulty?: number | null;
  model_used?: string | null;
  provider?: string | null;
  scientific_validation?: string | null;
  source_evidence?: { status: string; version: string; signature: string; text: string; missing_tables: string[] } | null;
  cost_usd?: number | null;
  duration_s?: number | null;
  /** Last in-frame execution check reported by the app; absent until one ran. */
  execution_check?: { status: HtmlCheckResult['status']; issues: string[]; checked_at: string } | null;
  status: 'pending' | 'generating' | 'completed' | 'error';
  error_message: string | null;
  /** 종합 뷰가 배정한 구획. 기존 논문(종합 도입 전 생성)에는 없어서 null. */
  block: 'concept' | 'method' | 'result' | null;
}

/** Result of the in-frame execution check of an HTML explainer (not a check against the paper). */
export interface HtmlCheckResult {
  status: 'passed' | 'failed' | 'timeout';
  issues: string[];
  probed: number;
}

export interface VisualizationPlan {
  image_model?: string | null;
  can_edit_html?: boolean;
  can_generate_image?: boolean;
  /** OpenAI와 Google 키가 모두 없어 이미지를 만들 수 없다. */
  image_key_missing?: boolean;
  can_regenerate?: boolean;
  paper_id: number;
  items: VisualizationItem[];
  total_count: number;
  model_used: string;
  planned_at: string | null;
  /** analysis_results.id of the run; regenerate, repair and overrides bind to it. */
  run_id?: number | null;
  /** Changes when a reanalysis with the same inputs reuses the row. */
  run_token?: string | null;
}

// ---------------------------------------------------------------------------
// Synthesis (Phase 5 종합 뷰) types
// ---------------------------------------------------------------------------

export interface SynthesisMetric {
  label: string;
  value: string;
  unit: string;
  evidence: string;
}

export interface SynthesisEquation {
  latex: string;
  meaning: string;
  symbols: { symbol: string; meaning: string }[];
  paper_number: string;
}

export interface SynthesisFigureRef {
  figure_num: string;
  interpretation: string;
}

export interface SynthesisParameterRef {
  name: string;
}

export interface SynthesisResult {
  paper_id: number;
  problem_sentence: string;
  method_sentence: string;
  key_metrics: SynthesisMetric[];
  equations: SynthesisEquation[];
  result_figures: SynthesisFigureRef[];
  key_parameters: SynthesisParameterRef[];
  equation_count: number;
  dropped: Record<string, number>;
  model_used: string | null;
  cost_usd: number | null;
  created_at: string | null;
}

// Settings types
export interface Settings {
  gemini_model?: string;
  settings_revision?: number;
  credential_epochs?: Record<'openai' | 'gemini', number> & { anthropic?: number };
  backend_mode?: string;
  mutation_supported?: boolean;
  upload_analysis_supported?: boolean;
  generation_supported?: boolean;
  gemini_api_key: string;
  gemini_key_unreadable: boolean;
  openai_api_key: string;
  openai_key_unreadable: boolean;
  /** Rust 서버만 준다. */
  anthropic_api_key?: string;
  anthropic_key_unreadable?: boolean;
  /** 공급사 선택의 단일 소스. image_provider는 백엔드가 갱신하는 미러다. */
  ai_provider?: 'openai' | 'gemini' | 'anthropic';
  /** 저장된 선택을 키 가용성으로 보정한 실사용 값. 키가 없으면 null. 읽기 전용. */
  active_provider?: 'openai' | 'gemini' | 'anthropic' | null;
  /** 키가 사라져 자동 전환됐다면 그 대상. 알림용. 읽기 전용. */
  switched_to?: 'openai' | 'gemini' | 'anthropic' | null;
  image_provider: 'openai' | 'gemini';
  image_quality: 'low' | 'medium' | 'high';
  library_path: string;
  active_library_path?: string;
  library_restart_required?: boolean;
  theme: 'dark' | 'light';
  default_domain: string;
  auto_analyze: boolean;
  language: string;
  max_concurrent_analyses: number;
  pdf_parser_mode: 'java';
  extraction_pipeline_version: 'resolver_v1';
  pdf_visual_engine: 'gemini' | 'odl';
  research_context: string;
  default_explanation_level: string;
  research_areas: string[];
  field_expertise: string;
  reading_experience: string;
  research_role: string;
  /** 홈 연구 지형의 주제. Rust 서버만 준다. */
  research_topics?: ResearchTopic[];
}

export interface ResearchTopic {
  name: string;
  keywords: string[];
}

export interface MapPaper {
  id: number;
  title: string;
  doi: string | null;
  year: number | null;
  type: 'article' | 'review' | 'conference' | 'preprint';
  key_topics: string[];
}

export interface ModelStats {
  provider?: string;
  model: string;
  calls: number;
  cost_usd: number;
  /** Requests whose usage was never reported; cost_usd leaves them out. */
  unknown_cost_count?: number;
  unknown_token_count?: number;
  tokens_in: number;
  tokens_out: number;
}

export interface CostSummary {
  cost_basis?: string;
  monthly_costs: {
    month: string;
    total_usd: number | null;
    unknown_cost_count?: number;
    unknown_token_count?: number;
    papers_analyzed: number;
    tokens_in: number;
    tokens_out: number;
    by_model: Record<string, number>;
    /** Requests per model left out of by_model because their usage is unknown. */
    by_model_unknown?: Record<string, number>;
  }[];
  per_paper_costs: {
    paper_id: number;
    title: string;
    total_usd: number;
    unknown_cost_count?: number;
    unknown_token_count?: number;
    tokens_in: number;
    tokens_out: number;
    phases: Record<string, number>;
  }[];
  by_model: ModelStats[];
  current_month: {
    month: string;
    cost_usd: number | null;
    unknown_cost_count?: number;
    unknown_token_count?: number;
    tokens_in: number | null;
    tokens_out: number | null;
    papers_analyzed: number;
  };
  totals: {
    papers_analyzed?: number;
    total_papers: number;
    total_cost_usd: number | null;
    /** Known costs only: this many requests are not in total_cost_usd. */
    unknown_cost_count?: number;
    unknown_token_count?: number;
    avg_cost_per_paper: number | null;
    total_tokens_in: number | null;
    total_tokens_out: number | null;
  };
  efficiency: EfficiencyMetrics | null;
}

// ---------------------------------------------------------------------------
// API Error
// ---------------------------------------------------------------------------

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
    public details?: unknown
  ) {
    super(message);
    this.name = 'ApiError';
  }
}

// ---------------------------------------------------------------------------
// Base request helper
// ---------------------------------------------------------------------------

// In Electron production (file:// protocol), use absolute URL
// In development (http://), use relative URL (Vite proxy handles it)
export function getApiBase(): string {
  const isFileProtocol = typeof window !== 'undefined' && window.location.protocol === 'file:';
  if (!isFileProtocol) {
    return '/api';
  }

  const bundledPort = window.electronAPI?.getBackendPort?.() || BACKEND_PORT;
  return `http://127.0.0.1:${bundledPort}/api`;
}

// For static URL helper
function isFileProtocolCheck(): boolean {
  return typeof window !== 'undefined' && window.location.protocol === 'file:';
}

async function getBackendAuthToken(): Promise<string> {
  return (await window.electronAPI?.getBackendAuthToken?.()) ?? '';
}

export async function getBackendAuthorizationHeaders(): Promise<Record<string, string>> {
  const token = await getBackendAuthToken();
  return token ? { Authorization: `Bearer ${token}` } : {};
}

function appendBackendAssetToken(url: string): string {
  let requestPath: string;
  try {
    requestPath = decodeURIComponent(new URL(url, window.location.origin).pathname);
  } catch {
    return url;
  }
  const token = window.electronAPI?.getBackendAssetToken?.(requestPath);
  if (!token) return url;
  return `${url}${url.includes('?') ? '&' : '?'}sasoo_asset_token=${encodeURIComponent(token)}`;
}

async function request<T>(
  endpoint: string,
  options: RequestInit = {}
): Promise<T> {
  const url = `${getApiBase()}${endpoint}`;
  const method = (options.method ?? 'GET').toUpperCase();
  const shouldRetryNetworkError = method === 'GET' || method === 'HEAD';
  const retryDelays = isFileProtocolCheck()
    ? ELECTRON_NETWORK_RETRY_DELAYS_MS
    : NETWORK_RETRY_DELAYS_MS;

  const headers: Record<string, string> = {
    ...(options.headers as Record<string, string>),
  };
  Object.assign(headers, await getBackendAuthorizationHeaders());

  // Don't set Content-Type for FormData (browser sets boundary automatically)
  if (!(options.body instanceof FormData)) {
    headers['Content-Type'] = 'application/json';
  }

  let response: Response;

  for (let attempt = 0; ; attempt += 1) {
    try {
      response = await fetch(url, {
        ...options,
        headers,
      });
      break;
    } catch (error) {
      const retryDelay = retryDelays[attempt];
      if (!shouldRetryNetworkError || retryDelay === undefined) {
        throw error;
      }
      await new Promise((resolve) => setTimeout(resolve, retryDelay));
    }
  }

  if (!response.ok) {
    let errorMessage =
      response.status >= 500
        ? '서버 응답을 기다리는 동안 문제가 생겼어요.'
        : response.status === 404
          ? '요청한 항목을 찾지 못했어요.'
          : '요청을 처리하지 못했어요.';
    let details: unknown = undefined;
    try {
      const errorBody = await response.json();
      errorMessage = errorBody.detail || errorBody.message || errorMessage;
      details = errorBody;
    } catch {
      // Response body is not JSON
    }
    throw new ApiError(response.status, errorMessage, details);
  }

  // Handle 204 No Content
  if (response.status === 204) {
    return undefined as T;
  }

  return response.json();
}

// ---------------------------------------------------------------------------
// Paper endpoints
// ---------------------------------------------------------------------------

export async function uploadPaper(
  file: File,
  onProgress?: (progress: number) => void
): Promise<UploadResponse> {
  // Use XMLHttpRequest for progress tracking
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    const formData = new FormData();
    formData.append('file', file);

    xhr.upload.addEventListener('progress', (event) => {
      if (event.lengthComputable && onProgress) {
        const progress = Math.round((event.loaded / event.total) * 100);
        onProgress(progress);
      }
    });

    xhr.addEventListener('load', () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        try {
          resolve(JSON.parse(xhr.responseText));
        } catch {
          reject(new ApiError(xhr.status, 'Invalid response'));
        }
      } else {
        let message = 'Upload failed';
        try {
          const body = JSON.parse(xhr.responseText);
          message = body.detail || body.message || message;
        } catch {
          // ignore parse error
        }
        reject(new ApiError(xhr.status, message));
      }
    });

    xhr.addEventListener('error', () => {
      reject(new ApiError(0, 'Network error during upload'));
    });

    xhr.addEventListener('abort', () => {
      reject(new ApiError(0, 'Upload aborted'));
    });

    xhr.open('POST', `${getApiBase()}/papers/upload`);
    void getBackendAuthToken().then((token) => {
      if (token) {
        xhr.setRequestHeader('Authorization', `Bearer ${token}`);
      }
      xhr.send(formData);
    }).catch(reject);
  });
}

export async function getPapers(
  filters?: PaperFilters
): Promise<PaginatedResponse> {
  const params = new URLSearchParams();

  if (filters) {
    if (filters.domain) params.set('domain', filters.domain);
    if (filters.year) params.set('year', String(filters.year));
    if (filters.status) params.set('status', filters.status);
    if (filters.search) params.set('search', filters.search);
    if (filters.sort_by) params.set('sort_by', filters.sort_by);
    if (filters.sort_order) params.set('sort_order', filters.sort_order);
    if (filters.page) params.set('page', String(filters.page));
    if (filters.page_size) params.set('page_size', String(filters.page_size));
  }

  const query = params.toString();
  return request<PaginatedResponse>(
    `/papers${query ? `?${query}` : ''}`
  );
}

export async function getPaper(id: string | number): Promise<Paper> {
  return request<Paper>(`/papers/${id}`);
}

export async function deletePaper(id: string | number): Promise<void> {
  return request<void>(`/papers/${id}`, { method: 'DELETE' });
}

export async function updatePaper(
  id: string | number,
  data: PaperUpdateData
): Promise<Paper> {
  return request<Paper>(`/papers/${id}`, {
    method: 'PATCH',
    body: JSON.stringify(data),
  });
}

// ---------------------------------------------------------------------------
// Analysis endpoints
// ---------------------------------------------------------------------------

// 백엔드 /run은 본문을 읽지 않는다. 그래서 보내는 쪽에서 아예 만들지 않는다.
export async function runAnalysis(paperId: string): Promise<AnalysisStatus> {
  return request<AnalysisStatus>(`/analysis/${paperId}/run`, { method: 'POST' });
}

export async function retryAnalysisStage(paperId: string, stage: StageCompletion['stage'], executionId: string): Promise<void> {
  await request(`/analysis/${paperId}/run`, {
    method: 'POST', body: JSON.stringify({ stage, execution_id: executionId }),
  });
}

export interface AnalysisReport {
  paper_id: number;
  title: string;
  markdown: string;
  generated_at: string;
}

export async function getAnalysisReport(paperId: string): Promise<AnalysisReport> {
  return request(`/analysis/${paperId}/report`);
}

export async function getAnalysisStatus(
  paperId: string
): Promise<AnalysisStatus> {
  return markUnreachedStages(await request<AnalysisStatus>(`/analysis/${paperId}/status`));
}

export async function getAnalysisResults(
  paperId: string
): Promise<AnalysisResults> {
  return request<AnalysisResults>(`/analysis/${paperId}/results`);
}

export async function cancelAnalysis(paperId: string, executionId?: string): Promise<void> {
  return request<void>(`/analysis/${paperId}/cancel`, {
    method: 'POST',
    ...(executionId ? { body: JSON.stringify({ execution_id: executionId }) } : {}),
  });
}

export async function reconcileAnalysis(
  paperId: string,
  executionId?: string,
): Promise<{
  paper_id: number;
  execution_id: string;
  reconciled: boolean;
  runtime_state: string;
}> {
  return request(`/analysis/${paperId}/reconcile`, {
    method: 'POST',
    ...(executionId ? { body: JSON.stringify({ execution_id: executionId }) } : {}),
  });
}

// ---------------------------------------------------------------------------
// Result sub-resource endpoints
// ---------------------------------------------------------------------------

export async function getFigures(paperId: string): Promise<FigureListResponse> {
  return request<FigureListResponse>(`/analysis/${paperId}/figures`);
}

export async function getTables(paperId: string): Promise<TableListResponse> {
  return request<TableListResponse>(`/analysis/${paperId}/tables`);
}

/** PDF에서 그림과 표를 다시 뽑는다. 본문과 분석 결과는 그대로 둔다. */
export async function reextractVisuals(paperId: string): Promise<void> {
  await request(`/papers/${paperId}/visuals`, { method: 'POST' });
}

export async function cancelFigureExplanation(paperId: string, figureId: number): Promise<boolean> {
  const result = await request<{ cancel_requested: boolean; paper_id: number; figure_id: number }>(
    `/analysis/${paperId}/figures/${figureId}/explain/cancel`, { method: 'POST' },
  );
  if (result.paper_id !== Number(paperId) || result.figure_id !== figureId || typeof result.cancel_requested !== 'boolean') {
    throw new ApiError(502, '그림 설명 취소 응답을 확인하지 못했어요.');
  }
  return result.cancel_requested;
}

/** Charge the full reservation of a figure request whose outcome is unknown and unlock the figure. */
export async function reconcileFigureExplanation(paperId: string, figureId: number): Promise<void> {
  await request(`/analysis/${paperId}/figures/${figureId}/explain/reconcile`, { method: 'POST' });
}

const figureExplanationRequests = new Map<string, {
  promise: Promise<FigureExplanationResponse>;
  text: string;
  listeners: Set<(text: string) => void>;
}>();

export async function generateFigureExplanation(
  paperId: string,
  figureId: number,
  onProgress?: (text: string) => void,
): Promise<FigureExplanationResponse> {
  const key = `${paperId}:${figureId}`;
  let pending = figureExplanationRequests.get(key);
  if (!pending) {
    const listeners = new Set<(text: string) => void>();
    let text = '';
    const promise = (async () => {
      const response = await fetch(`${getApiBase()}/analysis/${paperId}/figures/${figureId}/explain/stream`, {
        method: 'POST',
        headers: await getBackendAuthorizationHeaders(),
      });
      if (!response.ok) {
        const error = await response.json().catch(() => ({ detail: SseFigureFailure }));
        throw new ApiError(response.status, error.detail || SseFigureFailure);
      }
      let result: FigureExplanationResponse | undefined;
      await readEventStream(response, (event) => {
        if (event.type === 'token') {
          text += event.content ?? '';
          for (const listener of listeners) listener(text);
        } else if (event.type === 'error') {
          throw new ChatStreamError(event.message || SseFigureFailure, event.needs_reconciliation === true);
        } else if (event.type === 'done') {
          result = event.result;
          if (!result || result.figure_id !== figureId || result.paper_id !== Number(paperId)
            || typeof result.explanation !== 'string' || !result.explanation.trim()
            || typeof result.model_used !== 'string'
            || [result.tokens_in, result.tokens_out, result.cost_usd].some((value) => !Number.isFinite(value) || value < 0)) {
            throw new ChatStreamError('그림 설명의 완료 응답이 올바르지 않습니다.');
          }
          return true;
        }
        return false;
      });
      if (!result) throw new ChatStreamError(SseFigureFailure);
      return result;
    })().finally(() => figureExplanationRequests.delete(key));
    pending = { promise, listeners, get text() { return text; } };
    figureExplanationRequests.set(key, pending);
  }
  if (onProgress) {
    pending.listeners.add(onProgress);
    if (pending.text) onProgress(pending.text);
  }
  try {
    return await pending.promise;
  } finally {
    if (onProgress) pending.listeners.delete(onProgress);
  }
}

const SseFigureFailure = '그림 설명을 생성하지 못했습니다.';

export async function getRecipe(paperId: string): Promise<Recipe> {
  return request<Recipe>(`/analysis/${paperId}/recipe`);
}

export async function getMermaid(paperId: string): Promise<MermaidDiagram> {
  return request<MermaidDiagram>(`/analysis/${paperId}/mermaid`);
}

export async function generatePaperBanana(paperId: number, runToken: string): Promise<VisualizationItem> {
  return request<VisualizationItem>(`/analysis/${paperId}/paperbanana`, {
    method: 'POST',
    body: JSON.stringify({
      style: 'default', language: 'ko', include_recipe: true, include_figures: true, run_token: runToken,
    }),
  });
}

export interface MermaidRepairRequest {
  mermaid_code: string;
  error_message: string;
  viz_id?: number | null;
  run_id?: number | null;
  run_token?: string | null;
}

export async function repairMermaid(
  paperId: string | number,
  data: MermaidRepairRequest
): Promise<MermaidDiagram> {
  return request<MermaidDiagram>(`/analysis/${paperId}/mermaid/repair`, {
    method: 'POST',
    body: JSON.stringify(data),
  });
}

export async function regenerateVisualization(
  paperId: string | number,
  vizId: number,
  runId?: number | null,
  runToken?: string | null
): Promise<VisualizationItem> {
  const params = new URLSearchParams();
  if (runId != null) params.set('run_id', String(runId));
  if (runToken) params.set('run_token', runToken);
  const query = params.size ? `?${params}` : '';
  return request<VisualizationItem>(
    `/analysis/${paperId}/visualizations/${vizId}/regenerate${query}`,
    { method: 'POST' }
  );
}

export async function reportHtmlCheck(
  paperId: string | number,
  vizId: number,
  body: {
    run_id: number | null;
    run_token: string | null;
    status: HtmlCheckResult['status'];
    issues: string[];
    html_sha256: string;
  }
): Promise<VisualizationItem> {
  return request<VisualizationItem>(`/analysis/${paperId}/visualizations/${vizId}/html-check`, {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export async function getVisualizations(
  paperId: string
): Promise<VisualizationPlan> {
  return request<VisualizationPlan>(`/analysis/${paperId}/visualizations`);
}

export async function getSynthesis(
  paperId: string | number
): Promise<SynthesisResult | null> {
  try {
    return await request<SynthesisResult>(`/analysis/${paperId}/synthesis`);
  } catch (err) {
    if (err instanceof ApiError && err.status === 404) return null;
    throw err;
  }
}

export async function runSynthesis(
  paperId: string | number
): Promise<SynthesisResult> {
  return request<SynthesisResult>(`/analysis/${paperId}/synthesis`, {
    method: 'POST',
  });
}

// ---------------------------------------------------------------------------
// Experiment Planner endpoints
// ---------------------------------------------------------------------------

export interface ExperimentPlan {
  id: number;
  paper_id: number;
  content: Record<string, unknown>;
  model_used: string;
  tokens_in: number;
  tokens_out: number;
  cost_usd: number;
  created_at?: string;
}

export function getExperimentPlan(paperId: string): Promise<ExperimentPlan>;
export function getExperimentPlan(paperId: string, optional: boolean): Promise<ExperimentPlan | null>;
export async function getExperimentPlan(paperId: string, optional = false): Promise<ExperimentPlan | null> {
  const query = optional ? '?optional=true' : '';
  return request<ExperimentPlan | null>(`/analysis/${paperId}/experiment-plan${query}`);
}

export async function generateExperimentPlan(
  paperId: string
): Promise<ExperimentPlan> {
  return request<ExperimentPlan>(`/analysis/${paperId}/experiment-plan`, {
    method: 'POST',
  });
}

// ---------------------------------------------------------------------------
// Agent Chat (SSE streaming)
// ---------------------------------------------------------------------------

/** Lifecycle of a single chat turn, tracked per message so several can coexist. */
export type ChatMessageStatus = 'pending' | 'streaming' | 'done' | 'error';

export interface ChatMessage {
  id: string;
  role: 'user' | 'agent';
  content: string;
  status: ChatMessageStatus;
  error?: string;
}

export interface ChatDoneMeta {
  tokens_in: number;
  tokens_out: number;
  cost_usd: number;
  /** 토의로 저장된 답의 id(persist일 때만). */
  message_id?: number;
  /** 이 답의 실제 입력 토큰. 맥락 막대의 값이다. */
  context_tokens?: number;
}

export type DiscussionResetReason = 'manual' | 'reanalysis' | 'budget';

/** discussion_messages 한 행. 맥락 초기화도 kind='reset' 행으로 온다. */
export interface DiscussionRow {
  id: number;
  kind: 'user' | 'sasoo' | 'reset';
  content: string;
  status: 'complete' | 'interrupted';
  reset_reason: DiscussionResetReason | null;
  cost_usd: number | null;
  created_at: string;
}

export interface DiscussionSource {
  key: string;
  label: string;
  chars: number;
  truncated: boolean;
  /** 실제 입력 토큰을 글자 수 비율로 나눈 추정값. 첫 답 전에는 null. */
  estimated_tokens: number | null;
}

export interface DiscussionContext {
  budget: number;
  context_tokens: number | null;
  sources: DiscussionSource[];
}

export interface Discussion {
  messages: DiscussionRow[];
  context: DiscussionContext;
}

/** 채팅 스트림의 첫 이벤트. 서버가 질문을 저장한 뒤, 필요하면 맥락을 초기화하고 보낸다. */
export interface ChatStartMeta {
  user_message_id: number;
  reset: DiscussionRow | null;
}

export interface ChatOptions {
  selection?: ChatSelection;
  /** false면 토의 기록에 남기지 않고 history를 그대로 보낸다(읽기 안내). 기본 true. */
  persist?: boolean;
  onMeta?: (meta: ChatStartMeta) => void;
}

/** Raised when the backend reports a failure through the SSE `error` event. */
export class ChatStreamError extends Error {
  constructor(message: string, public needsReconciliation = false) {
    super(message);
    this.name = 'ChatStreamError';
  }
}

interface StreamEvent {
  type?: string;
  content?: string;
  message?: string;
  needs_reconciliation?: boolean;
  tokens_in?: number;
  tokens_out?: number;
  cost_usd?: number;
  result?: FigureExplanationResponse;
  message_id?: number;
  context_tokens?: number;
  user_message_id?: number;
  reset?: DiscussionRow | null;
}

async function readEventStream(response: Response, onEvent: (event: StreamEvent) => boolean): Promise<void> {
  const reader = response.body?.getReader();
  if (!reader) throw new ChatStreamError('응답 스트림이 없습니다.');
  const decoder = new TextDecoder();
  let buffer = '';
  const consume = (line: string): boolean => {
    if (!line.startsWith('data: ')) return false;
    let event: StreamEvent;
    try {
      event = JSON.parse(line.slice(6));
      if (!event || typeof event !== 'object') throw new Error('Invalid event');
    } catch {
      throw new ChatStreamError('응답 스트림을 해석하지 못했습니다.');
    }
    return onEvent(event);
  };
  try {
    while (true) {
      const { done, value } = await reader.read();
      buffer += done ? decoder.decode() : decoder.decode(value, { stream: true });
      const lines = buffer.split('\n');
      buffer = lines.pop() || '';
      for (const line of lines) if (consume(line)) return;
      if (done) {
        if (buffer && consume(buffer)) return;
        throw new ChatStreamError('응답이 완료되기 전에 연결이 끊겼습니다.');
      }
    }
  } finally {
    void reader.cancel().catch(() => {});
  }
}

/**
 * `history` must NOT contain `message` — the backend appends it as the final
 * user turn, so including it here would send the question to Gemini twice.
 * With `persist` (the default) the backend ignores `history` and builds the
 * context from the saved discussion instead.
 */
export async function chatWithAgent(
  paperId: string,
  message: string,
  history: ChatMessage[],
  onToken: (text: string) => void,
  onDone: (meta: ChatDoneMeta) => void,
  signal?: AbortSignal,
  options: ChatOptions = {},
): Promise<void> {
  const url = `${getApiBase()}/analysis/${paperId}/chat`;

  const authHeaders = await getBackendAuthorizationHeaders();
  const response = await fetch(url, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      ...authHeaders,
    },
    signal,
    body: JSON.stringify({
      message,
      persist: options.persist ?? true,
      selection: options.selection,
      history: history.map((m) => ({
        role: m.role === 'agent' ? 'model' : 'user',
        content: m.content,
      })),
    }),
  });

  if (!response.ok) {
    const err = await response.json().catch(() => ({ detail: 'Chat failed' }));
    throw new ApiError(response.status, err.detail || 'Chat failed');
  }

  await readEventStream(response, (data) => {
    if (data.type === 'meta') {
      options.onMeta?.({ user_message_id: data.user_message_id ?? 0, reset: data.reset ?? null });
    } else if (data.type === 'token') {
      onToken(data.content ?? '');
    } else if (data.type === 'done') {
      if (typeof data.tokens_in !== 'number' || typeof data.tokens_out !== 'number'
        || typeof data.cost_usd !== 'number'
        || [data.tokens_in, data.tokens_out, data.cost_usd].some((value) => !Number.isFinite(value) || value < 0)) {
        throw new ChatStreamError('응답 사용량을 확인하지 못했습니다.');
      }
      onDone({
        tokens_in: data.tokens_in,
        tokens_out: data.tokens_out,
        cost_usd: data.cost_usd,
        message_id: data.message_id,
        context_tokens: data.context_tokens,
      });
      return true;
    } else if (data.type === 'error') {
      throw new ChatStreamError(data.message || 'Chat failed');
    }
    return false;
  });
}

export async function getDiscussion(paperId: string): Promise<Discussion> {
  return request<Discussion>(`/analysis/${paperId}/discussion`);
}

export async function resetDiscussion(paperId: string): Promise<DiscussionRow> {
  return request<DiscussionRow>(`/analysis/${paperId}/discussion/reset`, { method: 'POST' });
}

export async function deleteDiscussion(paperId: string): Promise<void> {
  return request<void>(`/analysis/${paperId}/discussion`, { method: 'DELETE' });
}

// ---------------------------------------------------------------------------
// Settings endpoints
// ---------------------------------------------------------------------------

export async function getSettings(): Promise<Settings> {
  return request<Settings>('/settings');
}

export async function updateSettings(
  data: Partial<Settings>
): Promise<Settings> {
  return request<Settings>('/settings', {
    method: 'PUT',
    body: JSON.stringify(data),
  });
}

export async function getResearchMap(): Promise<{ topics: ResearchTopic[]; papers: MapPaper[] }> {
  return request('/research-map');
}

export type CostPeriod = { from: string; to: string };

export async function getCostSummary(period?: CostPeriod): Promise<CostSummary> {
  const query = period ? '?' + new URLSearchParams(period).toString() : '';
  return request<CostSummary>('/settings/cost' + query);
}

// ---------------------------------------------------------------------------
// Reading Sessions & Local Skim (Phase 0 — 0-cost skim + multi-axis profile)
// ---------------------------------------------------------------------------

export type ResearchType = 'original' | 'review' | 'tutorial' | 'perspective' | 'unknown';
export type PublicationFormat =
  | 'journal_article'
  | 'letter'
  | 'conference_full'
  | 'conference_short'
  | 'preprint'
  | 'unknown';
export type MethodologyKind = 'theoretical' | 'experimental' | 'computational' | 'synthesis';
export type FieldFamiliarity = 'familiar' | 'unfamiliar' | 'profile_unset';

export interface SkimCoverageView {
  total_pages: number;
  extracted_chars: number;
  missing_sections: string[];
  used_fallback_excerpts: boolean;
  text_deficient: boolean;
  reference_count: number;
}

export interface SourceIndexView {
  title: string | null;
  venue: string | null;
  doi: string | null;
  first_page_label: string | null;
  abstract_text: string | null;
  section_headings: string[];
  figure_captions: string[];
  table_captions: string[];
  coverage: SkimCoverageView;
}

export interface LocalDomainHintsView {
  broad_domain: string;
  sub_domains: string[];
  source: string;
}

export interface FamiliarityAssessmentView {
  familiarity: FieldFamiliarity;
  recommended_quick_check: boolean;
  matched_areas: string[];
  matched_topics: string[];
  detected_broad_domain: string;
  detected_sub_domains: string[];
}

export interface ActiveModelView {
  provider: 'openai' | 'gemini' | 'anthropic' | string;
  model: string;
  display_name: string;
  profile_key: string;
  has_api_key: boolean;
}

export interface EffectiveClassificationView {
  research_type: ResearchType;
  publication_format: PublicationFormat;
  methodologies: MethodologyKind[];
  broad_domain: string;
  primary_sub_domain: string;
  secondary_sub_domains: string[];
  legacy_paper_type: 'article' | 'letter' | 'review';
  overridden: boolean;
  plan_invalidated: boolean;
  needs_resolve: boolean;
  use_general_strategy: boolean;
}

export interface ReadingSessionRecord {
  session_id: string;
  owner: string;
  paper_id: number;
  provider_profile: string;
  policy_version: string;
  document_revision: string;
  state: string;
  revision: number;
  usage_unknown: boolean;
  last_error: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface ReadingSessionView {
  session: ReadingSessionRecord;
  active_model: ActiveModelView;
  source_index: SourceIndexView;
  local_domain_hints: LocalDomainHintsView;
  familiarity: FamiliarityAssessmentView;
  paper_profile: Record<string, unknown> | null;
  effective_classification: EffectiveClassificationView | null;
  quiz?: PublicQuiz | null;
  quiz_waiting?: boolean;
  reader_plan?: ReaderPlan | null;
  core_execution_id?: string | null;
  explanation?: ReaderExplanation | null;
}

export interface QuizItemView {
  item_id: string;
  stage: string;
  concept_id: string;
  prompt: string;
  choices: string[];
  allow_short_answer: boolean;
}

export interface PublicQuiz {
  items: QuizItemView[];
}

export interface QuizAnswer {
  item_id: string;
  selected_index?: number;
  dont_know?: boolean;
  short_answer?: string;
}

export interface ReaderPlan {
  source: 'quick_check' | 'profile';
  known_concepts: string[];
  focus_concepts: string[];
  reading_order: string[];
}

export interface ReaderExplanation {
  core_ref: string;
  content: {
    headline: string;
    summary_ko: string;
    concept_notes: { concept_id: string; explanation_ko: string }[];
    next_step_ko: string;
  };
}

export interface PaperSkimView {
  paper_id: number;
  document_revision: string;
  source_index: SourceIndexView;
  local_domain_hints: LocalDomainHintsView;
  familiarity: FamiliarityAssessmentView;
  active_model: ActiveModelView;
  latest_session: ReadingSessionView | null;
}

export async function getPaperSkim(paperId: string): Promise<PaperSkimView> {
  return request<PaperSkimView>(`/papers/${paperId}/skim`);
}

export async function createReadingSession(
  paperId: string,
  body: { request_id?: string; bootstrap_from_legacy_screening?: boolean } = {},
): Promise<ReadingSessionView> {
  return request<ReadingSessionView>(`/papers/${paperId}/reading-sessions`, {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export async function overrideReadingSession(
  sessionId: string,
  body: {
    request_id: string;
    expected_revision: number;
    research_type?: ResearchType;
    publication_format?: PublicationFormat;
    methodologies?: MethodologyKind[];
    primary_sub_domain?: string;
    secondary_sub_domains?: string[];
    reason?: string;
  },
): Promise<ReadingSessionView> {
  return request<ReadingSessionView>(`/reading-sessions/${sessionId}/override`, {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export async function getReadingSession(sessionId: string): Promise<ReadingSessionView> {
  return request<ReadingSessionView>(`/reading-sessions/${sessionId}`);
}

/** One reader-flow step. Each click is a new request id; the revision guards stale screens. */
export async function stepReadingSession(
  session: ReadingSessionView,
  step: 'quiz' | 'submit' | 'reuse' | 'deep' | 'explain',
  extra: { answers?: QuizAnswer[] } = {},
): Promise<ReadingSessionView> {
  return request<ReadingSessionView>(`/reading-sessions/${session.session.session_id}/${step}`, {
    method: 'POST',
    body: JSON.stringify({
      request_id: `${step}-${crypto.randomUUID()}`,
      expected_revision: session.session.revision,
      ...extra,
    }),
  });
}

export type ConceptMasteryState = 'demonstrated' | 'partial' | 'needs_support' | 'unknown';

export interface ReadingRecordView {
  enabled: boolean;
  concepts: {
    concept_id: string;
    state: ConceptMasteryState;
    evidence_count: number;
    updated_at_ms: number;
  }[];
}

export async function getReadingRecord(): Promise<ReadingRecordView> {
  return request<ReadingRecordView>('/reading-record');
}

export async function setReadingRecordEnabled(enabled: boolean): Promise<ReadingRecordView> {
  return request<ReadingRecordView>('/reading-record', {
    method: 'PUT',
    body: JSON.stringify({ enabled }),
  });
}

export async function editReadingConcept(
  concept_id: string,
  state: ConceptMasteryState,
): Promise<ReadingRecordView> {
  return request<ReadingRecordView>('/reading-record/concept', {
    method: 'PUT',
    body: JSON.stringify({ concept_id, state }),
  });
}

export async function resetReadingRecord(): Promise<ReadingRecordView> {
  return request<ReadingRecordView>('/reading-record', { method: 'DELETE' });
}

// ---------------------------------------------------------------------------
// PDF URL helper
// ---------------------------------------------------------------------------

export function getPdfUrl(paperId: string): string {
  return appendBackendAssetToken(`${getApiBase()}/papers/${paperId}/pdf`);
}

// ---------------------------------------------------------------------------
// Static file URL helper
// ---------------------------------------------------------------------------

/**
 * Transform a relative static URL (e.g., /static/library/...) to an absolute URL
 * when running in Electron production mode (file:// protocol).
 */
export function getStaticUrl(relativeUrl: string | null | undefined): string {
  if (!relativeUrl) return '';
  // In Electron production (file:// protocol), use absolute backend URL
  if (isFileProtocolCheck() && relativeUrl.startsWith('/static/')) {
    const bundledPort = window.electronAPI?.getBackendPort?.() || BACKEND_PORT;
    return appendBackendAssetToken(`http://127.0.0.1:${bundledPort}${relativeUrl}`);
  }
  return relativeUrl.startsWith('/static/') ? appendBackendAssetToken(relativeUrl) : relativeUrl;
}

export function getLibraryAssetUrl(assetPath: string | null | undefined): string {
  if (!assetPath) return '';

  const normalized = assetPath.replace(/\\/g, '/');
  // Static URLs already contain the backend's path encoding.
  if (normalized.startsWith('/static/library/')) return getStaticUrl(normalized);
  const libraryIdx = normalized.indexOf('/library/');
  if (libraryIdx >= 0) {
    const relative = normalized.substring(libraryIdx + '/library/'.length);
    return getStaticUrl(`/static/library/${encodeURI(relative)}`);
  }

  return getStaticUrl(assetPath);
}
