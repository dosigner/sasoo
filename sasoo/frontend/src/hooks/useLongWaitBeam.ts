import { useEffect, useState } from 'react';

export const DEFAULT_LONG_WAIT_BEAM_DELAY_MS = 3000;

function readResolvedTheme(): 'light' | 'dark' {
  return typeof document !== 'undefined' && document.documentElement.classList.contains('dark')
    ? 'dark'
    : 'light';
}

export function useResolvedTheme(): 'light' | 'dark' {
  const [theme, setTheme] = useState<'light' | 'dark'>(readResolvedTheme);
  useEffect(() => {
    if (typeof document === 'undefined' || typeof MutationObserver === 'undefined') return;
    setTheme(readResolvedTheme());
    const observer = new MutationObserver(() => setTheme(readResolvedTheme()));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
    return () => observer.disconnect();
  }, []);
  return theme;
}

export function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = useState(() =>
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-reduced-motion: reduce)').matches
      : false
  );
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)');
    setReduced(mq.matches);
    const onChange = (event: MediaQueryListEvent) => setReduced(event.matches);
    mq.addEventListener?.('change', onChange);
    return () => mq.removeEventListener?.('change', onChange);
  }, []);
  return reduced;
}

export function useDocumentVisible(): boolean {
  const [visible, setVisible] = useState(() =>
    typeof document === 'undefined' ? true : document.visibilityState !== 'hidden'
  );
  useEffect(() => {
    if (typeof document === 'undefined') return;
    const onVisibilityChange = () => setVisible(document.visibilityState !== 'hidden');
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => document.removeEventListener('visibilitychange', onVisibilityChange);
  }, []);
  return visible;
}

interface UseLongWaitBeamOptions {
  /** 긴 대기 상태가 실제로 활성인지 여부 (예: busy && open && !error, 또는 stage === 'parsing'). */
  active: boolean;
  /** 대기 표시가 켜지기까지의 지연 시간(ms). 기본 3000ms. */
  delayMs?: number;
  /** 값이 바뀌면 진행 중이던 지연 타이머를 리셋한다(예: paperId, 선택 파일 키). */
  resetKey?: string | number | null;
}

/**
 * 실제 진행률을 알 수 없는 긴 대기(>3초)에서만 하단 BorderBeam을 켠다.
 * 창이 숨겨졌거나 모션 감소가 켜져 있거나 resetKey가 바뀌면 즉시 끄고 타이머를 해제한다.
 */
export function useLongWaitBeam({
  active,
  delayMs = DEFAULT_LONG_WAIT_BEAM_DELAY_MS,
  resetKey,
}: UseLongWaitBeamOptions) {
  const resolvedTheme = useResolvedTheme();
  const reducedMotion = usePrefersReducedMotion();
  const windowVisible = useDocumentVisible();
  const canRun = active && windowVisible && !reducedMotion;
  const [longWait, setLongWait] = useState(false);

  useEffect(() => {
    setLongWait(false);
    if (!canRun) return;
    const timer = window.setTimeout(() => setLongWait(true), delayMs);
    return () => window.clearTimeout(timer);
  }, [canRun, delayMs, resetKey]);

  // border-beam@1.4.1 line 프리셋은 light strokeOpacity(0.16)가 dark(1.14)보다 훨씬 낮다.
  // 다크는 0.4를 유지하고 라이트만 0.72로 보정해 두 테마의 체감 강도를 맞춘다.
  const beamStrength = resolvedTheme === 'light' ? 0.72 : 0.4;

  return {
    showBeam: canRun && longWait,
    resolvedTheme,
    beamStrength,
  };
}
