// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it, vi } from 'vitest';
import { ProviderCards, type Provider } from './ProviderCards';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

it.each([
  ['gemini-helium', 'Gemini Helium'],
  ['gemini-4-neon', 'Gemini 4 Neon'],
  ['gemini-4-hydrogen', 'Gemini 4 Hydrogen'],
  [undefined, 'Gemini 4 Hydrogen'],
])('displays the backend model for %s', (model, name) => {
  const html = renderToStaticMarkup(
    <ProviderCards value="gemini" onChange={vi.fn()} hasOpenAIKey={false} hasGeminiKey geminiModel={model} />
  );
  expect(html).toContain(name);
});

it('shows the Anthropic card only when the server supports it', () => {
  const render = (hasAnthropicKey?: boolean) => renderToStaticMarkup(
    <ProviderCards value="openai" onChange={vi.fn()} hasOpenAIKey hasGeminiKey hasAnthropicKey={hasAnthropicKey} />
  );
  expect(render()).not.toContain('Claude Sonnet 5.6');
  expect(render(true)).toContain('Claude Sonnet 5.6');
});

it('moves focus together with selection on ArrowRight and ArrowLeft', () => {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const root = createRoot(container);

  function Harness() {
    const [provider, setProvider] = useState<Provider>('openai');
    return (
      <ProviderCards
        value={provider}
        onChange={setProvider}
        hasOpenAIKey
        hasGeminiKey
      />
    );
  }

  act(() => root.render(<Harness />));
  const buttons = container.querySelectorAll<HTMLButtonElement>('[role="radio"]');
  expect(buttons).toHaveLength(2);
  buttons[0].focus();
  expect(document.activeElement).toBe(buttons[0]);

  act(() => {
    buttons[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
  });
  expect(buttons[1].getAttribute('aria-checked')).toBe('true');
  expect(document.activeElement).toBe(buttons[1]);

  act(() => {
    buttons[1].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
  });
  expect(buttons[0].getAttribute('aria-checked')).toBe('true');
  expect(document.activeElement).toBe(buttons[0]);

  act(() => root.unmount());
  container.remove();
});
