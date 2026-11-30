import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { Info } from 'lucide-react';

/**
 * Quiet info mark for secondary notes (such as where pins are stored):
 * exposes the text in its tooltip and accessible description, and opens a
 * small bubble on click/tap so touch readers can read it too (ui-principles §8).
 */
export function ScheduleInfoMark({ text, label }: { text: string; label: string }) {
  const descId = useId();
  const bubbleId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const bubble = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [place, setPlace] = useState<CSSProperties>({ left: -9999, top: -9999 });

  const placeBubble = useCallback(() => {
    const button = trigger.current?.getBoundingClientRect();
    const box = bubble.current?.getBoundingClientRect();
    if (!button || !box) return;
    const width = Math.min(box.width, window.innerWidth - 16);
    const left = Math.max(8, Math.min(button.left + button.width / 2 - width / 2, window.innerWidth - width - 8));
    const below = button.bottom + 6 + box.height <= window.innerHeight - 8 || button.top - 6 - box.height < 8;
    setPlace({ left, top: below ? button.bottom + 6 : button.top - 6 - box.height });
  }, []);

  useLayoutEffect(() => {
    if (open) placeBubble();
  }, [open, text, placeBubble]);

  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!bubble.current?.contains(target) && !trigger.current?.contains(target)) setOpen(false);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.stopImmediatePropagation();
      event.preventDefault();
      setOpen(false);
      trigger.current?.focus();
    };
    const follow = () => {
      const button = trigger.current?.getBoundingClientRect();
      if (!button || button.bottom < 0 || button.top > window.innerHeight) setOpen(false);
      else placeBubble();
    };
    document.addEventListener('pointerdown', outside, true);
    window.addEventListener('keydown', key, true);
    window.addEventListener('resize', follow);
    window.addEventListener('scroll', follow, true);
    return () => {
      document.removeEventListener('pointerdown', outside, true);
      window.removeEventListener('keydown', key, true);
      window.removeEventListener('resize', follow);
      window.removeEventListener('scroll', follow, true);
    };
  }, [open, placeBubble]);

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className="schedule-info-mark"
        aria-label={label}
        aria-describedby={descId}
        aria-expanded={open}
        aria-controls={open ? bubbleId : undefined}
        title={text}
        onClick={() => setOpen(current => !current)}
      >
        <Info size={14} aria-hidden="true" />
      </button>
      <span id={descId} className="sr-only">{text}</span>
      {open ? createPortal(
        <div
          ref={bubble}
          id={bubbleId}
          role="dialog"
          aria-label={label}
          className="schedule-info-bubble"
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={place}
        >
          {text}
        </div>,
        document.body,
      ) : null}
    </>
  );
}
