import { translate } from '@pockymoe/thread-ui/i18n';
import type { HarnessResourceSettingsDto, WorkspaceSettingsDto } from '@pockymoe/shared';
import {
  ApiError,
  fetchContextInspectionSettings,
  fetchHarnessResourceSettings,
  fetchWorkspaceSettings,
  request,
} from './api';
import { prefetchDeviceResource } from './useDeviceResource';

export function deviceApiRoot(deviceId: string | null | undefined): string {
  return deviceId ? `relay/devices/${encodeURIComponent(deviceId)}/api` : 'api';
}

const isMissingRoute = (caught: unknown) =>
  caught instanceof SyntaxError || (caught instanceof ApiError && caught.statusCode === 404);

/**
 * Shared fetcher for `management/supervisor`, including the legacy `/version`
 * fallback for older Supervisors. Used by RuntimeManagement and background prefetch.
 */
export async function fetchSupervisorManagement<T extends { observedAt?: number }>(
  deviceId: string | null | undefined,
): Promise<T> {
  const apiRoot = deviceApiRoot(deviceId);
  try {
    const status = await request<T>(`${apiRoot}/management/supervisor`, { cache: 'no-store' });
    return { ...status, observedAt: performance.now() };
  } catch (caught) {
    // Older devices may serve their SPA fallback for an unknown management route.
    if (!isMissingRoute(caught)) throw caught;
    const current = await request<{ version: string }>(`${apiRoot}/version`);
    return {
      runningVersion: current.version,
      canUpdate: false,
      reason: translate('devices.upgradeThisDeviceTo01217'),
      observedAt: performance.now(),
    } as unknown as T;
  }
}

/**
 * Shared fetcher for `management/harnesses`. Used by RuntimeManagement,
 * UpstreamsSettings and background prefetch so every caller shares one read.
 */
export async function fetchHarnessesManagement<T>(
  deviceId: string | null | undefined,
): Promise<T[]> {
  const apiRoot = deviceApiRoot(deviceId);
  try {
    const list = await request<T[]>(`${apiRoot}/management/harnesses`, { cache: 'no-store' });
    return Array.isArray(list) ? list : [];
  } catch (caught) {
    if (!isMissingRoute(caught)) throw caught;
    return [];
  }
}

/**
 * Low-priority background prefetch for cheap, side-effect-free device settings
 * resources when the device settings window opens or a device page's Settings
 * tab is shown. Runs only while the device is online; fresh or in-flight keys
 * are skipped/joined automatically by `prefetchDeviceResource`.
 *
 * Intentionally excluded (side effects, external probes, subprocesses or larger
 * paginated reads):
 * - `management/connections` (migrates/announces and queries relay peer directory)
 * - `environments` (reconciles external Dokploy/Docker connections)
 * - `management/vscode-tunnel` (spawns `code tunnel user show` when stopped)
 * - `storage/overview-and-settings` (paginated thread storage table across 2 calls)
 * - `mcp/clients` + `workspaces/labels` (two calls for an infrequent tab)
 */
export function prefetchDeviceSettings(
  deviceId: string | null | undefined,
  options: { online: boolean },
): () => void {
  if (!options.online) return () => {};
  const targetId = deviceId ?? null;
  let cancelled = false;
  const run = () => {
    if (cancelled) return;
    const apiRoot = deviceApiRoot(targetId);
    prefetchDeviceResource(targetId, 'management/harnesses', () => fetchHarnessesManagement(targetId));
    prefetchDeviceResource(targetId, 'management/supervisor', () => fetchSupervisorManagement(targetId));
    prefetchDeviceResource<WorkspaceSettingsDto>(
      targetId,
      'config/workspace-settings',
      () => fetchWorkspaceSettings(targetId ?? undefined),
    );
    prefetchDeviceResource<HarnessResourceSettingsDto>(
      targetId,
      'harness-resources/settings',
      () => fetchHarnessResourceSettings(targetId ?? undefined),
    );
    prefetchDeviceResource<{ enabled: boolean }>(
      targetId,
      'context-inspection/settings',
      () => fetchContextInspectionSettings(targetId),
    );
    prefetchDeviceResource(
      targetId,
      'source-control/settings',
      () => request(`${apiRoot}/source-control/settings`),
    );
  };

  if (typeof window !== 'undefined' && typeof window.requestIdleCallback === 'function') {
    const handle = window.requestIdleCallback(run, { timeout: 150 });
    return () => {
      cancelled = true;
      window.cancelIdleCallback(handle);
    };
  }
  const timer = globalThis.setTimeout(run, 0);
  return () => {
    cancelled = true;
    globalThis.clearTimeout(timer);
  };
}
