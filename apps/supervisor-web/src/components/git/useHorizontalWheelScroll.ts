import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type RefObject,
} from 'react';

export interface HorizontalWheelScrollResult<T extends HTMLElement> {
  scrollRef: RefObject<T | null>;
  canScrollLeft: boolean;
  canScrollRight: boolean;
  scrollByStep: (direction: -1 | 1) => void;
  updateEdges: () => void;
}

function normalizeWheelDeltaY(event: WheelEvent, pageSize: number): number {
  if (event.deltaMode === 1) return event.deltaY * 16;
  if (event.deltaMode === 2) return event.deltaY * Math.max(120, pageSize);
  return event.deltaY;
}

/**
 * Turns ordinary vertical mouse-wheel input into horizontal scrolling while the
 * pointer is over a horizontal strip, passing the wheel straight on to page /
 * parent vertical scrolling when the strip does not overflow or has reached its
 * left or right end. Also tracks `canScrollLeft` and `canScrollRight` for fade
 * edges and arrow buttons.
 */
export function useHorizontalWheelScroll<T extends HTMLElement = HTMLDivElement>(
  deps: readonly unknown[] = [],
): HorizontalWheelScrollResult<T> {
  const scrollRef = useRef<T | null>(null);
  const [edges, setEdges] = useState({ left: false, right: false });

  const updateEdges = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const maxScroll = Math.max(0, el.scrollWidth - el.clientWidth);
    const left = el.scrollLeft > 1;
    const right = maxScroll > 1 && el.scrollLeft < maxScroll - 1;
    setEdges(prev => (prev.left === left && prev.right === right ? prev : { left, right }));
  }, []);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;

    updateEdges();

    const onScroll = () => updateEdges();
    const onWheel = (event: WheelEvent) => {
      // Preserve browser zoom (Ctrl/Meta+wheel), Alt+wheel browser gestures, and native horizontal trackpad gestures.
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      if (event.deltaY === 0 || Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;

      const maxScroll = el.scrollWidth - el.clientWidth;
      if (maxScroll <= 1) return;

      const delta = normalizeWheelDeltaY(event, el.clientWidth);
      if (delta < 0 && el.scrollLeft <= 0.5) return;
      if (delta > 0 && el.scrollLeft >= maxScroll - 0.5) return;

      event.preventDefault();
      const nextLeft = Math.max(0, Math.min(maxScroll, el.scrollLeft + delta));
      el.scrollLeft = nextLeft;
      updateEdges();
    };

    el.addEventListener('scroll', onScroll, { passive: true });
    el.addEventListener('wheel', onWheel, { passive: false });

    let ro: ResizeObserver | undefined;
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(updateEdges);
      ro.observe(el);
      for (const child of Array.from(el.children)) {
        ro.observe(child);
      }
    }

    let mo: MutationObserver | undefined;
    if (typeof MutationObserver !== 'undefined') {
      mo = new MutationObserver(() => {
        if (ro) {
          ro.disconnect();
          ro.observe(el);
          for (const child of Array.from(el.children)) {
            ro.observe(child);
          }
        }
        updateEdges();
      });
      mo.observe(el, { childList: true });
    }

    return () => {
      el.removeEventListener('scroll', onScroll);
      el.removeEventListener('wheel', onWheel);
      ro?.disconnect();
      mo?.disconnect();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [updateEdges, ...deps]);

  const scrollByStep = useCallback((direction: -1 | 1) => {
    const el = scrollRef.current;
    if (!el) return;
    const step = Math.max(140, Math.round(el.clientWidth * 0.72));
    const maxScroll = Math.max(0, el.scrollWidth - el.clientWidth);
    const target = Math.max(0, Math.min(maxScroll, el.scrollLeft + direction * step));
    if (typeof el.scrollTo === 'function') {
      el.scrollTo({ left: target, behavior: 'smooth' });
    } else {
      el.scrollLeft = target;
    }
    updateEdges();
  }, [updateEdges]);

  return {
    scrollRef,
    canScrollLeft: edges.left,
    canScrollRight: edges.right,
    scrollByStep,
    updateEdges,
  };
}
