import { useEffect, useRef, useState, type MouseEvent } from 'react';
import { AppIcon } from '@/components/icons';
import { copyTextToClipboard } from '@/lib/clipboard';
import { S } from '@/lib/strings';

export interface CopyButtonProps {
  text: string | (() => string);
  label?: string;
  textLabel?: string;
  copiedLabel?: string;
  size?: 'xs' | 'sm';
  revealOnHover?: boolean;
  preventDefault?: boolean;
  stopPropagation?: boolean;
  className?: string;
}

type CopyState = 'idle' | 'copied' | 'error';

export default function CopyButton({
  text,
  label,
  textLabel,
  copiedLabel = S.copy.copied,
  size = 'sm',
  revealOnHover = false,
  preventDefault = false,
  stopPropagation = true,
  className = '',
}: CopyButtonProps) {
  const [state, setState] = useState<CopyState>('idle');
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (timerRef.current !== null) clearTimeout(timerRef.current);
    };
  }, []);

  const ariaLabel = label ?? (textLabel || S.copy.action);
  const titleText =
    state === 'copied' ? copiedLabel : state === 'error' ? S.copy.failed : ariaLabel;
  const statusText =
    state === 'copied' ? copiedLabel : state === 'error' ? S.copy.failed : '';

  const handleClick = async (event: MouseEvent<HTMLButtonElement>) => {
    if (preventDefault) event.preventDefault();
    if (stopPropagation) event.stopPropagation();
    if (timerRef.current !== null) clearTimeout(timerRef.current);

    const value = typeof text === 'function' ? text() : text;
    const ok = await copyTextToClipboard(value);
    if (!mountedRef.current) return;

    setState(ok ? 'copied' : 'error');
    timerRef.current = setTimeout(() => {
      if (mountedRef.current) setState('idle');
    }, 1600);
  };

  const sizeClasses = textLabel
    ? size === 'xs'
      ? 'px-1.5 py-0.5 text-2xs'
      : 'px-2 py-1 text-2xs'
    : size === 'xs'
      ? 'h-6 w-6'
      : 'h-7 w-7';

  const hoverClasses = revealOnHover
    ? 'opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 data-[copy-state=copied]:opacity-100 data-[copy-state=error]:opacity-100'
    : '';

  const stateClasses =
    state === 'copied'
      ? 'text-success-fg'
      : state === 'error'
        ? 'text-danger-fg'
        : 'text-fg-muted hover:text-fg';

  return (
    <>
      <button
        type="button"
        onClick={(event) => void handleClick(event)}
        aria-label={ariaLabel}
        title={titleText}
        data-copy-state={state}
        className={`inline-flex shrink-0 items-center justify-center gap-1 rounded-control transition-colors hover:bg-surface-hover focus-visible:outline-2 focus-visible:outline-accent ${sizeClasses} ${hoverClasses} ${stateClasses} ${className}`}
      >
        <AppIcon
          name={state === 'copied' ? 'success' : 'copy'}
          className={size === 'xs' ? 'h-3 w-3' : 'h-3.5 w-3.5'}
          aria-hidden="true"
        />
        {textLabel && <span>{state === 'copied' ? copiedLabel : state === 'error' ? S.copy.failed : textLabel}</span>}
      </button>
      {statusText && (
        <span className="sr-only" role="status">
          {statusText}
        </span>
      )}
    </>
  );
}
