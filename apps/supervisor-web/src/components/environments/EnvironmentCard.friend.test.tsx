import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { EnvironmentCard } from './EnvironmentCard';
import { standaloneSandbox } from '../../test/environmentFixtures';
import type { SandboxResourceDto } from '../../lib/environmentApi';
import type { SandboxOffer } from '../../lib/sandboxFriend';

const m = vi.hoisted(() => ({
  cancelOffer: vi.fn(async () => ({ friend: { userId: 'u-bob', username: 'bob', accountKeyId: 'k', state: 'cancelled', updatedAt: 2 } })),
  offerCancel: vi.fn(async () => ({})),
  deleteStandaloneSandbox: vi.fn(async () => ({})),
}));
vi.mock('../../lib/sandboxFriend', async original => ({
  ...await original<typeof import('../../lib/sandboxFriend')>(),
  cancelOffer: m.cancelOffer,
  offerApi: { cancel: m.offerCancel },
}));
vi.mock('../../lib/environmentApi', async original => ({
  ...await original<typeof import('../../lib/environmentApi')>(),
  deleteStandaloneSandbox: m.deleteStandaloneSandbox,
}));

const waiting: SandboxResourceDto = {
  ...standaloneSandbox,
  state: 'stopped',
  relayConfigured: false,
  friend: { userId: 'u-bob', username: 'bob', accountKeyId: 'k', state: 'waiting', updatedAt: 1 },
};
const offer = (status: SandboxOffer['status']): SandboxOffer => ({
  id: 'o1', hostDeviceId: 'host-1', hostDeviceName: 'Studio', creatorUsername: 'alice', friendUserId: 'u-bob',
  friendUsername: 'bob', sandboxId: waiting.id, name: waiting.name, status, updatedAt: 'now',
});

beforeEach(() => { vi.clearAllMocks(); setLocale('en'); });

it('a sandbox waiting for a friend says for whom, cannot start, and the offer can be withdrawn', async () => {
  const onUpdate = vi.fn();
  render(<EnvironmentCard sandbox={waiting} deviceId="host-1" offer={offer('pending')} onUpdate={onUpdate} />);
  const card = within(screen.getByRole('article', { name: waiting.name }));
  expect(card.getByText('Waiting for bob')).toBeVisible();
  expect(card.queryByRole('button', { name: 'Start' })).toBeNull();
  expect(card.queryByRole('button', { name: 'Rebuild' })).toBeNull();
  fireEvent.click(card.getByRole('button', { name: 'Withdraw' }));
  const confirm = within(await screen.findByRole('dialog', { name: 'Withdraw the offer to bob?' }));
  fireEvent.click(confirm.getByRole('button', { name: 'Withdraw' }));
  await waitFor(() => expect(m.cancelOffer).toHaveBeenCalledWith('host-1', waiting.id, 'o1'));
  expect(onUpdate).toHaveBeenCalledWith(expect.objectContaining({ friend: expect.objectContaining({ state: 'cancelled' }) }));
});

it('deleting a waiting sandbox withdraws its offer first', async () => {
  render(<EnvironmentCard sandbox={waiting} deviceId="host-1" offer={offer('pending')} onUpdate={() => {}} />);
  fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
  const confirm = within(await screen.findByRole('dialog'));
  fireEvent.click(confirm.getByRole('button', { name: /Delete/ }));
  await waitFor(() => expect(m.deleteStandaloneSandbox).toHaveBeenCalled());
  expect(m.offerCancel).toHaveBeenCalledWith('o1');
});

it('names a declined and an accepted offer', () => {
  const { unmount } = render(<EnvironmentCard sandbox={{ ...waiting, friend: { ...waiting.friend!, state: 'cancelled' } }} deviceId="host-1" offer={offer('declined')} onUpdate={() => {}} />);
  expect(screen.getByText('bob declined')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Start' })).toBeVisible();
  unmount();
  render(<EnvironmentCard sandbox={{ ...waiting, state: 'running', relayConfigured: true, friend: { ...waiting.friend!, state: 'accepted', deviceId: 'dev-bob' } }} deviceId="host-1" offer={offer('accepted')} onUpdate={() => {}} />);
  expect(screen.getByText("bob's device")).toBeVisible();
});
