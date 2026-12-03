import { renderHook, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { forgetOwnProfileSupport, ownProfileField, ownProfileShape, useOwnProfileOffer } from './ownProfileOffer';
import { deviceOwnProfileSupport } from './sharedDeviceTrust';

vi.mock('./sharedDeviceTrust', () => ({ deviceOwnProfileSupport: vi.fn() }));
afterEach(() => { forgetOwnProfileSupport(); vi.mocked(deviceOwnProfileSupport).mockReset(); });

it('offers their own sign-ins only on a workspace or device grant with control and new threads', () => {
  expect(ownProfileShape({ scope: 'device', threadAccess: 'control', canCreateThreads: true })).toBe(true);
  expect(ownProfileShape({ scope: 'workspace', threadAccess: 'control', canCreateThreads: true })).toBe(true);
  expect(ownProfileShape({ scope: 'thread', threadAccess: 'control', canCreateThreads: true })).toBe(false);
  expect(ownProfileShape({ scope: 'device', threadAccess: 'read', canCreateThreads: true })).toBe(false);
  expect(ownProfileShape({ scope: 'device', threadAccess: 'control', canCreateThreads: false })).toBe(false);
});

it('sends ownProfile true only when ticked on that shape, and false when an edit narrows the grant', () => {
  expect(ownProfileField({ scope: 'device', threadAccess: 'control', canCreateThreads: true, ownProfile: true })).toEqual({ ownProfile: true });
  expect(ownProfileField({ scope: 'device', threadAccess: 'control', canCreateThreads: true, ownProfile: false })).toEqual({ ownProfile: false });
  expect(ownProfileField({ scope: 'device', threadAccess: 'read', canCreateThreads: true, ownProfile: true })).toEqual({ ownProfile: false });
  expect(ownProfileField({ scope: 'thread', threadAccess: 'control', canCreateThreads: true, ownProfile: true })).toEqual({ ownProfile: false });
});

it.each([
  ['available', { available: true }],
  ['unprotected', { available: false, reason: 'Only a device protected with your account key can give someone their own sign-ins.' }],
  ['update', { available: false, reason: 'Update the device to offer this.' }],
] as const)('a device that is %s', async (support, offer) => {
  vi.mocked(deviceOwnProfileSupport).mockResolvedValue(support);
  const { result } = renderHook(() => useOwnProfileOffer('dev'));
  expect(result.current).toEqual({ available: false, reason: 'Checking the device…' });
  await waitFor(() => expect(result.current).toEqual(offer));
});

it('says why when the device cannot be asked, and asks nothing while closed', async () => {
  vi.mocked(deviceOwnProfileSupport).mockRejectedValue(new Error('The device must be online.'));
  const { result } = renderHook(() => useOwnProfileOffer('dev'));
  await waitFor(() => expect(result.current).toEqual({ available: false, reason: 'The device must be online.' }));
  const closed = renderHook(() => useOwnProfileOffer('dev', false));
  expect(closed.result.current).toBeUndefined();
});
