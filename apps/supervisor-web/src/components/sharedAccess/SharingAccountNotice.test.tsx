import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { AccountTrustError } from '../../lib/accountVaultState';

const ensure = vi.hoisted(() => vi.fn());
vi.mock('../AccountUnlockPrompt', () => ({ ensureBrowserAccess: ensure }));
import { SharingAccountNotice } from './SharingAccountNotice';

beforeEach(() => ensure.mockReset());

it('opens the unlock prompt and treats closing it as no failure', async () => {
  ensure.mockRejectedValueOnce(new AccountTrustError('accountUnlockCancelled'));
  render(<SharingAccountNotice />);
  expect(screen.getByRole('status')).toHaveTextContent("This browser hasn't unlocked your account");
  fireEvent.click(screen.getByRole('button', { name: 'Unlock' }));
  await waitFor(() => expect(ensure).toHaveBeenCalledWith('shared-by-me'));
  expect(screen.queryByRole('button', { name: 'Why it failed' })).toBeNull();
});

it('shows why an unlock failed after its button', async () => {
  ensure.mockRejectedValueOnce(new Error('Wrong password'));
  render(<SharingAccountNotice />);
  fireEvent.click(screen.getByRole('button', { name: 'Unlock' }));
  expect(await screen.findByRole('button', { name: 'Why it failed' })).toBeVisible();
});
