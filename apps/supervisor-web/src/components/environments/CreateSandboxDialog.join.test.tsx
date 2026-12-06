import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { CreateSandboxDialog } from './CreateSandboxDialog';
import * as api from '../../lib/environmentApi';
import * as friendApi from '../../lib/sandboxFriend';
import { ApiError } from '../../lib/api';
import { environmentConnection, signInOptionsFixture } from '../../test/environmentFixtures';

vi.mock('../../lib/environmentApi', async original => ({
  ...await original<typeof import('../../lib/environmentApi')>(),
  fetchSignInOptions: vi.fn(),
  validateEnvironmentPath: vi.fn(),
}));
vi.mock('../../lib/sandboxFriend', async original => ({
  ...await original<typeof import('../../lib/sandboxFriend')>(),
  lookupAccount: vi.fn(),
}));

const bob = { userId: 'u-bob', username: 'bob', accountKeyId: 'k-bob', accountPublicKey: 'pk-bob' };

beforeEach(() => {
  vi.clearAllMocks();
  setLocale('en');
  vi.mocked(api.fetchSignInOptions).mockResolvedValue(signInOptionsFixture());
  vi.mocked(friendApi.lookupAccount).mockImplementation(async name => {
    if (name === 'bob') return bob;
    throw new ApiError(404, { code: 'account_not_found' as never, message: 'No account has this username' });
  });
});

function renderDialog(accountJoin: { hostName: string } | null = { hostName: 'Studio' }) {
  const onSubmit = vi.fn(async (_input: unknown, _join: unknown) => {});
  render(<CreateSandboxDialog connections={[environmentConnection]} deviceId="host-1" accountJoin={accountJoin} onClose={() => {}} onSubmit={onSubmit} />);
  return { dialog: within(screen.getByRole('dialog', { name: 'New persistent sandbox' })), onSubmit };
}

it('joins my account by default in Relay mode and starts at once', async () => {
  const { dialog, onSubmit } = renderDialog();
  expect(dialog.getByRole('radio', { name: 'My account' })).toHaveAttribute('aria-checked', 'true');
  expect(dialog.getByText('It shows up in your Devices after its first start.')).toBeVisible();
  // No command to paste on this path.
  expect(dialog.queryByPlaceholderText(/Paste the command/)).toBeNull();
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  await waitFor(() => expect(onSubmit).toHaveBeenCalled());
  expect(onSubmit.mock.calls[0]).toEqual([expect.objectContaining({ start: true }), { mode: 'mine' }]);
  expect(JSON.stringify(onSubmit.mock.calls[0]![0])).not.toMatch(/relayAgentToken|enrollSecret/);
});

it('offers it to a friend by username: who it is, whose computer, mounts cleared and warned', async () => {
  const { dialog, onSubmit } = renderDialog();
  await waitFor(() => expect(dialog.getByText('Codex')).toBeVisible());
  // A sign-in picked for my own sandbox is cleared when the friend's account is chosen.
  fireEvent.click(within(dialog.getByText('Codex').closest('li')!).getByRole('checkbox'));
  fireEvent.click(dialog.getByRole('radio', { name: "A friend's" }));
  expect(within(dialog.getByText('Codex').closest('li')!).getByRole('checkbox')).not.toBeChecked();
  expect(dialog.getAllByTestId('sandbox-friend-mounts')).toHaveLength(2);
  expect(dialog.getByTestId('sandbox-friend-host')).toHaveTextContent('It runs on this computer (Studio): you start, stop and delete it. Your friend reads this');
  expect(dialog.queryByRole('checkbox', { name: /Start it after creating/ })).toBeNull();
  expect(dialog.getByText('It starts when they accept.')).toBeVisible();
  const create = dialog.getByRole('button', { name: 'Create' });
  expect(create).toBeDisabled();

  const input = dialog.getByRole('textbox', { name: "Friend's username" });
  fireEvent.change(input, { target: { value: 'nobody' } });
  expect(await dialog.findByText('No account has this username.')).toBeVisible();
  expect(create).toBeDisabled();
  fireEvent.change(input, { target: { value: '@bob' } });
  expect(await dialog.findByText("Becomes bob's device")).toBeVisible();
  expect(dialog.getByTestId('sandbox-friend-host')).toHaveTextContent('bob reads this in their inbox');
  expect(friendApi.lookupAccount).toHaveBeenLastCalledWith('bob', expect.anything());
  fireEvent.click(create);
  await waitFor(() => expect(onSubmit).toHaveBeenCalled());
  const [payload, join] = onSubmit.mock.calls[0]!;
  expect(join).toEqual({ mode: 'friend', account: bob });
  expect(payload).toEqual(expect.objectContaining({ start: false }));
  expect(payload).not.toHaveProperty('signInPicks');
});

it('joins no account with a note, and keeps the pasted command collapsed', async () => {
  const { dialog, onSubmit } = renderDialog();
  fireEvent.click(dialog.getByRole('radio', { name: 'None' }));
  expect(dialog.getByText('Nobody can open it until it joins an account.')).toBeVisible();
  const toggle = dialog.getByRole('button', { name: 'Paste an Add device command instead' });
  expect(toggle).toHaveAttribute('aria-expanded', 'false');
  fireEvent.click(toggle);
  expect(dialog.getByPlaceholderText(/Paste the command/)).toBeVisible();
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  await waitFor(() => expect(onSubmit).toHaveBeenCalled());
  expect(onSubmit.mock.calls[0]![1]).toEqual({ mode: 'none' });
});

it('shows a refusal of the offer in the reader\'s words', async () => {
  const onSubmit = vi.fn(async (_input: unknown, _join: unknown) => { throw new ApiError(409, { code: 'sandbox_offer_limit' as never, message: 'x' }); });
  render(<CreateSandboxDialog connections={[environmentConnection]} deviceId="host-1" accountJoin={{ hostName: 'Studio' }} onClose={() => {}} onSubmit={onSubmit} />);
  const dialog = within(screen.getByRole('dialog', { name: 'New persistent sandbox' }));
  fireEvent.click(dialog.getByRole('radio', { name: "A friend's" }));
  fireEvent.change(dialog.getByRole('textbox', { name: "Friend's username" }), { target: { value: 'bob' } });
  await dialog.findByText("Becomes bob's device");
  fireEvent.click(dialog.getByRole('button', { name: 'Create' }));
  expect(await screen.findByText('Too many offers are waiting. Withdraw some first.')).toBeInTheDocument();
});
