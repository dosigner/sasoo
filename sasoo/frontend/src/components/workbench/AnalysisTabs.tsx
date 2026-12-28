// Lucian UX/UI Prompt #048 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/#048

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { AppIcon } from '@/components/icons';
import '@/styles/workbench-tabs-progress.css';

export interface AnalysisTabItem<K extends string = string> {
  key: K;
  label: string;
  count?: number;
  hasCue?: boolean;
  disabled?: boolean;
  id?: string;
  panelId?: string;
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
      width: buttonRect.width,
      viewWidth: list.clientWidth || listRect.width,
    };
  }
  return {
    left: button.offsetLeft,
    right: button.offsetLeft + button.offsetWidth,
    width: button.offsetWidth,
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
  const instantIndicatorRef = useRef(true);

  const [overflow, setOverflow] = useState({ left: false, right: false });
  const [indicator, setIndicator] = useState<{ left: number; width: number; instant: boolean }>({
    left: 0,
    width: 0,
    instant: true,
  });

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

  const syncIndicator = useCallback((instant: boolean) => {
    const list = listRef.current;
    const button = buttonRefs.current.get(activeKeyRef.current);
    if (!list || !button) {
      setIndicator((prev) => (prev.width === 0 ? prev : { left: 0, width: 0, instant: true }));
      return;
    }
    const { left, width } = getButtonBounds(list, button);
    setIndicator((prev) =>
      prev.left === left && prev.width === width && prev.instant === instant
        ? prev
        : { left, width, instant },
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

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLButtonElement>, currentKey: K) => {
      const enabledTabs = tabs.filter((tab) => !tab.disabled);
      if (enabledTabs.length <= 1) return;
      const currentIndex = enabledTabs.findIndex((tab) => tab.key === currentKey);
      if (currentIndex === -1) return;

      let nextIndex: number | null = null;
      if (event.key === 'ArrowRight') {
        nextIndex = (currentIndex + 1) % enabledTabs.length;
      } else if (event.key === 'ArrowLeft') {
        nextIndex = (currentIndex - 1 + enabledTabs.length) % enabledTabs.length;
      } else if (event.key === 'Home') {
        nextIndex = 0;
      } else if (event.key === 'End') {
        nextIndex = enabledTabs.length - 1;
      }

      if (nextIndex === null) return;
      event.preventDefault();
      const targetTab = enabledTabs[nextIndex];
      const targetButton = buttonRefs.current.get(targetTab.key);
      instantIndicatorRef.current = true;
      revealButton(targetButton, { instant: true });
      targetButton?.focus();
      onSelect(targetTab.key);
    },
    [onSelect, revealButton, tabs],
  );

  const tabSignature = tabs.map((tab) => `${tab.key}:${tab.label}:${tab.count ?? ''}`).join('|');

  useLayoutEffect(() => {
    const activeButton = buttonRefs.current.get(activeKey);
    const isInitial = !didMountRef.current;
    const instant = isInitial || instantIndicatorRef.current || prefersReducedMotion();
    revealButton(activeButton, { instant: isInitial });
    syncIndicator(instant);
    instantIndicatorRef.current = false;
    didMountRef.current = true;
    syncOverflow();
  }, [activeKey, tabSignature, revealButton, syncIndicator, syncOverflow]);

  useEffect(() => {
    const list = listRef.current;
    if (!list) return;

    const handleResize = () => {
      const focused = list.querySelector<HTMLButtonElement>('button:focus');
      revealButton(focused ?? buttonRefs.current.get(activeKeyRef.current), { instant: true });
      syncIndicator(true);
      syncOverflow();
    };

    if (typeof ResizeObserver !== 'undefined') {
      const observer = new ResizeObserver(handleResize);
      observer.observe(list);
      return () => observer.disconnect();
    }

    window.addEventListener('resize', handleResize);
    return () => window.removeEventListener('resize', handleResize);
  }, [revealButton, syncIndicator, syncOverflow]);

  return (
    <div
      className="analysis-tabs-shell editorial-tabs-shell"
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
        role="tablist"
        aria-label={ariaLabel}
        aria-orientation="horizontal"
        onScroll={syncOverflow}
        className="analysis-tabs"
      >
        {tabs.map((tab) => {
          const isActive = activeKey === tab.key;
          return (
            <button
              key={tab.key}
              id={tab.id}
              ref={(node) => {
                if (node) {
                  buttonRefs.current.set(tab.key, node);
                } else {
                  buttonRefs.current.delete(tab.key);
                }
              }}
              type="button"
              role="tab"
              disabled={tab.disabled}
              aria-selected={isActive}
              aria-controls={tab.panelId}
              tabIndex={isActive ? 0 : -1}
              data-tab-key={tab.key}
              onClick={(event) => {
                if (!tab.disabled) {
                  instantIndicatorRef.current = event.detail === 0;
                  onSelect(tab.key);
                }
              }}
              onKeyDown={(event) => handleKeyDown(event, tab.key)}
              onFocus={(event) => revealButton(event.currentTarget, { instant: true })}
            >
              <span>{tab.label}</span>
              {typeof tab.count === 'number' && tab.count > 0 && (
                <span className="editorial-tab-count" aria-hidden="true">
                  {tab.count}
                </span>
              )}
              {tab.hasCue && (
                <span className="editorial-tab-dot" aria-hidden="true" />
              )}
            </button>
          );
        })}
        {indicator.width > 0 && (
          <span
            aria-hidden="true"
            data-tab-indicator
            className={`editorial-tab-indicator ${indicator.instant ? 'editorial-tab-indicator--instant' : ''}`}
            style={{ transform: `translateX(${indicator.left}px) scaleX(${indicator.width})` }}
          />
        )}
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
