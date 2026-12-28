import { useEffect, useState } from 'react';
import type { BackendPreference } from '../../../../electron/preload';
import { SegmentGroup, SettingSection } from './SettingPrimitives';

const names = { rust: 'Rust', python: 'Python' };

export function BackendSelector() {
  const [preference, setPreference] = useState<BackendPreference | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState(false);

  useEffect(() => {
    let mounted = true;
    window.electronAPI?.backendPreference?.().then((value) => {
      if (mounted) setPreference(value);
    }).catch(() => { if (mounted) setError(true); });
    return () => { mounted = false; };
  }, []);

  async function select(next: string) {
    if (saving || (next !== 'rust' && next !== 'python')) return;
    setSaving(true);
    setError(false);
    try {
      const saved = await window.electronAPI.backendPreference(next);
      if (!saved) throw new Error();
      setPreference(saved);
    } catch {
      setError(true);
    } finally {
      setSaving(false);
    }
  }

  if (!preference && !error) return null;
  return (
    <SettingSection title="분석 서버" description="선택은 바로 저장돼요. 앱을 완전히 종료하고 다시 열면 적용돼요.">
      {preference && (
        <fieldset className="settings-row-block bg-surface py-4" disabled={saving}>
          <SegmentGroup ariaLabel="다음 실행에서 사용할 분석 서버"
            options={[{ key: 'rust', label: 'Rust' }, { key: 'python', label: 'Python' }]}
            value={preference.next} onChange={select} />
          <p className="mt-2.5 text-xs text-fg-muted" role="status">
            현재 {names[preference.active]} 사용 중. 다음 실행은 {names[preference.next]}입니다.
            {preference.overridden && ' 저장한 선택을 적용하려면 SASOO_BACKEND 환경 변수를 해제하세요.'}
            {preference.next === 'python' && ' Python을 시작하기 전에 백업과 호환성 검사를 실행해요.'}
          </p>
        </fieldset>
      )}
      {error && (
        <div className="settings-row-block bg-surface py-3">
          <p role="alert" className="archive-inline-status archive-inline-status-error">
            서버 설정을 처리하지 못했어요. 다시 시도해 주세요.
          </p>
        </div>
      )}
    </SettingSection>
  );
}
