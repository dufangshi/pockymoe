import { getLocale, translate } from '@pockymoe/thread-ui/i18n';
import { threadFileLabel } from './threadFilesI18n';
import { request, ApiError } from './api';
import { getTransportStatus } from './relayTransport';

import { reusablePreviewLease, type PreviewLease } from './previewLease';
export type { PreviewLease } from './previewLease';

export type PreviewAccess = 'private' | 'password' | 'public';
export interface PortMapping {
  id: string; port: number; label: string; createdAt: string; threadId?: string; embed?: boolean;
  health?: 'online' | 'unreachable' | 'starting' | 'checking';
  checkedAt?: number | null;
  /** From here on absent before long-term mappings (docs/port-previews.md). */
  persistent?: boolean;
  source?: 'cli' | 'web' | 'panel' | null;
  forwarding?: 'online' | 'paused' | 'unreachable' | 'starting' | 'checking';
  paused?: { reason: PortPauseReason; since: number } | null;
  /** It can be used now: reachable, confirmed and read a moment ago. */
  active?: boolean;
  managed?: boolean;
  sharing?: {
    canShare: boolean; mode: PreviewAccess; url?: string;
    /** `null`: until it is revoked. */
    expiresAt?: number | null;
    /** Links can have any end or none. `false`: the Relay only knows eight hours;
        absent: the device does. */
    durable?: boolean;
  };
}
export type PortPauseReason = 'serviceStopped' | 'serviceChanged' | 'identityUnknown' | 'notConfirmed' | 'deviceChanged';
export interface PortMappingList { mappings: PortMapping[]; activeCount?: number | null }

/** What binding a paused mapping again would do; nothing changed yet. */
export interface PortRebindProposal {
  confirmationRequired: true;
  confirm: string;
  service: { port: number; unit?: string | null; processes: { pid: number; name?: string | null }[] };
  restores: { sharing: NonNullable<PortMapping['sharing']> };
}

/** The first Supervisor that reports `health` and `sharing` on its mappings. */
const SHARING_SINCE = [0, 14, 54] as const;

/** An older Supervisor leaves both fields out; with no mapping to look at, its version tells. */
export function lacksPortSharing(mappings: PortMapping[], appVersion: string | undefined): boolean {
  if (mappings.length) return mappings.some(mapping => !mapping.health || !mapping.sharing);
  const parts = /^v?(\d+)\.(\d+)\.(\d+)/.exec(appVersion ?? '')?.slice(1).map(Number);
  if (!parts) return false;
  const at = SHARING_SINCE.findIndex((value, index) => value !== parts[index]);
  return at >= 0 && parts[at]! < SHARING_SINCE[at]!;
}

export function privatePreviewUrl(base: string | undefined, id: string) {
  if (!base || !/^[a-f0-9]{32}$/.test(id)) return;
  try {
    const address = new URL(base);
    if (!['https:', 'http:'].includes(address.protocol) || address.username || address.password) return;
    const host = `p-${id}.${address.hostname}`;
    address.hostname = host;
    if (address.hostname === host) return `${address.origin}/`;
  } catch { return; }
}

export function fetchPortMappings(deviceId: string, signal?: AbortSignal) {
  return request<PortMappingList>(`relay/devices/${encodeURIComponent(deviceId)}/api/port-mappings`, signal ? { signal } : {});
}

export function loadPortMappings(deviceId: string, signal: AbortSignal) {
  return Promise.all([
    fetchPortMappings(deviceId, signal),
    request<{ available: boolean; baseUrl?: string }>('relay/port-mappings/config', { signal }),
  ]);
}

/** Device authorization precedes the relay's preview-host login handoff. */
export async function openDevicePortPreview(deviceId: string, mappingId: string, path: string, signal?: AbortSignal, providedLease?: PreviewLease) {
  const device = `relay/devices/${encodeURIComponent(deviceId)}`;
  let leaseId = providedLease?.leaseId;
  if (!reusablePreviewLease(providedLease)) {
    leaseId = undefined;
    try {
      const lease = await request<{ leaseId: string; expiresAt: number }>(`${device}/api/port-mappings/${encodeURIComponent(mappingId)}/lease`, { method: 'POST', ...(signal ? { signal } : {}) });
      if (!lease.leaseId || !Number.isSafeInteger(lease.expiresAt) || lease.expiresAt <= Date.now()) throw new Error(translate('devices.portMappingFailed'));
      leaseId = lease.leaseId;
    } catch (error) {
      const status = getTransportStatus(deviceId);
      if (error instanceof ApiError && error.statusCode === 401 && status?.paired === false) {
        throw new Error(threadFileLabel(getLocale())('Enable device protection and register this browser before opening a preview.'));
      }
      // Old unpaired Supervisors have no lease route. A protected device must
      // never fall back on a relay-generated 404 or other lease failure.
      if (!(error instanceof ApiError && error.statusCode === 404 && status?.paired === false && ['legacy', 'encrypted'].includes(status.state))) throw error;
    }
  }
  return request<{ url: string }>(`${device}/port-mappings/${encodeURIComponent(mappingId)}/open${leaseId ? `?lease=${encodeURIComponent(leaseId)}` : ''}`, {
    method: 'POST', ...(signal ? { signal } : {}), body: JSON.stringify({ path }),
  });
}
