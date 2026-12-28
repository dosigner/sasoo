import { useId, type ReactNode } from 'react';
import '@/styles/forms-controls.css';

interface ToggleProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  id?: string;
  label?: string;
  /** Accessible name only — does not render visually. Falls back to `label` if omitted. */
  ariaLabel?: string;
  description?: ReactNode;
  disabled?: boolean;
}

export default function Toggle({
  checked,
  onChange,
  id,
  label,
  ariaLabel,
  description,
  disabled,
}: ToggleProps) {
  const generatedId = useId();
  const switchId = id ?? generatedId;

  return (
    <div className="sasoo-toggle flex items-center justify-between gap-3">
      {(label || description) && (
        <div className="min-w-0">
          {label && (
            <label
              htmlFor={switchId}
              className={`text-sm font-medium text-fg ${disabled ? 'cursor-not-allowed opacity-60' : 'cursor-pointer'}`}
            >
              {label}
            </label>
          )}
          {description && (
            <p className="mt-0.5 text-xs text-fg-muted">{description}</p>
          )}
        </div>
      )}
      <button
        id={switchId}
        onClick={() => !disabled && onChange(!checked)}
        className={`sasoo-toggle-btn focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent ${
          disabled ? 'cursor-not-allowed opacity-50' : 'cursor-pointer'
        }`}
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={ariaLabel ?? label}
        disabled={disabled}
      >
        <span aria-hidden="true" className="sasoo-toggle-track motion-reduce:transition-none">
          <span className="sasoo-toggle-thumb motion-reduce:transition-none" />
        </span>
      </button>
    </div>
  );
}
