import { useRef, type KeyboardEvent } from 'react';
import { AppIcon } from '@/components/icons';
import { S } from '@/lib/strings';
import '@/styles/forms-controls.css';

export const LEVEL_ORDER = ['elementary', 'middle', 'high', 'undergrad', 'masters', 'phd'] as const;
export type LevelKey = (typeof LEVEL_ORDER)[number];

// S.levels(strings.ts)가 단일 출처다 - 라벨/프리뷰 문장은 거기서 파생한다.
export const LEVEL_LABELS: Record<LevelKey, string> = {
  elementary: S.levels.elementary.label,
  middle: S.levels.middle.label,
  high: S.levels.high.label,
  undergrad: S.levels.undergrad.label,
  masters: S.levels.masters.label,
  phd: S.levels.phd.label,
};

const LEVEL_PREVIEWS: Record<LevelKey, string> = {
  elementary: S.levels.elementary.preview,
  middle: S.levels.middle.preview,
  high: S.levels.high.preview,
  undergrad: S.levels.undergrad.preview,
  masters: S.levels.masters.preview,
  phd: S.levels.phd.preview,
};

interface Props {
  value: string;
  onChange: (key: LevelKey) => void;
  compact?: boolean; // true면 프리뷰 문장 숨김 (결과 화면용)
  disabled?: boolean; // true면 상호작용 차단 (재작성 로딩 중)
}

export default function LevelSlider({ value, onChange, compact = false, disabled = false }: Props) {
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const index = Math.max(0, LEVEL_ORDER.indexOf(value as LevelKey));
  const current = LEVEL_ORDER[index];

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, currentIndex: number) => {
    if (disabled) return;
    const count = LEVEL_ORDER.length;
    let nextIndex: number;

    switch (event.key) {
      case 'ArrowRight':
      case 'ArrowDown':
        nextIndex = (currentIndex + 1) % count;
        break;
      case 'ArrowLeft':
      case 'ArrowUp':
        nextIndex = (currentIndex - 1 + count) % count;
        break;
      case 'Home':
        nextIndex = 0;
        break;
      case 'End':
        nextIndex = count - 1;
        break;
      default:
        return;
    }

    event.preventDefault();
    onChange(LEVEL_ORDER[nextIndex]);
    buttonRefs.current[nextIndex]?.focus();
  };

  return (
    <div className={disabled ? 'sasoo-level-picker is-disabled' : 'sasoo-level-picker'}>
      <div
        role="radiogroup"
        aria-label="설명 수준"
        aria-disabled={disabled}
        className="sasoo-level-picker-grid"
      >
        {LEVEL_ORDER.map((key, stepIndex) => {
          const active = key === current;
          return (
            <button
              key={key}
              ref={(el) => {
                buttonRefs.current[stepIndex] = el;
              }}
              type="button"
              role="radio"
              aria-checked={active}
              tabIndex={active ? 0 : -1}
              disabled={disabled}
              className={
                active
                  ? 'level-label active sasoo-level-step'
                  : 'level-label sasoo-level-step'
              }
              onClick={() => !disabled && onChange(key)}
              onKeyDown={(event) => handleKeyDown(event, stepIndex)}
            >
              {active && <AppIcon name="success" className="h-3 w-3 shrink-0 text-accent" />}
              <span>{LEVEL_LABELS[key]}</span>
            </button>
          );
        })}
      </div>
      {!compact && (
        <p
          className="level-preview rounded-control border border-border/60 bg-bg px-3 py-2 text-xs leading-5 text-fg-secondary"
          aria-live="polite"
        >
          {LEVEL_PREVIEWS[current]}
        </p>
      )}
    </div>
  );
}
