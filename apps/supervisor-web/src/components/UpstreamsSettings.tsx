import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { request } from '../lib/api';
import { useSettingsDevice } from '../lib/settingsDevice';
import { useConnectionCatalog } from '../lib/useConnectionCatalog';
import { useDeviceResource } from '../lib/useDeviceResource';
import { ConnectionCatalog } from './ConnectionCatalog';
import {
  HarnessConnections,
  type InventoryHarness,
} from './HarnessConnections';

/** `deviceId` names the device (null: this Supervisor). Without it the panel follows
 *  the page's device or the one chosen in the settings window, never a remembered one. */
export function UpstreamsSettings({ deviceId: explicitDeviceId }: { deviceId?: string | null } = {}) {
  useI18n();
  const { deviceId, missing } = useSettingsDevice(explicitDeviceId);
  // The settings window asks for the device (SettingsDeviceBar); there is nothing to list yet.
  if (missing) return null;
  const apiRoot = deviceId
    ? `relay/devices/${encodeURIComponent(deviceId)}/api`
    : 'api';
  return <DeviceUpstreams key={apiRoot} deviceId={deviceId ?? null} apiRoot={apiRoot} />;
}

/**
 * Connections first: they are saved, synced and edited without any harness. Using
 * them in a harness is a separate section below that reads the same catalog.
 */
function DeviceUpstreams({ deviceId, apiRoot }: { deviceId: string | null; apiRoot: string }) {
  const store = useConnectionCatalog(apiRoot);
  const harnessesRes = useDeviceResource<InventoryHarness[]>(
    deviceId,
    'management/harnesses',
    async () => {
      const inventory = await request<InventoryHarness[]>(`${apiRoot}/management/harnesses`, {
        cache: 'no-store',
      });
      return Array.isArray(inventory) ? inventory : [];
    },
  );
  const harnesses = harnessesRes.data ?? [];
  const error = harnessesRes.error ? translate('settings.upstreamsInventoryError') : '';
  return (
    <section
      className="min-w-0 space-y-6 py-1"
      aria-label={translate('settings.upstreamsTab')}
    >
      <ConnectionCatalog
        apiRoot={apiRoot}
        store={store}
        harnessNames={Object.fromEntries(harnesses.map((h) => [h.id, h.name]))}
        onRefresh={() => {
          void store.reload();
          void harnessesRes.reload();
        }}
      />
      <HarnessConnections
        apiRoot={apiRoot}
        store={store}
        harnesses={harnesses}
        loading={harnessesRes.loading}
        error={error}
        onRetry={() => void harnessesRes.reload()}
      />
    </section>
  );
}
