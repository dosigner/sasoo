// @vitest-environment jsdom
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it, vi } from 'vitest';
import { ProviderCards } from './ProviderCards';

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
