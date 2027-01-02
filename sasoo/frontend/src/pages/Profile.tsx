import { useState, useEffect, useCallback } from 'react';
import {
  getSettings,
  updateSettings,
} from '@/lib/api';
import { type LevelKey } from '@/components/LevelSlider';
import { LevelCards } from '@/components/profile/LevelCards';
import { AreaPicker } from '@/components/profile/AreaPicker';
import { SaveBar } from '@/components/settings/SaveBar';
import { SettingSection, SettingRow, SegmentGroup } from '@/components/settings/SettingPrimitives';
import { useToast } from '@/components/Toast';
import { formatTopics, parseTopics } from '@/lib/researchMap';
import { S } from '@/lib/strings';
import { AppIcon } from '@/components/icons';
import { ContentState, Select } from '@/components/ui';
import ReadingRecordSection from '@/components/ReadingRecordSection';
import '@/styles/forms-controls.css';

// ---------------------------------------------------------------------------
// 연구자 프로필 — 연구 배경과 기본 설명 수준을 관리하는 전용 페이지.
// analysis_focus(분석 초점)는 논문마다 다르므로 여기 두지 않고 업로드 화면에서만 받는다.
// 레이아웃은 Settings.tsx와 같은 원시 컴포넌트(SettingSection/SettingRow/SegmentGroup)를 쓴다.
// ---------------------------------------------------------------------------

// 주요 연구 분야 - 최대 3개. key는 백엔드 research_areas로 그대로 저장된다.
// AreaPicker의 max prop으로 넘긴다 - 상한 값을 두 곳에 따로 박지 않는다.
const MAX_RESEARCH_AREAS = 3;

// 아래 세 표의 key는 backend/api/analysis_context.py의 표와 집합이 같아야 한다
// (test_analysis_context.py가 고정). 라벨은 S.profile이 단일 출처다.
const toOptions = (labels: Record<string, string>) =>
  Object.entries(labels).map(([key, label]) => ({ key, label }));

// 분야 숙련도 — 5단계 세그먼트
const FIELD_EXPERTISE_OPTIONS = toOptions(S.profile.fieldExpertise);
const DEFAULT_FIELD_EXPERTISE = 'major';

// 논문 읽기 경험 — 4단계 세그먼트
const READING_EXPERIENCE_OPTIONS = toOptions(S.profile.readingExperience);
const DEFAULT_READING_EXPERIENCE = 'regular';

// 연구 역할 — 단일 선택 드롭다운
const RESEARCH_ROLE_OPTIONS = toOptions(S.profile.researchRole);
const DEFAULT_RESEARCH_ROLE = 'grad_student';

const MAX_TOPICS = 8;

