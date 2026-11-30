import { translate } from '@pockymoe/thread-ui/i18n';
import { useCallback, useMemo, useState } from 'react';
import {
  connectionErrorMessage,
  connectionsApi,
  syncConnection,
  type ConnectionCatalog,
  type ConnectionSource,
  type ConnectionSummary,
} from './connections';
import { useDeviceResource } from './useDeviceResource';

function deviceKeyFromApiRoot(apiRoot: string): string | null {
  const match = /^relay\/devices\/([^/]+)\/api$/.exec(apiRoot);
  return match ? decodeURIComponent(match[1]!) : null;
}

/** Loads the account catalog for one device and keeps per-row sync state. */
export function useConnectionCatalog(apiRoot: string) {
  const api = useMemo(() => connectionsApi(apiRoot), [apiRoot]);
  const deviceKey = deviceKeyFromApiRoot(apiRoot);
  const resource = useDeviceResource<ConnectionCatalog>(
    deviceKey,
    'management/connections',
    () => api.list(),
  );
  const catalog = resource.data ?? null;
  const loading = resource.loading;
  const refreshing = resource.refreshing;
  const error = resource.error
    ? connectionErrorMessage(resource.error, translate('settings.connLoadFailed'))
    : '';
  const [syncing, setSyncing] = useState<string | null>(null);
  const [syncErrors, setSyncErrors] = useState<Record<string, string>>({});

  const { reload: reloadResource } = resource;
  const reload = useCallback(async () => {
    const value = await reloadResource();
    return value ?? null;
  }, [reloadResource]);

  /** Credentials land on this device only; the caller decides what to do next. */
  const sync = useCallback(
    async (connection: ConnectionSummary, source: ConnectionSource) => {
      const deviceId = catalog?.deviceId;
      if (!deviceId) return null;
      setSyncing(connection.id);
      setSyncErrors(({ [connection.id]: _, ...rest }) => rest);
      try {
        const result = await syncConnection(
          apiRoot,
          connection,
          source,
          deviceId,
        );
        await reload();
        return result;
      } catch (e) {
        setSyncErrors((current) => ({
          ...current,
          [connection.id]: connectionErrorMessage(
            e,
            translate('settings.connSyncFailed'),
          ),
        }));
        return null;
      } finally {
        setSyncing(null);
      }
    },
    [apiRoot, catalog?.deviceId, reload],
  );

  return {
    api,
    catalog,
    loading,
    refreshing,
    error,
    reload,
    sync,
    syncing,
    syncErrors,
    /** Updates one row immediately after a save, before the reload lands. */
    upsert: (connection: ConnectionSummary) =>
      resource.set((current) =>
        current
          ? {
              ...current,
              connections: current.connections.some(
                (c) => c.id === connection.id,
              )
                ? current.connections.map((c) =>
                    c.id === connection.id ? { ...c, ...connection } : c,
                  )
                : [...current.connections, connection],
            }
          : (current as unknown as ConnectionCatalog),
      ),
  };
}

/** One device's catalog, shared by the Connections list and harness usage. */
export type ConnectionCatalogStore = ReturnType<typeof useConnectionCatalog>;
