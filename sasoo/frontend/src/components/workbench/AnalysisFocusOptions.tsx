import { useId, useState } from 'react';
import { AppIcon } from '@/components/icons';
import LevelSlider from '@/components/LevelSlider';
import { S } from '@/lib/strings';

// 분석 초점 칩 — 다중 선택. key는 Rust backend `prompts::focus_label`과 1:1 매칭된다.
export const FOCUS_CHIPS = [
  { key: 'reproduction', label: '재현 방법' },
  { key: 'contribution', label: '핵심 기여' },
  { key: 'limitations', label: '한계·후속 연구' },
  { key: 'theory', label: '수식·이론' },
  { key: 'related_work', label: '선행연구 대비' },
] as const;

interface AnalysisFocusOptionsProps {
  chips: string[];
  note: string;
  level: string;
  onChipsChange: (chips: string[]) => void;
  onNoteChange: (note: string) => void;
  onLevelChange: (level: string) => void;
  defaultOpen?: boolean;
  disabled?: boolean;
}

export default function AnalysisFocusOptions({
  chips,
  note,
  level,
  onChipsChange,
  onNoteChange,
  onLevelChange,
  defaultOpen = false,
  disabled = false,
}: AnalysisFocusOptionsProps) {
  const [open, setOpen] = useState(defaultOpen);
  const noteId = useId();
  const hasNote = note.trim().length > 0;

  const summaryHint =
    chips.length > 0 && hasNote
      ? `초점 ${chips.length}개 · 메모 있음`
      : chips.length > 0
        ? `초점 ${chips.length}개`
        : hasNote
          ? '질문 메모 있음'
          : S.upload.analysisOptionsHint;

  const toggleChip = (key: string) => {
    if (disabled) return;
    onChipsChange(
      chips.includes(key) ? chips.filter((item) => item !== key) : [...chips, key],
    );
  };

  return (
    <div className="rounded-surface border border-border bg-surface/60">
      <button
        type="button"
        onClick={() => setOpen((prev) => !prev)}
        aria-expanded={open}
        aria-label={open ? S.upload.analysisOptionsCloseLabel : S.upload.analysisOptionsOpenLabel}
        className="flex w-full items-center justify-between gap-3 px-4 py-3 text-left focus-visible:outline-2 focus-visible:outline-accent rounded-surface"
      >
        <div className="min-w-0">
          <div className="text-sm font-medium text-fg">분석 관점 지정 (선택)</div>
          {!open && (
            <p className="mt-0.5 truncate text-xs leading-5 text-fg-muted">{summaryHint}</p>
          )}
        </div>
        <AppIcon
          name="chevron-down"
          className={`h-4 w-4 shrink-0 text-fg-muted transition-transform duration-200 motion-reduce:transition-none ${
            open ? 'rotate-180' : ''
          }`}
        />
      </button>

      <div
        className={`analysis-options ${open ? 'is-open' : ''}`}
        aria-hidden={!open}
        inert={!open}
      >
        <div>
          <div className="space-y-4 border-t border-border/70 px-4 pb-4 pt-3.5">
            <div>
              <span className="text-2xs uppercase tracking-[0.22em] text-fg-muted">
                {S.upload.focusChipsLabel}
              </span>
              <p className="mt-1 text-xs leading-5 text-fg-muted">{S.upload.focusChipsHelp}</p>
              <div className="mt-2.5 flex flex-wrap gap-1.5">
                {FOCUS_CHIPS.map((chip) => {
                  const selected = chips.includes(chip.key);
                  return (
                    <button
                      key={chip.key}
                      type="button"
                      disabled={disabled}
                      aria-pressed={selected}
                      onClick={() => toggleChip(chip.key)}
                      className={`inline-flex items-center gap-1.5 rounded-full border px-3 py-1.5 text-xs transition-colors focus-visible:outline-2 focus-visible:outline-accent disabled:cursor-not-allowed disabled:opacity-60 ${
                        selected
                          ? 'border-accent bg-accent font-semibold accent-solid-fg'
                          : 'border-border bg-surface font-normal text-fg-secondary hover:border-accent/50 hover:text-fg'
                      }`}
                    >
                      {selected && <AppIcon name="success" className="h-3 w-3" />}
                      {chip.label}
                    </button>
                  );
                })}
              </div>
            </div>

            <div>
              <label
                htmlFor={noteId}
                className="text-2xs uppercase tracking-[0.22em] text-fg-muted"
              >
                {S.upload.focusNoteLabel}
              </label>
              <textarea
                id={noteId}
                value={note}
                disabled={disabled}
                onChange={(e) => onNoteChange(e.target.value)}
                placeholder={S.upload.focusNotePlaceholder}
                rows={2}
                className="input mt-1.5 resize-none"
              />
              <p className="mt-1.5 text-xs leading-5 text-fg-muted">{S.upload.focusNoteHelper}</p>
            </div>

            <div>
              <span className="text-2xs uppercase tracking-[0.22em] text-fg-muted">
                {S.explanationLevel.title}
              </span>
              <div className="mt-2.5">
                <LevelSlider
                  value={level}
                  onChange={onLevelChange}
                  compact
                  disabled={disabled}
                />
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
