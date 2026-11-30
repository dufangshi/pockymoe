import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale, translate } from '@pockymoe/thread-ui/i18n';
import { ApiError } from '../../lib/api';
import {
  supervisorReachedTarget,
  supervisorUpdateAvailable,
  type SupervisorManagementStatus,
} from '../../lib/supervisorManagement';
import {
  classifyBatchDevices,
  orderBatchCandidates,
  runBatchSupervisorUpdate,
  type BatchDeviceInput,
  type BatchDeviceProgress,
  type BatchUpdatableCandidate,
  type BatchUpdateClient,
  type DeviceCheckResult,
} from './batchUpdate';

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeCandidate(
  deviceId: string,
  overrides: Partial<BatchUpdatableCandidate> = {},
): BatchUpdatableCandidate {
  const runningVersion = overrides.runningVersion ?? '0.14.9';
  const targetVersion = overrides.targetVersion ?? '0.14.10';
  return {
    deviceId,
    name: overrides.name ?? `Device ${deviceId}`,
    runningVersion,
    targetVersion,
    nativeMigration: overrides.nativeMigration ?? false,
    runningTurns: overrides.runningTurns ?? 0,
    runsLast: overrides.runsLast ?? false,
    status: overrides.status ?? {
      runningVersion,
      installedVersion: runningVersion,
      latestVersion: targetVersion,
      canUpdate: true,
    },
  };
}

const instantSleep = async () => {};
const makeApiError = (status: number, code: string, message: string) =>
  new ApiError(status, { code: code as never, message });

beforeEach(() => {
  setLocale('en', false);
});

afterEach(() => {
  setLocale('en', false);
});

describe('classifyBatchDevices (selection & eligibility)', () => {
  it('separates updatable owned online devices from non-updatable devices with reasons', () => {
    const devices: BatchDeviceInput[] = [
      { id: 'owned-updatable', name: 'Mac Studio', connected: true, ownership: 'owner', runningTurns: 2 },
      { id: 'owned-migrate', name: 'Legacy npm box', connected: true, ownership: 'owner', runningTurns: 0 },
      { id: 'owned-uptodate', name: 'Build Server', connected: true, ownership: 'owner', runningTurns: 1 },
      { id: 'owned-offline', name: 'Travel Laptop', connected: false, ownership: 'owner', runningTurns: 0 },
      { id: 'owned-old', name: 'Old Linux', connected: true, ownership: 'owner', runningTurns: 0 },
      { id: 'owned-source', name: 'Dev Machine', connected: true, ownership: 'owner', runningTurns: 0 },
      { id: 'owned-busy', name: 'Updating Box', connected: true, ownership: 'owner', runningTurns: 0 },
      { id: 'owned-err', name: 'Flaky Box', connected: true, ownership: 'owner', runningTurns: 0 },
      { id: 'shared-1', name: 'Alice Mac', connected: true, ownership: 'shared', ownerName: 'Alice', runningTurns: 0 },
      { id: 'proj-1', name: 'CI Runner', connected: true, ownership: 'project', ownerName: 'Bob', contextLabel: 'Web · Acme', runningTurns: 0 },
      // Owned device also attached to a project must not be duplicated in skipped.
      { id: 'owned-updatable', name: 'Mac Studio', connected: true, ownership: 'project', ownerName: 'Me', contextLabel: 'Web · Acme', runningTurns: 0 },
    ];

    const checks: Record<string, DeviceCheckResult> = {
      'owned-updatable': {
        checkedAt: 1,
        status: { runningVersion: '0.14.9', installedVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true },
      },
      'owned-migrate': {
        checkedAt: 1,
        status: { runningVersion: '0.12.77', installedVersion: '0.12.77', latestVersion: '0.12.77', canUpdate: true, nativeMigration: true },
      },
      'owned-uptodate': {
        checkedAt: 1,
        status: { runningVersion: '0.14.10', installedVersion: '0.14.10', latestVersion: '0.14.10', canUpdate: true },
      },
      'owned-old': {
        checkedAt: 1,
        status: { runningVersion: '0.11.0', canUpdate: false, reason: translate('devices.upgradeThisDeviceTo01217') },
      },
      'owned-source': {
        checkedAt: 1,
        status: { runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: false, reason: 'This is a source or unmanaged executable.' },
      },
      'owned-busy': {
        checkedAt: 1,
        status: { runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true, job: { phase: 'installing', action: 'update' } },
      },
      'owned-err': {
        checkedAt: 1,
        error: 'Gateway timeout',
      },
    };

    const result = classifyBatchDevices(devices, checks);

    expect(result.updatable.map((d) => d.deviceId)).toEqual(['owned-updatable', 'owned-migrate']);
    expect(result.updatable[0]).toMatchObject({
      runningVersion: '0.14.9',
      targetVersion: '0.14.10',
      runningTurns: 2,
      runsLast: false,
    });
    expect(result.updatable[1]).toMatchObject({
      nativeMigration: true,
      runningVersion: '0.12.77',
      targetVersion: '0.12.77',
    });

    const skippedById = Object.fromEntries(result.skipped.map((s) => [s.deviceId, s]));
    expect(skippedById['owned-updatable']).toBeUndefined();
    expect(skippedById['owned-offline']?.reasonKind).toBe('offline');
    expect(skippedById['owned-uptodate']?.reasonKind).toBe('up-to-date');
    expect(skippedById['owned-old']?.reasonKind).toBe('unsupported');
    expect(skippedById['owned-source']).toMatchObject({
      reasonKind: 'unmanaged',
      reason: 'This is a source or unmanaged executable.',
    });
    expect(skippedById['owned-busy']?.reasonKind).toBe('already-updating');
    expect(skippedById['owned-err']).toMatchObject({
      reasonKind: 'check-failed',
      reason: expect.stringContaining('Gateway timeout'),
    });
    expect(skippedById['shared-1']).toMatchObject({
      reasonKind: 'shared',
      reason: expect.stringContaining('Alice'),
    });
    expect(skippedById['proj-1']).toMatchObject({
      reasonKind: 'project',
      reason: expect.stringContaining('Web · Acme'),
    });
  });

  it('orders the browser current connection or local device last', () => {
    const devices: BatchDeviceInput[] = [
      { id: 'current-dev', name: 'Alpha (current)', connected: true, ownership: 'owner', runningTurns: 0 },
      { id: 'dev-b', name: 'Beta', connected: true, ownership: 'owner', runningTurns: 0 },
      { id: 'local', name: 'Local Supervisor', connected: true, ownership: 'owner', runningTurns: 0, isLocal: true },
      { id: 'dev-c', name: 'Gamma', connected: true, ownership: 'owner', runningTurns: 0 },
    ];
    const status: SupervisorManagementStatus = {
      runningVersion: '0.14.9',
      installedVersion: '0.14.9',
      latestVersion: '0.14.10',
      canUpdate: true,
    };
    const checks = Object.fromEntries(devices.map((d) => [d.id, { checkedAt: 1, status }]));

    const result = classifyBatchDevices(devices, checks, 'current-dev');
    expect(result.updatable.map((d) => d.deviceId)).toEqual(['dev-b', 'dev-c', 'current-dev', 'local']);
    expect(result.updatable.filter((d) => d.runsLast).map((d) => d.deviceId)).toEqual([
      'current-dev',
      'local',
    ]);
  });
});

