import { useState, useEffect, useCallback, useRef } from 'react';
import { useLocation, Link } from 'react-router';
import {
  ApiError,
  type AgentOverrides,
  getSettings,
  updateSettings,
  type Settings as SettingsType,
} from '@/lib/api';
import { BackendSelector } from '@/components/settings/BackendSelector';
import { AgentPrompts } from '@/components/settings/AgentPrompts';
import CostDashboard from '@/components/CostDashboard';
import { useToast } from '@/components/Toast';
import { ProviderCards, type Provider } from '@/components/settings/ProviderCards';
import { SaveBar } from '@/components/settings/SaveBar';
import { SettingSection, SettingRow, SegmentGroup } from '@/components/settings/SettingPrimitives';
import { ContentState, Toggle } from '@/components/ui';
import { S } from '@/lib/strings';
import { applyTheme, readStoredTheme, type Theme } from '@/lib/theme';
import { AppIcon } from '@/components/icons';
import '@/styles/forms-controls.css';

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export default function Settings() {
  const defaultSettings: SettingsType = {
    gemini_api_key: '',
    gemini_key_unreadable: false,
    openai_api_key: '',
    openai_key_unreadable: false,
    image_provider: 'openai',
    image_quality: 'high',
    library_path: '',
    default_domain: 'optics',
    auto_analyze: false,
    language: 'ko',
    theme: 'light',
    max_concurrent_analyses: 3,
    pdf_parser_mode: 'java',
    extraction_pipeline_version: 'resolver_v1',
    pdf_visual_engine: 'gemini',
    research_context: '',
    default_explanation_level: 'masters',
    research_areas: [],
    field_expertise: 'major',
    reading_experience: 'regular',
    research_role: 'grad_student',
  };

  const [baselineSettings, setBaselineSettings] = useState<SettingsType>(defaultSettings);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const { toast } = useToast();
  const location = useLocation();
  const costSectionRef = useRef<HTMLDivElement | null>(null);

  // Form state
  const [geminiKey, setGeminiKey] = useState('');
  const [openaiKey, setOpenaiKey] = useState('');
  const [deleteOpenai, setDeleteOpenai] = useState(false);
  const [deleteGemini, setDeleteGemini] = useState(false);
  const [overrides, setOverrides] = useState<AgentOverrides>({});
  const [conflict, setConflict] = useState(false);
  const nativeSettings = baselineSettings.settings_revision !== undefined;
  const libraryPathLocked = nativeSettings && baselineSettings.backend_mode !== 'rust';
  const [libraryPath, setLibraryPath] = useState('');
  const [theme, setTheme] = useState<Theme>(() => readStoredTheme() ?? 'light');
  const [autoAnalyze, setAutoAnalyze] = useState(false);
  const [pdfParserMode, setPdfParserMode] = useState<'java'>('java');
  const [extractionPipelineVersion, setExtractionPipelineVersion] = useState<'resolver_v1'>('resolver_v1');
  const [imageQuality, setImageQuality] = useState<'low' | 'medium' | 'high'>('high');
  const [aiProvider, setAiProvider] = useState<Provider>('openai');

  // API key status (masked value from server, for display only)
  const [geminiKeyStatus, setGeminiKeyStatus] = useState('');
  const [geminiKeyUnreadable, setGeminiKeyUnreadable] = useState(false);
  const [openaiKeyStatus, setOpenaiKeyStatus] = useState('');
  const [openaiKeyUnreadable, setOpenaiKeyUnreadable] = useState(false);

  // Visibility toggles
  const [showGeminiKey, setShowGeminiKey] = useState(false);
  const [showOpenaiKey, setShowOpenaiKey] = useState(false);
  const geminiInputRef = useRef<HTMLInputElement | null>(null);
  const openaiInputRef = useRef<HTMLInputElement | null>(null);

  const clearApiKeyInputs = useCallback(() => {
    setDeleteOpenai(false);
    setDeleteGemini(false);
    setShowOpenaiKey(false);
    setShowGeminiKey(false);
    setGeminiKey('');
    if (geminiInputRef.current) geminiInputRef.current.value = '';
    setOpenaiKey('');
    if (openaiInputRef.current) openaiInputRef.current.value = '';
  }, []);

  const applySettingsToForm = useCallback((data: SettingsType) => {
    setOverrides(data.agent_overrides ?? {});
    setLibraryPath(data.library_path || '');
    // Theme is already initialized from localStorage (the live, instantly-applied
    // preference) and kept in sync by the effect below. Only fall back to the
    // backend value on a true first run, where no local preference exists yet —
    // otherwise a stale/unsaved backend value would silently revert an
    // already-applied theme toggle on every settings reload.
    if (!readStoredTheme() && data.theme) {
      setTheme(data.theme as Theme);
    }
    setAutoAnalyze(data.auto_analyze ?? false);
    setPdfParserMode((data.pdf_parser_mode || 'java') as 'java');
    setExtractionPipelineVersion(
      (data.extraction_pipeline_version || 'resolver_v1') as 'resolver_v1'
    );
    setAiProvider((data.active_provider || data.ai_provider || 'openai') as Provider);
    setImageQuality((data.image_quality || 'high') as 'low' | 'medium' | 'high');
  }, []);

  // -----------------------------------------------------------------------
  // Load settings
  // -----------------------------------------------------------------------
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setLoadFailed(false);
    setConflict(false);
    setError(null);

    async function loadSettings() {
      try {
        const data = await getSettings();
        if (cancelled) return;
        // Store masked keys for status display, but DON'T populate inputs
        setGeminiKeyStatus(data.gemini_api_key || '');
        setGeminiKeyUnreadable(data.gemini_key_unreadable ?? false);
        setOpenaiKeyStatus(data.openai_api_key || '');
        setOpenaiKeyUnreadable(data.openai_key_unreadable ?? false);
        // Key inputs start empty — user types new key only when they want to change
        clearApiKeyInputs();
        applySettingsToForm(data);
        setBaselineSettings(data);
      } catch (err) {
        if (!cancelled) {
          if (err instanceof Error) console.warn('[settings] load error:', err.message);
          setError(S.settings.loadFailed);
          setLoadFailed(true);
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    }

    loadSettings();
    return () => {
      cancelled = true;
    };
  }, [applySettingsToForm, clearApiKeyInputs, loadAttempt]);

  // -----------------------------------------------------------------------
  // Apply theme
  // -----------------------------------------------------------------------
  useEffect(() => {
    applyTheme(theme);
  }, [theme]);

  // -----------------------------------------------------------------------
  // Deep-link into the cost section (Home "자세히 보기" -> /settings#cost)
  // -----------------------------------------------------------------------
  useEffect(() => {
    if (loading) return;
    if (location.hash === '#cost' && costSectionRef.current) {
      costSectionRef.current.scrollIntoView({ block: 'start' });
    }
  }, [loading, location.hash]);

  // -----------------------------------------------------------------------
  // Save settings
  // -----------------------------------------------------------------------
  const handleSave = useCallback(async () => {
    if (baselineSettings.mutation_supported === false) return;
    setSaving(true);
    setError(null);
    setSaved(false);

    try {
      // Only include API keys if user actually typed new ones
      const payload: Partial<SettingsType> = {
        settings_revision: baselineSettings.settings_revision,
        credential_epochs: baselineSettings.credential_epochs,
        library_path: libraryPath,
        theme,
        auto_analyze: autoAnalyze,
        pdf_parser_mode: pdfParserMode,
        extraction_pipeline_version: extractionPipelineVersion,
        // image_provider는 보내지 않는다 — 백엔드가 ai_provider의 미러로
        // 함께 갱신한다(services/provider_state.mirror_legacy_settings).
        ai_provider: aiProvider,
        image_quality: imageQuality,
      };
      if (geminiKey.trim()) payload.gemini_api_key = geminiKey.trim();
      if (openaiKey.trim()) payload.openai_api_key = openaiKey.trim();

      if (deleteOpenai) payload.openai_api_key = '';
      if (deleteGemini) payload.gemini_api_key = '';
      if (overrides !== baselineSettings.agent_overrides && baselineSettings.agent_overrides) {
        payload.agent_overrides = overrides;
      }
      const updated = await updateSettings(payload);
      setBaselineSettings(updated);
      applySettingsToForm(updated);
      // Update status badges with new masked values
      setGeminiKeyStatus(updated.gemini_api_key || '');
      setGeminiKeyUnreadable(updated.gemini_key_unreadable ?? false);
      setOpenaiKeyStatus(updated.openai_api_key || '');
      setOpenaiKeyUnreadable(updated.openai_key_unreadable ?? false);
      // Clear key inputs after save. This also fights password-manager autofill
      // that can leave the settings screen permanently "dirty".
      clearApiKeyInputs();
      setSaved(true);
      setTimeout(() => setSaved(false), 3000);
      // 성공 피드백은 저장바가 사라지는 것 자체다 — 토스트를 겹치지 않는다.
      // 다만 키가 사라져 공급사가 자동 전환된 것은 사용자가 요청하지 않은
      // 변화이므로 알린다.
      if (updated.switched_to) {
        const label =
          updated.switched_to === 'openai'
            ? S.settings.aiProviderOpenAI
            : S.settings.aiProviderGemini;
        toast.info(S.settings.aiProviderSwitched(label));
      }
    } catch (err) {
      const stale = err instanceof ApiError && err.status === 409;
      setConflict(stale);
      setError(stale ? '설정이 변경됐어요. 최신 설정을 불러온 뒤 다시 편집하세요.' : S.settings.saveFailed);
      toast.error(S.toast.settingsFailed);
    } finally {
      setSaving(false);
    }
  }, [baselineSettings, deleteOpenai, deleteGemini, overrides, geminiKey, openaiKey, libraryPath, theme, autoAnalyze, pdfParserMode, extractionPipelineVersion, aiProvider, imageQuality, toast, applySettingsToForm, clearApiKeyInputs]);

  const handleBrowseDirectory = useCallback(async () => {
    if (!window.electronAPI?.openDirectory) {
      toast.error(S.settings.browseFolderUnavailable);
      return;
    }

    try {
      const fallbackPath =
        libraryPath.trim() ||
        await window.electronAPI.getAppPath('documents') ||
        await window.electronAPI.getAppPath('home') ||
        undefined;

      let result;
      try {
        result = await window.electronAPI.openDirectory({
          title: S.settings.browseFolderTitle,
          defaultPath: fallbackPath,
        });
      } catch (error) {
        console.warn('[settings] browse dialog retry without defaultPath:', error);
        result = await window.electronAPI.openDirectory({
          title: S.settings.browseFolderTitle,
        });
      }

      if (!result.canceled && result.directoryPath) {
        setLibraryPath(result.directoryPath);
      }
    } catch (error) {
      console.warn('[settings] browse directory failed:', error);
      toast.error(S.settings.browseFolderFailed);
    }
  }, [libraryPath, toast]);

  const handleDiscard = useCallback(() => {
    clearApiKeyInputs();
    setError(null);
    if (conflict) setLoadAttempt((attempt) => attempt + 1);
    setOverrides(baselineSettings.agent_overrides ?? {});
    setLibraryPath(baselineSettings.library_path || '');
    setTheme((baselineSettings.theme || 'light') as 'dark' | 'light');
    setAutoAnalyze(baselineSettings.auto_analyze ?? false);
    setPdfParserMode((baselineSettings.pdf_parser_mode || 'java') as 'java');
    setExtractionPipelineVersion((baselineSettings.extraction_pipeline_version || 'resolver_v1') as 'resolver_v1');
    setAiProvider((baselineSettings.active_provider || baselineSettings.ai_provider || 'openai') as Provider);
    setImageQuality((baselineSettings.image_quality || 'high') as 'low' | 'medium' | 'high');
    setSaved(false);
  }, [baselineSettings, clearApiKeyInputs, conflict]);

  // -----------------------------------------------------------------------
  // Check for unsaved changes
  // -----------------------------------------------------------------------
  // 저장바가 "변경 N개"를 보여주므로 불리언이 아니라 개수를 센다. 사용자가
  // 무심코 건드린 게 있는지 확인하고 되돌리기를 누를지 판단하는 근거가 된다.
  //
  // image_provider는 세지 않는다 — ai_provider의 미러라 백엔드가 함께 갱신한다.
  const changedFields = baselineSettings.mutation_supported === false ? 0 : [
    deleteGemini || geminiKey.trim() !== '',
    deleteOpenai || openaiKey.trim() !== '',
    JSON.stringify(overrides) !== JSON.stringify(baselineSettings.agent_overrides ?? {}),
    aiProvider !== (baselineSettings.active_provider || baselineSettings.ai_provider || 'openai'),
    libraryPath !== (baselineSettings.library_path || ''),
    theme !== (baselineSettings.theme || 'light'),
    autoAnalyze !== (baselineSettings.auto_analyze ?? false),
    imageQuality !== (baselineSettings.image_quality || 'high'),
  ].filter(Boolean).length;

  const hasChanges = changedFields > 0;

  // 공급사 카드의 키 상태는 저장된 값 기준이다. 타이핑 중인 입력으로 판정하면
  // 글자를 칠 때마다 카드가 깜빡인다.
  const hasSavedOpenAIKey = Boolean(baselineSettings.openai_api_key) && !openaiKeyUnreadable;
  const hasSavedGeminiKey = Boolean(baselineSettings.gemini_api_key) && !geminiKeyUnreadable;
  const activeKeyReady = aiProvider === 'openai'
    ? hasSavedOpenAIKey
    : hasSavedGeminiKey;
  const savedLibraryPath = Boolean(baselineSettings.library_path);

  if (loading) {
    return (
      <div className="flex items-center justify-center h-full">
        <span className="text-sm shimmer-label">{S.settings.loadingSettings}</span>
      </div>
    );
  }

  if (loadFailed) {
    return (
      <div className="page-container-settings">
        <ContentState icon={(props) => <AppIcon name="error" {...props} />} title={S.settings.loadFailed}
          description="현재 설정을 불러온 뒤 편집할 수 있어요. 연결 상태를 확인하고 다시 시도하세요."
          actionLabel="다시 시도" onAction={() => setLoadAttempt((attempt) => attempt + 1)} tone="error" />
      </div>
    );
  }

  return (
    <div className="page-container-settings">
      <header className="mb-6 space-y-3 border-b border-border/60 pb-5">
        <div className="flex flex-wrap items-baseline justify-between gap-3">
          <div>
            <h1 className="settings-hero-title text-2xl font-semibold tracking-tight text-fg">
              {S.settings.title}
            </h1>
            <p className="settings-hero-body mt-1 text-sm leading-6 text-fg-secondary">
              {S.settings.heroBody}
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-3">
            {saved && (
              <div className="archive-inline-status archive-inline-status-success shrink-0">
                <AppIcon name="success" className="h-4 w-4" />
                {S.settings.saved}
              </div>
            )}
            <Link
              to="/profile"
              className="inline-flex min-h-8 items-center gap-1.5 rounded-control px-2 py-1 text-sm font-medium text-accent transition-colors hover:bg-accent/10 hover:text-accent-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
            >
              <AppIcon name="profile" className="h-4 w-4" />
              {S.settings.openProfileLink}
              <AppIcon name="arrow-right" className="h-3.5 w-3.5" />
            </Link>
          </div>
        </div>
        <div className="page-status-strip">
          <span className={`archive-inline-status ${activeKeyReady ? 'archive-inline-status-success' : 'archive-inline-status-warning'}`}>
            <AppIcon name={activeKeyReady ? 'success' : 'warning'} className="h-3.5 w-3.5" />
            {S.settings.apiKeys} {activeKeyReady ? S.settings.keyConfigured : S.settings.statusMissing}
          </span>
          <span className={`archive-inline-status ${savedLibraryPath ? 'archive-inline-status-success' : 'archive-inline-status-warning'}`}>
            <AppIcon name={savedLibraryPath ? 'success' : 'warning'} className="h-3.5 w-3.5" />
            {S.settings.librarySection} {savedLibraryPath ? S.settings.keyConfigured : S.settings.keyNotConfigured}
          </span>
          <span className="archive-inline-status archive-inline-status-muted">
            {S.settings.appearance} {theme === 'light' ? S.settings.light : S.settings.dark}
          </span>
        </div>
      </header>

      {error && (
        <div className="mb-5 archive-inline-status archive-inline-status-error">
          <AppIcon name="warning" className="h-4 w-4 shrink-0" />
          {error}
          {conflict && (
            <button
              type="button"
              className="btn-ghost min-h-8 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
              onClick={handleDiscard}
            >
              변경 취소 후 다시 불러오기
            </button>
          )}
        </div>
      )}

      <div className="space-y-6">
        <BackendSelector />
        {baselineSettings.mutation_supported === false && (
          <p className="archive-inline-status archive-inline-status-warning" role="status">현재 읽기 전용 실행 환경에서는 공급사, API 키, 보관함 설정을 바꿀 수 없어요. 화면 테마는 이 기기에서만 바꿀 수 있어요.</p>
        )}
        <fieldset disabled={saving || baselineSettings.mutation_supported === false} className="space-y-6">
        {/* 1. AI 공급사 — 이 페이지의 최상위 결정. 공급사 카드 + 두 키를
            한자리에 모은다. 이전에는 OpenAI 키가 "이미지 생성" 섹션에 있어
            Gemini 키와 따로 놀았다. */}
        <SettingSection
          title={S.settings.aiProvider}
          description={S.settings.aiProviderDesc}
        >
          <div className="settings-row-block bg-surface">
            <ProviderCards
              value={aiProvider}
              onChange={setAiProvider}
              hasOpenAIKey={hasSavedOpenAIKey}
              hasGeminiKey={hasSavedGeminiKey}
              geminiModel={baselineSettings.gemini_model}
            />
            {!hasSavedOpenAIKey && !hasSavedGeminiKey && (
              <p className="mt-2.5 text-xs text-fg-muted">{S.settings.aiProviderLocked}</p>
            )}
          </div>
          <div className="settings-key-group">
            <SettingRow
              full
              label={S.settings.openaiKey}
              labelFor="settings-openai-key"
              badge={
                openaiKeyUnreadable ? (
                  <span className="rounded-full border border-danger/25 bg-danger/10 px-2 py-0.5 text-2xs font-medium text-danger-fg">
                    {S.settings.keyUnreadable}
                  </span>
                ) : openaiKeyStatus ? (
                  <span className="rounded-full border border-success/25 bg-success/10 px-2 py-0.5 text-2xs font-medium text-success-fg">
                    {S.settings.keyConfigured} ({openaiKeyStatus})
                  </span>
                ) : (
                  <span className="rounded-full border border-warning/25 bg-warning/10 px-2 py-0.5 text-2xs font-medium text-warning-fg">
                    {S.settings.keyNotConfigured}
                  </span>
                )
              }
            >
              {openaiKeyUnreadable && (
                <p className="mb-1.5 text-2xs text-danger-fg">
                  {S.settings.keyUnreadableHelp}
                </p>
              )}
              <div className="relative">
                <input
                  id="settings-openai-key"
                  disabled={deleteOpenai}
                  ref={openaiInputRef}
                  type={showOpenaiKey ? 'text' : 'password'}
                  value={openaiKey}
                  onChange={(e) => setOpenaiKey(e.target.value)}
                  name="sasoo-openai-api-key"
                  autoComplete="off"
                  data-lpignore="true"
                  data-1p-ignore="true"
                  data-bwignore="true"
                  spellCheck={false}
                  placeholder={S.settings.enterNewKey}
                  className="input h-9 py-1.5 pr-10"
                />
                <button
                  onClick={() => setShowOpenaiKey(!showOpenaiKey)}
                  className="absolute right-0.5 top-1/2 grid h-8 w-8 -translate-y-1/2 place-items-center rounded-control text-fg-muted transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                  type="button"
                  aria-label={`${S.settings.openaiKey} ${showOpenaiKey ? '숨기기' : '보기'}`}
                >
                  {showOpenaiKey ? (
                    <AppIcon name="eye-off" className="h-4 w-4" />
                  ) : (
                    <AppIcon name="eye" className="h-4 w-4" />
                  )}
                </button>
              </div>
              {nativeSettings && (openaiKeyStatus || openaiKeyUnreadable) && (
                <label className="mt-2 inline-flex min-h-8 cursor-pointer items-center gap-2 text-xs font-medium text-danger-fg">
                  <input
                    type="checkbox"
                    className="sasoo-danger-checkbox"
                    checked={deleteOpenai}
                    onChange={(event) => {
                      setDeleteOpenai(event.target.checked);
                      setOpenaiKey('');
                    }}
                  />
                  저장할 때 OpenAI 키 삭제
                </label>
              )}
              <p className="mt-1.5 text-2xs text-fg-muted">
                {S.settings.openaiHelp}{' '}
                <a
                  href="https://platform.openai.com/api-keys"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="rounded-control text-accent underline underline-offset-2 hover:text-accent-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                >
                  OpenAI Platform
                </a>
                {S.settings.getKeyAt('')}
              </p>
            </SettingRow>

            <SettingRow
              full
              label={S.settings.geminiKey}
              labelFor="settings-gemini-key"
              badge={
                geminiKeyUnreadable ? (
                  <span className="rounded-full border border-danger/25 bg-danger/10 px-2 py-0.5 text-2xs font-medium text-danger-fg">
                    {S.settings.keyUnreadable}
                  </span>
                ) : geminiKeyStatus ? (
                  <span className="rounded-full border border-success/25 bg-success/10 px-2 py-0.5 text-2xs font-medium text-success-fg">
                    {S.settings.keyConfigured} ({geminiKeyStatus})
                  </span>
                ) : (
                  <span className="rounded-full border border-warning/25 bg-warning/10 px-2 py-0.5 text-2xs font-medium text-warning-fg">
                    {S.settings.keyNotConfigured}
                  </span>
                )
              }
            >
              {geminiKeyUnreadable && (
                <p className="mb-1.5 text-2xs text-danger-fg">
                  {S.settings.keyUnreadableHelp}
                </p>
              )}
              <div className="relative">
                <input
                  id="settings-gemini-key"
                  disabled={deleteGemini}
                  ref={geminiInputRef}
                  type={showGeminiKey ? 'text' : 'password'}
                  value={geminiKey}
                  onChange={(e) => setGeminiKey(e.target.value)}
                  name="sasoo-gemini-api-key"
                  autoComplete="off"
                  data-lpignore="true"
                  data-1p-ignore="true"
                  data-bwignore="true"
                  spellCheck={false}
                  placeholder={S.settings.enterNewKey}
                  className="input h-9 py-1.5 pr-10"
                />
                <button
                  onClick={() => setShowGeminiKey(!showGeminiKey)}
                  className="absolute right-0.5 top-1/2 grid h-8 w-8 -translate-y-1/2 place-items-center rounded-control text-fg-muted transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                  type="button"
                  aria-label={`${S.settings.geminiKey} ${showGeminiKey ? '숨기기' : '보기'}`}
                >
                  {showGeminiKey ? (
                    <AppIcon name="eye-off" className="h-4 w-4" />
                  ) : (
                    <AppIcon name="eye" className="h-4 w-4" />
                  )}
                </button>
              </div>
              {nativeSettings && (geminiKeyStatus || geminiKeyUnreadable) && (
                <label className="mt-2 inline-flex min-h-8 cursor-pointer items-center gap-2 text-xs font-medium text-danger-fg">
                  <input
                    type="checkbox"
                    className="sasoo-danger-checkbox"
                    checked={deleteGemini}
                    onChange={(event) => {
                      setDeleteGemini(event.target.checked);
                      setGeminiKey('');
                    }}
                  />
                  저장할 때 Gemini 키 삭제
                </label>
              )}
              <p className="mt-1.5 text-2xs text-fg-muted">
                {S.settings.geminiHelp}{' '}
                <a
                  href="https://aistudio.google.com/api-keys"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="rounded-control text-accent underline underline-offset-2 hover:text-accent-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                >
                  Google AI Studio
                </a>
                {S.settings.getKeyAt('')}
              </p>
            </SettingRow>
          </div>
        </SettingSection>

        {baselineSettings.agent_overrides && (
          <AgentPrompts value={overrides} onChange={setOverrides} />
        )}

        {/* 2. 분석 */}
        <SettingSection
          title={S.settings.analysisSection}
          description={S.settings.analysisSectionDesc}
        >
          <SettingRow
            label={S.settings.autoAnalyze}
            labelFor="settings-auto-analyze"
            description={S.settings.autoAnalyzeHelp}
          >
            <Toggle
              id="settings-auto-analyze"
              checked={autoAnalyze}
              onChange={setAutoAnalyze}
              ariaLabel={S.settings.autoAnalyze}
            />
          </SettingRow>
        </SettingSection>

        {/* 3. 이미지 생성 */}
        <SettingSection
          title={S.settings.imageSection}
          description={aiProvider === 'openai' ? S.settings.imageSectionDescOpenAI : S.settings.imageSectionDescGemini}
        >
          <SettingRow label={S.settings.imageProvider}>
            <span className="text-sm text-fg-secondary">
              {aiProvider === 'openai' ? S.settings.imageProviderOpenai : S.settings.imageProviderGemini}
            </span>
          </SettingRow>

          <SettingRow
            label={S.settings.imageQuality}
            description={aiProvider === 'openai' ? S.settings.imageQualityHelp : S.settings.geminiImageHelp}
          >
            <SegmentGroup
              value={imageQuality}
              onChange={(value) => setImageQuality(value as 'low' | 'medium' | 'high')}
              ariaLabel={S.settings.imageQuality}
              options={[
                { key: 'high', label: S.settings.imageQualityHigh },
                { key: 'medium', label: S.settings.imageQualityMedium },
                { key: 'low', label: S.settings.imageQualityLow },
              ]}
            />
          </SettingRow>
        </SettingSection>

        {/* 3. 보관함 */}
        <SettingSection
          title={S.settings.librarySection}
          description={S.settings.librarySectionDesc}
        >
          <SettingRow full label={S.settings.libraryPath} labelFor="settings-library-path">
            <div className="flex flex-wrap items-center gap-2">
              <input
                readOnly={libraryPathLocked}
                id="settings-library-path"
                type="text"
                value={libraryPath}
                onChange={(e) => setLibraryPath(e.target.value)}
                placeholder="/path/to/papers"
                className="input h-9 min-w-0 flex-1 py-1.5"
              />
              <button
                type="button"
                disabled={libraryPathLocked}
                onClick={handleBrowseDirectory}
                className="btn-ghost h-9 w-9 shrink-0 px-0 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                title={S.settings.browseFolder}
                aria-label={S.settings.browseFolder}
              >
                <AppIcon name="folder" className="h-4 w-4" />
              </button>
              <button
                type="button"
                onClick={handleSave}
                disabled={saving || !hasChanges}
                className="btn-ghost h-9 shrink-0 px-3 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
              >
                {saving ? (
                  <AppIcon name="spinner" className="h-4 w-4 animate-spin motion-reduce:animate-none" />
                ) : (
                  <AppIcon name="save" className="h-4 w-4" />
                )}
                {saving ? S.settings.saving : S.settings.save}
              </button>
            </div>
            {baselineSettings.library_restart_required && (
              <p className="mt-2 rounded-control border border-warning/20 bg-warning/10 px-2.5 py-1.5 text-xs text-warning-fg">
                보관함 경로 변경을 저장했어요. 앱을 다시 시작하면 적용돼요 (현재: {baselineSettings.active_library_path || '기본 경로'} → 저장됨: {baselineSettings.library_path}).
              </p>
            )}
            <p className="mt-1.5 text-2xs text-fg-muted">
              {libraryPathLocked ? '개발 모드에서는 격리된 보관함 경로를 사용해요.' : S.settings.libraryPathHelp}
            </p>
          </SettingRow>
        </SettingSection>

        </fieldset>

        {/* 4. 화면 */}
        <SettingSection title={S.settings.appearance} description={S.settings.appearanceDesc}>
          {/* 프로필의 숙련도·읽기 경험과 같은 세그먼트 컨트롤이다. */}
          <div className="settings-row-block bg-surface py-4">
            <SegmentGroup
              options={[
                { key: 'dark', label: S.settings.dark, icon: 'moon' },
                { key: 'light', label: S.settings.light, icon: 'sun' },
              ]}
              value={theme}
              onChange={(key) => setTheme(key as Theme)}
              ariaLabel={S.settings.appearance}
            />
          </div>
        </SettingSection>

        {/* 5. 사용량과 비용 */}
        <div id="cost" ref={costSectionRef}>
          <SettingSection
            title={S.settings.usageCosts}
            description={S.settings.usageCostsDesc}
          >
            <CostDashboard enablePeriodFilter={nativeSettings} />
          </SettingSection>
        </div>
      </div>

      {/* 변경이 있을 때만 나타난다. sticky라 스크롤 컨테이너(.page-scaffold)
          안 44rem 컬럼에 붙어 사이드바 폭을 알 필요가 없다. */}
      <SaveBar
        changeCount={changedFields}
        saving={saving}
        error={error}
        onSave={handleSave}
        onDiscard={handleDiscard}
      />
    </div>
  );
}
