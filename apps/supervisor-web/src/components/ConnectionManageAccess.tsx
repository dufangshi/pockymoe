import { ErrorMark } from '@pockymoe/thread-ui';
import { useId, useState } from 'react';
import { connectionErrorMessage } from '../lib/connections';
import type { ConnectionCatalogStore } from '../lib/useConnectionCatalog';
import { useModelText } from '../lib/upstreamI18n';

/**
 * Whether agents may change this device's connections, and the owner's other devices
 * sync them. Separate from calling one: that stays a per-connection choice.
 */
export function ConnectionManageAccess({
  store: { api, catalog, reload },
}: {
  store: ConnectionCatalogStore;
}) {
  const text = useModelText();
  const id = useId();
  const [next, setNext] = useState<boolean | null>(null);
  const [failed, setFailed] = useState<{ message: string; enabled: boolean } | null>(null);
  const saved = catalog?.agentManagement;
  // A Supervisor that cannot allow it has nothing to switch.
  if (saved === undefined) return null;
  async function change(enabled: boolean) {
    if (next !== null) return;
    setNext(enabled);
    setFailed(null);
    try {
      await api.setAgentManagement(enabled);
      await reload();
    } catch (e) {
      setFailed({
        message: connectionErrorMessage(e, text('manageAccessFailed')),
        enabled,
      });
    } finally {
      setNext(null);
    }
  }
  return (
    <div className="settings-card settings-card-rows mt-3">
      <div className="settings-row is-toggle">
        <div className="settings-row-copy">
          <label htmlFor={id} className="settings-row-label cursor-pointer">
            {text('manageAccess')}
          </label>
          <p id={`${id}-hint`} className="settings-row-desc">
            {text('manageAccessHint')}
          </p>
        </div>
        <span className="settings-row-control">
          {failed && (
            <ErrorMark
              message={failed.message}
              onRetry={() => void change(failed.enabled)}
            />
          )}
          <input
            id={id}
            type="checkbox"
            role="switch"
            aria-describedby={`${id}-hint`}
            aria-busy={next !== null || undefined}
            checked={next ?? saved}
            onChange={(event) => void change(event.target.checked)}
          />
        </span>
      </div>
    </div>
  );
}
