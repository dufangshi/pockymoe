import { request } from './api';

export interface DevicePresence {
  connected: boolean;
  /** The relay asked the device for this answer (absent from older relays). */
  probed?: boolean;
}

/**
 * Whether a device is online, as the relay sees its tunnel: cached, so reading
 * it never reaches the device. `probe` is for a device the reader just went to
 * (selected, opened, refreshed): the relay then asks the device once, shares that
 * check with other askers and runs at most one per device every 10 seconds.
 * `query` carries a share's `threadId`/`workspaceId` for a guest.
 */
export function fetchDevicePresence(
  deviceId: string,
  options: { probe?: boolean; signal?: AbortSignal; query?: URLSearchParams } = {},
) {
  const query = new URLSearchParams(options.query);
  if (options.probe) query.set('probe', '1');
  const search = query.toString();
  return request<DevicePresence>(
    `relay/devices/${encodeURIComponent(deviceId)}/presence${search ? `?${search}` : ''}`,
    { cache: 'no-store', ...(options.signal ? { signal: options.signal } : {}) },
  );
}
