import { useEffect, useState } from 'react';
import { request } from './api';
import { invalidateDeviceResource } from './useDeviceResource';

/** The owner's VS Code Remote Tunnel on one device (docs/vscode.md). */
export type VsCodeTunnelState = 'notInstalled' | 'signedOut' | 'stopped' | 'starting' | 'running' | 'error';

export interface VsCodeTunnelStatus {
  supported: boolean;
  platform: string | null;
  licenseUrl: string;
  privacyUrl: string;
  licenseAcceptedAt: string | null;
  installed: { version: string; sha256: string; platform: string; sourceUrl: string; installedAt: string; path: string } | null;
  enabled: boolean;
  state: VsCodeTunnelState;
  signedIn: boolean | null;
  account: 'github' | 'microsoft' | null;
  name: string | null;
  url: string | null;
  error: string | null;
  log: string[];
  signInAvailable: boolean;
  cliDataDir: string;
  job: { state?: string; action?: string; error?: string; signedIn?: boolean } | null;
}

/** A device's API root: this Supervisor (`null`) or a relay device. */
function apiRoot(deviceId: string | null) {
  return deviceId ? `relay/devices/${encodeURIComponent(deviceId)}/api` : 'api';
}

export function vsCodeTunnelPath(deviceId: string | null) {
  return `${apiRoot(deviceId)}/management/vscode-tunnel`;
}

export function fetchVsCodeTunnel(deviceId: string | null) {
  return request<VsCodeTunnelStatus>(vsCodeTunnelPath(deviceId), { cache: 'no-store' });
}

export function vsCodeTunnelAction(deviceId: string | null, action: 'install' | 'start' | 'stop' | 'signOut' | 'uninstall', acceptLicense = false) {
  return request<VsCodeTunnelStatus | { state: 'running' }>(vsCodeTunnelPath(deviceId), {
    method: 'POST',
    body: JSON.stringify(action === 'install' ? { action, acceptLicense } : { action }),
  });
}

/**
 * `https://vscode.dev/tunnel/<name>/<folder>`: the folder is the device's
 * absolute path, each segment encoded. A Windows path keeps its drive
 * (`C:\work` becomes `/C:/work`).
 */
export function vsCodeTunnelUrl(name: string, folder: string) {
  const segments = folder.replace(/\\/g, '/').split('/').filter(Boolean)
    .map(segment => encodeURIComponent(segment).replace(/%3A/gi, ':'));
  return `https://vscode.dev/tunnel/${encodeURIComponent(name)}${segments.length ? `/${segments.join('/')}` : ''}`;
}

/** Open a vscode.dev address in a new tab: the destination goes straight to
 * the browser's (or native host's) new-window entry, never a blank window first. */
export function openVsCodeTunnel(url: string) {
  window.open(url, '_blank', 'noopener,noreferrer');
}

/** The tunnel name to open, or null: only for the device's owner, and only while it runs. */
export function vsCodeOpenName(status: Pick<VsCodeTunnelStatus, 'state' | 'name'> | null, owner: boolean) {
  return owner && status?.state === 'running' && status.name ? status.name : null;
}

// One reading per device for a short while: every thread page and the
// workspace list ask, and the answer rarely changes.
const cache = new Map<string, { at: number; value: Promise<VsCodeTunnelStatus | null> }>();
const CACHE_MS = 30_000;

/** Forget what was read, after Settings changed the tunnel. */
export function forgetVsCodeTunnel(deviceId: string | null) {
  cache.delete(deviceId ?? 'local');
  invalidateDeviceResource(deviceId, 'management/vscode-tunnel');
}

function cachedStatus(deviceId: string | null) {
  const key = deviceId ?? 'local';
  const hit = cache.get(key);
  if (hit && Date.now() - hit.at < CACHE_MS) return hit.value;
  // A recipient is refused (403), an older device knows no such route (404):
  // either way there is nothing to open.
  // Never lets a failure, even a synchronous one, reach the page that asked.
  const value = Promise.resolve().then(() => fetchVsCodeTunnel(deviceId)).catch((error: unknown) => {
    // Read the status by shape: pages that stub the API module still render.
    const status = (error as { statusCode?: unknown } | null)?.statusCode;
    if (typeof status === 'number' || error instanceof SyntaxError) return null;
    // A connection that failed is asked again next time.
    cache.delete(key);
    return null;
  });
  cache.set(key, { at: Date.now(), value });
  return value;
}

/**
 * The running tunnel's name for "Open in VS Code", or null. A share
 * recipient never asks: the action is the owner's alone, and the device
 * refuses everyone else anyway.
 */
export function useVsCodeTunnelName(deviceId: string | null, owner: boolean) {
  const [name, setName] = useState<string | null>(null);
  useEffect(() => {
    setName(null);
    if (!owner) return;
    let active = true;
    void cachedStatus(deviceId).then(status => { if (active) setName(vsCodeOpenName(status, owner)); });
    return () => { active = false; };
  }, [deviceId, owner]);
  return name;
}
