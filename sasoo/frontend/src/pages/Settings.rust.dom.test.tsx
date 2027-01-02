// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { ApiError } from '@/lib/api';
import Settings from './Settings';

const api = vi.hoisted(() => ({ getSettings: vi.fn(), updateSettings: vi.fn() }));
vi.mock('@/lib/api', async (actual) => ({ ...await actual<object>(), ...api }));
vi.mock('@/lib/agents', () => ({ fetchAllAgents: async () => [{ key: 'photon', enabled: true }] }));
vi.mock('@/components/Toast', () => ({ useToast: () => ({ toast: { info: vi.fn(), error: vi.fn() } }) }));
vi.mock('@/components/CostDashboard', () => ({ default: () => null }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const initial = {
  settings_revision: 0, credential_epochs: { openai: 2, gemini: 5 },
  openai_api_key: '***', gemini_api_key: '***', library_path: '/isolated/library',
  agent_overrides: { photon: { recipe: 'existing' }, other: { visual: 'preserve' } },
};
let root: Root;
let container: HTMLDivElement;
beforeEach(async () => {
  vi.clearAllMocks();
  vi.stubGlobal('localStorage', { getItem: () => null, setItem: vi.fn() });
  api.getSettings.mockResolvedValue(initial);
  api.updateSettings.mockResolvedValue({ ...initial, settings_revision: 1 });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  const router = createMemoryRouter([{ path: '/', element: <Settings /> }]);
  await act(async () => root.render(<RouterProvider router={router} />));
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

function edit(id: string, value: string) {
  const input = container.querySelector<HTMLInputElement | HTMLTextAreaElement>('#' + id)!;
  act(() => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value')!.set!.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

async function save() {
  await act(async () => container.querySelector<HTMLButtonElement>('.settings-savebar button:last-child')!.click());
}

it('keeps masked keys out of inputs and sends deletion only after an explicit choice and save', async () => {
  expect(container.querySelector<HTMLInputElement>('#settings-openai-key')!.value).toBe('');
  expect(container.querySelector<HTMLInputElement>('#settings-library-path')!.readOnly).toBe(true);
  act(() => container.querySelector<HTMLInputElement>('.settings-key-group input[type=checkbox]')!.click());
  expect(api.updateSettings).not.toHaveBeenCalled();
  await save();
  const payload = api.updateSettings.mock.calls[0][0];
  expect(payload).toMatchObject({ openai_api_key: '', settings_revision: 0, credential_epochs: initial.credential_epochs });
  expect(payload).not.toHaveProperty('gemini_api_key');
});

it('preserves other agents and restores a default stage by removing its override', async () => {
  edit('prompt-photon-recipe', '');
  edit('prompt-photon-deep_dive', 'new instructions');
  await save();
  const payload = api.updateSettings.mock.calls[0][0];
  expect(payload.agent_overrides).toEqual({ photon: { deep_dive: 'new instructions' }, other: { visual: 'preserve' } });
  expect(payload).not.toHaveProperty('openai_api_key');
  expect(payload).not.toHaveProperty('gemini_api_key');
});

it('keeps edits after a conflict until the user discards them and never renders server diagnostics', async () => {
  api.updateSettings.mockRejectedValueOnce(new ApiError(409, 'private diagnostic'));
  edit('settings-gemini-key', 'fixture-value');
  await save();
  expect(api.updateSettings.mock.calls[0][0].gemini_api_key).toBe('fixture-value');
  expect(container.textContent).not.toContain('private diagnostic');
  expect(container.querySelector<HTMLInputElement>('#settings-gemini-key')!.value).toBe('fixture-value');
  const reload = [...container.querySelectorAll('button')].find((button) => button.textContent === '변경 취소 후 다시 불러오기');
  await act(async () => reload!.click());
  expect(api.getSettings).toHaveBeenCalledTimes(2);
  expect(container.querySelector<HTMLInputElement>('#settings-gemini-key')!.value).toBe('');
});

it('shows Google Nano Banana 3 copy, Korean quality labels, no figure_gen, and separates auto-analyze from image generation', async () => {
  act(() => root.unmount());
  container.remove();
  api.getSettings.mockResolvedValue({
    ...initial,
    ai_provider: 'gemini',
    active_provider: 'gemini',
    image_quality: 'high',
    auto_analyze: true,
    mutation_supported: true,
  });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  const router = createMemoryRouter([{ path: '/', element: <Settings /> }]);
  await act(async () => root.render(<RouterProvider router={router} />));

  const sections = [...container.querySelectorAll('section')];
  const analysisSection = sections.find((s) => s.querySelector('h2')?.textContent?.trim() === '분석');
  const imageSection = sections.find((s) => s.querySelector('h2')?.textContent?.trim() === '이미지 생성');
  expect(analysisSection).toBeDefined();
  expect(imageSection).toBeDefined();
  expect(analysisSection?.textContent).toContain('업로드 후 자동 분석');
  expect(imageSection?.textContent).not.toContain('업로드 후 자동 분석');

  expect(imageSection?.textContent).toContain('Google · Nano Banana 3');
  expect(imageSection?.textContent).not.toContain('Sunburst');
  expect(imageSection?.textContent).not.toContain('Flare');
  expect(imageSection?.textContent).not.toContain('OpenAI API 키');
  expect(container.textContent).not.toContain('(figure_gen)');

  const qualityGroup = imageSection?.querySelector<HTMLElement>('[role="radiogroup"][aria-label="도해 품질"]');
  expect(qualityGroup).not.toBeNull();
  const activeQuality = qualityGroup?.querySelector<HTMLButtonElement>('[role="radio"][aria-checked="true"]');
  expect(activeQuality?.textContent).toContain('높음');
  expect(qualityGroup?.textContent).not.toMatch(/\bhigh\b|\bmedium\b|\blow\b/);

  // Redundant English eyebrow removed
  expect(container.querySelector('.archive-kicker')).toBeNull();

  // Clicking the auto-analyze label toggles the switch
  const autoAnalyzeLabel = analysisSection?.querySelector<HTMLLabelElement>('label[for="settings-auto-analyze"]');
  const autoAnalyzeSwitch = analysisSection?.querySelector<HTMLButtonElement>('#settings-auto-analyze[role="switch"]');
  expect(autoAnalyzeLabel).not.toBeNull();
  expect(autoAnalyzeSwitch?.getAttribute('aria-checked')).toBe('true');
  act(() => autoAnalyzeLabel!.click());
  expect(autoAnalyzeSwitch?.getAttribute('aria-checked')).toBe('false');

  // Changing imageQuality via SegmentGroup saves exact backend value ('medium')
  const mediumBtn = [...(qualityGroup?.querySelectorAll<HTMLButtonElement>('[role="radio"]') ?? [])].find(
    (b) => b.textContent?.includes('보통'),
  )!;
  act(() => mediumBtn.click());
  await save();
  expect(api.updateSettings.mock.calls[0][0]).toMatchObject({
    image_quality: 'medium',
    auto_analyze: false,
  });
});

it('hides Anthropic on servers without it, and saves its key and names the image provider otherwise', async () => {
  expect(container.querySelector('#settings-anthropic-key')).toBeNull();
  act(() => root.unmount());
  container.remove();
  api.getSettings.mockResolvedValue({
    ...initial, openai_api_key: '', anthropic_api_key: '***', ai_provider: 'anthropic', image_provider: 'openai',
  });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  const router = createMemoryRouter([{ path: '/', element: <Settings /> }]);
  await act(async () => root.render(<RouterProvider router={router} />));

  expect(container.textContent).toContain('Claude Sonnet 5.6');
  // OpenAI 키가 없으면 도해는 Google 키로 만든다.
  expect(container.textContent).toContain('Google · Nano Banana 3');
  expect(container.textContent).toContain('Anthropic은 이미지 생성 모델이 없어서 OpenAI나 Google 키로 도해를 생성해요.');
  edit('settings-anthropic-key', 'fixture-value');
  await save();
  const payload = api.updateSettings.mock.calls[0][0];
  expect(payload).toMatchObject({ ai_provider: 'anthropic', anthropic_api_key: 'fixture-value' });
  expect(payload).not.toHaveProperty('image_provider');
});

it('asks for an OpenAI or Google key when Anthropic is the only key', async () => {
  act(() => root.unmount());
  container.remove();
  api.getSettings.mockResolvedValue({
    ...initial, openai_api_key: '', gemini_api_key: '', anthropic_api_key: '***', ai_provider: 'anthropic',
  });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  const router = createMemoryRouter([{ path: '/', element: <Settings /> }]);
  await act(async () => root.render(<RouterProvider router={router} />));

  expect(container.textContent).toContain('OpenAI 또는 Google API 키를 등록해야 도해를 생성할 수 있어요.');
  expect(container.textContent).not.toContain('OpenAI · GPT Image');
});
