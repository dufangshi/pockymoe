import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { HorizontalScrollStrip } from './HorizontalScrollStrip';

function mockHorizontalMetrics(
  el: HTMLElement,
  metrics: { clientWidth: number; scrollWidth: number; scrollLeft?: number },
) {
  let currentLeft = metrics.scrollLeft ?? 0;
  Object.defineProperty(el, 'clientWidth', { configurable: true, get: () => metrics.clientWidth });
  Object.defineProperty(el, 'scrollWidth', { configurable: true, get: () => metrics.scrollWidth });
  Object.defineProperty(el, 'scrollLeft', {
    configurable: true,
    get: () => currentLeft,
    set: (v: number) => { currentLeft = v; },
  });
  el.scrollTo = ((opts?: ScrollToOptions | number) => {
    if (typeof opts === 'object' && opts && typeof opts.left === 'number') {
      currentLeft = opts.left;
    }
  }) as typeof el.scrollTo;
}

describe('HorizontalScrollStrip / useHorizontalWheelScroll', () => {
  it('scrolls horizontally with vertical wheel and passes wheel through at both ends', () => {
    setLocale('zh-CN');
    const { container } = render(
      <HorizontalScrollStrip size="card" ariaLabel="工作目录">
        <div>Card 1</div>
        <div>Card 2</div>
        <div>Card 3</div>
      </HorizontalScrollStrip>,
    );

    const strip = container.querySelector('.git-hscroll') as HTMLElement;
    const track = container.querySelector('.git-hscroll-track') as HTMLElement;
    mockHorizontalMetrics(track, { clientWidth: 300, scrollWidth: 700, scrollLeft: 0 });
    act(() => {
      fireEvent.scroll(track);
    });

    // At left end: fade-right + right arrow visible, left arrow hidden.
    expect(strip).not.toHaveAttribute('data-fade-left');
    expect(strip).toHaveAttribute('data-fade-right', 'true');
    expect(screen.queryByRole('button', { name: '向左滚动' })).toBeNull();
    expect(screen.getByRole('button', { name: '向右滚动' })).toBeInTheDocument();

    // Vertical wheel UP at left end must NOT be hijacked (defaultPrevented === false).
    const upAtStart = new WheelEvent('wheel', { deltaY: -80, cancelable: true });
    act(() => { track.dispatchEvent(upAtStart); });
    expect(upAtStart.defaultPrevented).toBe(false);
    expect(track.scrollLeft).toBe(0);

    // Vertical wheel DOWN while room remains scrolls horizontally and prevents vertical scroll.
    const downMid = new WheelEvent('wheel', { deltaY: 120, cancelable: true });
    act(() => { track.dispatchEvent(downMid); });
    expect(downMid.defaultPrevented).toBe(true);
    expect(track.scrollLeft).toBe(120);
    expect(strip).toHaveAttribute('data-fade-left', 'true');
    expect(strip).toHaveAttribute('data-fade-right', 'true');
    expect(screen.getByRole('button', { name: '向左滚动' })).toBeInTheDocument();

    // Scroll all the way to the right end (max = 400).
    const downToEnd = new WheelEvent('wheel', { deltaY: 500, cancelable: true });
    act(() => { track.dispatchEvent(downToEnd); });
    expect(downToEnd.defaultPrevented).toBe(true);
    expect(track.scrollLeft).toBe(400);
    expect(strip).not.toHaveAttribute('data-fade-right');

    // Vertical wheel DOWN at right end must pass through (defaultPrevented === false).
    const downAtEnd = new WheelEvent('wheel', { deltaY: 80, cancelable: true });
    act(() => { track.dispatchEvent(downAtEnd); });
    expect(downAtEnd.defaultPrevented).toBe(false);

    // Clicking the left arrow scrolls back toward the start.
    fireEvent.click(screen.getByRole('button', { name: '向左滚动' }));
    expect(track.scrollLeft).toBeLessThan(400);
  });

  it('does not hijack vertical wheel or show arrows when content does not overflow', () => {
    setLocale('en');
    const { container } = render(
      <HorizontalScrollStrip size="compact">
        <span>Tab 1</span>
      </HorizontalScrollStrip>,
    );
    const strip = container.querySelector('.git-hscroll') as HTMLElement;
    const track = container.querySelector('.git-hscroll-track') as HTMLElement;
    mockHorizontalMetrics(track, { clientWidth: 400, scrollWidth: 200, scrollLeft: 0 });
    act(() => { fireEvent.scroll(track); });

    expect(strip).not.toHaveAttribute('data-fade-left');
    expect(strip).not.toHaveAttribute('data-fade-right');
    expect(screen.queryByRole('button', { name: 'Scroll left' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Scroll right' })).toBeNull();

    const wheel = new WheelEvent('wheel', { deltaY: 100, cancelable: true });
    act(() => { track.dispatchEvent(wheel); });
    expect(wheel.defaultPrevented).toBe(false);
  });
});
