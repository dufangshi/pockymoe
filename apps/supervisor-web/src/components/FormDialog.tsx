import { useRef, type ReactNode } from 'react';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from '@pockymoe/thread-ui';
import { useSheetViewport } from '../lib/useSheetViewport';

const fromTour = (target: EventTarget | null) => target instanceof Element && Boolean(target.closest('#pockymoe-tour-root'));

export function FormDialog({
  title,
  description,
  children,
  onClose,
  busy = false,
  meta,
  className,
  focusCancel = false,
  onRestoreFocus,
  secondary = false,
  fullScreenOnPhone = false,
  tourHost = false,
  stacked = false,
  prompt = false,
  testId,
}: {
  title: string;
  description?: string;
  /** Small inline details shown beside the title. */
  meta?: ReactNode;
  className?: string;
  /** Destructive confirmation forms start on their explicit Cancel control. */
  focusCancel?: boolean;
  onRestoreFocus?: () => void;
  /** A thread window: bottom sheet on phones, centered dialog on desktop. */
  secondary?: boolean;
  /** Fill the full visual viewport on phones instead of leaving a top sheet gap. */
  fullScreenOnPhone?: boolean;
  /** The onboarding tour points at controls in this window and stays shown over it. */
  tourHost?: boolean;
  /** Opened from another form window: drawn, and dimmed, above it. */
  stacked?: boolean;
  /**
   * An action already running waits for this window (re-verification, grant
   * review): it goes in the prompt layer, above every other window, including
   * a busy confirmation that started the action (docs/ui-principles.md §4).
   */
  prompt?: boolean;
  testId?: string;
  children: ReactNode;
  onClose: () => void;
  busy?: boolean;
}) {
  const content = useRef<HTMLDivElement>(null);
  const sheet = useSheetViewport(secondary);
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <DialogContent
        ref={content}
        prompt={prompt}
        onCloseAutoFocus={onRestoreFocus ? event => { event.preventDefault(); onRestoreFocus(); } : undefined}
        onOpenAutoFocus={event => {
          if (focusCancel) { event.preventDefault(); content.current?.querySelector<HTMLButtonElement>('[data-dialog-cancel]')?.focus(); }
        }}
        className={`host-dialog ${secondary ? 'host-secondary-window' : ''} ${className ?? ''} ${stacked ? '!z-[140]' : '!z-[130]'} ${fullScreenOnPhone ? 'max-sm:!h-[var(--sheet-height,100dvh)] max-sm:!max-h-[var(--sheet-height,100dvh)] sm:!max-h-[calc(var(--sheet-height,100dvh)-2rem)]' : '!max-h-[calc(var(--sheet-height,100dvh)-2rem)]'} !overflow-y-auto !overscroll-contain`}
        {...(sheet ? { style: sheet } : {})}
        overlayClassName={`${stacked ? '!z-[139]' : '!z-[129]'} ${secondary ? 'host-secondary-window-overlay' : ''}`}
        {...(!description ? { 'aria-describedby': undefined } : {})}
        {...(tourHost ? { 'data-tour-host': '' } : {})}
        {...(testId ? { 'data-testid': testId } : {})}
        onPointerDownOutside={(event) => {
          if (busy || fromTour(event.target)) event.preventDefault();
        }}
        // The tour's card explains this window; using it does not close the window.
        onFocusOutside={(event) => { if (fromTour(event.target)) event.preventDefault(); }}
        onEscapeKeyDown={(event) => {
          // A terminal in the window owns its keys (ui-principles §19): Esc
          // goes to the program running there, or closes its find bar, not the window.
          if (busy || (event.target instanceof Element && event.target.closest('.xterm, .terminal-find'))) event.preventDefault();
        }}
      >
        <DialogHeader className={meta ? 'text-left' : undefined}>
          {meta ? (
            <div className="form-dialog-title-row">
              <DialogTitle>{title}</DialogTitle>
              {meta}
            </div>
          ) : (
            <DialogTitle>{title}</DialogTitle>
          )}
          {description && <DialogDescription>{description}</DialogDescription>}
        </DialogHeader>
        {secondary ? <div className="host-secondary-window-body">{children}</div> : children}
      </DialogContent>
    </Dialog>
  );
}
