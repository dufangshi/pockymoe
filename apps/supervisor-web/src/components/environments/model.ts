import { useCallback, useEffect } from 'react';
import { ApiError } from '../../lib/api';
import { fetchEnvironments, type EnvironmentsDto, type SandboxResourceState } from '../../lib/environmentApi';
import { environmentText as t, type EnvironmentMessage } from '../../lib/environmentI18n';
import { useDeviceResource } from '../../lib/useDeviceResource';

export const GIB = 1024 ** 3;
export const sandboxTransitioning = (state: SandboxResourceState) => ['starting', 'stopping'].includes(state);

export function environmentError(cause: unknown, fallback: EnvironmentMessage = 'operationFailed') {
  if (cause instanceof ApiError) {
    const code = String(cause.payload.code), message = String(cause.payload.message ?? '');
    if (code === 'owner_required' || code === 'environment_owner_authorization_required') return t('ownerRequired');
    if ([404, 501].includes(cause.statusCode)) return t('unsupported');
    if ([401, 403].includes(cause.statusCode)) return t('forbidden');
    if (code.includes('budget') || message.includes('budget would be exceeded')) return t('budgetExceeded');
    if (cause.statusCode === 409) return t('conflict');
  }
  // Never render upstream HTTP bodies or an error containing the submitted key.
  return t(fallback);
}

export function positive(value: string, integer = false, zero = false) {
  const number = value.trim() ? Number(value) : NaN;
  return Number.isFinite(number) && (zero ? number >= 0 : number > 0) && (!integer || Number.isSafeInteger(number));
}

export function useEnvironmentSnapshot(deviceId?: string | null) {
  const resource = useDeviceResource<EnvironmentsDto>(
    deviceId ?? null,
    'environments',
    () => fetchEnvironments(deviceId),
  );
  const { set: setResource, reload: reloadResource } = resource;
  const snapshot = resource.data ?? null;
  const setSnapshot = useCallback(
    (next: EnvironmentsDto | null | ((current: EnvironmentsDto | null) => EnvironmentsDto | null)) => {
      setResource((previous) => {
        const value = typeof next === 'function' ? next(previous ?? null) : next;
        return value as EnvironmentsDto;
      });
    },
    [setResource],
  );
  const refresh = useCallback(
    async (manual = true) => {
      if (manual) {
        await reloadResource();
        return;
      }
      // Background polling keeps the last snapshot quietly on failure (UI §11).
      try {
        const next = await fetchEnvironments(deviceId);
        setResource(next);
      } catch {
        /* Keep last reading. */
      }
    },
    [deviceId, reloadResource, setResource],
  );
  const active = snapshot?.sandboxes.some(sb => sandboxTransitioning(sb.state) || sb.state === 'running');
  useEffect(() => {
    if (!active) return;
    const timer = window.setInterval(() => { if (document.visibilityState !== 'hidden') void refresh(false); }, 5000);
    return () => window.clearInterval(timer);
  }, [active, refresh]);
  const error = resource.error ? environmentError(resource.error, 'loadFailed') : null;
  return {
    snapshot,
    setSnapshot,
    loading: resource.loading,
    refreshing: resource.refreshing,
    error,
    refresh,
  };
}

/** Shapes of `EnvironmentStateMark`: a sandbox resource's states, plus the
 *  org sandbox's `creating` (waiting for its provisioner) and `destroyed`
 *  (closed or deleted, `components/sandboxes/parts.tsx`). */
const STATE_SHAPES = ['creating', 'stopped', 'starting', 'running', 'stopping', 'error', 'destroyed'] as const;
export const environmentStateKey = (state: string): EnvironmentMessage =>
  state === 'deleted'
    ? 'destroyed'
    : (STATE_SHAPES as readonly string[]).includes(state)
      ? (state as EnvironmentMessage)
      : 'unknown';

/** Lifecycle actions offered for a standalone sandbox state; org sandboxes stay read-only here. */
export function sandboxResourceActions(state: SandboxResourceState): ('start' | 'stop' | 'rebuild' | 'delete')[] {
  if (state === 'deleted' || sandboxTransitioning(state)) return [];
  if (state === 'running') return ['stop', 'rebuild', 'delete'];
  if (state === 'error') return ['stop', 'rebuild', 'delete'];
  return ['start', 'rebuild', 'delete'];
}

export const gibValue = (bytes: number) => Math.round((bytes / GIB) * 100) / 100;
