// @vitest-environment jsdom
import { expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import type { VisualizationItem } from '@/lib/api';
import { DiagramCard } from './DiagramCard';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const concept: VisualizationItem = {
  id: 2, title: '논문 개념도', tool: 'paperbanana', diagram_type: 'structure', description: '', category: '',
  mermaid_code: null, image_url: 'data:image/png;base64,AA==', image_path: null, status: 'completed',
  error_message: null, block: 'method',
};

it('요청한 이름표를 그림 아래에 보여주고, 저장된 이름표가 없는 그림에는 아무것도 붙이지 않는다', () => {
  const container = document.createElement('div');
  const root = createRoot(container);
  const text = (image_labels?: string[]) => {
    act(() => root.render(
      <DiagramCard item={{ ...concept, image_labels }} paperId={7} expandAll={false} onOpen={vi.fn()} />,
    ));
    return container.textContent;
  };
  expect(text(['레이저 532 nm', '렌즈'])).toContain('요청한 이름표: 레이저 532 nm / 렌즈');
  expect(text([])).toContain('글자 없이 그리도록 요청했어요');
  expect(text()).toBe('논문 개념도');
  act(() => root.unmount());
});
