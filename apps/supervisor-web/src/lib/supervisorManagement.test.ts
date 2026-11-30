import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { clearDeviceResourceCache, readDeviceResourceCache } from './useDeviceResource';
import {
  checkSupervisorUpdate,
  startSupervisorUpdate,
  type SupervisorManagementStatus,
} from './supervisorManagement';

const mocks = vi.hoisted(() => ({
  request: vi.fn(),
  clearTransportKeyCache: vi.fn(),
}));

vi.mock('./api', async (original) => ({
  ...(await original<typeof import('./api')>()),
  request: mocks.request,
}));

vi.mock('./relayTransportCrypto', async (original) => ({
  ...(await original<typeof import('./relayTransportCrypto')>()),
  clearTransportKeyCache: mocks.clearTransportKeyCache,
}));

import { ApiError } from './api';

beforeEach(() => {
  setLocale('en', false);
  clearDeviceResourceCache();
  mocks.request.mockReset();
  mocks.clearTransportKeyCache.mockReset();
});

describe('supervisorManagement shared client', () => {
  it('checks via POST management/supervisor/check and caches the merged status', async () => {
    mocks.request.mockResolvedValueOnce({
      runningVersion: '0.14.9',
      installedVersion: '0.14.9',
      latestVersion: '0.14.10',
      canUpdate: true,
    });

    const status = await checkSupervisorUpdate('dev-1');
    expect(mocks.request).toHaveBeenCalledWith(
      'relay/devices/dev-1/api/management/supervisor/check',
      { method: 'POST', body: '{}' },
    );
    expect(status).toMatchObject({
      runningVersion: '0.14.9',
      latestVersion: '0.14.10',
      canUpdate: true,
    });
    expect(
      readDeviceResourceCache<SupervisorManagementStatus>('dev-1', 'management/supervisor'),
    ).toMatchObject({ latestVersion: '0.14.10' });
  });

  it('falls back to GET management/supervisor and /version for older Supervisors returning 404', async () => {
    mocks.request
      .mockRejectedValueOnce(new ApiError(404, { code: 'not_found', message: 'Not found' }))
      .mockRejectedValueOnce(new ApiError(404, { code: 'not_found', message: 'Not found' }))
      .mockResolvedValueOnce({ version: '0.11.4' });

    const status = await checkSupervisorUpdate('legacy-dev');
    expect(status.runningVersion).toBe('0.11.4');
    expect(status.canUpdate).toBe(false);
    expect(status.reason).toContain('0.12.17');
  });

  it('starts an update via POST management/supervisor/update and clears cached transport keys', async () => {
    mocks.request.mockResolvedValueOnce({
      runningVersion: '0.14.9',
      latestVersion: '0.14.10',
      canUpdate: true,
      job: { phase: 'preparing', action: 'update', targetVersion: '0.14.10' },
    });

    const res = await startSupervisorUpdate('dev-2');
    expect(mocks.request).toHaveBeenCalledWith(
      'relay/devices/dev-2/api/management/supervisor/update',
      { method: 'POST', body: '{}' },
    );
    expect(mocks.clearTransportKeyCache).toHaveBeenCalledWith('dev-2');
    expect(res.job?.phase).toBe('preparing');
  });

  it('uses the local api root when deviceId is local and skips relay transport key clearing', async () => {
    mocks.request.mockResolvedValueOnce({
      runningVersion: '0.14.9',
      latestVersion: '0.14.10',
      canUpdate: true,
      job: { phase: 'preparing', action: 'update', targetVersion: '0.14.10' },
    });

    await startSupervisorUpdate('local');
    expect(mocks.request).toHaveBeenCalledWith('api/management/supervisor/update', {
      method: 'POST',
      body: '{}',
    });
    expect(mocks.clearTransportKeyCache).not.toHaveBeenCalled();
  });
});
