import { useRef } from 'react';
import type { KeyboardEvent } from 'react';
import { AppIcon } from '@/components/icons';
import { S } from '@/lib/strings';
import { LEVEL_ORDER, type LevelKey } from '@/components/LevelSlider';
import '@/styles/forms-controls.css';

interface Props {
  value: LevelKey;
  onChange: (next: LevelKey) => void;
}

/**
 * 설명 수준 선택 (3×2 컴팩트 그리드 + 하단 1줄 설명 패널).
 *
 * 6단계 전체(초등학생~박사생)가 첫 화면(1440×900) 안에 한눈에 들어오도록
 * 3×2 그리드로 배치하고, 선택한 수준의 설명 규칙을 바로 아래 1줄 패널에
 * 실시간으로 표시한다.
 *
 * roving tabIndex(선택된 카드만 tabIndex=0)와 WAI-ARIA radiogroup 키보드
 * 패턴을 유지해 화살표 키로 선택과 포커스가 함께 이동한다.
 */
export function LevelCards({ value, onChange }: Props) {
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const activeLevel = LEVEL_ORDER.includes(value) ? value : 'masters';

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const count = LEVEL_ORDER.length;
    let nextIndex: number;

    switch (event.key) {
      case 'ArrowDown':
      case 'ArrowRight':
        nextIndex = (index + 1) % count;
        break;
      case 'ArrowUp':
      case 'ArrowLeft':
        nextIndex = (index - 1 + count) % count;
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
    <div>
      <div
        role="radiogroup"
        aria-label={S.settings.defaultLevel}
        className="grid grid-cols-2 gap-2 sm:grid-cols-3"
      >
        {LEVEL_ORDER.map((level, index) => {
          const selected = activeLevel === level;
          return (
            <button
              key={level}
              ref={(el) => {
                buttonRefs.current[index] = el;
              }}
              type="button"
              role="radio"
              aria-checked={selected}
              tabIndex={selected ? 0 : -1}
              className={`flex min-h-10 w-full items-center justify-between gap-2 rounded-control border px-3 py-2 text-left transition-colors duration-150 motion-reduce:transition-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent ${
                selected
                  ? 'border-accent bg-accent/10 font-medium text-fg'
                  : 'border-border bg-surface text-fg-secondary hover:bg-surface-hover hover:text-fg'
              }`}
              onClick={() => onChange(level)}
              onKeyDown={(event) => handleKeyDown(event, index)}
            >
              <span className="truncate text-sm">{S.levels[level].label}</span>
              <span
                aria-hidden="true"
                className={`inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-full border ${
                  selected
                    ? 'border-accent bg-accent accent-solid-fg'
                    : 'border-fg-muted/60 bg-surface'
                }`}
              >
                {selected && <AppIcon name="success" className="h-3 w-3" />}
              </span>
            </button>
          );
        })}
      </div>
      <div
        aria-live="polite"
        className="mt-2.5 flex items-baseline gap-2 rounded-control border border-border/60 bg-bg px-3 py-2 text-xs leading-5 text-fg-secondary"
      >
        <span className="shrink-0 font-medium text-fg">{S.levels[activeLevel].label}</span>
        <span>{S.levels[activeLevel].preview}</span>
      </div>
    </div>
  );
}

export default LevelCards;
