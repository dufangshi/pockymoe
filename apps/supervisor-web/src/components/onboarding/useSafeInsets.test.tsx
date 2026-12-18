import { act, render } from '@testing-library/react';
import { useEffect } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { SafeInsets } from './tourPlacement';
import { useSafeInsets } from './useSafeInsets';

// jsdom has no layout: the probes report the inset (plus their 1px) that a phone would.
let insets: SafeInsets = { top: 0, right: 0, bottom: 0, left: 0 };
const realRect = HTMLElement.prototype.getBoundingClientRect;
function fakeRect(this: HTMLElement) {
  const probe = this.dataset.safeAreaProbe;
  if (probe === 'start') return { width: insets.left + 1, height: insets.top + 1 } as DOMRect;
  if (probe === 'end') return { width: insets.right + 1, height: insets.bottom + 1 } as DOMRect;
  return realRect.call(this);
}

class FakeResizeObserver {
  static all: FakeResizeObserver[] = [];
  observed = new Set<Element>();
  disconnected = false;
  constructor(private readonly callback: () => void) { FakeResizeObserver.all.push(this); }
  observe(element: Element) { this.observed.add(element); }
  unobserve(element: Element) { this.observed.delete(element); }
  disconnect() { this.disconnected = true; this.observed.clear(); }
  fire() { this.callback(); }
}

// Committed values: an effect runs once per commit, so a bail-out on equal insets adds nothing.
const seen: SafeInsets[] = [];
function Probe() {
  const value = useSafeInsets();
  useEffect(() => { seen.push(value); });
  return null;
}
const probes = () => document.querySelectorAll('[data-safe-area-probe]');
const observer = () => {
  const [first] = FakeResizeObserver.all;
  if (!first) throw new Error('no ResizeObserver was created');
  return first;
};
const landscape = (side: 'left' | 'right'): SafeInsets => ({ top: 0, bottom: 21, left: side === 'left' ? 48 : 0, right: side === 'right' ? 48 : 0 });

beforeEach(() => {
  seen.length = 0;
  FakeResizeObserver.all = [];
  insets = landscape('left');
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(fakeRect);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('useSafeInsets with ResizeObserver', () => {
  beforeEach(() => vi.stubGlobal('ResizeObserver', FakeResizeObserver));

  it('has the insets on the first commit and follows a swap of left and right with an unchanged sum', () => {
    const view = render(<Probe />);
    expect(seen.at(-1)).toEqual(landscape('left'));
    // Measured during the first render: the first commit already has the insets, none with zeros.
    expect(seen).toEqual([landscape('left')]);
    expect(observer().observed.size).toBe(2);

    // The other landscape: same window size and same left+right, no resize or orientation event.
    insets = landscape('right');
    act(() => observer().fire());
    expect(seen.at(-1)).toEqual(landscape('right'));

    // Only the bottom inset changes, frames later.
    insets = { ...landscape('right'), bottom: 0 };
    act(() => observer().fire());
    expect(seen.at(-1)).toEqual({ ...landscape('right'), bottom: 0 });
    view.unmount();
  });

  it('does not commit again for the same values', () => {
    render(<Probe />);
    const commits = seen.length;
    act(() => { observer().fire(); observer().fire(); });
    expect(seen).toHaveLength(commits);
  });

  it('removes its probes and disconnects on unmount', () => {
    const view = render(<Probe />);
    expect(probes()).toHaveLength(2);
    view.unmount();
    expect(probes()).toHaveLength(0);
    expect(observer().disconnected).toBe(true);
  });
});

describe('useSafeInsets without ResizeObserver', () => {
  let frames: FrameRequestCallback[] = [];
  beforeEach(() => {
    vi.stubGlobal('ResizeObserver', undefined);
    frames = [];
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback));
    vi.stubGlobal('cancelAnimationFrame', () => undefined);
  });

  it('reads again on viewport and orientation events and one frame later, and stops on unmount', () => {
    const view = render(<Probe />);
    expect(seen.at(-1)).toEqual(landscape('left'));

    insets = landscape('right');
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(seen.at(-1)).toEqual(landscape('right'));

    // The orientation event arrives first; the new insets land before the next frame.
    act(() => { window.dispatchEvent(new Event('orientationchange')); });
    insets = landscape('left');
    act(() => { frames.splice(0).forEach((frame) => frame(0)); });
    expect(seen.at(-1)).toEqual(landscape('left'));

    view.unmount();
    expect(probes()).toHaveLength(0);
    const renders = seen.length;
    insets = landscape('right');
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(seen).toHaveLength(renders);
  });
});
