import { useEffect, useRef, useState } from 'react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { openDevicePortPreview, type PreviewLease } from '../lib/portPreview';

/** What the preview gateway's own pages tell an embedding page (`postMessage`). */
export const GATEWAY_MESSAGE = 'pockymoe-preview-gateway';
/** Gateway answers that opening the preview again resolves. */
const REOPEN = new Set(['sign-in-required', 'lease-required']);
/** A preview that keeps asking to be reopened is not reopened in a loop. */
const REOPEN_INTERVAL_MS = 30_000;

/**
 * The gateway code in a message, when it comes from this frame's current
 * preview origin; `null` for every other message.
 */
export function gatewayCode(event: MessageEvent, frame: Window | null | undefined, src: string | null): string | null {
  if (!frame || !src || event.source !== frame) return null;
  try { if (event.origin !== new URL(src).origin) return null; } catch { return null; }
  const data: unknown = event.data;
  if (!data || typeof data !== 'object') return null;
  const { type, code } = data as { type?: unknown; code?: unknown };
  return type === GATEWAY_MESSAGE && typeof code === 'string' ? code : null;
}

/**
 * A device port preview inside the page. The document-navigation sign-in
 * handoff only works for tabs, so this posts the CSRF-protected open request
 * and points the frame at the one-time launch address, which signs the frame
 * in. The gateway's explanation pages show in the frame; when one says the
 * frame has no session or its lease ended, the preview is opened again.
 *
 * The mapping must be embeddable (`embed`) when the application forbids
 * framing, and the Web and the preview base must be on the same site: browsers
 * do not keep the SameSite=Lax preview cookie in a cross-site frame.
 */
export function EmbeddedPreview({ deviceId, mappingId, title, path = '/', lease, className, onGatewayCode }: {
  deviceId: string;
  mappingId: string;
  /** The frame's accessible name. */
  title: string;
  /** Application path, with query, to open. */
  path?: string;
  /** A lease already held, such as a CLI link's; otherwise the device is asked. */
  lease?: PreviewLease;
  className?: string;
  /** Every gateway answer the frame reports, for answers its owner resolves
      (a panel whose service stopped is opened again by its host). */
  onGatewayCode?: (code: string) => void;
}) {
  useI18n();
  const frame = useRef<HTMLIFrameElement>(null);
  const supplied = useRef(lease);
  const reopened = useRef(0);
  const report = useRef(onGatewayCode);
  report.current = onGatewayCode;
  const [src, setSrc] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => { supplied.current = lease; }, [lease]);
  useEffect(() => {
    const controller = new AbortController();
    setError(null);
    openDevicePortPreview(deviceId, mappingId, path, controller.signal, supplied.current).then(({ url }) => {
      if (!controller.signal.aborted) setSrc(url);
    }).catch((cause: unknown) => {
      if (!controller.signal.aborted) { setSrc(null); setError(cause instanceof Error ? cause.message : String(cause)); }
    });
    return () => controller.abort();
  }, [deviceId, mappingId, path, attempt]);
  useEffect(() => {
    const listen = (event: MessageEvent) => {
      const code = gatewayCode(event, frame.current?.contentWindow, src);
      if (code) report.current?.(code);
      if (!code || !REOPEN.has(code) || Date.now() - reopened.current < REOPEN_INTERVAL_MS) return;
      reopened.current = Date.now();
      // The device no longer accepts that lease: ask for a new one.
      if (code === 'lease-required') supplied.current = undefined;
      setAttempt(value => value + 1);
    };
    window.addEventListener('message', listen);
    return () => window.removeEventListener('message', listen);
  }, [src]);
  return <div className={className} data-embedded-preview="">
    {src
      ? <iframe ref={frame} className="h-full w-full border-0" title={title} src={src} allow="clipboard-read; clipboard-write" referrerPolicy="no-referrer" />
      : error
        ? <p className="flex items-center gap-1.5 p-4 text-sm text-[var(--theme-fg-muted)]">{translate('devices.unavailable')}<ErrorMark message={error} onRetry={() => setAttempt(value => value + 1)} /></p>
        : <p className="p-4 text-sm text-[var(--theme-fg-muted)]" role="status">{translate('devices.opening')}</p>}
  </div>;
}
