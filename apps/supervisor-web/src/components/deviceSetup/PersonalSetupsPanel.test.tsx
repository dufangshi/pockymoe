import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { deviceRequest } from '../../lib/api';
import type { OwnedProfile } from '../../lib/profileApi';
import { PersonalSetupsPanel } from './PersonalSetupsPanel';

const h = vi.hoisted(() => ({ confirm: vi.fn(async (_options: unknown) => true), forget: vi.fn() }));
vi.mock('./ThreadProfile', () => ({ forgetOwnedProfiles: h.forget }));
vi.mock('@pockymoe/thread-ui', async (original) => ({ ...(await original<typeof import('@pockymoe/thread-ui')>()), confirmAsync: h.confirm }));
vi.mock('../../lib/api', async (original) => ({ ...(await original<typeof import('../../lib/api')>()), deviceRequest: vi.fn() }));

const day = Date.UTC(2026, 10, 1);
const profile = (over: Partial<OwnedProfile>): OwnedProfile => ({
  userId: 'bob', label: 'Bob', state: 'active', keyMismatch: false, createdAt: day, lastUsedAt: day, sizeBytes: 2048,
  harnessHomes: ['codex', 'github-cli', 'ssh'], pinnedThreads: 3, git: { identity: true, credentials: ['ssh'], repositories: 2 }, ...over,
});
let list: OwnedProfile[];

beforeEach(() => {
  h.confirm.mockClear();
  list = [profile({ userId: 'carol', label: 'Carol', state: 'disabled', lastUsedAt: null }), profile({}), profile({ userId: 'dave', label: 'Dave', keyMismatch: true })];
  vi.mocked(deviceRequest).mockReset().mockImplementation(async (_device, path) => (String(path) === 'api/transport/profiles' ? { profiles: list } : {}));
});

it('lists each person\'s setup, active first, with coarse state only', async () => {
  render(<PersonalSetupsPanel deviceId="dev" connected />);
  const rows = await screen.findAllByTestId('personal-setup');
  expect(rows.map((row) => row.getAttribute('data-user'))).toEqual(['bob', 'carol', 'dave']);
  expect(rows[0]).toHaveTextContent('Active');
  expect(rows[0]).toHaveTextContent('3 conversations');
  expect(rows[0]).toHaveTextContent('Codex, GitHub CLI, SSH');
  expect(rows[1]).toHaveTextContent('Disabled');
  expect(rows[1]).toHaveTextContent('Not used yet');
  expect(rows[2]).toHaveTextContent('Account key changed');
  expect(within(rows[2]!).getByTestId('personal-setup-key-mismatch')).toHaveTextContent('Dave now uses another account key');
});

it('deletes a live setup only with force, saying so', async () => {
  render(<PersonalSetupsPanel deviceId="dev" connected />);
  const [bob] = await screen.findAllByTestId('personal-setup');
  fireEvent.click(within(bob!).getByTestId('personal-setup-delete'));
  await waitFor(() => expect(deviceRequest).toHaveBeenCalledWith('dev', 'api/transport/profiles/bob?force=true', { method: 'DELETE' }));
  // Thread pages read the list again: the deleted setup's threads turn read-only there.
  await waitFor(() => expect(h.forget).toHaveBeenCalledWith('dev'));
  expect(h.confirm).toHaveBeenCalledWith(expect.objectContaining({ tone: 'danger', title: "Delete Bob's setup?", description: expect.stringContaining('Bob still has their own sign-ins through your share') }));
});

it('deletes a disabled setup without force', async () => {
  render(<PersonalSetupsPanel deviceId="dev" connected />);
  const rows = await screen.findAllByTestId('personal-setup');
  fireEvent.click(within(rows[1]!).getByTestId('personal-setup-delete'));
  await waitFor(() => expect(deviceRequest).toHaveBeenCalledWith('dev', 'api/transport/profiles/carol', { method: 'DELETE' }));
  expect(h.confirm).toHaveBeenCalledWith(expect.objectContaining({ description: expect.stringContaining('3 of their conversations stay as read-only history') }));
});

it('keeps the setup when the confirmation is cancelled', async () => {
  h.confirm.mockResolvedValueOnce(false);
  render(<PersonalSetupsPanel deviceId="dev" connected />);
  const [bob] = await screen.findAllByTestId('personal-setup');
  fireEvent.click(within(bob!).getByTestId('personal-setup-delete'));
  await waitFor(() => expect(h.confirm).toHaveBeenCalled());
  expect(vi.mocked(deviceRequest).mock.calls.some((call) => (call[2] as RequestInit | undefined)?.method === 'DELETE')).toBe(false);
});

it('stays away with nobody to list, on an older device and offline', async () => {
  list = [];
  const { container, rerender } = render(<PersonalSetupsPanel deviceId="dev" connected />);
  await waitFor(() => expect(deviceRequest).toHaveBeenCalled());
  expect(container).toBeEmptyDOMElement();
  const { ApiError } = await import('../../lib/api');
  vi.mocked(deviceRequest).mockRejectedValue(new ApiError(404, { code: 'not_found', message: 'no route' }));
  rerender(<PersonalSetupsPanel deviceId="dev2" connected />);
  await waitFor(() => expect(deviceRequest).toHaveBeenCalledWith('dev2', 'api/transport/profiles', expect.anything()));
  expect(container).toBeEmptyDOMElement();
  rerender(<PersonalSetupsPanel deviceId="dev3" connected={false} />);
  expect(container).toBeEmptyDOMElement();
});
