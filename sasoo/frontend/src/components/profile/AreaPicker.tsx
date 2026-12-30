import { AppIcon } from '@/components/icons';
import { S } from '@/lib/strings';
import '@/styles/forms-controls.css';

// 키는 백엔드 analysis_context.py의 AREA_LABELS와 집합이 같아야 한다(test_analysis_context.py가 고정).
const AREAS = [
  'optics_photonics',
  'ai_ml',
  'robotics_control',
  'electrical_electronics',
  'computer_science',
  'physics_math',
  'bio_medical',
  'other',
] as const;

interface Props {
  value: string[];
  onChange: (next: string[]) => void;
  max?: number;
}

/**
 * 연구 분야 선택.
 *
 * 검색 팝오버를 쓰지 않는다. 선택지가 8개뿐이라 전부 펼쳐 보이는 편이
 * 빠르다. 상한(3개)에 도달하면 고르지 않은 칩만 비활성화하고, 선택된 칩은
 * 체크 표시와 함께 계속 해제할 수 있다.
 */
export function AreaPicker({ value, onChange, max = 3 }: Props) {
  const atMax = value.length >= max;

  const toggle = (id: string) => {
    if (value.includes(id)) {
      onChange(value.filter((v) => v !== id));
      return;
    }
    if (atMax) return;
    onChange([...value, id]);
  };

  return (
    <div>
      <div className="flex flex-wrap gap-2">
        {AREAS.map((id) => {
          const selected = value.includes(id);
          const blocked = atMax && !selected;
          const className = blocked
            ? 'sasoo-choice-chip sasoo-choice-chip-disabled'
            : selected
              ? 'sasoo-choice-chip sasoo-choice-chip-active'
              : 'sasoo-choice-chip';

          return (
            <button
              key={id}
              type="button"
              role="checkbox"
              aria-checked={selected}
              aria-disabled={blocked}
              disabled={blocked}
              className={`${className} focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent`}
              onClick={() => toggle(id)}
            >
              {selected && <AppIcon name="success" className="h-3.5 w-3.5 shrink-0 text-accent" />}
              <span>{S.areas[id]}</span>
            </button>
          );
        })}
      </div>
      <div className="mt-2.5 flex items-center justify-between gap-3 text-xs text-fg-muted" aria-live="polite">
        <span>{atMax ? S.settings.researchAreasMaxReached : S.settings.researchAreasHelper}</span>
        <span className="shrink-0 font-medium tabular-nums text-fg-secondary">
          {value.length}/{max}
        </span>
      </div>
    </div>
  );
}

export default AreaPicker;
