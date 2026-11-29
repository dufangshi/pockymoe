import { useCallback, useEffect, useRef, useState } from 'react';
import { ErrorMark, type WebPanelContribution } from '@pockymoe/thread-ui';
import { translate, useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { ApiError, openThreadWebPanel, type WebPanelOpening } from '../lib/api';
import { EmbeddedPreview } from './EmbeddedPreview';

/** Why the device would not open a panel, by its answer's code. */
const REASONS: Record<string, TranslationKey> = {
  panel_not_installed: 'workbench.webPanelNotInstalled',
  panel_installing: 'workbench.webPanelInstalling',
  panel_disabled: 'workbench.webPanelDisabled',
  panel_environment: 'workbench.webPanelEnvironment',
  panel_needs_relay: 'workbench.webPanelNeedsRelay',
};
/** Gateway answers that mean the service or its mapping went away: open again. */
const RESTART = new Set(['mapping-stopped', 'not-mapped', 'service-not-running']);
const RESTART_INTERVAL_MS = 30_000;

/**
 * A plugin's web panel in the thread dock: the device starts the service and
 * maps it for this owner, then the page shows it in an embedded preview. A
 * service that was stopped (idle, or the device restarted) is started again
 * when its frame reports so.
 */
export function WebPanelView({ deviceId, threadId, panel }: { deviceId: string; threadId: string; panel: WebPanelContribution }) {
  useI18n();
  const [opened, setOpened] = useState<WebPanelOpening | null>(null);
  const [failure, setFailure] = useState<{ reason: string | null; detail: string } | null>(null);
  const [attempt, setAttempt] = useState(0);
  const restarted = useRef(0);
  useEffect(() => {
    const controller = new AbortController();
    setFailure(null);
    openThreadWebPanel(threadId, panel.pluginId, panel.id, deviceId, controller.signal).then(next => {
      if (!controller.signal.aborted) setOpened(next);
    }).catch((cause: unknown) => {
      if (controller.signal.aborted) return;
      setOpened(null);
      const code = cause instanceof ApiError ? cause.payload.code : undefined;
      setFailure({ reason: code && REASONS[code] ? code : null, detail: cause instanceof Error ? cause.message : String(cause) });
    });
    return () => controller.abort();
  }, [deviceId, threadId, panel.pluginId, panel.id, attempt]);
  const onGatewayCode = useCallback((code: string) => {
    if (!RESTART.has(code) || Date.now() - restarted.current < RESTART_INTERVAL_MS) return;
    restarted.current = Date.now();
    setAttempt(value => value + 1);
  }, []);
  const name = { panel: panel.label };
  if (opened) {
    return <EmbeddedPreview className="web-panel-view" deviceId={deviceId} mappingId={opened.mappingId} title={panel.label} path={opened.path}
      {...(opened.leaseId && opened.expiresAt ? { lease: { leaseId: opened.leaseId, expiresAt: opened.expiresAt } } : {})}
      onGatewayCode={onGatewayCode} />;
  }
  if (failure) {
    // One short line and the reason behind the mark (ui-principles §11).
    const reason = failure.reason ? REASONS[failure.reason]! : null;
    return <div className="web-panel-view web-panel-message" data-reason={failure.reason ?? 'error'}>
      <p className="flex items-center gap-1.5">{translate('workbench.webPanelUnavailable', name)}
        <ErrorMark kind="unavailable" message={reason ? translate(reason, name) : failure.detail} onRetry={() => setAttempt(value => value + 1)} />
      </p>
    </div>;
  }
  return <div className="web-panel-view web-panel-message"><p role="status">{translate('workbench.webPanelOpening', name)}</p></div>;
}