export default function Profile() {
  const { toast } = useToast();
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);

  const [baseline, setBaseline] = useState<{
    settings_revision?: number;
    credential_epochs?: { openai: number; gemini: number; anthropic?: number };
    research_context: string;
    default_explanation_level: string;
    research_areas: string[];
    field_expertise: string;
    reading_experience: string;
    research_role: string;
    // Python 서버는 이 값을 주지 않는다. 그때는 입력란을 숨긴다.
    research_topics?: string;
  }>({
    research_context: '',
    default_explanation_level: 'masters',
    research_areas: [],
    field_expertise: DEFAULT_FIELD_EXPERTISE,
    reading_experience: DEFAULT_READING_EXPERIENCE,
    research_role: DEFAULT_RESEARCH_ROLE,
  });
  const [researchContext, setResearchContext] = useState('');
  const [defaultLevel, setDefaultLevel] = useState<LevelKey>('masters');
  const [researchAreas, setResearchAreas] = useState<string[]>([]);
  const [fieldExpertise, setFieldExpertise] = useState(DEFAULT_FIELD_EXPERTISE);
  const [readingExperience, setReadingExperience] = useState(DEFAULT_READING_EXPERIENCE);
  const [researchRole, setResearchRole] = useState(DEFAULT_RESEARCH_ROLE);
  const [topicsText, setTopicsText] = useState<string>();

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setLoadFailed(false);
    setError(null);
    getSettings()
      .then((data) => {
        if (cancelled) return;
        setResearchContext(data.research_context || '');
        setDefaultLevel((data.default_explanation_level || 'masters') as LevelKey);
        setResearchAreas(data.research_areas || []);
        setFieldExpertise(data.field_expertise || DEFAULT_FIELD_EXPERTISE);
        setReadingExperience(data.reading_experience || DEFAULT_READING_EXPERIENCE);
        setResearchRole(data.research_role || DEFAULT_RESEARCH_ROLE);
        setTopicsText(data.research_topics && formatTopics(data.research_topics));
        setBaseline({
          settings_revision: data.settings_revision,
          credential_epochs: data.credential_epochs,
          research_context: data.research_context || '',
          default_explanation_level: data.default_explanation_level || 'masters',
          research_areas: data.research_areas || [],
          field_expertise: data.field_expertise || DEFAULT_FIELD_EXPERTISE,
          reading_experience: data.reading_experience || DEFAULT_READING_EXPERIENCE,
          research_role: data.research_role || DEFAULT_RESEARCH_ROLE,
          research_topics: data.research_topics && formatTopics(data.research_topics),
        });
      })
      .catch((err) => {
        if (!cancelled) {
          if (err instanceof Error) console.warn('[profile] load error:', err.message);
          setError(S.settings.loadFailed);
          setLoadFailed(true);
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [loadAttempt]);

  // 저장바가 "변경 N개"를 보여주므로 불리언이 아니라 개수를 센다. Settings.tsx와 같은 형태다.
  const changedFields = [
    researchContext !== baseline.research_context,
    JSON.stringify(researchAreas) !== JSON.stringify(baseline.research_areas),
    researchRole !== baseline.research_role,
    defaultLevel !== baseline.default_explanation_level,
    fieldExpertise !== baseline.field_expertise,
    readingExperience !== baseline.reading_experience,
    topicsText !== baseline.research_topics,
  ].filter(Boolean).length;

  const handleSave = useCallback(async () => {
    const topics = topicsText === undefined ? undefined : parseTopics(topicsText);
    if (topics && topics.length > MAX_TOPICS) {
      setError(S.profile.topicsTooMany(topics.length));
      return;
    }
    setSaving(true);
    setError(null);
    setSaved(false);
    try {
      const updated = await updateSettings({
        settings_revision: baseline.settings_revision,
        credential_epochs: baseline.credential_epochs,
        research_context: researchContext,
        default_explanation_level: defaultLevel,
        research_areas: researchAreas,
        field_expertise: fieldExpertise,
        reading_experience: readingExperience,
        research_role: researchRole,
        research_topics: topics,
      });
      setResearchContext(updated.research_context || '');
      setDefaultLevel((updated.default_explanation_level || 'masters') as LevelKey);
      setResearchAreas(updated.research_areas || []);
      setFieldExpertise(updated.field_expertise || DEFAULT_FIELD_EXPERTISE);
      setReadingExperience(updated.reading_experience || DEFAULT_READING_EXPERIENCE);
      setResearchRole(updated.research_role || DEFAULT_RESEARCH_ROLE);
      setTopicsText(updated.research_topics && formatTopics(updated.research_topics));
      setBaseline({
        settings_revision: updated.settings_revision,
        credential_epochs: updated.credential_epochs,
        research_context: updated.research_context || '',
        default_explanation_level: updated.default_explanation_level || 'masters',
        research_areas: updated.research_areas || [],
        field_expertise: updated.field_expertise || DEFAULT_FIELD_EXPERTISE,
        reading_experience: updated.reading_experience || DEFAULT_READING_EXPERIENCE,
        research_role: updated.research_role || DEFAULT_RESEARCH_ROLE,
        research_topics: updated.research_topics && formatTopics(updated.research_topics),
      });
      setSaved(true);
      setTimeout(() => setSaved(false), 3000);
      // 성공 피드백은 SaveBar가 사라지는 것 자체다 - 토스트를 겹치지 않는다(SaveBar.tsx 참고).
    } catch (err) {
      setError(err instanceof Error ? err.message : S.settings.saveFailed);
      if (err instanceof Error) console.warn('[profile] save error:', err.message);
      toast.error(S.toast.settingsFailed);
    } finally {
      setSaving(false);
    }
  }, [baseline, researchContext, defaultLevel, researchAreas, fieldExpertise, readingExperience, researchRole, topicsText, toast]);

  const handleDiscard = useCallback(() => {
    setResearchContext(baseline.research_context);
    setDefaultLevel(baseline.default_explanation_level as LevelKey);
    setResearchAreas(baseline.research_areas);
    setFieldExpertise(baseline.field_expertise);
    setReadingExperience(baseline.reading_experience);
    setResearchRole(baseline.research_role);
    setTopicsText(baseline.research_topics);
    setSaved(false);
  }, [baseline]);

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
          description="프로필을 불러온 뒤 편집할 수 있어요. 연결 상태를 확인하고 다시 시도하세요."
          actionLabel="다시 시도" onAction={() => setLoadAttempt((attempt) => attempt + 1)} tone="error" />
      </div>
    );
  }

  return (
    <div className="page-container-settings">
      <header className="mb-6 flex flex-wrap items-baseline justify-between gap-3 border-b border-border/60 pb-5">
        <div className="flex flex-wrap items-baseline gap-3">
          <h1 className="text-2xl font-semibold tracking-tight text-fg">
            {S.settings.researcherProfile}
          </h1>
          <span className="text-xs text-fg-muted">
            {S.profile.defaultsNote}
          </span>
        </div>
        {saved && (
          <span className="archive-inline-status archive-inline-status-success shrink-0">
            <AppIcon name="success" className="h-3.5 w-3.5" />
            {S.settings.saved}
          </span>
        )}
      </header>

      {error && (
        <div className="mb-4 archive-inline-status archive-inline-status-error">
          <AppIcon name="warning" className="w-4 h-4 shrink-0" />
          {error}
        </div>
      )}

      <div className="space-y-6">
        {/* 1. 연구 배경 */}
        <SettingSection title={S.profile.backgroundTitle}>
          <SettingRow full label={S.settings.researchContext} labelFor="profile-research-context">
            <textarea
              id="profile-research-context"
              value={researchContext}
              onChange={(e) => setResearchContext(e.target.value)}
              placeholder={S.settings.researchContextPlaceholder}
              aria-label={S.settings.researchContext}
              rows={3}
              className="input resize-none"
            />
          </SettingRow>

          <SettingRow full label={S.settings.researchAreas}>
            <AreaPicker value={researchAreas} onChange={setResearchAreas} max={MAX_RESEARCH_AREAS} />
          </SettingRow>

          {topicsText !== undefined && (
            <SettingRow full label={S.profile.topics} labelFor="profile-topics" description={S.profile.topicsHelp}>
              <textarea
                id="profile-topics"
                value={topicsText}
                onChange={(e) => setTopicsText(e.target.value)}
                placeholder={S.profile.topicsPlaceholder}
                rows={6}
                className="input resize-y"
              />
            </SettingRow>
          )}

          <SettingRow label={S.settings.researchRole}>
            <div className="w-56">
              <Select
                value={researchRole}
                onValueChange={setResearchRole}
                options={RESEARCH_ROLE_OPTIONS.map((opt) => ({ value: opt.key, label: opt.label }))}
                placeholder={S.settings.researchRolePlaceholder}
                aria-label={S.settings.researchRole}
              />
            </div>
          </SettingRow>
        </SettingSection>

        {/* 2. 설명 눈높이 */}
        <SettingSection title={S.profile.levelTitle}>
          <SettingRow full label={S.settings.defaultLevel}>
            <LevelCards value={defaultLevel} onChange={setDefaultLevel} />
          </SettingRow>

          <SettingRow full label={S.settings.fieldExpertise}>
            <SegmentGroup
              options={FIELD_EXPERTISE_OPTIONS}
              value={fieldExpertise}
              onChange={setFieldExpertise}
              ariaLabel={S.settings.fieldExpertise}
            />
          </SettingRow>

          <SettingRow full label={S.settings.readingExperience}>
            <SegmentGroup
              options={READING_EXPERIENCE_OPTIONS}
              value={readingExperience}
              onChange={setReadingExperience}
              ariaLabel={S.settings.readingExperience}
            />
          </SettingRow>
        </SettingSection>

        <ReadingRecordSection />
      </div>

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
