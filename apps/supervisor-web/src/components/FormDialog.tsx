import { useRef, type ReactNode } from 'react';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from '@pockymoe/thread-ui';
import { useSheetViewport } from '../lib/useSheetViewport';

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
        onCloseAutoFocus={onRestoreFocus ? event => { event.preventDefault(); onRestoreFocus(); } : undefined}
        onOpenAutoFocus={event => {
          if (focusCancel) { event.preventDefault(); content.current?.querySelector<HTMLButtonElement>('[data-dialog-cancel]')?.focus(); }
        }}
        className={`host-dialog ${secondary ? 'host-secondary-window' : ''} ${className ?? ''} !z-[130] ${fullScreenOnPhone ? 'max-sm:!h-[var(--sheet-height,100dvh)] max-sm:!max-h-[var(--sheet-height,100dvh)] sm:!max-h-[calc(var(--sheet-height,100dvh)-2rem)]' : '!max-h-[calc(var(--sheet-height,100dvh)-2rem)]'} !overflow-y-auto !overscroll-contain`}
        {...(sheet ? { style: sheet } : {})}
        overlayClassName={`!z-[129] ${secondary ? 'host-secondary-window-overlay' : ''}`}
        {...(!description ? { 'aria-describedby': undefined } : {})}
        onPointerDownOutside={(event) => {
          if (busy) event.preventDefault();
        }}
        onEscapeKeyDown={(event) => {
          // A terminal in the window owns its keys (ui-principles §19): Esc
          // goes to the program running there, not to the window.
          if (busy || (event.target instanceof Element && event.target.closest('.xterm'))) event.preventDefault();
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
