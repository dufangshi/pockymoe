import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import type { HostCapabilitiesDto, HostScopeDto, RuntimeConfigDto } from '@pockymoe/shared';
import { translate } from '@pockymoe/thread-ui/i18n';
import { ErrorMark } from '@pockymoe/thread-ui';
import { fetchRuntimeConfig, relayModeActive } from './api';
import { isTourDevice } from './tourSandbox/tourDevice';
import { DEFAULT_STALE_TIME_MS, fetchDeviceResource, readDeviceResourceCache } from './useDeviceResource';

const standalone: HostCapabilitiesDto = {
  relay: true, accountBinding: true, devicePeer: true, previews: true,
};
const HostScopeContext = createContext<HostScopeDto | null>(null);
export const useHostScope = () => useContext(HostScopeContext);

const HostCapabilitiesContext = createContext(standalone);
export const useHostCapabilities = () => useContext(HostCapabilitiesContext);

/** Fetch after the existing access gate; old Supervisors retain their entry points. */
type HostSnapshot = { scope: string; capabilities: HostCapabilitiesDto; hostScope: HostScopeDto | null };

function toSnapshot(scope: string, config: RuntimeConfigDto): HostSnapshot {
  return {
    scope,
    capabilities: config.hostCapabilities ?? standalone,
    hostScope: config.hostScope ?? null,
  };
}

/**
 * Shared cached/deduplicated `config/runtime` reader. Concurrent callers
 * (including StrictMode double-effects, remounted capability providers, and
 * WorkspacesPage) join the in-flight request or reuse a fresh reading instead
 * of firing a duplicate device round trip.
 */
export function fetchCachedRuntimeConfig(
  deviceId?: string,
  options: { force?: boolean; staleTimeMs?: number } = {},
) {
  return fetchDeviceResource<RuntimeConfigDto>(
    deviceId ?? null,
    'config/runtime',
    () => fetchRuntimeConfig(deviceId),
    // Relay devices cache across mounts for DEFAULT_STALE_TIME_MS to avoid
    // slow repeat round trips; a local host still deduplicates in-flight reads
    // (e.g. StrictMode double-effects) but re-reads scope on a fresh mount.
    { ...options, staleTimeMs: options.staleTimeMs ?? (deviceId ? DEFAULT_STALE_TIME_MS : 0) },
  );
}

export function HostCapabilitiesProvider({ scope, children }: { scope: string; children: ReactNode }) {
  const [snapshot, setSnapshot] = useState<HostSnapshot | null>(null);
  // What each device answered in this visit, shown at once when it is opened again.
  const known = useRef(new Map<string, HostSnapshot>());
  // Track which retry attempt has already triggered a forced refresh so StrictMode's
  // second effect pass joins the in-flight retry instead of sending two requests.
  const forcedAttemptRef = useRef(0);
  // Why the scope could not be read; null while it has not failed.
  const [failed, setFailed] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const relay = relayModeActive();
  // Relay pages outside a device describe no Supervisor; the relay's
  // compatibility route would answer for an arbitrary (often protected) device.
  const relayPage = relay && scope === 'local';
  const targetDevice = relay ? scope : undefined;
  const cachedConfig = !relayPage && targetDevice
    ? readDeviceResourceCache<RuntimeConfigDto>(targetDevice, 'config/runtime')
    : undefined;
  useEffect(() => {
    if (relayPage) return;
    setFailed(null);
    let active = true;
    const force = attempt > forcedAttemptRef.current;
    if (force) forcedAttemptRef.current = attempt;
    const settle = (next: HostSnapshot) => { known.current.set(next.scope, next); setSnapshot(next); };
    void fetchCachedRuntimeConfig(targetDevice, { force }).then(config => {
      if (active) settle(toSnapshot(scope, config));
    }).catch((cause: unknown) => {
      if (!active) return;
      // A relay device that is offline or older keeps its usual pages; only a
      // local host must state its scope before routes mount.
      if (relay) settle({ scope, capabilities: standalone, hostScope: null });
      else setFailed(cause instanceof Error && cause.message ? cause.message : translate('workbench.statusUnavailable'));
    });
    return () => { active = false; };
  }, [scope, attempt, relay, relayPage, targetDevice]);
  // The same providers as on a device's pages, so moving between them keeps the app mounted.
  if (relayPage) return <HostScopeContext.Provider value={null}><HostCapabilitiesContext.Provider value={standalone}>{children}</HostCapabilitiesContext.Provider></HostScopeContext.Provider>;
  // Wait for scope discovery before mounting routes or unrestricted controls.
  // Nothing else can show: a short label, the reason behind a mark, and a visible Retry.
  // On the relay, devices default to standalone capabilities until their runtime
  // config answers so opening a thread on a slow link commits within the 200ms bound
  // and moving between devices never unmounts the app.
  // The tour's sample device is answered in the page; it keeps the app mounted too.
  const cachedSnapshot = cachedConfig ? toSnapshot(scope, cachedConfig) : null;
  const shown = snapshot?.scope === scope
    ? snapshot
    : known.current.get(scope) ?? cachedSnapshot ?? (relay ? (snapshot ?? { scope, capabilities: standalone, hostScope: null }) : isTourDevice(scope) ? snapshot : null);
  if (!shown) return failed !== null
    ? <p className="flex items-center gap-2">{translate('workbench.statusUnavailable')}<ErrorMark message={failed} /><button onClick={() => setAttempt(value => value + 1)}>{translate('files.retry')}</button></p>
    : null;
  return <HostScopeContext.Provider value={shown.hostScope}><HostCapabilitiesContext.Provider value={shown.hostScope ? { relay: false, accountBinding: false, devicePeer: false, previews: false } : shown.capabilities}>
    {children}
  </HostCapabilitiesContext.Provider></HostScopeContext.Provider>;
}

export function HostFeatureGate({ feature, children }: { feature: keyof HostCapabilitiesDto; children: ReactNode }) {
  const capabilities = useHostCapabilities();
  return capabilities[feature] ? children : null;
}

export function UnscopedOnly({ children }: { children: ReactNode }) {
  return useHostScope() ? null : children;
}
