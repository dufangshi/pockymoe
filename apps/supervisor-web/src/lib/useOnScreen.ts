import { useEffect, useState, type RefObject } from 'react';

/**
 * Whether an element shows any of itself: inside the viewport and not clipped
 * away (a card scrolled off, a collapsed sidebar, which clips its content to
 * nothing and hides it). Where IntersectionObserver is missing it counts as
 * shown; otherwise it is not shown until the first observation.
 */
export function useOnScreen(ref: RefObject<Element | null>) {
  const [shown, setShown] = useState(() => typeof IntersectionObserver === 'undefined');
  useEffect(() => {
    const element = ref.current;
    if (!element || typeof IntersectionObserver === 'undefined') {
      setShown(true);
      return;
    }
    const observer = new IntersectionObserver(entries => {
      const entry = entries.at(-1);
      if (!entry) return;
      setShown(entry.isIntersecting && entry.intersectionRatio > 0
        && (element.checkVisibility?.({ visibilityProperty: true }) ?? true));
    }, { threshold: [0, 0.01] });
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return shown;
}
