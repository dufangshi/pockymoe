import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import { readSelectedRelayDeviceId, relayModeActive } from '../../lib/api';
import { currentRelayDeviceIdFromPath } from '../../lib/relayRoutes';
import { fetchSupervisorManagement } from '../../lib/deviceSettingsPrefetch';
import {
  checkSupervisorUpdate,
  isSupervisorJobActive,
  type SupervisorManagementStatus,
} from '../../lib/supervisorManagement';
import {
  fetchDeviceResource,
  onDeviceResourceCacheClear,
} from '../../lib/useDeviceResource';
import {
  classifyBatchDevices,
  defaultBatchUpdateClient,
  orderBatchCandidates,
  runBatchSupervisorUpdate,
  type BatchClassification,
  type BatchDeviceInput,
  type BatchDeviceProgress,
  type BatchUpdatableCandidate,
  type DeviceCheckResult,
} from './batchUpdate';

export interface BatchRunState {
  id: number;
  active: boolean;
  startedAt: number;
  finishedAt?: number | undefined;
  order: readonly string[];
  devices: Readonly<Record<string, BatchDeviceProgress>>;
  candidates: Readonly<Record<string, BatchUpdatableCandidate>>;
  dismissed: boolean;
}

export interface BatchStoreSnapshot {
  accountId: string;
  checking: boolean;
  checkedAt: number | null;
  checks: Readonly<Record<string, DeviceCheckResult>>;
  run: BatchRunState | null;
}

const CHECK_TTL_MS = 5 * 60_000;
const CHECK_CONCURRENCY = 4;

const EMPTY_SNAPSHOT: BatchStoreSnapshot = Object.freeze({
  accountId: '',
  checking: false,
  checkedAt: null,
  checks: Object.freeze({}),
  run: null,
});

interface AccountEntry {
  snapshot: BatchStoreSnapshot;
  checkGeneration: number;
  runCounter: number;
  runController: AbortController | null;
  activeCheckIds: Set<string>;
}

const accounts = new Map<string, AccountEntry>();
const listeners = new Set<() => void>();

function notify() {
  for (const listener of listeners) listener();
}

function getEntry(accountId: string): AccountEntry {
  let entry = accounts.get(accountId);
  if (!entry) {
    entry = {
      snapshot: {
        accountId,
        checking: false,
        checkedAt: null,
        checks: {},
        run: null,
      },
      checkGeneration: 0,
      runCounter: 0,
      runController: null,
      activeCheckIds: new Set(),
    };
    accounts.set(accountId, entry);
  }
  return entry;
}

function updateSnapshot(accountId: string, updater: (prev: BatchStoreSnapshot) => BatchStoreSnapshot) {
  const entry = getEntry(accountId);
  entry.snapshot = updater(entry.snapshot);
  notify();
}

/** Resets all batch update state and aborts active runs (account logout & test cleanup). */
export function resetBatchSupervisorUpdateStore() {
  for (const entry of accounts.values()) {
    entry.runController?.abort();
    entry.runController = null;
    entry.checkGeneration += 1;
    entry.activeCheckIds.clear();
  }
  accounts.clear();
  notify();
}

onDeviceResourceCacheClear(() => {
  resetBatchSupervisorUpdateStore();
});