describe('runBatchSupervisorUpdate (concurrency, failure isolation, ordering, strict done)', () => {
  it('enforces max concurrency of 2 and runs the current/local device strictly after all others finish', async () => {
    const candidates = orderBatchCandidates(
      [
        makeCandidate('self-dev', { runsLast: true }),
        makeCandidate('d1'),
        makeCandidate('d2'),
        makeCandidate('d3'),
        makeCandidate('d4'),
      ],
      'self-dev',
    );

    let inFlight = 0;
    let maxInFlight = 0;
    const startOrder: string[] = [];
    const finishOrder: string[] = [];
    const gates = new Map<string, ReturnType<typeof deferred<SupervisorManagementStatus>>>();

    for (const c of candidates) {
      gates.set(c.deviceId, deferred<SupervisorManagementStatus>());
    }

    const client: BatchUpdateClient = {
      async startUpdate(deviceId) {
        startOrder.push(deviceId);
        inFlight += 1;
        maxInFlight = Math.max(maxInFlight, inFlight);
        return {
          runningVersion: '0.14.9',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'preparing', action: 'update', targetVersion: '0.14.10' },
        };
      },
      async readStatus(deviceId) {
        const result = await gates.get(deviceId)!.promise;
        inFlight -= 1;
        finishOrder.push(deviceId);
        return result;
      },
    };

    const runPromise = runBatchSupervisorUpdate(candidates, client, {
      concurrency: 2,
      sleep: instantSleep,
    });

    // Wait for first two workers to start.
    await vi.waitFor(() => expect(startOrder).toEqual(['d1', 'd2']));
    expect(maxInFlight).toBe(2);
    expect(startOrder).not.toContain('d3');
    expect(startOrder).not.toContain('self-dev');

    const doneStatus: SupervisorManagementStatus = {
      runningVersion: '0.14.10',
      installedVersion: '0.14.10',
      latestVersion: '0.14.10',
      canUpdate: true,
      job: { phase: 'completed', action: 'update', targetVersion: '0.14.10' },
    };

    // Finish d1 -> d3 starts; concurrency stays 2.
    gates.get('d1')!.resolve(doneStatus);
    await vi.waitFor(() => expect(startOrder).toEqual(['d1', 'd2', 'd3']));
    expect(maxInFlight).toBe(2);

    // Finish d2 -> d4 starts; self-dev STILL waits.
    gates.get('d2')!.resolve(doneStatus);
    await vi.waitFor(() => expect(startOrder).toEqual(['d1', 'd2', 'd3', 'd4']));
    expect(startOrder).not.toContain('self-dev');

    // Finish d3 while d4 is still in flight -> self-dev STILL waits for d4 to settle!
    gates.get('d3')!.resolve(doneStatus);
    await Promise.resolve();
    await Promise.resolve();
    expect(startOrder).toEqual(['d1', 'd2', 'd3', 'd4']);

    // Finish d4 -> now self-dev runs alone last!
    gates.get('d4')!.resolve(doneStatus);
    await vi.waitFor(() => expect(startOrder).toEqual(['d1', 'd2', 'd3', 'd4', 'self-dev']));
    gates.get('self-dev')!.resolve(doneStatus);

    const results = await runPromise;
    expect(maxInFlight).toBe(2);
    expect(finishOrder.at(-1)).toBe('self-dev');
    for (const c of candidates) {
      expect(results[c.deviceId]?.phase).toBe('done');
    }
  });

  it('isolates failures so one device failing on start or rollback never stops siblings', async () => {
    const candidates = [
      makeCandidate('fail-start'),
      makeCandidate('fail-rollback'),
      makeCandidate('ok-1'),
      makeCandidate('ok-2'),
    ];

    const client: BatchUpdateClient = {
      async startUpdate(deviceId) {
        if (deviceId === 'fail-start') {
          throw makeApiError(403, 'owner_only', 'Owner only');
        }
        return {
          runningVersion: '0.14.9',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'preparing', action: 'update', targetVersion: '0.14.10' },
        };
      },
      async readStatus(deviceId) {
        if (deviceId === 'fail-rollback') {
          return {
            runningVersion: '0.14.9',
            latestVersion: '0.14.10',
            canUpdate: true,
            job: { phase: 'rolled-back', action: 'update', error: 'Checksum mismatch' },
          };
        }
        return {
          runningVersion: '0.14.10',
          installedVersion: '0.14.10',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'completed', action: 'update', targetVersion: '0.14.10' },
        };
      },
    };

    const doneCallbacks: string[] = [];
    const results = await runBatchSupervisorUpdate(candidates, client, {
      concurrency: 2,
      sleep: instantSleep,
      onDeviceDone: (id) => doneCallbacks.push(id),
    });

    expect(results['fail-start']).toMatchObject({ phase: 'failed', error: 'Owner only' });
    expect(results['fail-rollback']).toMatchObject({
      phase: 'failed',
      error: 'Checksum mismatch',
    });
    expect(results['ok-1']).toMatchObject({ phase: 'done', runningVersion: '0.14.10' });
    expect(results['ok-2']).toMatchObject({ phase: 'done', runningVersion: '0.14.10' });
    expect(doneCallbacks.sort()).toEqual(['ok-1', 'ok-2']);
  });

  it('survives transient relay disconnects during restart and only marks done once the new running version is reported', async () => {
    const candidate = makeCandidate('d-restart');
    const observedPhases: BatchDeviceProgress['phase'][] = [];
    const reconnectRetries: string[] = [];
    let pollStep = 0;

    const client: BatchUpdateClient = {
      async startUpdate() {
        return {
          runningVersion: '0.14.9',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'preparing', action: 'update', targetVersion: '0.14.10' },
        };
      },
      async readStatus() {
        pollStep += 1;
        switch (pollStep) {
          case 1:
            return {
              runningVersion: '0.14.9',
              latestVersion: '0.14.10',
              canUpdate: true,
              job: { phase: 'installing', action: 'update', targetVersion: '0.14.10' },
            };
          case 2:
            throw new TypeError('Failed to fetch');
          case 3:
            throw makeApiError(503, 'device_offline', 'Device offline');
          case 4:
            throw makeApiError(502, 'device_unresponsive', 'Bad gateway');
          case 5:
            // New binary started but verification is still running -> NOT done yet!
            return {
              runningVersion: '0.14.10',
              installedVersion: '0.14.10',
              latestVersion: '0.14.10',
              canUpdate: true,
              job: { phase: 'verifying', action: 'update', targetVersion: '0.14.10' },
            };
          default:
            return {
              runningVersion: '0.14.10',
              installedVersion: '0.14.10',
              latestVersion: '0.14.10',
              canUpdate: true,
              job: { phase: 'completed', action: 'update', targetVersion: '0.14.10' },
            };
        }
      },
      onReconnectRetry: (id) => reconnectRetries.push(id),
    };

    const results = await runBatchSupervisorUpdate([candidate], client, {
      sleep: instantSleep,
      onProgress: (p) => observedPhases.push(p.phase),
    });

    expect(reconnectRetries).toEqual(['d-restart', 'd-restart', 'd-restart']);
    expect(observedPhases).toContain('queued');
    expect(observedPhases).toContain('downloading');
    expect(observedPhases).toContain('restarting');
    expect(observedPhases).toContain('verifying');
    expect(observedPhases.at(-1)).toBe('done');
    expect(results['d-restart']).toMatchObject({
      phase: 'done',
      runningVersion: '0.14.10',
    });
  });

  it('never treats job acceptance or completion on the old running version as done', async () => {
    const candidate = makeCandidate('wrong-ver');

    const client: BatchUpdateClient = {
      async startUpdate() {
        return {
          runningVersion: '0.14.9',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'preparing', action: 'update', targetVersion: '0.14.10' },
        };
      },
      async readStatus() {
        // Job claims completed, yet runningVersion never moved off 0.14.9!
        return {
          runningVersion: '0.14.9',
          installedVersion: '0.14.10',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'completed', action: 'update', targetVersion: '0.14.10' },
        };
      },
    };

    const results = await runBatchSupervisorUpdate([candidate], client, {
      sleep: instantSleep,
    });

    expect(results['wrong-ver']?.phase).toBe('failed');
    expect(results['wrong-ver']?.error).toContain('0.14.9');
    expect(results['wrong-ver']?.error).toContain('0.14.10');
  });

  it('fails with timeout if the device never reconnects on the target version', async () => {
    let clock = 1000;
    const candidate = makeCandidate('timeout-dev');
    const client: BatchUpdateClient = {
      async startUpdate() {
        return {
          runningVersion: '0.14.9',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'restarting', action: 'update', targetVersion: '0.14.10' },
        };
      },
      async readStatus() {
        clock += 60_000;
        throw makeApiError(503, 'device_offline', 'Device offline');
      },
    };

    const results = await runBatchSupervisorUpdate([candidate], client, {
      timeoutMs: 120_000,
      now: () => clock,
      sleep: instantSleep,
    });

    expect(results['timeout-dev']?.phase).toBe('failed');
    expect(results['timeout-dev']?.error).toContain('0.14.10');
  });
});

