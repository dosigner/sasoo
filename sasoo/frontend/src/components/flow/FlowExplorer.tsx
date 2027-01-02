import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  BookOpen,
  Download,
  ListTree,
  Maximize2,
  Minimize2,
  Minus,
  Pause,
  Play,
  Plus,
  ScanSearch,
  X,
} from 'lucide-react';
import {
  FLOW_STATUS_META,
  type FlowBoard,
  type FlowExplorerSpec,
  type FlowNodeDetail,
  type FlowSchematicKind,
} from '@/lib/flowExplorerTypes';
import {
  computeBoardLayout,
  routeFlowEdges,
  type RectBox,
  type RoutedEdge,
} from '@/lib/flowExplorerLayout';
import { downloadBlob, safeAssetFilename } from '@/lib/download';
import { exportFlowExplorerHtml } from '@/lib/flowExplorerExport';
import { FlowText } from './FlowText';
import { FlowWidgetStage } from './FlowWidgetStage';
import './flowExplorer.css';

interface CameraState {
  x: number;
  y: number;
  k: number;
}

export interface FlowExplorerProps {
  spec: FlowExplorerSpec;
  /** Optional jump hook into Sasoo's PDF viewer when clicking page references. */
  onJumpToPage?: (page: number) => void;
  /** Height class when embedded inside a panel (ignored in fullscreen mode). */
  className?: string;
  /** Allow toggling full-viewport mode. */
  allowFullscreen?: boolean;
}

function FlowSchematic({ kind }: { kind: FlowSchematicKind }) {
  return (
    <svg
      className="fe-pic"
      viewBox="0 0 260 118"
      fill="none"
      stroke="var(--fe-d)"
      strokeWidth="2.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {kind === 'path' && (
        <g>
          <circle cx="38" cy="30" r="10" fill="var(--fe-paper)" />
          <circle cx="38" cy="88" r="10" fill="var(--fe-paper)" />
          <circle cx="222" cy="30" r="10" fill="var(--fe-paper)" />
          <circle cx="222" cy="88" r="10" fill="var(--fe-paper)" />
          <path d="M52 30 Q130 6 206 30" strokeDasharray="5 5" opacity="0.55" />
          <path d="M52 88 Q130 112 206 88" strokeDasharray="5 5" opacity="0.55" />
          <path d="M52 30 L206 30 M198 24 L206 30 L198 36" />
          <path d="M52 88 L206 88 M198 82 L206 88 L198 94" />
          <circle cx="130" cy="30" r="5" fill="var(--fe-d)" />
          <circle cx="130" cy="88" r="5" fill="var(--fe-d)" />
        </g>
      )}
      {kind === 'network' && (
        <g fill="var(--fe-paper)">
          <rect x="20" y="20" width="44" height="78" rx="8" />
          <rect x="82" y="32" width="40" height="54" rx="8" />
          <rect x="140" y="32" width="40" height="54" rx="8" />
          <rect x="198" y="20" width="44" height="78" rx="8" />
          <path d="M64 59 H82 M122 59 H140 M180 59 H198" />
          <path d="M42 20 V10 H220 V20" strokeDasharray="5 4" />
        </g>
      )}
      {kind === 'ode' && (
        <g>
          <path d="M22 92 H238" opacity="0.35" />
          <path d="M28 84 L82 68 L136 52 L190 36 L232 24" />
          <circle cx="28" cy="84" r="6" fill="var(--fe-paper)" />
          <circle cx="82" cy="68" r="5" fill="var(--fe-paper)" />
          <circle cx="136" cy="52" r="5" fill="var(--fe-paper)" />
          <circle cx="190" cy="36" r="5" fill="var(--fe-paper)" />
          <circle cx="232" cy="24" r="7" fill="var(--fe-d)" />
        </g>
      )}
      {kind === 'metrics' && (
        <g fill="var(--fe-paper)">
          <path d="M26 96 H234" />
          <rect x="44" y="54" width="34" height="42" rx="6" />
          <rect x="108" y="36" width="34" height="60" rx="6" />
          <rect x="172" y="20" width="34" height="76" rx="6" fill="var(--fe-c)" />
        </g>
      )}
      {kind === 'generic' && (
        <g fill="var(--fe-paper)">
          <rect x="24" y="32" width="60" height="54" rx="10" />
          <rect x="102" y="32" width="60" height="54" rx="10" />
          <rect x="180" y="32" width="60" height="54" rx="10" />
          <path d="M84 59 H102 M162 59 H180" />
        </g>
      )}
    </svg>
  );
}

function ExpandArrowIcon() {
  return (
    <svg
      className="fe-node-go"
      viewBox="0 0 20 20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M12 3h5v5M17 3l-6 6M8 17H3v-5M3 17l6-6" />
    </svg>
  );
}

function getParentId(spec: FlowExplorerSpec, id: string): string | null {
  if (id === spec.rootBoardId) return null;
  if (spec.boards[id]) return spec.boards[id].parentId;
  if (spec.details[id]) return spec.details[id].parentBoardId;
  return null;
}

function getScreenTitle(spec: FlowExplorerSpec, id: string): string {
  if (spec.boards[id]) return spec.boards[id].title.split(':')[0].trim();
  if (spec.details[id]) return spec.details[id].title;
  return id;
}

