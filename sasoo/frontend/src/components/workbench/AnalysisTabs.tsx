// Lucian UX/UI Prompt #048 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/#048

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { AppIcon } from '@/components/icons';

export interface AnalysisTabItem<K extends string = string> {
  key: K;
  label: string;
  disabled?: boolean;
}

export interface AnalysisTabsProps<K extends string = string> {
  tabs: ReadonlyArray<AnalysisTabItem<K>>;
  activeKey: K;
  onSelect: (key: K) => void;
  ariaLabel?: string;
}

const OVERFLOW_EPSILON = 2;
const EDGE_CLEARANCE = 36;

function prefersReducedMotion(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-reduced-motion: reduce)').matches
  );
}

function getButtonBounds(list: HTMLDivElement, button: HTMLButtonElement) {
  const listRect = list.getBoundingClientRect();
  const buttonRect = button.getBoundingClientRect();
  if (listRect.width > 0 && buttonRect.width > 0) {
    return {
      left: buttonRect.left - listRect.left + list.scrollLeft,
      right: buttonRect.right - listRect.left + list.scrollLeft,
      viewWidth: list.clientWidth || listRect.width,
    };
  }
  return {
    left: button.offsetLeft,
    right: button.offsetLeft + button.offsetWidth,
    viewWidth: list.clientWidth,
  };
}

export default function AnalysisTabs<K extends string>({
  tabs,
  activeKey,
  onSelect,
  ariaLabel = '분석 결과 탭',
}: AnalysisTabsProps<K>) {
  const listRef = useRef<HTMLDivElement>(null);
  const buttonRefs = useRef(new Map<K, HTMLButtonElement>());
  const activeKeyRef = useRef(activeKey);
  activeKeyRef.current = activeKey;
  const didMountRef = useRef(false);

  const [overflow, setOverflow] = useState({ left: false, right: false });

  const syncOverflow = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    const maxScroll = Math.max(0, list.scrollWidth - list.clientWidth);
    const nextLeft = list.scrollLeft > OVERFLOW_EPSILON;
    const nextRight = maxScroll > OVERFLOW_EPSILON && list.scrollLeft < maxScroll - OVERFLOW_EPSILON;
    setOverflow((prev) =>
      prev.left === nextLeft && prev.right === nextRight
        ? prev
        : { left: nextLeft, right: nextRight },
    );
  }, []);

  const revealButton = useCallback(
    (button: HTMLButtonElement | null | undefined, options: { instant?: boolean } = {}) => {
      const list = listRef.current;
      if (!list || !button) return;

      const { left: tabLeft, right: tabRight, viewWidth } = getButtonBounds(list, button);
      if (viewWidth <= 0 || list.scrollWidth <= viewWidth + 1) return;

      const maxScroll = Math.max(0, list.scrollWidth - viewWidth);
      const viewLeft = list.scrollLeft;
      const viewRight = viewLeft + viewWidth;
      const leftAllowance = tabLeft > OVERFLOW_EPSILON ? EDGE_CLEARANCE : 0;
      const rightAllowance = tabRight < list.scrollWidth - OVERFLOW_EPSILON ? EDGE_CLEARANCE : 0;

      let nextLeft = viewLeft;
      if (tabLeft < viewLeft + leftAllowance) {
        nextLeft = Math.max(0, tabLeft - leftAllowance);
      } else if (tabRight > viewRight - rightAllowance) {
        nextLeft = Math.min(maxScroll, tabRight - viewWidth + rightAllowance);
      }

      if (Math.abs(nextLeft - viewLeft) < 1) return;

      const immediate = Boolean(options.instant) || prefersReducedMotion();
      if (immediate || typeof list.scrollTo !== 'function') {
        list.scrollLeft = nextLeft;
        syncOverflow();
      } else {
        list.scrollTo({ left: nextLeft, behavior: 'smooth' });
      }
    },
    [syncOverflow],
  );

  const scrollByStep = useCallback(
    (direction: -1 | 1) => {
      const list = listRef.current;
      if (!list) return;
      const maxScroll = Math.max(0, list.scrollWidth - list.clientWidth);
      if (maxScroll <= OVERFLOW_EPSILON) return;

      const step = Math.max(120, Math.round(list.clientWidth * 0.65));
      const nextLeft = Math.max(0, Math.min(maxScroll, list.scrollLeft + direction * step));
      if (Math.abs(nextLeft - list.scrollLeft) < 1) return;

      if (prefersReducedMotion() || typeof list.scrollTo !== 'function') {
        list.scrollLeft = nextLeft;
        syncOverflow();
      } else {
        list.scrollTo({ left: nextLeft, behavior: 'smooth' });
      }
    },
    [syncOverflow],
  );

  const tabSignature = tabs.map((tab) => tab.key).join('|');

  useLayoutEffect(() => {
    const activeButton = buttonRefs.current.get(activeKey);
    revealButton(activeButton, { instant: !didMountRef.current });
    didMountRef.current = true;
    syncOverflow();
  }, [activeKey, tabSignature, revealButton, syncOverflow]);

  useEffect(() => {
    const list = listRef.current;
    if (!list) return;

    const handleResize = () => {
      const focused = list.querySelector<HTMLButtonElement>('button:focus');
      revealButton(focused ?? buttonRefs.current.get(activeKeyRef.current), { instant: true });
      syncOverflow();
    };

    if (typeof ResizeObserver !== 'undefined') {
      const observer = new ResizeObserver(handleResize);
      observer.observe(list);
      return () => observer.disconnect();
    }

    window.addEventListener('resize', handleResize);
    return () => window.removeEventListener('resize', handleResize);
  }, [revealButton, syncOverflow]);

  return (
    <div
      className="analysis-tabs-shell"
      data-overflow-left={overflow.left ? 'true' : undefined}
      data-overflow-right={overflow.right ? 'true' : undefined}
    >
      {overflow.left && (
        <div className="analysis-tabs-edge analysis-tabs-edge--left">
          <button
            type="button"
            tabIndex={-1}
            data-tabs-scroll="prev"
            aria-label="이전 탭 보기"
            onClick={() => scrollByStep(-1)}
            className="analysis-tabs-scroll"
          >
            <AppIcon name="chevron-left" className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      )}

      <div
        ref={listRef}
        role="group"
        aria-label={ariaLabel}
        onScroll={syncOverflow}
        className="analysis-tabs"
      >
        {tabs.map((tab) => {
          const isActive = activeKey === tab.key;
          return (
            <button
              key={tab.key}
              ref={(node) => {
                if (node) {
                  buttonRefs.current.set(tab.key, node);
                } else {
                  buttonRefs.current.delete(tab.key);
                }
              }}
              type="button"
              disabled={tab.disabled}
              aria-pressed={isActive}
              onClick={() => {
                if (!tab.disabled) onSelect(tab.key);
              }}
              onFocus={(event) => revealButton(event.currentTarget, { instant: true })}
            >
              {tab.label}
            </button>
          );
        })}
      </div>

      {overflow.right && (
        <div className="analysis-tabs-edge analysis-tabs-edge--right">
          <button
            type="button"
            tabIndex={-1}
            data-tabs-scroll="next"
            aria-label="다음 탭 보기"
            onClick={() => scrollByStep(1)}
            className="analysis-tabs-scroll"
          >
            <AppIcon name="chevron-right" className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      )}
    </div>
  );
}
