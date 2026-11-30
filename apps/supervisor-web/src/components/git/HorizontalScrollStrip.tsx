import type { ReactNode } from 'react';
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { gitText as gt } from '../../lib/gitI18n';
import { useHorizontalWheelScroll } from './useHorizontalWheelScroll';

export interface HorizontalScrollStripProps {
  children: ReactNode;
  className?: string | undefined;
  trackClassName?: string | undefined;
  size?: 'compact' | 'card' | undefined;
  role?: string | undefined;
  ariaLabel?: string | undefined;
  /** Values whose change can alter content width (e.g. item count). */
  watchDeps?: readonly unknown[] | undefined;
}

/**
 * Shared horizontal scroll strip: vertical mouse wheel scrolls horizontally
 * without trapping scroll at ends, with theme-token fade edges and ‹ › arrows
 * whenever content overflows.
 */
export function HorizontalScrollStrip({
  children,
  className = '',
  trackClassName = '',
  size = 'compact',
  role,
  ariaLabel,
  watchDeps = [],
}: HorizontalScrollStripProps) {
  useI18n();
  const { scrollRef, canScrollLeft, canScrollRight, scrollByStep } =
    useHorizontalWheelScroll<HTMLDivElement>(watchDeps);

  return (
    <div
      className={`git-hscroll${size === 'card' ? ' is-card' : ' is-compact'}${className ? ` ${className}` : ''}`}
      data-fade-left={canScrollLeft || undefined}
      data-fade-right={canScrollRight || undefined}
    >
      {canScrollLeft && (
        <button
          type="button"
          className="git-hscroll-arrow is-left"
          tabIndex={-1}
          aria-label={gt('graphScrollLeft')}
          title={gt('graphScrollLeft')}
          onClick={event => {
            event.stopPropagation();
            scrollByStep(-1);
          }}
        >
          <ChevronLeft size={size === 'card' ? 15 : 13} aria-hidden="true" />
        </button>
      )}
      <div
        ref={scrollRef}
        className={`git-hscroll-track${trackClassName ? ` ${trackClassName}` : ''}`}
        role={role}
        aria-label={ariaLabel}
      >
        {children}
      </div>
      {canScrollRight && (
        <button
          type="button"
          className="git-hscroll-arrow is-right"
          tabIndex={-1}
          aria-label={gt('graphScrollRight')}
          title={gt('graphScrollRight')}
          onClick={event => {
            event.stopPropagation();
            scrollByStep(1);
          }}
        >
          <ChevronRight size={size === 'card' ? 15 : 13} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