function buildTrail(spec: FlowExplorerSpec, id: string): string[] {
  const trail: string[] = [];
  let cur: string | null = id;
  let guard = 0;
  while (cur && guard < 12) {
    trail.unshift(cur);
    cur = getParentId(spec, cur);
    guard += 1;
  }
  return trail;
}

export function FlowExplorer({
  spec,
  onJumpToPage,
  className = 'h-[660px]',
  allowFullscreen = true,
}: FlowExplorerProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<HTMLDivElement>(null);
  const worldRef = useRef<HTMLDivElement>(null);

  const [currentId, setCurrentId] = useState<string>(spec.rootBoardId);
  const [historyStack, setHistoryStack] = useState<string[]>([]);
  const [cam, setCam] = useState<CameraState>({ x: 32, y: 74, k: 0.8 });
  const [animated, setAnimated] = useState(false);
  const [fading, setFading] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [tocOpen, setTocOpen] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [flowDots, setFlowDots] = useState(() => {
    if (typeof window === 'undefined' || !window.matchMedia) return true;
    return !window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  });
  const [routedEdges, setRoutedEdges] = useState<RoutedEdge[]>([]);

  const pointersRef = useRef<Map<number, [number, number]>>(new Map());
  const dragStartRef = useRef<[number, number] | null>(null);
  const movedRef = useRef(false);
  const contentSizeRef = useRef<{ w: number; h: number }>({ w: 1200, h: 720 });
  const navTokenRef = useRef(0);

  // Reset to root if spec identity changes
  useEffect(() => {
    setCurrentId(spec.rootBoardId);
    setHistoryStack([]);
  }, [spec]);

  const activeBoard: FlowBoard | undefined = spec.boards[currentId];
  const activeDetail: FlowNodeDetail | undefined = spec.details[currentId];

  const boardLayout = useMemo(
    () => (activeBoard ? computeBoardLayout(activeBoard) : null),
    [activeBoard],
  );

  const trail = useMemo(() => buildTrail(spec, currentId), [spec, currentId]);

  const measureAndFit = useCallback(
    (animateFit: boolean) => {
      const viewEl = viewRef.current;
      const worldEl = worldRef.current;
      if (!viewEl || !worldEl) return;

      const vw = viewEl.clientWidth || 1024;
      const vh = viewEl.clientHeight || 640;

      let contentW = boardLayout?.width ?? 1180;
      let contentH = boardLayout?.height ?? 780;

      if (activeBoard && boardLayout) {
        const boxes: Record<string, RectBox> = {};
        for (const pn of boardLayout.nodes) {
          const domNode = worldEl.querySelector<HTMLElement>(`[data-fe-node="${pn.node.id}"]`);
          if (domNode && domNode.offsetWidth > 0 && domNode.offsetHeight > 0) {
            boxes[pn.node.id] = {
              x: domNode.offsetLeft,
              y: domNode.offsetTop,
              w: domNode.offsetWidth,
              h: domNode.offsetHeight,
            };
          } else {
            boxes[pn.node.id] = pn.rect;
          }
        }
        setRoutedEdges(routeFlowEdges(activeBoard.edges, boxes));
      } else {
        setRoutedEdges([]);
        const detailEl = worldEl.querySelector<HTMLElement>('.fe-detail');
        if (detailEl && detailEl.offsetWidth > 0) {
          contentW = detailEl.offsetWidth;
          contentH = Math.max(540, detailEl.offsetHeight);
        }
      }

      contentSizeRef.current = { w: contentW, h: contentH };

      const topPad = 68;
      const bottomPad = 72;
      const sidePad = vw < 760 ? 16 : 36;
      const scaleX = (vw - sidePad * 2) / Math.max(1, contentW);
      const scaleY = (vh - topPad - bottomPad) / Math.max(1, contentH);
      // A top-down board scrolls down, so keep its text readable instead of showing every row.
      const topDown = activeBoard?.nodes.every((n) => n.layer !== undefined);
      const minScale = activeDetail ? 0.72 : topDown ? 0.62 : 0.45;
      let k = Math.min(1.05, scaleX, scaleY);
      if (activeDetail) {
        // For detail boards, prioritize readable width with vertical scroll-pan
        k = Math.min(1.0, Math.max(minScale, scaleX));
      } else if (k < minScale) {
        k = Math.min(scaleX, Math.max(minScale, k));
      }
      if (!Number.isFinite(k) || k <= 0) k = 0.8;

      const x =
        contentW * k <= vw - sidePad * 2 + 1
          ? (vw - contentW * k) / 2
          : sidePad;
      const y =
        contentH * k <= vh - topPad - bottomPad
          ? topPad + (vh - topPad - bottomPad - contentH * k) / 2
          : topPad;

      setAnimated(animateFit);
      setCam({ x, y, k });
    },
    [activeBoard, activeDetail, boardLayout],
  );

  useLayoutEffect(() => {
    measureAndFit(false);
    // Re-measure one frame later after font metrics / SVG layout settle
    const raf = requestAnimationFrame(() => measureAndFit(false));
    return () => cancelAnimationFrame(raf);
  }, [currentId, fullscreen, measureAndFit]);

  useEffect(() => {
    const viewEl = viewRef.current;
    if (!viewEl || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => measureAndFit(false));
    ro.observe(viewEl);
    return () => ro.disconnect();
  }, [measureAndFit]);

  const clampCamera = useCallback((next: CameraState): CameraState => {
    const viewEl = viewRef.current;
    if (!viewEl) return next;
    const vw = viewEl.clientWidth || 1024;
    const vh = viewEl.clientHeight || 640;
    const margin = 120;
    const { w, h } = contentSizeRef.current;
    return {
      k: next.k,
      x: Math.min(vw - margin, Math.max(margin - w * next.k, next.x)),
      y: Math.min(vh - margin, Math.max(margin - h * next.k, next.y)),
    };
  }, []);

  const zoomBy = useCallback(
    (factor: number, clientX?: number, clientY?: number, smooth = false) => {
      const viewEl = viewRef.current;
      const rect = viewEl?.getBoundingClientRect();
      const cx = clientX !== undefined && rect ? clientX - rect.left : (rect?.width ?? 1024) / 2;
      const cy = clientY !== undefined && rect ? clientY - rect.top : (rect?.height ?? 640) / 2;
      setAnimated(smooth);
      setCam((prev) => {
        const nextK = Math.max(0.25, Math.min(2.5, prev.k * factor));
        const ratio = nextK / prev.k;
        return clampCamera({
          k: nextK,
          x: cx - (cx - prev.x) * ratio,
          y: cy - (cy - prev.y) * ratio,
        });
      });
    },
    [clampCamera],
  );

  const navigateTo = useCallback(
    (targetId: string, pushHistory = true) => {
      if (!targetId || targetId === currentId) return;
      if (!spec.boards[targetId] && !spec.details[targetId]) return;

      const token = ++navTokenRef.current;
      // The pressed card is about to unmount. Keep the keyboard focus inside the map.
      rootRef.current?.focus({ preventScroll: true });
      const into = getParentId(spec, targetId) === currentId;
      const reduceMotion =
        typeof window !== 'undefined' &&
        window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;

      if (pushHistory) {
        setHistoryStack((prev) => [...prev, currentId]);
      }

      if (reduceMotion) {
        setCurrentId(targetId);
        return;
      }

      if (into && worldRef.current && viewRef.current) {
        const targetEl = worldRef.current.querySelector<HTMLElement>(
          `[data-fe-go="${targetId}"]`,
        );
        if (targetEl) {
          const vw = viewRef.current.clientWidth || 1024;
          const vh = viewRef.current.clientHeight || 640;
          const s = Math.min(vw / Math.max(1, targetEl.offsetWidth), vh / Math.max(1, targetEl.offsetHeight)) * 0.65;
          setAnimated(true);
          setCam({
            k: Math.min(2.2, Math.max(0.6, s)),
            x: vw / 2 - (targetEl.offsetLeft + targetEl.offsetWidth / 2) * s,
            y: vh / 2 - (targetEl.offsetTop + targetEl.offsetHeight / 2) * s,
          });
        }
      }
      setFading(true);
      window.setTimeout(() => {
        if (navTokenRef.current !== token) return;
        setCurrentId(targetId);
        setFading(false);
      }, 170);
    },
    [currentId, spec],
  );

  const goBack = useCallback(() => {
    if (historyStack.length > 0) {
      const prevId = historyStack[historyStack.length - 1];
      setHistoryStack((prev) => prev.slice(0, -1));
      navigateTo(prevId, false);
      return;
    }
    const parentId = getParentId(spec, currentId);
    if (parentId) navigateTo(parentId, false);
  }, [currentId, historyStack, navigateTo, spec]);

  // Wheel pan / Ctrl+Cmd zoom (non-passive so browser zoom doesn't hijack)
  useEffect(() => {
    const el = viewRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      // Let the page scroll past an embedded map until the reader clicks into it.
      const inUse = fullscreen || e.ctrlKey || e.metaKey || rootRef.current?.contains(document.activeElement);
      if (!inUse) return;
      e.preventDefault();
      const unit = e.deltaMode ? 18 : 1;
      if (e.ctrlKey || e.metaKey) {
        const clamped = Math.max(-60, Math.min(60, e.deltaY * unit));
        zoomBy(Math.exp(-clamped * 0.008), e.clientX, e.clientY, false);
      } else {
        const dx = (e.shiftKey && !e.deltaX ? e.deltaY : e.deltaX) * unit;
        const dy = (e.shiftKey && !e.deltaX ? 0 : e.deltaY) * unit;
        setAnimated(false);
        setCam((prev) => clampCamera({ ...prev, x: prev.x - dx, y: prev.y - dy }));
      }
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [clampCamera, fullscreen, zoomBy]);

  // Keyboard shortcuts when explorer has focus or is fullscreen
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const rootEl = rootRef.current;
      if (!rootEl) return;
      const within = fullscreen || rootEl.contains(document.activeElement);
      if (!within) return;
      if (
        e.target instanceof HTMLElement &&
        e.target.matches('input, select, textarea')
      ) {
        return;
      }
      if (e.ctrlKey || e.metaKey || e.altKey) return;

      if (e.key === 'Escape') {
        if (tocOpen) {
          setTocOpen(false);
        } else {
          const parentId = getParentId(spec, currentId);
          if (parentId) navigateTo(parentId);
          else if (fullscreen) setFullscreen(false);
        }
      } else if (e.key === '+' || e.key === '=') {
        zoomBy(1.25, undefined, undefined, true);
      } else if (e.key === '-') {
        zoomBy(0.8, undefined, undefined, true);
      } else if (e.key === '0') {
        measureAndFit(true);
      } else if (e.key === 'ArrowLeft') {
        e.preventDefault();
        setAnimated(false);
        setCam((prev) => clampCamera({ ...prev, x: prev.x + 80 }));
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        setAnimated(false);
        setCam((prev) => clampCamera({ ...prev, x: prev.x - 80 }));
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        setAnimated(false);
        setCam((prev) => clampCamera({ ...prev, y: prev.y + 80 }));
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        setAnimated(false);
        setCam((prev) => clampCamera({ ...prev, y: prev.y - 80 }));
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [clampCamera, currentId, fullscreen, measureAndFit, navigateTo, spec, tocOpen, zoomBy]);

  // Pointer drag pan & two-finger pinch zoom
  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    movedRef.current = false;
    if (e.button !== 0) return;
    if (
      (e.target as HTMLElement).closest(
        'input, select, textarea, .fe-stage, .fe-refs, .fe-kv',
      )
    ) {
      return;
    }
    pointersRef.current.set(e.pointerId, [e.clientX, e.clientY]);
    dragStartRef.current = [e.clientX, e.clientY];
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const prev = pointersRef.current.get(e.pointerId);
    if (!prev) return;
    const next: [number, number] = [e.clientX, e.clientY];

    if (pointersRef.current.size === 2) {
      const otherEntry = [...pointersRef.current.entries()].find(
        ([pid]) => pid !== e.pointerId,
      );
      if (otherEntry) {
        const other = otherEntry[1];
        const d0 = Math.hypot(prev[0] - other[0], prev[1] - other[1]);
        const d1 = Math.hypot(next[0] - other[0], next[1] - other[1]);
        movedRef.current = true;
        pointersRef.current.set(e.pointerId, next);
        if (d0 > 0) {
          zoomBy(d1 / d0, (next[0] + other[0]) / 2, (next[1] + other[1]) / 2, false);
        }
      }
      return;
    }

    const start = dragStartRef.current;
    if (!movedRef.current && start && Math.hypot(next[0] - start[0], next[1] - start[1]) < 5) {
      return;
    }
    movedRef.current = true;
    setDragging(true);
    setAnimated(false);
    const dx = next[0] - prev[0];
    const dy = next[1] - prev[1];
    pointersRef.current.set(e.pointerId, next);
    setCam((c) => clampCamera({ ...c, x: c.x + dx, y: c.y + dy }));
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    pointersRef.current.delete(e.pointerId);
    if (pointersRef.current.size === 0) setDragging(false);
  };

  const handleExportHtml = () => {
    const html = exportFlowExplorerHtml(spec);
    const filename = `${safeAssetFilename(spec.paperTitle, 'flow_explorer')}.html`;
    downloadBlob(filename, new Blob([html], { type: 'text/html;charset=utf-8' }));
  };

  // Sibling navigation for detail boards
  const siblingNav = useMemo(() => {
    if (!activeDetail) return { prevId: null as string | null, nextId: null as string | null };
    const parentBoard = spec.boards[activeDetail.parentBoardId];
    if (!parentBoard) return { prevId: null, nextId: null };
    const ids = parentBoard.nodes
      .filter((n) => !n.targetBoardId && spec.details[n.id])
      .map((n) => n.id);
    const idx = ids.indexOf(activeDetail.id);
    return {
      prevId: idx > 0 ? ids[idx - 1] : null,
      nextId: idx >= 0 && idx < ids.length - 1 ? ids[idx + 1] : null,
    };
  }, [activeDetail, spec]);

  // Grid spacing scales gracefully with zoom
  let gridGap = 24 * cam.k;
  while (gridGap < 14) gridGap *= 2;

  const canGoBack = historyStack.length > 0 || getParentId(spec, currentId) !== null;
  const foundationsId = spec.foundationsBoardId;

  // Ordered TOC items
  const tocBoards = useMemo(() => {
    const rootBoard = spec.boards[spec.rootBoardId];
    if (!rootBoard) return [];
    const out: Array<{ id: string; title: string; region: string; children: Array<{ id: string; title: string }> }> = [];
    if (foundationsId && spec.boards[foundationsId]) {
      const fb = spec.boards[foundationsId];
      out.push({
        id: fb.id,
        title: fb.title.split(':')[0].trim(),
        region: fb.region,
        children: fb.nodes.map((n) => ({ id: n.targetBoardId ?? n.id, title: n.title })),
      });
    }
    for (const node of rootBoard.nodes) {
      const childId = node.targetBoardId;
      if (childId && spec.boards[childId]) {
        const b = spec.boards[childId];
        out.push({
          id: b.id,
          title: node.title,
          region: b.region,
          children: b.nodes.map((cn) => ({ id: cn.targetBoardId ?? cn.id, title: cn.title })),
        });
      } else if (spec.details[node.id]) {
        out.push({ id: node.id, title: node.title, region: node.region, children: [] });
      }
    }
    return out;
  }, [foundationsId, spec]);

  return (
    <div
      ref={rootRef}
      tabIndex={0}
      aria-label="논문 플로우 탐색기"
      className={`fe-root ${fullscreen ? 'fe-fullscreen' : className}`}
    >
      {/* Top floating breadcrumb bar */}
      <nav className="fe-bar fe-bar-top" aria-label="현재 위치">
        <button type="button" onClick={goBack} disabled={!canGoBack} aria-label="뒤로">
          <ArrowLeft className="h-3.5 w-3.5" />
          뒤로
        </button>
        <i className="fe-sep" aria-hidden="true" />
        <div className="fe-crumb">
          {trail.map((id, idx) => (
            <span key={id} className="inline-flex items-center">
              {idx > 0 && <span className="fe-crumb-sep">/</span>}
                <button
                  key={id}
                  type="button"
                  aria-current={idx === trail.length - 1 ? 'page' : undefined}
                  onClick={() => navigateTo(id)}
                >
                  <FlowText text={idx === 0 ? '전체 지도' : getScreenTitle(spec, id)} />
                </button>
            </span>
          ))}
        </div>
      </nav>

      {/* Bottom floating toolbar */}
      <div className="fe-bar fe-bar-bottom" role="toolbar" aria-label="탐색기 화면 도구">
        <button type="button" onClick={() => zoomBy(0.8, undefined, undefined, true)} aria-label="축소" title="축소 (-)">
          <Minus className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          className="fe-pct"
          onClick={() => zoomBy(1 / cam.k, undefined, undefined, true)}
          title="100%로 보기"
        >
          {Math.round(cam.k * 100)}%
        </button>
        <button type="button" onClick={() => zoomBy(1.25, undefined, undefined, true)} aria-label="확대" title="확대 (+)">
          <Plus className="h-3.5 w-3.5" />
        </button>
        <i className="fe-sep" aria-hidden="true" />
        <button type="button" onClick={() => measureAndFit(true)} title="화면 맞춤 (0)">
          <ScanSearch className="h-3.5 w-3.5" />
          화면 맞춤
        </button>
        {foundationsId && spec.boards[foundationsId] && (
          <button type="button" onClick={() => navigateTo(foundationsId)}>
            <BookOpen className="h-3.5 w-3.5" />
            기초 원리
          </button>
        )}
        <button
          type="button"
          aria-pressed={flowDots}
          onClick={() => setFlowDots((v) => !v)}
        >
          {flowDots ? <Pause className="h-3.5 w-3.5" /> : <Play className="h-3.5 w-3.5" />}
          {flowDots ? '흐름 멈추기' : '흐름 보기'}
        </button>
        <button
          type="button"
          aria-expanded={tocOpen}
          onClick={() => setTocOpen((v) => !v)}
        >
          <ListTree className="h-3.5 w-3.5" />
          목차
        </button>
        <i className="fe-sep" aria-hidden="true" />
        <button type="button" onClick={handleExportHtml} title="오프라인 단일 HTML로 저장">
          <Download className="h-3.5 w-3.5" />
          HTML 내보내기
        </button>
        {allowFullscreen && (
          <button
            type="button"
            onClick={() => setFullscreen((v) => !v)}
            aria-label={fullscreen ? '전체화면 닫기' : '전체화면 보기'}
            title={fullscreen ? '전체화면 닫기' : '전체화면 보기'}
          >
            {fullscreen ? <Minimize2 className="h-3.5 w-3.5" /> : <Maximize2 className="h-3.5 w-3.5" />}
          </button>
        )}
      </div>

      {/* Slide-out TOC */}
      {tocOpen && (
        <aside className="fe-toc" aria-label="목차">
          <div className="fe-toc-header">
            <span>탐색 목차</span>
            <button type="button" onClick={() => setTocOpen(false)} aria-label="목차 닫기">
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
          <button
            type="button"
            className={currentId === spec.rootBoardId ? 'fe-toc-active' : ''}
            onClick={() => {
              navigateTo(spec.rootBoardId);
              setTocOpen(false);
            }}
          >
            전체 지도
          </button>
          {tocBoards.map((group) => (
            <div key={group.id}>
              <button
                type="button"
                className={`fe-toc-l1 fe-r-${group.region} ${currentId === group.id ? 'fe-toc-active' : ''}`}
                onClick={() => {
                  navigateTo(group.id);
                  setTocOpen(false);
                }}
              >
                {group.title}
              </button>
              {group.children.map((child) => (
                <button
                  key={child.id}
                  type="button"
                  className={`fe-toc-l2 ${currentId === child.id ? 'fe-toc-active' : ''}`}
                  onClick={() => {
                    navigateTo(child.id);
                    setTocOpen(false);
                  }}
                >
                  <FlowText text={child.title} />
                </button>
              ))}
            </div>
          ))}
        </aside>
      )}

      {/* Dot-grid pan/zoom viewport */}
      <div
        ref={viewRef}
        className={`fe-viewport ${dragging ? 'fe-dragging' : ''}`}
        style={{
          backgroundSize: `${gridGap}px ${gridGap}px`,
          backgroundPosition: `${cam.x}px ${cam.y}px`,
        }}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
      >
        <div
          ref={worldRef}
          className={`fe-world ${animated ? 'fe-anim' : ''}`}
          style={{
            transform: `translate(${cam.x}px, ${cam.y}px) scale(${cam.k})`,
            opacity: fading ? 0 : 1,
          }}
        >
          {/* Board View (Root / Subflow / Foundations) */}
          {activeBoard && boardLayout && (
            <>
              <div
                className="fe-title fe-abs"
                style={{
                  left: boardLayout.headerRect.x,
                  top: boardLayout.headerRect.y,
                  width: boardLayout.headerRect.w,
                }}
              >
                <h1><FlowText text={activeBoard.title} /></h1>
                <p><FlowText text={activeBoard.subtitle} /></p>
              </div>

              {activeBoard.startCard && boardLayout.startCardRect && (
                <button
                  type="button"
                  className="fe-node fe-r-foundation"
                  data-fe-go={activeBoard.startCard.targetId}
                  style={{
                    left: boardLayout.startCardRect.x,
                    top: boardLayout.startCardRect.y,
                    width: boardLayout.startCardRect.w,
                  }}
                  onClick={() => {
                    if (!movedRef.current && activeBoard.startCard) {
                      navigateTo(activeBoard.startCard.targetId);
                    }
                  }}
                >
                  <ExpandArrowIcon />
                  <span className="fe-node-title">{activeBoard.startCard.title}</span>
                  <span className="fe-node-summary">{activeBoard.startCard.summary}</span>
                </button>
              )}

              {/* Section containers */}
              {boardLayout.sections.map((sec) => (
                <div
                  key={sec.id}
                  className={`fe-sec fe-r-${sec.region} ${sec.dashed ? 'fe-dashed' : ''}`}
                  style={{
                    left: sec.rect.x,
                    top: sec.rect.y,
                    width: sec.rect.w,
                    height: sec.rect.h,
                  }}
                >
                  <b className="fe-sec-tab">{sec.title}</b>
                </div>
              ))}

              {/* Trace strip container (quiet editorial band aligned under root cards) */}
              {boardLayout.traceSectionRect && activeBoard.traceTitle && (
                <div
                  className="fe-trace-band"
                  style={{
                    left: boardLayout.traceSectionRect.x,
                    top: boardLayout.traceSectionRect.y,
                    width: boardLayout.traceSectionRect.w,
                    height: boardLayout.traceSectionRect.h,
                  }}
                >
                  <div className="fe-trace-head">
                    <span><FlowText text={activeBoard.traceTitle} /></span>
                    {activeBoard.traceBadge && (
                      <span className="fe-trace-pill">{activeBoard.traceBadge}</span>
                    )}
                  </div>
                </div>
              )}

              {/* Orthogonal SVG wires + flowing dots + trace step arrows */}
              <svg className="fe-wires" aria-hidden="true">
                <defs>
                  <marker
                    id="fe-arrow"
                    viewBox="0 0 10 10"
                    refX="8.5"
                    refY="5"
                    markerWidth="5"
                    markerHeight="5"
                    orient="auto-start-reverse"
                  >
                    <path
                      d="M1 1 9 5 1 9"
                      fill="none"
                      stroke="context-stroke"
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  </marker>
                </defs>
                {boardLayout.traceConnectors.map((conn, idx) => (
                  <path
                    key={`tc-${idx}`}
                    d={`M${conn.x1},${conn.y1} L${conn.x2},${conn.y2}`}
                    fill="none"
                    stroke="var(--fe-ink2)"
                    strokeWidth="2"
                    strokeDasharray="4 4"
                    opacity="0.55"
                    markerEnd="url(#fe-arrow)"
                  />
                ))}
                {routedEdges.map((re, idx) => {
                  const col = re.edge.feedback ? 'var(--fe-output-d)' : 'var(--fe-line)';
                  return (
                    <g key={`${re.edge.from}-${re.edge.to}-${idx}`}>
                      <path
                        d={re.path}
                        fill="none"
                        stroke={col}
                        strokeWidth="2.8"
                        strokeDasharray={re.edge.dashed ? '9 7' : undefined}
                        markerEnd={re.edge.noArrow ? undefined : 'url(#fe-arrow)'}
                      />
                      {flowDots && !re.edge.noArrow && (
                        <circle r="5.2" fill={col}>
                          <animateMotion
                            dur={`${re.durationSec}s`}
                            repeatCount="indefinite"
                            path={re.path}
                          />
                        </circle>
                      )}
                    </g>
                  );
                })}
              </svg>

              {/* Wire labels */}
              {routedEdges.map((re, idx) =>
                re.edge.label && re.labelPos ? (
                  <span
                    key={`lab-${idx}`}
                    className="fe-edge-label"
                    style={{ left: re.labelPos.x, top: re.labelPos.y }}
                  >
                    <FlowText text={re.edge.label} />
                  </span>
                ) : null,
              )}

              {/* Clickable nodes */}
              {boardLayout.nodes.map(({ node, rect, index }) => {
                const isRoot = activeBoard.kind === 'root';
                const target = node.targetBoardId ?? node.id;
                const meta = FLOW_STATUS_META[node.status];
                const isDashed = meta.isDashed;
                const prefix = activeBoard.kind === 'foundations' ? `${index + 1}. ` : '';

                return (
                  <button
                    key={node.id}
                    type="button"
                    data-fe-node={node.id}
                    data-fe-go={target}
                    className={`fe-node fe-r-${node.region} ${isRoot ? 'fe-big' : ''} ${
                      isDashed ? 'fe-dashed' : ''
                    }`}
                    style={{
                      left: rect.x,
                      top: rect.y,
                      width: rect.w,
                      minHeight: rect.h,
                    }}
                    onClick={() => {
                      if (!movedRef.current) navigateTo(target);
                    }}
                  >
                    <ExpandArrowIcon />
                    <span className="fe-node-title">
                      {prefix}
                      <FlowText text={node.title} />
                    </span>
                    {isRoot && node.schematic ? (
                      <FlowSchematic kind={node.schematic} />
                    ) : node.subtitle ? (
                      <span className="fe-node-sub">
                        <FlowText text={node.subtitle} />
                      </span>
                    ) : null}
                    <span className="fe-node-summary">
                      <FlowText text={node.summary} />
                    </span>
                    {(node.badge || node.status !== 'reported' || node.statusLabel) && (
                      <span className="fe-node-foot">
                        {node.badge && (
                          <span className={`fe-badge fe-r-${node.badge.tone}`}>
                            {node.badge.label}
                          </span>
                        )}
                        {(node.status !== 'reported' || node.statusLabel) && (
                          <span className={`fe-status fe-st-${node.status}`}>
                            {node.statusLabel ?? meta.label}
                          </span>
                        )}
                      </span>
                    )}
                  </button>
                );
              })}

              {/* Aligned editorial trace step cards */}
              {boardLayout.traceNotes.map(({ note, rect }) => (
                <div
                  key={note.id}
                  className={`fe-trace-card fe-r-${note.region ?? 'neutral'} ${
                    note.dashed ? 'fe-dashed' : ''
                  }`}
                  style={{ left: rect.x, top: rect.y, width: rect.w, minHeight: rect.h }}
                >
                  <div className="fe-trace-card-head">
                    {note.stepLabel && (
                      <span className="fe-trace-step">{note.stepLabel}</span>
                    )}
                    <h3><FlowText text={note.title} /></h3>
                  </div>
                  {note.highlight && (
                    <div className="fe-trace-hl">
                      <FlowText text={note.highlight} />
                    </div>
                  )}
                  <p><FlowText text={note.body} /></p>
                </div>
              ))}

              {/* Bottom legend / insight notes */}
              {boardLayout.notes.map(({ note, rect }) =>
                activeBoard.kind === 'root' ? (
                  <div
                    key={note.id}
                    className="fe-legend-card"
                    style={{ left: rect.x, top: rect.y, width: rect.w, minHeight: rect.h }}
                  >
                    <h3>{note.title}</h3>
                    <p><FlowText text={note.body} /></p>
                  </div>
                ) : (
                  <div
                    key={note.id}
                    className={`fe-note fe-abs fe-tone-${note.tone ?? 'yellow'}`}
                    style={{ left: rect.x, top: rect.y, width: rect.w, minHeight: rect.h }}
                  >
                    <h3>{note.title}</h3>
                    <p><FlowText text={note.body} /></p>
                    {note.bullets && note.bullets.length > 0 && (
                      <ul style={{ margin: '6px 0 0', paddingLeft: 18 }}>
                        {note.bullets.map((b, i) => (
                          <li key={i}><FlowText text={b} /></li>
                        ))}
                      </ul>
                    )}
                  </div>
                ),
              )}
            </>
          )}

          {/* Node Detail Board */}
          {activeDetail && (
            <article className={`fe-detail fe-r-${activeDetail.region}`}>
              <div className="fe-title">
                <h1><FlowText text={activeDetail.title} /></h1>
                <div className="fe-detail-meta">
                  <span className={`fe-status fe-st-${activeDetail.status}`}>
                    {activeDetail.statusLabel ?? FLOW_STATUS_META[activeDetail.status].label}
                  </span>
                  {activeDetail.subtitle && (
                    <span className="fe-detail-sub">
                      <FlowText text={activeDetail.subtitle} />
                    </span>
                  )}
                  {activeDetail.badge && (
                    <span className={`fe-badge fe-r-${activeDetail.badge.tone}`}>
                      {activeDetail.badge.label}
                    </span>
                  )}
                </div>
                <p style={{ marginTop: 8 }}>
                  <FlowText text={activeDetail.oneLiner} />
                </p>
                {activeDetail.prerequisites && activeDetail.prerequisites.length > 0 && (
                  <div className="fe-needs">
                    <span>먼저 알면 쉬운 원리</span>
                    {activeDetail.prerequisites.map((pid) => (
                      <button key={pid} type="button" onClick={() => navigateTo(pid)}>
                        <FlowText text={getScreenTitle(spec, pid)} />
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {activeDetail.io && (
                <div className="fe-io">
                  <div className="fe-io-col">
                    <small>들어오는 것</small>
                    <b><FlowText text={activeDetail.io.inputTitle} /></b>
                    <span><FlowText text={activeDetail.io.inputSub} /></span>
                  </div>
                  <svg
                    viewBox="0 0 56 24"
                    fill="none"
                    stroke="var(--fe-line)"
                    strokeWidth="2.8"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M4 12h44m-9-8 9 8-9 8" />
                  </svg>
                  <div className="fe-io-col">
                    <small>나가는 것</small>
                    <b><FlowText text={activeDetail.io.outputTitle} /></b>
                    <span><FlowText text={activeDetail.io.outputSub} /></span>
                  </div>
                </div>
              )}

              {activeDetail.widgets && activeDetail.widgets.length > 0 && (
                <FlowWidgetStage key={activeDetail.id} widgets={activeDetail.widgets} />
              )}

              <div className="fe-under">
                <div className="fe-col">
                  {activeDetail.rows.length > 0 && (
                    <section className="fe-card">
                      <h3>값과 규칙</h3>
                      <table className="fe-kv">
                        <tbody>
                          {activeDetail.rows.map((row, idx) => (
                            <tr key={idx}>
                              <td><FlowText text={row.label} /></td>
                              <td><FlowText text={row.value} /></td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </section>
                  )}

                  {activeDetail.compareTable && (
                    <section className="fe-card">
                      <h3>{activeDetail.compareTable.title}</h3>
                      <table className="fe-kv">
                        <thead>
                          <tr>
                            {activeDetail.compareTable.headers.map((h, i) => (
                              <th key={i}><FlowText text={h} /></th>
                            ))}
                          </tr>
                        </thead>
                        <tbody>
                          {activeDetail.compareTable.rows.map((r, ri) => (
                            <tr key={ri}>
                              {r.map((cell, ci) => (
                                <td key={ci}><FlowText text={cell} /></td>
                              ))}
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </section>
                  )}

                  {activeDetail.deeper && activeDetail.deeper.length > 0 && (
                    <section className="fe-card">
                      <h3>더 깊이 보기</h3>
                      {activeDetail.deeper.map((p, idx) => (
                        <p key={idx} style={{ margin: idx > 0 ? '8px 0 0' : 0, fontSize: 14.5, lineHeight: 1.55 }}>
                          <FlowText text={p} />
                        </p>
                      ))}
                    </section>
                  )}
                </div>

                <div className="fe-col">
                  {activeDetail.analogy && (
                    <div className="fe-note fe-tone-pink">
                      <h3>비유하면</h3>
                      <p><FlowText text={activeDetail.analogy} /></p>
                    </div>
                  )}

                  {activeDetail.numericExample && (
                    <div className="fe-note fe-tone-blue">
                      <h3>{activeDetail.numericExample.title ?? '숫자로 보면'}</h3>
                      <p><FlowText text={activeDetail.numericExample.body} /></p>
                      {activeDetail.numericExample.isExample && (
                        <p style={{ marginTop: 6, fontSize: 12.5, color: 'var(--fe-ink2)' }}>
                          ※ 이해를 돕기 위한 설명용 예시 수치예요.
                        </p>
                      )}
                    </div>
                  )}

                  {activeDetail.warnings && activeDetail.warnings.length > 0 && (
                    <div className="fe-note fe-tone-warn">
                      <h3>조심할 점</h3>
                      {activeDetail.warnings.map((w, idx) => (
                        <p key={idx}><FlowText text={w} /></p>
                      ))}
                    </div>
                  )}

                  {activeDetail.usedIn && activeDetail.usedIn.length > 0 && (
                    <div className="fe-note fe-tone-blue">
                      <h3>이 원리를 쓰는 곳</h3>
                      <div className="fe-needs" style={{ marginTop: 6 }}>
                        {activeDetail.usedIn.map((uid) => (
                          <button key={uid} type="button" onClick={() => navigateTo(uid)}>
                            <FlowText text={getScreenTitle(spec, uid)} />
                          </button>
                        ))}
                      </div>
                    </div>
                  )}

                  {activeDetail.refs.length > 0 && (
                    <div className="fe-note fe-tone-gray">
                      <h3>논문 근거 위치</h3>
                      <ul className="fe-refs">
                        {activeDetail.refs.map((ref, idx) => (
                          <li key={idx} className="fe-ref-row">
                            <div>
                              <span style={{ fontSize: 14 }}><FlowText text={ref.note} /></span>
                              <span className="fe-ref-loc">{ref.location}</span>
                            </div>
                            {typeof ref.page === 'number' && (
                              <button
                                type="button"
                                className="fe-page-btn"
                                onClick={() => onJumpToPage?.(ref.page!)}
                                title={`PDF ${ref.page}쪽으로 이동`}
                              >
                                p.{ref.page}
                              </button>
                            )}
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}
                </div>
              </div>

              {(siblingNav.prevId || siblingNav.nextId) && (
                <div className="fe-nav">
                  {siblingNav.prevId ? (
                    <button type="button" onClick={() => navigateTo(siblingNav.prevId!)}>
                      <small>이전 블록</small>
                      <FlowText text={getScreenTitle(spec, siblingNav.prevId)} />
                    </button>
                  ) : (
                    <span />
                  )}
                  {siblingNav.nextId ? (
                    <button type="button" onClick={() => navigateTo(siblingNav.nextId!)}>
                      <small>다음 블록</small>
                      <FlowText text={getScreenTitle(spec, siblingNav.nextId)} />
                    </button>
                  ) : (
                    <span />
                  )}
                </div>
              )}
            </article>
          )}
        </div>
      </div>
    </div>
  );
}

export default FlowExplorer;
