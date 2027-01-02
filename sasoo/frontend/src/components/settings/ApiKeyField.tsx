import type { Ref } from 'react';
import { AppIcon } from '@/components/icons';
import { S } from '@/lib/strings';
import { SettingRow } from './SettingPrimitives';

interface Props {
  provider: 'openai' | 'gemini' | 'anthropic';
  label: string;
  help: string;
  issuer: string;
  issuerUrl: string;
  /** 서버가 준 가려진 키. 입력란에는 넣지 않는다. */
  status: string;
  unreadable: boolean;
  inputRef: Ref<HTMLInputElement>;
  value: string;
  onChange: (next: string) => void;
  shown: boolean;
  onToggleShown: () => void;
  /** 삭제를 지원하지 않는 서버에서는 체크박스를 숨긴다. */
  canDelete: boolean;
  deleteLabel: string;
  deleting: boolean;
  onDeletingChange: (next: boolean) => void;
}

export function ApiKeyField({
  provider, label, help, issuer, issuerUrl, status, unreadable, inputRef, value, onChange,
  shown, onToggleShown, canDelete, deleteLabel, deleting, onDeletingChange,
}: Props) {
  const id = `settings-${provider}-key`;
  return (
    <SettingRow
      full
      label={label}
      labelFor={id}
      badge={
        unreadable ? (
          <span className="rounded-full border border-danger/25 bg-danger/10 px-2 py-0.5 text-2xs font-medium text-danger-fg">
            {S.settings.keyUnreadable}
          </span>
        ) : status ? (
          <span className="rounded-full border border-success/25 bg-success/10 px-2 py-0.5 text-2xs font-medium text-success-fg">
            {S.settings.keyConfigured} ({status})
          </span>
        ) : (
          <span className="rounded-full border border-warning/25 bg-warning/10 px-2 py-0.5 text-2xs font-medium text-warning-fg">
            {S.settings.keyNotConfigured}
          </span>
        )
      }
    >
      {unreadable && (
        <p className="mb-1.5 text-2xs text-danger-fg">
          {S.settings.keyUnreadableHelp}
        </p>
      )}
      <div className="relative">
        <input
          id={id}
          disabled={deleting}
          ref={inputRef}
          type={shown ? 'text' : 'password'}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          name={`sasoo-${provider}-api-key`}
          autoComplete="off"
          data-lpignore="true"
          data-1p-ignore="true"
          data-bwignore="true"
          spellCheck={false}
          placeholder={S.settings.enterNewKey}
          className="input h-9 py-1.5 pr-10"
        />
        <button
          onClick={onToggleShown}
          className="absolute right-0.5 top-1/2 grid h-8 w-8 -translate-y-1/2 place-items-center rounded-control text-fg-muted transition-colors hover:bg-surface-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
          type="button"
          aria-label={`${label} ${shown ? '숨기기' : '보기'}`}
        >
          <AppIcon name={shown ? 'eye-off' : 'eye'} className="h-4 w-4" />
        </button>
      </div>
      {canDelete && (status || unreadable) && (
        <label className="mt-2 inline-flex min-h-8 cursor-pointer items-center gap-2 text-xs font-medium text-danger-fg">
          <input
            type="checkbox"
            className="sasoo-danger-checkbox"
            checked={deleting}
            onChange={(event) => {
              onDeletingChange(event.target.checked);
              onChange('');
            }}
          />
          {deleteLabel}
        </label>
      )}
      <p className="mt-1.5 text-2xs text-fg-muted">
        {help}{' '}
        <a
          href={issuerUrl}
          target="_blank"
          rel="noopener noreferrer"
          className="rounded-control text-accent underline underline-offset-2 hover:text-accent-hover focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
        >
          {issuer}
        </a>
        {S.settings.getKeyAt('')}
      </p>
    </SettingRow>
  );
}
