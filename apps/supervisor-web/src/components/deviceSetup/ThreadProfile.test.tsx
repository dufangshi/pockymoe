import { fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { expect, it } from 'vitest';
import { profileErrorText } from '../../lib/api';
import type { OwnedProfile } from '../../lib/profileApi';
import { ThreadProfileChip, threadProfileComposer, threadProfileFrom } from './ThreadProfile';

const bob: OwnedProfile = { userId: 'bob', label: 'Bob', state: 'active', keyMismatch: false, createdAt: Date.UTC(2026, 10, 1), lastUsedAt: null, sizeBytes: 0, harnessHomes: [], pinnedThreads: 1 };
const threadCreatedAt = '2026-11-02T00:00:00Z';

it('says the owner drives Bob\'s thread on Bob\'s sign-ins', () => {
  const profile = threadProfileFrom({ profileUserId: 'bob', owner: true, holder: false, myUserId: null, list: [bob], threadCreatedAt });
  expect(profile).toEqual({ kind: 'person', driver: 'owner', name: 'Bob', state: 'active' });
  expect(threadProfileComposer(profile)).toEqual({ disabledReason: null, notice: "You are prompting Bob's thread; it runs on Bob's sign-ins." });
});

it('makes a disabled or deleted setup\'s thread read-only, the owner included', () => {
  const disabled = threadProfileFrom({ profileUserId: 'bob', owner: true, holder: false, myUserId: null, list: [{ ...bob, state: 'disabled' }] });
  expect(threadProfileComposer(disabled).disabledReason).toBe("Bob's access to this device ended; this conversation is read-only.");
  const mismatch = threadProfileFrom({ profileUserId: 'bob', owner: true, holder: false, myUserId: null, list: [{ ...bob, keyMismatch: true }] });
  expect(mismatch?.kind === 'person' && mismatch.state).toBe('disabled');
  const deleted = threadProfileFrom({ profileUserId: 'bob', owner: true, holder: false, myUserId: null, list: [] });
  expect(threadProfileComposer(deleted).disabledReason).toBe('The setup this conversation runs with was deleted; it is read-only.');
  // The owner's list could not be read: nothing is blocked on a guess.
  const unknown = threadProfileFrom({ profileUserId: 'bob', owner: true, holder: false, myUserId: null, list: null });
  expect(threadProfileComposer(unknown).disabledReason).toBeNull();
});

it('lets the holder drive their own thread, and nobody else', () => {
  const own = threadProfileFrom({ profileUserId: 'bob', owner: false, holder: true, myUserId: 'bob', list: null });
  expect(threadProfileComposer(own)).toEqual({ disabledReason: null, notice: null });
  const carol = threadProfileFrom({ profileUserId: 'bob', owner: false, holder: true, myUserId: 'carol', list: null });
  expect(threadProfileComposer(carol).disabledReason).toBe("This conversation runs with another person's sign-ins; only they or the device owner can continue it.");
  const plain = threadProfileFrom({ profileUserId: 'bob', owner: false, holder: false, myUserId: 'carol', list: null });
  expect(threadProfileComposer(plain).disabledReason).toMatch(/only they or the device owner/);
  // Not known yet: nothing guessed.
  expect(threadProfileFrom({ profileUserId: 'bob', owner: false, holder: true, myUserId: null, list: null })).toBeNull();
});

it('tells a holder on an owner thread whose sign-ins it spends; others see nothing', () => {
  const holder = threadProfileFrom({ profileUserId: null, owner: false, holder: true, myUserId: 'bob', list: null });
  expect(threadProfileComposer(holder).notice).toBe("This thread runs on the device owner's sign-ins, not yours.");
  expect(threadProfileFrom({ profileUserId: null, owner: true, holder: false, myUserId: null, list: null })).toBeNull();
  expect(threadProfileFrom({ profileUserId: null, owner: false, holder: false, myUserId: null, list: null })).toBeNull();
});

it('shows the chip with the full sentence on tap', () => {
  render(<MemoryRouter><ThreadProfileChip deviceId="dev" profile={{ kind: 'person', driver: 'owner', name: 'Bob', state: 'active' }} /></MemoryRouter>);
  const chip = screen.getByTestId('thread-profile-chip');
  expect(chip).toHaveTextContent("Bob's sign-ins");
  fireEvent.click(chip);
  expect(screen.getByText("Runs with Bob's sign-ins, git identity and keys.")).toBeInTheDocument();
});

it('links the holder\'s own chip to My setup, and draws no chip for an owner thread', () => {
  const { unmount } = render(<MemoryRouter><ThreadProfileChip deviceId="dev" profile={{ kind: 'person', driver: 'holder', name: null, state: 'active' }} /></MemoryRouter>);
  fireEvent.click(screen.getByTestId('thread-profile-chip'));
  expect(screen.getByRole('link', { name: 'My setup' })).toHaveAttribute('href', '/desktop/devices/dev/setup');
  unmount();
  render(<MemoryRouter><ThreadProfileChip deviceId="dev" profile={{ kind: 'owner', holderReading: true }} /></MemoryRouter>);
  expect(screen.queryByTestId('thread-profile-chip')).toBeNull();
});

it('maps the device\'s profile refusals to words', () => {
  expect(profileErrorText('profile_mismatch')).toMatch(/only they or the device owner/);
  expect(profileErrorText('profile_disabled')).toMatch(/read-only/);
  expect(profileErrorText('profile_launch_unavailable')).toBe('This device cannot run conversations with your own sign-ins.');
  expect(profileErrorText('profile_harness_unsupported')).toBe('This harness cannot run with your own sign-ins on this device.');
  expect(profileErrorText('not_found')).toBeNull();
});

it('says unknown, not active, when the thread may belong to an earlier, deleted setup', () => {
  const older = threadProfileFrom({ profileUserId: 'bob', owner: true, holder: false, myUserId: null, list: [bob], threadCreatedAt: '2026-10-01T00:00:00Z' });
  expect(older?.kind === 'person' && older.state).toBe('unknown');
  const undated = threadProfileFrom({ profileUserId: 'bob', owner: true, holder: false, myUserId: null, list: [bob] });
  expect(undated?.kind === 'person' && undated.state).toBe('unknown');
  // Unknown blocks nothing; the owner is still told whose sign-ins it runs on.
  expect(threadProfileComposer(older).notice).toBe("You are prompting Bob's thread; it runs on Bob's sign-ins.");
});

it('tells a recipient whose grant no longer gives a setup that their own thread is read-only', () => {
  const narrowed = threadProfileFrom({ profileUserId: 'bob', owner: false, holder: false, myUserId: 'bob', list: null });
  expect(narrowed).toEqual({ kind: 'person', driver: 'holder', name: null, state: 'disabled' });
  expect(threadProfileComposer(narrowed).disabledReason).toBe('This device no longer gives you your own sign-ins; this conversation is read-only.');
  // Not yet known who reads it: nothing guessed.
  expect(threadProfileFrom({ profileUserId: 'bob', owner: false, holder: false, myUserId: null, list: null })).toBeNull();
});
