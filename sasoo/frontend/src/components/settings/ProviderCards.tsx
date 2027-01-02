import { useRef } from 'react';
import { AppIcon } from '@/components/icons';
import { S } from '@/lib/strings';
import '@/styles/forms-controls.css';

export type Provider = 'openai' | 'gemini' | 'anthropic';

interface Props {
  value: Provider;
  onChange: (next: Provider) => void;
  hasOpenAIKey: boolean;
  hasGeminiKey: boolean;
  /** undefined면 서버가 Anthropic을 지원하지 않으므로 카드를 숨긴다. */
  hasAnthropicKey?: boolean;
  geminiModel?: string;
}

/**
 * 공급사 선택 카드.
 *
 * select 대신 카드를 쓰는 이유는 이 결정이 페이지에서 가장 중요하기 때문이다.
 * 나머지 설정은 전부 부수적이라 시각적 비중을 여기 한 곳에만 준다.
 *
 * 모델명을 카드에 노출한다 — 사용자가 "OpenAI"만 보고는 무엇이 도는지 모른다.
 * 이름이 적혀 있으면 그 이름으로 벤치마크와 가격을 직접 확인할 수 있다.
 *
 * 키 상태 판정은 저장된 값 기준이다(hasOpenAIKey/hasGeminiKey를 baseline에서
 * 받는다). 타이핑 중인 값으로 판정하면 카드가 깜빡인다.
 */
export function ProviderCards({ value, onChange, hasOpenAIKey, hasGeminiKey, hasAnthropicKey, geminiModel }: Props) {
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const options = [
    {
      id: 'openai' as const,
      name: S.settings.aiProviderOpenAI,
      model: S.settings.aiProviderOpenAIModel,
      hasKey: hasOpenAIKey,
    },
    {
      id: 'gemini' as const,
      name: S.settings.aiProviderGemini,
      model: geminiModel === 'gemini-helium' ? 'Gemini Helium'
        : geminiModel === 'gemini-4-neon' ? 'Gemini 4 Neon'
        : S.settings.aiProviderGeminiModel,
      hasKey: hasGeminiKey,
    },
    ...(hasAnthropicKey === undefined ? [] : [{
      id: 'anthropic' as const,
      name: S.settings.aiProviderAnthropic,
      model: S.settings.aiProviderAnthropicModel,
      hasKey: hasAnthropicKey,
    }]),
  ];

  const selectable = options
    .map((option, optionIndex) => ({ ...option, optionIndex }))
    .filter((o) => o.hasKey);

  // 좌우/상하 화살표로 선택 가능한 카드 사이를 순환하며 포커스도 함께 이동한다.
  const handleKeyDown = (event: React.KeyboardEvent) => {
    if (!['ArrowRight', 'ArrowLeft', 'ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
      return;
    }
    if (selectable.length < 2) return;
    event.preventDefault();
    const at = Math.max(0, selectable.findIndex((o) => o.id === value));
    const nextItem =
      event.key === 'Home'
        ? selectable[0]
        : event.key === 'End'
          ? selectable[selectable.length - 1]
          : selectable[
              (at + (event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : -1) + selectable.length) %
                selectable.length
            ];
    onChange(nextItem.id);
    buttonRefs.current[nextItem.optionIndex]?.focus();
  };

  return (
    <div
      role="radiogroup"
      aria-label={S.settings.aiProvider}
      className={`grid gap-3 ${options.length === 3 ? 'sm:grid-cols-3' : 'sm:grid-cols-2'}`}
      onKeyDown={handleKeyDown}
    >
      {options.map((opt, index) => {
        const selected = value === opt.id;
        const statusId = `provider-status-${opt.id}`;
        const className = !opt.hasKey
          ? 'sasoo-provider-card sasoo-provider-card-disabled'
          : selected
            ? 'sasoo-provider-card sasoo-provider-card-active'
            : 'sasoo-provider-card sasoo-provider-card-inactive';

        return (
          <button
            key={opt.id}
            ref={(el) => {
              buttonRefs.current[index] = el;
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            aria-disabled={!opt.hasKey}
            aria-describedby={statusId}
            disabled={!opt.hasKey}
            // 선택된 카드만 탭 순서에 남긴다 — 그룹 안 이동은 화살표로 한다.
            tabIndex={selected || (!selectable.some((o) => o.id === value) && opt.hasKey) ? 0 : -1}
            className={`${className} focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent`}
            onClick={() => opt.hasKey && onChange(opt.id)}
          >
            <span className="flex w-full items-center justify-between gap-2">
              <span className={`text-sm font-semibold ${opt.hasKey ? 'text-fg' : 'text-fg-secondary'}`}>
                {opt.name}
              </span>
              <span
                aria-hidden="true"
                className={`inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-full border ${
                  !opt.hasKey
                    ? 'border-border bg-bg'
                    : selected
                      ? 'border-accent bg-accent accent-solid-fg'
                      : 'border-fg-muted/60 bg-surface'
                }`}
              >
                {selected && opt.hasKey && <AppIcon name="success" className="h-3 w-3" />}
              </span>
            </span>
            <span className={`text-xs ${opt.hasKey ? 'text-fg-secondary' : 'text-fg-muted'}`}>
              {opt.model}
            </span>
            <span
              id={statusId}
              className={`mt-2 inline-flex items-center gap-1.5 text-xs ${
                opt.hasKey ? 'text-fg-muted' : 'font-medium text-fg-secondary'
              }`}
            >
              <AppIcon
                name={opt.hasKey ? 'success-circle' : 'warning'}
                className={`h-3.5 w-3.5 ${opt.hasKey ? 'text-success-fg' : 'text-warning-fg'}`}
              />
              {opt.hasKey ? S.settings.aiProviderKeyReady : S.settings.aiProviderKeyMissing}
            </span>
          </button>
        );
      })}
    </div>
  );
}

export default ProviderCards;