describe('supervisorUpdateAvailable & supervisorReachedTarget', () => {
  it('evaluates strict completion including native migration', () => {
    expect(
      supervisorUpdateAvailable({
        runningVersion: '0.14.9',
        latestVersion: '0.14.10',
        canUpdate: true,
      }),
    ).toBe(true);
    expect(
      supervisorUpdateAvailable({
        runningVersion: '0.14.10',
        latestVersion: '0.14.10',
        canUpdate: true,
      }),
    ).toBe(false);
    expect(
      supervisorUpdateAvailable({
        runningVersion: '0.14.10',
        latestVersion: '0.14.10',
        canUpdate: true,
        nativeMigration: true,
      }),
    ).toBe(true);

    // Job accepted is not reached.
    expect(
      supervisorReachedTarget(
        {
          runningVersion: '0.14.9',
          latestVersion: '0.14.10',
          canUpdate: true,
          job: { phase: 'preparing', targetVersion: '0.14.10' },
        },
        '0.14.10',
        '0.14.9',
      ),
    ).toBe(false);

    // Native migration still pending is not reached even when version matches.
    expect(
      supervisorReachedTarget(
        {
          runningVersion: '0.12.77',
          canUpdate: true,
          nativeMigration: true,
          job: { phase: 'completed' },
        },
        '0.12.77',
        '0.12.77',
        true,
      ),
    ).toBe(false);

    // Native migration cleared + target version running -> reached.
    expect(
      supervisorReachedTarget(
        {
          runningVersion: '0.12.77',
          canUpdate: true,
          nativeMigration: false,
          job: { phase: 'completed' },
        },
        '0.12.77',
        '0.12.77',
        true,
      ),
    ).toBe(true);
  });
});
