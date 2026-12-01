import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowLeft, ExternalLink, RotateCw, X } from 'lucide-react';
import { Dialog, DialogContent, DialogTitle, ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useSheetViewport } from '../lib/useSheetViewport';
import type { DshConsoleTarget } from './DshHarnessPanel';
import { EmbeddedPreview } from './EmbeddedPreview';
import './dsh-console.css';

/** Gateway answers that mean the DSH process or its preview mapping ended: reopen. */
const RESTART = new Set(['mapping-stopped', 'not-mapped', 'service-not-running']);
const RESTART_INTERVAL_MS = 30_000;

export function localDshConsoleUrl(target: DshConsoleTarget): string {
  const host = window.location.hostname;
  if (!['localhost', '127.0.0.1', '[::1]'].includes(host)) {
    throw new Error(translate('settings.dshConsoleLoopbackOnly'));
  }
  const normalizedHost = host === '[::1]' ? '127.0.0.1' : host;
  const path = target.path?.startsWith('/') ? target.path : '/';
  return `http://${normalizedHost}:${target.port}${path}`;
}

export interface DshConsoleEmbedProps {
  /** Fetches (and starts if needed) the DSH console loopback port and Relay mapping. */
  openConsole: () => Promise<DshConsoleTarget>;
  /** Relay device id when viewing a remote device; null/undefined/'local' for local Supervisor. */
  deviceId?: string | null | undefined;
  /** Accessible iframe title. */
  title?: string | undefined;
  /** Optional external URL resolver for "Open in new tab". */
  resolveExternalUrl?: ((target: DshConsoleTarget) => Promise<string>) | undefined;
  /** Increment to force a fresh open/reload from a parent dock header. */
  reloadToken?: number | undefined;
  /** Show the built-in toolbar (title, reload, optional open-in-tab, optional close). */
  showToolbar?: boolean | undefined;
  /** Render phone-friendly Back label on the close control. */
  phoneSheet?: boolean | undefined;
  onClose?: (() => void) | undefined;
}

/**
 * Embeds DSH's own Web console inside Pockymoe.
 * - Relay mode: reuses `EmbeddedPreview` with an owner-only `embed: true` mapping.
 * - Local mode: frames the device-side loopback proxy directly.
 * DSH's session cookie stays strictly device-side inside the bridge proxy.
 */
