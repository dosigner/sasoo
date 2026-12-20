import { useState, useEffect, useCallback, useRef } from 'react';
import { useLocation, Link } from 'react-router';
import {
  Loader2,
} from 'lucide-react';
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
import { ContentState, Select, Toggle } from '@/components/ui';
import { S } from '@/lib/strings';
import { applyTheme, readStoredTheme, type Theme } from '@/lib/theme';
import { AppIcon } from '@/components/icons';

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
  const [libraryPath, setLibraryPath] = useState('');
  const [theme, setTheme] = useState<Theme>(() => readStoredTheme() ?? 'light');
  const [autoAnalyze, setAutoAnalyze] = useState(false);
  const [pdfParserMode, setPdfParserMode] = useState<'java'>('java');
  const [extractionPipelineVersion, setExtractionPipelineVersion] = useState<'resolver_v1'>('resolver_v1');
  const [pdfVisualEngine, setPdfVisualEngine] = useState<'gemini' | 'odl'>('gemini');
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
    setPdfVisualEngine((data.pdf_visual_engine || 'gemini') as 'gemini' | 'odl');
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
        pdf_visual_engine: pdfVisualEngine,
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
  }, [baselineSettings, deleteOpenai, deleteGemini, overrides, geminiKey, openaiKey, libraryPath, theme, autoAnalyze, pdfParserMode, extractionPipelineVersion, pdfVisualEngine, aiProvider, imageQuality, toast, applySettingsToForm, clearApiKeyInputs]);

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
    setPdfVisualEngine((baselineSettings.pdf_visual_engine || 'gemini') as 'gemini' | 'odl');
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
    pdfVisualEngine !== (baselineSettings.pdf_visual_engine || 'gemini'),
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
      <section className="archive-panel panel-compact mb-4">
        <div className="page-header-dense gap-4 lg:flex lg:items-start lg:justify-between">
          <div>
            <div className="archive-kicker">{S.settings.heroKicker}</div>
            <h1 className="settings-hero-title mt-1 text-[1.8rem] font-semibold tracking-tighter">
              {S.settings.title}
            </h1>
            <p className="settings-hero-body mt-1 text-sm leading-6">
              {S.settings.heroBody}
            </p>
            <div className="page-status-strip mt-3">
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
          </div>
          {/* 저장·되돌리기 버튼은 하단 저장바(SaveBar)로 옮겼다. 페이지가 길어
              헤더에 두면 아래쪽을 편집하는 동안 화면 밖으로 사라진다. */}
          {saved && (
            <div className="archive-inline-status archive-inline-status-success shrink-0">
              <AppIcon name="success" className="w-4 h-4" />
              {S.settings.saved}
            </div>
          )}
        </div>
      </section>

      {error && (
        <div className="mb-4 archive-inline-status archive-inline-status-error">
          <AppIcon name="warning" className="w-4 h-4 shrink-0" />
          {error}
          {conflict && <button type="button" className="btn-ghost" onClick={handleDiscard}>변경 취소 후 다시 불러오기</button>}
        </div>
      )}

      <Link
        to="/profile"
        className="mb-4 inline-flex items-center gap-1.5 text-sm text-accent transition-colors hover:text-accent-hover"
      >
        <AppIcon name="profile" className="w-4 h-4" />
        {S.settings.openProfileLink}
        <AppIcon name="arrow-right" className="w-3.5 h-3.5" />
      </Link>

      <div className="space-y-4">
        <BackendSelector />
        {baselineSettings.mutation_supported === false && (
          <p className="archive-inline-status archive-inline-status-warning" role="status">Unsupported: 격리 Rust 실행에서는 공급사, API key, 보관함 설정을 바꿀 수 없어요. 화면 테마는 이 기기에서만 바꿀 수 있어요.</p>
        )}
        <fieldset disabled={saving || baselineSettings.mutation_supported === false} className="space-y-4">
        {/* 1. AI 공급사 — 이 페이지의 최상위 결정. 공급사 카드 + 두 키를
            한자리에 모은다. 이전에는 OpenAI 키가 "이미지 생성" 섹션에 있어
            Gemini 키와 따로 놀았다. */}
        <SettingSection
          title={S.settings.aiProvider}
          description={S.settings.aiProviderDesc}
        >
          <div className="py-3">
            <ProviderCards
              value={aiProvider}
              onChange={setAiProvider}
              hasOpenAIKey={hasSavedOpenAIKey}
              hasGeminiKey={hasSavedGeminiKey}
              geminiModel={baselineSettings.gemini_model}
            />
            {!hasSavedOpenAIKey && !hasSavedGeminiKey && (
              <p className="mt-2 text-xs text-fg-muted">{S.settings.aiProviderLocked}</p>
            )}
          </div>
          <div className="settings-key-group">
            <SettingRow
              full
              label={S.settings.openaiKey}
              labelFor="settings-openai-key"
              badge={
                openaiKeyUnreadable ? (
                  <span className="text-2xs text-danger-fg bg-danger/10 border border-danger/20 px-1.5 py-0.5 rounded-sm">
                    {S.settings.keyUnreadable}
                  </span>
                ) : openaiKeyStatus ? (
                  <span className="text-2xs text-success-fg bg-success/10 border border-success/20 px-1.5 py-0.5 rounded-sm">
                    {S.settings.keyConfigured} ({openaiKeyStatus})
                  </span>
                ) : (
                  <span className="text-2xs text-warning-fg bg-warning/10 border border-warning/20 px-1.5 py-0.5 rounded-sm">
                    {S.settings.keyNotConfigured}
                  </span>
                )
              }
            >
              {openaiKeyUnreadable && (
                <p className="text-2xs text-danger mb-1.5">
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
                  className="input pr-10"
                />
                <button
                  onClick={() => setShowOpenaiKey(!showOpenaiKey)}
                  className="absolute right-1 top-1/2 grid h-8 w-8 -translate-y-1/2 place-items-center rounded-control text-fg-muted transition-colors hover:text-fg-secondary"
                  type="button"
                  aria-label={`${S.settings.openaiKey} ${showOpenaiKey ? '숨기기' : '보기'}`}
                >
                  {showOpenaiKey ? (
                    <AppIcon name="eye-off" className="w-4 h-4" />
                  ) : (
                    <AppIcon name="eye" className="w-4 h-4" />
                  )}
                </button>
              </div>
              {nativeSettings && (openaiKeyStatus || openaiKeyUnreadable) && (
                <label className="mt-2 flex items-center gap-2 text-xs text-danger-fg">
                  <input type="checkbox" checked={deleteOpenai} onChange={(event) => {
                    setDeleteOpenai(event.target.checked);
                    setOpenaiKey('');
                  }} />
                  저장할 때 OpenAI 키 삭제
                </label>
              )}
              <p className="text-2xs text-fg-muted mt-1">
                {S.settings.openaiHelp}{' '}
                <a
                  href="https://platform.openai.com/api-keys"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="text-accent hover:text-accent-hover underline underline-offset-2"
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
                  <span className="text-2xs text-danger-fg bg-danger/10 border border-danger/20 px-1.5 py-0.5 rounded-sm">
                    {S.settings.keyUnreadable}
                  </span>
                ) : geminiKeyStatus ? (
                  <span className="text-2xs text-success-fg bg-success/10 border border-success/20 px-1.5 py-0.5 rounded-sm">
                    {S.settings.keyConfigured} ({geminiKeyStatus})
                  </span>
                ) : (
                  <span className="text-2xs text-warning-fg bg-warning/10 border border-warning/20 px-1.5 py-0.5 rounded-sm">
                    {S.settings.keyNotConfigured}
                  </span>
                )
              }
            >
              {geminiKeyUnreadable && (
                <p className="text-2xs text-danger mb-1.5">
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
                  className="input pr-10"
                />
                <button
                  onClick={() => setShowGeminiKey(!showGeminiKey)}
                  className="absolute right-1 top-1/2 grid h-8 w-8 -translate-y-1/2 place-items-center rounded-control text-fg-muted transition-colors hover:text-fg-secondary"
                  type="button"
                  aria-label={`${S.settings.geminiKey} ${showGeminiKey ? '숨기기' : '보기'}`}
                >
                  {showGeminiKey ? (
                    <AppIcon name="eye-off" className="w-4 h-4" />
                  ) : (
                    <AppIcon name="eye" className="w-4 h-4" />
                  )}
                </button>
              </div>
              {nativeSettings && (geminiKeyStatus || geminiKeyUnreadable) && (
                <label className="mt-2 flex items-center gap-2 text-xs text-danger-fg">
                  <input type="checkbox" checked={deleteGemini} onChange={(event) => {
                    setDeleteGemini(event.target.checked);
                    setGeminiKey('');
                  }} />
                  저장할 때 Gemini 키 삭제
                </label>
              )}
              <p className="text-2xs text-fg-muted mt-1">
                {S.settings.geminiHelp}{' '}
                <a
                  href="https://aistudio.google.com/api-keys"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="text-accent hover:text-accent-hover underline underline-offset-2"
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
          title={S.settings.imageSection}
          description={S.settings.imageSectionDesc}
        >
          <SettingRow label={S.settings.pdfVisualEngine} description={S.settings.pdfVisualEngineHelp}>
            <div className="w-56">
              <Select
                value={pdfVisualEngine}
                onValueChange={(value) => setPdfVisualEngine(value as 'gemini' | 'odl')}
                aria-label={S.settings.pdfVisualEngine}
                options={[
                  { value: 'gemini', label: S.settings.pdfVisualEngineGemini },
                  { value: 'odl', label: S.settings.pdfVisualEngineOdl },
                ]}
              />
            </div>
          </SettingRow>

          <SettingRow
            label={S.settings.imageProvider}
          >
            <span className="text-sm text-fg-secondary">
              {aiProvider === 'openai' ? S.settings.aiProviderOpenAI : S.settings.aiProviderGemini}
            </span>
          </SettingRow>

          {(
            <SettingRow label={S.settings.imageQuality} description={S.settings.imageQualityHelp}>
              <div className="w-44">
                <Select
                  value={imageQuality}
                  onValueChange={(value) => setImageQuality(value as 'low' | 'medium' | 'high')}
                  aria-label={S.settings.imageQuality}
                  options={[
                    { value: 'high', label: 'high' },
                    { value: 'medium', label: 'medium' },
                    { value: 'low', label: 'low' },
                  ]}
                />
              </div>
            </SettingRow>
          )}

          <SettingRow label={S.settings.autoAnalyze} description={S.settings.autoAnalyzeHelp}>
            <Toggle checked={autoAnalyze} onChange={setAutoAnalyze} ariaLabel={S.settings.autoAnalyze} />
          </SettingRow>
        </SettingSection>

        {/* 3. 보관함 */}
        <SettingSection
          title={S.settings.librarySection}
          description={S.settings.librarySectionDesc}
        >
          <SettingRow full label={S.settings.libraryPath} labelFor="settings-library-path">
            <div className="flex flex-wrap gap-2">
              <input
                readOnly={nativeSettings}
                id="settings-library-path"
                type="text"
                value={libraryPath}
                onChange={(e) => setLibraryPath(e.target.value)}
                placeholder="/path/to/papers"
                className="input min-w-0 flex-1"
              />
              <button
                type="button"
                disabled={nativeSettings}
                onClick={handleBrowseDirectory}
                className="btn-ghost px-3 shrink-0"
                title={S.settings.browseFolder}
                aria-label={S.settings.browseFolder}
              >
                <AppIcon name="folder" className="w-4 h-4" />
              </button>
              <button
                type="button"
                onClick={handleSave}
                disabled={saving || !hasChanges}
                className="btn-ghost shrink-0 text-sm"
              >
                {saving ? (
                  <Loader2 className="w-4 h-4 animate-spin" />
                ) : (
                  <AppIcon name="save" className="w-4 h-4" />
                )}
                {saving ? S.settings.saving : S.settings.save}
              </button>
            </div>
            <p className="text-2xs text-fg-muted mt-1">
              {nativeSettings ? '개발 모드에서는 격리된 보관함 경로를 사용해요.' : S.settings.libraryPathHelp}
            </p>
          </SettingRow>
        </SettingSection>

        </fieldset>

        {/* 4. 화면 */}
        <SettingSection title={S.settings.appearance} description={S.settings.appearanceDesc}>
          {/* 프로필의 숙련도·읽기 경험과 같은 세그먼트 컨트롤이다. */}
          <div className="settings-row-block">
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