if (typeof window !== 'undefined') {
  window.addEventListener('pockymoe-account-logout', () => {
    resetBatchSupervisorUpdateStore();
  });
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function readSnapshot(accountId: string): BatchStoreSnapshot {
  if (!accountId) return EMPTY_SNAPSHOT;
  return accounts.get(accountId)?.snapshot ?? EMPTY_SNAPSHOT;
}

async function runDeviceChecks(
  accountId: string,
  deviceIds: readonly string[],
  options: { forceCheck: boolean },
): Promise<void> {
  if (!accountId || deviceIds.length === 0) {
    if (accountId && options.forceCheck) {
      updateSnapshot(accountId, (prev) => ({
        ...prev,
        checking: false,
        checkedAt: Date.now(),
      }));
    }
    return;
  }

  const entry = getEntry(accountId);
  const now = Date.now();
  const targets = options.forceCheck
    ? [...deviceIds]
    : deviceIds.filter((id) => {
        if (entry.activeCheckIds.has(id)) return false;
        const existing = entry.snapshot.checks[id];
        return !existing || now - existing.checkedAt >= CHECK_TTL_MS;
      });

  if (targets.length === 0) return;

  const generation = options.forceCheck ? ++entry.checkGeneration : entry.checkGeneration;
  for (const id of targets) entry.activeCheckIds.add(id);
  updateSnapshot(accountId, (prev) => ({ ...prev, checking: true }));

  let cursor = 0;
  const workerCount = Math.min(CHECK_CONCURRENCY, targets.length);
  try {
    await Promise.all(
      Array.from({ length: workerCount }, async () => {
        while (cursor < targets.length) {
          const deviceId = targets[cursor++]!;
          try {
            let status: SupervisorManagementStatus;
            if (options.forceCheck) {
              status = await checkSupervisorUpdate(deviceId);
            } else {
              // Join the shared GET management/supervisor read started by useDeviceStats;
              // only follow up with POST /check when a real Supervisor omitted latestVersion.
              const initial = await fetchDeviceResource<SupervisorManagementStatus>(
                deviceId,
                'management/supervisor',
                () => fetchSupervisorManagement<SupervisorManagementStatus>(deviceId),
              );
              if (
                initial.canUpdate &&
                !initial.latestVersion &&
                !isSupervisorJobActive(initial.job)
              ) {
                status = await checkSupervisorUpdate(deviceId);
              } else {
                status = initial;
              }
            }
            if (!accounts.has(accountId) || entry.checkGeneration !== generation) continue;
            updateSnapshot(accountId, (prev) => ({
              ...prev,
              checks: {
                ...prev.checks,
                [deviceId]: { status, checkedAt: Date.now() },
              },
            }));
          } catch (caught) {
            if (!accounts.has(accountId) || entry.checkGeneration !== generation) continue;
            const message = caught instanceof Error ? caught.message : String(caught);
            updateSnapshot(accountId, (prev) => ({
              ...prev,
              checks: {
                ...prev.checks,
                [deviceId]: {
                  status: prev.checks[deviceId]?.status,
                  error: message,
                  checkedAt: Date.now(),
                },
              },
            }));
          } finally {
            entry.activeCheckIds.delete(deviceId);
          }
        }
      }),
    );
  } finally {
    if (accounts.has(accountId) && entry.checkGeneration === generation) {
      updateSnapshot(accountId, (prev) => ({
        ...prev,
        checking: entry.activeCheckIds.size > 0,
        checkedAt: Date.now(),
      }));
    }
  }
}

async function launchBatchRun(
  accountId: string,
  candidates: readonly BatchUpdatableCandidate[],
  selfDeviceId: string | null,
  onDeviceDone?: (deviceId: string, status: SupervisorManagementStatus) => void,
): Promise<void> {
  if (!accountId || candidates.length === 0) return;
  const entry = getEntry(accountId);
  if (entry.snapshot.run?.active) return;

  const ordered = orderBatchCandidates(candidates, selfDeviceId);
  const runId = ++entry.runCounter;
  const controller = new AbortController();
  entry.runController = controller;

  const initialDevices: Record<string, BatchDeviceProgress> = {};
  const candidateMap: Record<string, BatchUpdatableCandidate> = {};
  for (const item of ordered) {
    candidateMap[item.deviceId] = item;
    initialDevices[item.deviceId] = {
      deviceId: item.deviceId,
      name: item.name,
      phase: 'queued',
      fromVersion: item.runningVersion,
      targetVersion: item.targetVersion,
      runningVersion: item.runningVersion,
      runsLast: item.runsLast,
    };
  }

  updateSnapshot(accountId, (prev) => ({
    ...prev,
    run: {
      id: runId,
      active: true,
      startedAt: Date.now(),
      order: ordered.map((item) => item.deviceId),
      devices: initialDevices,
      candidates: candidateMap,
      dismissed: false,
    },
  }));

  try {
    await runBatchSupervisorUpdate(ordered, defaultBatchUpdateClient, {
      signal: controller.signal,
      onProgress: (progress) => {
        if (!accounts.has(accountId) || entry.snapshot.run?.id !== runId) return;
        updateSnapshot(accountId, (prev) => {
          if (!prev.run || prev.run.id !== runId) return prev;
          return {
            ...prev,
            run: {
              ...prev.run,
              devices: {
                ...prev.run.devices,
                [progress.deviceId]: progress,
              },
            },
          };
        });
      },
      onDeviceDone: (deviceId, status) => {
        if (!accounts.has(accountId)) return;
        updateSnapshot(accountId, (prev) => ({
          ...prev,
          checks: {
            ...prev.checks,
            [deviceId]: { status, checkedAt: Date.now() },
          },
        }));
        onDeviceDone?.(deviceId, status);
      },
    });
  } finally {
    if (accounts.has(accountId) && entry.snapshot.run?.id === runId) {
      if (entry.runController === controller) entry.runController = null;
      updateSnapshot(accountId, (prev) => {
        if (!prev.run || prev.run.id !== runId) return prev;
        return {
          ...prev,
          run: {
            ...prev.run,
            active: false,
            finishedAt: Date.now(),
          },
        };
      });
    }
  }
}

export function resolveCurrentConnectionDeviceId(): string | null {
  const fromPath = currentRelayDeviceIdFromPath();
  if (fromPath) return fromPath;
  if (!relayModeActive()) return 'local';
  return readSelectedRelayDeviceId();
}

export function useBatchSupervisorUpdate({
  accountId,
  devices,
  enabled,
  onDeviceDone,
}: {
  accountId: string;
  devices: readonly BatchDeviceInput[];
  enabled: boolean;
  onDeviceDone?: (deviceId: string, status: SupervisorManagementStatus) => void;
}) {
  const snapshot = useSyncExternalStore(
    subscribe,
    () => readSnapshot(accountId),
    () => EMPTY_SNAPSHOT,
  );

  const ownedOnlineSignature = useMemo(
    () =>
      devices
        .filter((d) => d.ownership === 'owner' && d.connected)
        .map((d) => d.id)
        .sort()
        .join('|'),
    [devices],
  );

  const ownedOnlineIds = useMemo(
    () => (ownedOnlineSignature ? ownedOnlineSignature.split('|') : []),
    [ownedOnlineSignature],
  );

  useEffect(() => {
    if (!enabled || !accountId || ownedOnlineIds.length === 0) return;
    void runDeviceChecks(accountId, ownedOnlineIds, { forceCheck: false });
  }, [enabled, accountId, ownedOnlineIds]);

  const selfDeviceId = resolveCurrentConnectionDeviceId();

  const classification: BatchClassification = useMemo(
    () => classifyBatchDevices(devices, snapshot.checks, selfDeviceId),
    [devices, snapshot.checks, selfDeviceId],
  );

  const recheckAll = useCallback(async () => {
    if (!accountId) return;
    await runDeviceChecks(accountId, ownedOnlineIds, { forceCheck: true });
  }, [accountId, ownedOnlineIds]);

  const onDeviceDoneRef = useRef(onDeviceDone);
  onDeviceDoneRef.current = onDeviceDone;

  const startBatch = useCallback(
    (selectedIds: ReadonlySet<string>) => {
      const selected = classification.updatable.filter((item) => selectedIds.has(item.deviceId));
      void launchBatchRun(accountId, selected, selfDeviceId, (deviceId, status) => {
        onDeviceDoneRef.current?.(deviceId, status);
      });
    },
    [accountId, classification.updatable, selfDeviceId],
  );

  const retryDevices = useCallback(
    (deviceIds?: readonly string[]) => {
      const run = readSnapshot(accountId).run;
      if (!run || run.active) return;
      const targetIds = deviceIds
        ? new Set(deviceIds)
        : new Set(
            run.order.filter((id) => run.devices[id]?.phase === 'failed'),
          );
      const retryCandidates: BatchUpdatableCandidate[] = [];
      for (const id of run.order) {
        if (!targetIds.has(id)) continue;
        const fresh = classification.updatable.find((item) => item.deviceId === id);
        const saved = run.candidates[id];
        const candidate = fresh ?? saved;
        if (candidate) retryCandidates.push(candidate);
      }
      if (retryCandidates.length > 0) {
        void launchBatchRun(accountId, retryCandidates, selfDeviceId, (deviceId, status) => {
          onDeviceDoneRef.current?.(deviceId, status);
        });
      }
    },
    [accountId, classification.updatable, selfDeviceId],
  );

  const dismissSummary = useCallback(() => {
    if (!accountId) return;
    updateSnapshot(accountId, (prev) => {
      if (!prev.run || prev.run.active) return prev;
      return { ...prev, run: { ...prev.run, dismissed: true } };
    });
  }, [accountId]);

  const progressByDevice = useMemo<Readonly<Record<string, BatchDeviceProgress>>>(() => {
    if (!snapshot.run || snapshot.run.dismissed) return {};
    return snapshot.run.devices;
  }, [snapshot.run]);

  return {
    checking: snapshot.checking,
    checkedAt: snapshot.checkedAt,
    checks: snapshot.checks,
    classification,
    run: snapshot.run,
    progressByDevice,
    recheckAll,
    startBatch,
    retryDevices,
    dismissSummary,
  };
}