export function DshConsoleEmbed({
  openConsole,
  deviceId,
  title,
  resolveExternalUrl,
  reloadToken = 0,
  showToolbar = false,
  phoneSheet = false,
  onClose,
}: DshConsoleEmbedProps) {
  useI18n();
  const [target, setTarget] = useState<DshConsoleTarget | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [frameKey, setFrameKey] = useState(0);
  const restarted = useRef(0);
  const openRef = useRef(openConsole);
  openRef.current = openConsole;

  useEffect(() => {
    let cancelled = false;
    setError(null);
    setTarget(null);
    openRef
      .current()
      .then((next) => {
        if (!cancelled) setTarget(next);
      })
      .catch((cause: unknown) => {
        if (!cancelled) {
          setTarget(null);
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [deviceId, attempt, reloadToken]);

  const onGatewayCode = useCallback((code: string) => {
    if (!RESTART.has(code) || Date.now() - restarted.current < RESTART_INTERVAL_MS) return;
    restarted.current = Date.now();
    setAttempt((value) => value + 1);
  }, []);

  const handleReload = () => {
    setFrameKey((value) => value + 1);
    setAttempt((value) => value + 1);
  };

  const handleOpenExternal = () => {
    if (!target || !resolveExternalUrl) return;
    const tab = window.open('about:blank', '_blank');
    if (!tab) {
      setError(translate('devices.allowPopupsForThisSiteThenTry'));
      return;
    }
    tab.opener = null;
    void resolveExternalUrl(target)
      .then((url) => tab.location.replace(url))
      .catch((cause: unknown) => {
        tab.close();
        setError(cause instanceof Error ? cause.message : String(cause));
      });
  };

  const label = title ?? translate('settings.dshConsoleTitle');
  const isRelay = Boolean(deviceId && deviceId !== 'local');

  let localSrc: string | null = null;
  let localError: string | null = null;
  if (target && !isRelay) {
    try {
      localSrc = localDshConsoleUrl(target);
    } catch (cause: unknown) {
      localError = cause instanceof Error ? cause.message : String(cause);
    }
  }

  const displayError = error ?? localError;

  return (
    <div className="dsh-console-frame" data-testid="dsh-console-embed">
      {showToolbar && (
        <header className="dsh-console-toolbar">
          {onClose && phoneSheet && (
            <button
              type="button"
              className="dsh-console-icon-btn"
              aria-label={translate('settings.dshConsoleClose')}
              onClick={onClose}
            >
              <ArrowLeft size={16} aria-hidden="true" />
            </button>
          )}
          <span className="dsh-console-toolbar-title">{label}</span>
          <div className="dsh-console-toolbar-actions">
            <button
              type="button"
              className="dsh-console-icon-btn"
              aria-label={translate('settings.dshConsoleReload')}
              title={translate('settings.dshConsoleReload')}
              onClick={handleReload}
            >
              <RotateCw size={14} aria-hidden="true" />
            </button>
            {target && resolveExternalUrl && (
              <button
                type="button"
                className="dsh-console-icon-btn"
                aria-label={translate('settings.dshConsoleOpenNewTab')}
                title={translate('settings.dshConsoleOpenNewTab')}
                onClick={handleOpenExternal}
              >
                <ExternalLink size={14} aria-hidden="true" />
              </button>
            )}
            {onClose && !phoneSheet && (
              <button
                type="button"
                className="dsh-console-icon-btn"
                aria-label={translate('settings.dshConsoleClose')}
                title={translate('settings.dshConsoleClose')}
                onClick={onClose}
              >
                <X size={15} aria-hidden="true" />
              </button>
            )}
          </div>
        </header>
      )}
      <div className="dsh-console-body">
        {displayError ? (
          <div className="dsh-console-message">
            <span>{translate('settings.dshConsoleUnavailable')}</span>
            <ErrorMark
              kind="unavailable"
              message={displayError}
              onRetry={handleReload}
            />
          </div>
        ) : !target ? (
          <div className="dsh-console-message">
            <p role="status">{translate('settings.dshConsoleOpening')}</p>
          </div>
        ) : isRelay && target.mappingId && deviceId ? (
          <EmbeddedPreview
            key={`${target.mappingId}:${frameKey}`}
            className="web-panel-view"
            deviceId={deviceId}
            mappingId={target.mappingId}
            title={label}
            path={target.path || '/'}
            {...(target.leaseId && target.expiresAt
              ? { lease: { leaseId: target.leaseId, expiresAt: target.expiresAt } }
              : {})}
            onGatewayCode={onGatewayCode}
          />
        ) : localSrc ? (
          <iframe
            key={`${localSrc}:${frameKey}`}
            title={label}
            src={localSrc}
            allow="clipboard-read; clipboard-write"
            referrerPolicy="no-referrer"
          />
        ) : (
          <div className="dsh-console-message">
            <span>{translate('settings.dshConsoleUnavailable')}</span>
            <ErrorMark
              kind="unavailable"
              message={
                isRelay
                  ? translate('workbench.webPanelNeedsRelay', { panel: label })
                  : translate('settings.dshConsoleLoopbackOnly')
              }
              onRetry={handleReload}
            />
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * Modal (desktop) / full-screen sheet (phone <640px) hosting `DshConsoleEmbed`,
 * used by Settings -> Harnesses -> DeepSeek Harness and `/harness` when no host
 * dock handles it. Reuses the shared Radix `Dialog` so it stacks cleanly over
 * Settings without dismissing the parent window.
 */
export function DshConsoleSheet({
  open,
  onClose,
  openConsole,
  deviceId,
  title,
  resolveExternalUrl,
}: {
  open: boolean;
  onClose: () => void;
  openConsole: () => Promise<DshConsoleTarget>;
  deviceId?: string | null | undefined;
  title?: string | undefined;
  resolveExternalUrl?: ((target: DshConsoleTarget) => Promise<string>) | undefined;
}) {
  useI18n();
  const [isPhone, setIsPhone] = useState(
    () => typeof window !== 'undefined' && window.innerWidth < 640,
  );
  const sheet = useSheetViewport(open);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onResize = () => setIsPhone(window.innerWidth < 640);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  if (!open) return null;

  const label = title ?? translate('settings.dshConsoleTitle');
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <DialogContent
        showCloseButton={false}
        aria-describedby={undefined}
        overlayClassName="dsh-console-sheet-overlay !z-[159]"
        className="dsh-console-sheet !z-[160] !flex !max-w-none !flex-col !gap-0 !p-0"
        {...(sheet ? { style: sheet } : {})}
        data-testid="dsh-console-sheet"
      >
        <DialogTitle className="sr-only">{label}</DialogTitle>
        <DshConsoleEmbed
          openConsole={openConsole}
          deviceId={deviceId}
          title={label}
          resolveExternalUrl={resolveExternalUrl}
          showToolbar
          phoneSheet={isPhone}
          onClose={onClose}
        />
      </DialogContent>
    </Dialog>
  );
}
