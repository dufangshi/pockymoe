import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useState } from 'react';
import { harnessLabels } from './ConnectionModels';
import { useModelText } from '../lib/upstreamI18n';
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
export function UpstreamsSettings({
  deviceId: explicitDeviceId,
}: { deviceId?: string | null } = {}) {
  useI18n();
  const { deviceId, missing } = useSettingsDevice(explicitDeviceId);
  // The settings window asks for the device (SettingsDeviceBar); there is nothing to list yet.
  if (missing) return null;
  const apiRoot = deviceId
    ? `relay/devices/${encodeURIComponent(deviceId)}/api`
    : 'api';
  return (
    <DeviceUpstreams
      key={apiRoot}
      deviceId={deviceId ?? null}
      apiRoot={apiRoot}
    />
  );
}

/**
 * Connections first: they are saved, synced and edited without any harness. Using
 * them in a harness is a separate section below that reads the same catalog.
 */
function DeviceUpstreams({
  deviceId,
  apiRoot,
}: {
  deviceId: string | null;
  apiRoot: string;
}) {
  const store = useConnectionCatalog(apiRoot);
  const [focus, setFocus] = useState('');
  const text = useModelText();
  const harnessesRes = useDeviceResource<InventoryHarness[]>(
    deviceId,
    'management/harnesses',
    async () => {
      const inventory = await request<InventoryHarness[]>(
        `${apiRoot}/management/harnesses`,
        {
          cache: 'no-store',
        },
      );
      return Array.isArray(inventory) ? inventory : [];
    },
  );
  const harnesses = harnessesRes.data ?? [];
  const error = harnessesRes.error
    ? translate('settings.upstreamsInventoryError')
    : '';
  return (
    <section
      className="min-w-0 space-y-6 py-1"
      aria-label={translate('settings.upstreamsTab')}
    >
      {store.catalog?.modelPoliciesSupported && (
        <div className="flex flex-wrap gap-1 rounded-xl border border-[var(--theme-border)] bg-[var(--theme-panel)] p-1">
          {Object.entries({
            '': text('allConnections'),
            ...harnessLabels,
          }).map(([key, name]) => (
            <button
              type="button"
              key={key}
              aria-pressed={key === focus}
              onClick={() => setFocus(key)}
              className={`flex-1 whitespace-nowrap rounded-lg px-2 text-xs font-medium min-h-10 sm:min-h-9 ${key === focus ? 'bg-[var(--theme-hover)] text-[var(--theme-accent-strong)]' : 'text-[var(--theme-fg-muted)]'}`}
            >
              {name}
            </button>
          ))}
        </div>
      )}
      <ConnectionCatalog
        focus={focus}
        apiRoot={apiRoot}
        store={store}
        harnessNames={Object.fromEntries(harnesses.map((h) => [h.id, h.name]))}
        onRefresh={() => {
          void store.reload();
          void harnessesRes.reload();
        }}
        onRemoved={() => void harnessesRes.reload()}
      />
      <HarnessConnections
        apiRoot={apiRoot}
        store={store}
        harnesses={harnesses.filter(
          (harness) => !focus || harness.id === focus,
        )}
        loading={harnessesRes.loading}
        error={error}
        onRetry={() => void harnessesRes.reload()}
      />
    </section>
  );
}
