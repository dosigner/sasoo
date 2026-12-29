// @vitest-environment jsdom
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { S } from '@/lib/strings';
import Profile from './Profile';

const mocks = vi.hoisted(() => ({ getSettings: vi.fn(), updateSettings: vi.fn() }));
vi.mock('@/lib/api', async (actual) => ({ ...await actual<typeof import('@/lib/api')>(), ...mocks }));
vi.mock('@/components/Toast', () => ({ useToast: () => ({ toast: { error: vi.fn() } }) }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: Root;
let container: HTMLDivElement;
beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = '';
});
const render = () => act(async () => root.render(
  <RouterProvider router={createMemoryRouter([{ path: '/', element: <Profile /> }])} />
));
const field = () => container.querySelector<HTMLTextAreaElement>('#profile-topics');
async function type(text: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(field(), text);
    field()!.dispatchEvent(new Event('input', { bubbles: true }));
  });
}
async function save() {
  const button = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('저장'))!;
  await act(async () => button.click());
}

it('saves one topic per line and refuses more than eight', async () => {
  mocks.getSettings.mockResolvedValue({ research_topics: [{ name: '난류', keywords: ['turbulence'] }] });
  mocks.updateSettings.mockImplementation(async (data) => data);
  await render();
  expect(field()!.value).toBe('난류: turbulence');

  await type(Array.from({ length: 9 }, (_, i) => `주제 ${i}`).join('\n'));
  await save();
  expect(mocks.updateSettings).not.toHaveBeenCalled();
  expect(container.textContent).toContain(S.profile.topicsTooMany(9));

  await type('난류: turbulence, 파면\n메타표면');
  await save();
  expect(mocks.updateSettings.mock.calls[0][0].research_topics).toEqual([
    { name: '난류', keywords: ['turbulence', '파면'] },
    { name: '메타표면', keywords: [] },
  ]);
});

it('hides the topic field when the server does not support it', async () => {
  mocks.getSettings.mockResolvedValue({});
  await render();
  expect(field()).toBeNull();
});
