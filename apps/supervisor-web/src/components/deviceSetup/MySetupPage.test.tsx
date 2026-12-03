// "My setup" binds the shared setup panel to the caller's own setup
// (`/api/profile/*`): sign-ins open the profile sign-in window, secrets go
// only through the encrypted channel, Gemini is shown as unavailable.
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { deviceRequest, encryptedDeviceRequest } from '../../lib/api';
import { MySetupPage } from './MySetupPage';

const h = vi.hoisted(() => ({ confirm: vi.fn(async () => true) }));
vi.mock('@pockymoe/thread-ui', async (original) => ({ ...(await original<typeof import('@pockymoe/thread-ui')>()), confirmAsync: h.confirm }));
vi.mock('../../lib/api', async (original) => ({ ...(await original<typeof import('../../lib/api')>()), deviceRequest: vi.fn(), encryptedDeviceRequest: vi.fn() }));
vi.mock('../HarnessSignInDialog', () => ({
  HarnessSignInDialog: ({ agentId, route }: { agentId: string; route?: string }) => <div role="dialog" data-testid="sign-in-window" data-route={route}>{agentId}</div>,
}));

const summary = {
  kind: 'person', userId: 'bob', label: 'Bob', state: 'active',
  harnesses: [
    { id: 'codex', name: 'Codex', supported: true, signInAvailable: true, signIn: 'needed' },
    { id: 'gemini', name: 'Gemini', supported: true, signInAvailable: false, signIn: 'unknown' },
    { id: 'cursor', name: 'Cursor', supported: false, signInAvailable: false, signIn: 'unknown' },
  ],
  githubCliJob: null,
  git: { identity: false, credentials: [], repositories: 0 },
};
const gitState = {
  identity: { name: null, email: null },
  githubCli: { installed: true, accounts: [] },
  credentialHelpers: [], savedTokens: [], sshKeys: [], repositories: [],
};

beforeEach(() => {
  h.confirm.mockClear();
  vi.mocked(encryptedDeviceRequest).mockReset().mockResolvedValue({});
  vi.mocked(deviceRequest).mockReset().mockImplementation(async (_device, path) => {
    if (path === 'api/profile') return summary;
    if (path === 'api/profile/git-state') return gitState;
    return {};
  });
});

const page = () => render(<MemoryRouter><MySetupPage deviceId="dev" deviceName="build box" connected /></MemoryRouter>);

it('sets up the caller\'s own profile only through /api/profile', async () => {
  page();
  expect(await screen.findByRole('heading', { name: 'My setup on build box' })).toBeVisible();
  expect(screen.getByTestId('my-setup-lead')).toHaveTextContent('The owner and their agents can read these files.');
  const name = await screen.findByLabelText('Name (user.name)');
  fireEvent.change(name, { target: { value: 'Bob' } });
  fireEvent.change(screen.getByLabelText('Email (user.email)'), { target: { value: 'bob@example.com' } });
  fireEvent.click(within(screen.getByTestId('sandbox-git-identity')).getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(deviceRequest).toHaveBeenCalledWith('dev', 'api/profile/identity', expect.objectContaining({ method: 'PUT' })));
  // The token goes only through the encrypted channel.
  fireEvent.click(screen.getByText('Paste a token instead'));
  fireEvent.change(screen.getByLabelText('GitHub token'), { target: { value: 'ghp_secret' } });
  fireEvent.click(within(screen.getByTestId('sandbox-git-token')).getByRole('button', { name: /token/i }));
  await waitFor(() => expect(encryptedDeviceRequest).toHaveBeenCalledWith('dev', 'api/profile/github-token', expect.anything()));
  const plain = vi.mocked(deviceRequest).mock.calls.map((call) => String(call[1]));
  expect(plain.every((path) => path === 'api/profile' || path.startsWith('api/profile/'))).toBe(true);
  expect(JSON.stringify(vi.mocked(deviceRequest).mock.calls)).not.toContain('ghp_secret');
});

it('signs in in the setup, and shows Gemini and Cursor as unavailable with the reason', async () => {
  page();
  const codex = await screen.findByText('Codex');
  fireEvent.click(within(codex.closest('li')!).getByRole('button', { name: 'Sign in' }));
  expect(screen.getByTestId('sign-in-window')).toHaveAttribute('data-route', 'profile');
  const gemini = screen.getByText('Gemini').closest('li')!;
  expect(gemini).toHaveAttribute('data-sign-in', 'unavailable');
  expect(within(gemini).getByRole('button', { name: 'Sign in' })).toBeDisabled();
  fireEvent.click(within(gemini).getByRole('button', { name: 'Why it is unavailable' }));
  expect(await screen.findByText(/Gemini signs in through its interactive agent/)).toBeInTheDocument();
  const cursor = screen.getByText('Cursor').closest('li')!;
  expect(within(cursor).getByRole('button', { name: 'Sign in' })).toBeDisabled();
  fireEvent.click(within(cursor).getByRole('button', { name: 'Why it is unavailable' }));
  expect(await screen.findByText(/shared keyring/)).toBeInTheDocument();
});

it('deletes my setup after a danger confirmation', async () => {
  page();
  fireEvent.click(await screen.findByTestId('my-setup-delete-button'));
  await waitFor(() => expect(deviceRequest).toHaveBeenCalledWith('dev', 'api/profile', { method: 'DELETE' }));
  expect(h.confirm).toHaveBeenCalledWith(expect.objectContaining({ tone: 'danger', title: 'Delete your setup on build box?' }));
  expect(await screen.findByText('Your setup was deleted.')).toBeVisible();
});

it('says when the device gives no setup', async () => {
  const { ApiError } = await import('../../lib/api');
  vi.mocked(deviceRequest).mockRejectedValue(new ApiError(403, { code: 'profile_required' as never, message: 'x' }));
  page();
  expect(await screen.findByTestId('my-setup-error')).toHaveTextContent('This device has not given you your own setup.');
});

it('drops the setup it showed when reading it again fails', async () => {
  page();
  expect(await screen.findByTestId('sandbox-signins')).toBeVisible();
  const { ApiError } = await import('../../lib/api');
  vi.mocked(deviceRequest).mockImplementation(async (_device, path, init) => {
    if (path === 'api/profile' && (init as RequestInit | undefined)?.method === 'DELETE') return {};
    throw new ApiError(503, { code: 'device_offline' as never, message: 'offline' });
  });
  fireEvent.click(screen.getByTestId('my-setup-delete-button'));
  expect(await screen.findByTestId('my-setup-error')).toBeVisible();
  expect(screen.queryByTestId('sandbox-signins')).toBeNull();
});
