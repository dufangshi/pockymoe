import { useLayoutEffect, useState } from 'react';

import type { SafeInsets } from './tourPlacement';

const NONE: SafeInsets = { top: 0, right: 0, bottom: 0, left: 0 };

function sameInsets(a: SafeInsets, b: SafeInsets) {
  return a.top === b.top && a.right === b.right && a.bottom === b.bottom && a.left === b.left;
}

// Two hidden fixed boxes whose size is the inset plus 1px: the first measures the left and
// top insets, the second the right and bottom ones. Turning a phone from one landscape to
// the other swaps left and right without changing their sum, so one box for all four
// sides would keep its size; each side has its own dimension here.
const PROBE = 'position:fixed;top:0;left:0;visibility:hidden;pointer-events:none;contain:strict;';
const START = 'width:calc(env(safe-area-inset-left, 0px) + 1px);height:calc(env(safe-area-inset-top, 0px) + 1px)';
const END = 'width:calc(env(safe-area-inset-right, 0px) + 1px);height:calc(env(safe-area-inset-bottom, 0px) + 1px)';

function createProbes() {
  const start = document.createElement('div');
  const end = document.createElement('div');
  start.setAttribute('aria-hidden', 'true');
  end.setAttribute('aria-hidden', 'true');
  start.dataset.safeAreaProbe = 'start';
  end.dataset.safeAreaProbe = 'end';
  start.style.cssText = PROBE + START;
  end.style.cssText = PROBE + END;
  document.body.append(start, end);
  return { start, end };
}

/** One synchronous reading for the first render, so the card's first commit is already placed right. */
function measureOnce(): SafeInsets {
  if (typeof document === 'undefined' || !document.body) return NONE;
  const { start, end } = createProbes();
  try {
    return readProbes(start, end);
  } finally {
    start.remove();
    end.remove();
  }
}

function readProbes(start: HTMLElement, end: HTMLElement): SafeInsets {
  const a = start.getBoundingClientRect();
  const b = end.getBoundingClientRect();
  const inset = (size: number) => Math.max(0, Math.round((size - 1) * 100) / 100);
  return { top: inset(a.height), right: inset(b.width), bottom: inset(b.height), left: inset(a.width) };
}

/**
 * The page's safe-area insets (env(safe-area-inset-*)) in CSS pixels, kept current while the
 * caller is mounted. A ResizeObserver watches the probes, so the value follows the insets
 * themselves, whenever they change: on a turn the orientation event, the resize and the
 * new insets can arrive in any order and frames apart, or with no resize at all. Without
 * ResizeObserver it reads again on viewport and orientation events and one frame later.
 * The first value is measured during the first render (temporary probes, removed at once), so
 * the caller's first commit already uses it; the lasting probes exist only while it is mounted.
 */
export function useSafeInsets(): SafeInsets {
  const [insets, setInsets] = useState<SafeInsets>(measureOnce);
  useLayoutEffect(() => {
    if (typeof document === 'undefined' || !document.body) return;
    const { start, end } = createProbes();
    // Same values keep the same object, so React skips the render.
    const read = () => {
      const next = readProbes(start, end);
      setInsets((current) => (sameInsets(current, next) ? current : next));
    };
    read();
    if (typeof ResizeObserver !== 'undefined') {
      const observer = new ResizeObserver(read);
      observer.observe(start);
      observer.observe(end);
      return () => {
        observer.disconnect();
        start.remove();
        end.remove();
      };
    }
    let frame = 0;
    const later = () => {
      read();
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(read);
    };
    const orientation = window.screen?.orientation;
    window.addEventListener('resize', later);
    window.addEventListener('orientationchange', later);
    orientation?.addEventListener?.('change', later);
    window.visualViewport?.addEventListener('resize', later);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener('resize', later);
      window.removeEventListener('orientationchange', later);
      orientation?.removeEventListener?.('change', later);
      window.visualViewport?.removeEventListener('resize', later);
      start.remove();
      end.remove();
    };
  }, []);
  return insets;
}
