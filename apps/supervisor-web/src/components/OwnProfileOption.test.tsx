// "Their own sign-ins" in the device share and grant windows: shown only for
// control with new threads, greyed on a device that cannot give it, sent only
// when ticked (docs/device-profiles.md).
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { RelayAccessGrantDto, RelayDeviceDto } from '@pockymoe/shared';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, expect, it, vi } from 'vitest';
import { forgetOwnProfileSupport } from '../lib/ownProfileOffer';
import { deviceOwnProfileSupport } from '../lib/sharedDeviceTrust';
import { GrantPermissionsDialog, ShareDeviceDialog } from './DeviceManagement';

vi.mock('../lib/sharedDeviceTrust', async (original) => ({ ...(await original<typeof import('../lib/sharedDeviceTrust')>()), deviceOwnProfileSupport: vi.fn() }));
afterEach(() => { forgetOwnProfileSupport(); vi.mocked(deviceOwnProfileSupport).mockReset(); });

const device = { id: 'dev', name: 'build box' } as RelayDeviceDto;
function share(onShare = vi.fn()) {
  render(<MemoryRouter><ShareDeviceDialog busy={false} device={device} error={null} onClose={() => {}} onShare={onShare} /></MemoryRouter>);
  return onShare;
}
const control = () => {
  fireEvent.change(screen.getByPlaceholderText('username or email'), { target: { value: 'bob' } });
  // The shared Select: pick Collaborator.
  const access = screen.getAllByRole('combobox')[0]!;
  fireEvent.click(access);
  fireEvent.click(screen.getByRole('option', { name: 'Collaborator' }));
};

it('offers it only with control and new threads, and signs it only when ticked', async () => {
  vi.mocked(deviceOwnProfileSupport).mockResolvedValue('available');
  const onShare = share();
  expect(screen.queryByTestId('share-own-profile')).toBeNull();
  control();
  expect(screen.queryByTestId('share-own-profile')).toBeNull();
  fireEvent.click(screen.getByRole('checkbox', { name: /new threads/i }));
  const option = screen.getByTestId('share-own-profile');
  const box = within(option).getByRole('checkbox');
  await waitFor(() => expect(box).toBeEnabled());
  expect(option).toHaveTextContent('give this only to someone you would trust with your own sign-ins');
  fireEvent.click(screen.getByRole('button', { name: 'Share device' }));
  expect(onShare).toHaveBeenLastCalledWith(expect.objectContaining({ threadAccess: 'control', canCreateThreads: true, ownProfile: false }));
  fireEvent.click(box);
  fireEvent.click(screen.getByRole('button', { name: 'Share device' }));
  expect(onShare).toHaveBeenLastCalledWith(expect.objectContaining({ ownProfile: true }));
});

it('greys it with the reason on a device without the capability', async () => {
  vi.mocked(deviceOwnProfileSupport).mockResolvedValue('update');
  share();
  control();
  fireEvent.click(screen.getByRole('checkbox', { name: /new threads/i }));
  const option = screen.getByTestId('share-own-profile');
  await waitFor(() => expect(within(option).getByRole('checkbox')).toBeDisabled());
  fireEvent.click(within(option).getByRole('button', { name: 'Why it is unavailable' }));
  expect(await screen.findByText('Update the device to offer this.')).toBeInTheDocument();
});

it('an edit that narrows the grant sends ownProfile false', async () => {
  vi.mocked(deviceOwnProfileSupport).mockResolvedValue('available');
  const grant = { id: 'g', deviceId: 'dev', scope: 'device', threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, ownProfile: true,
    label: null, expiresAt: null, targetUsername: 'bob', workspaceId: null, workspaceScope: 'all', workspaceIds: [] } as unknown as RelayAccessGrantDto;
  const onSave = vi.fn();
  render(<MemoryRouter><GrantPermissionsDialog busy={false} error={null} grant={grant} onClose={() => {}} onSave={onSave} /></MemoryRouter>);
  expect(within(screen.getByTestId('share-own-profile')).getByRole('checkbox')).toBeChecked();
  fireEvent.click(screen.getByRole('checkbox', { name: /new threads/i }));
  expect(screen.queryByTestId('share-own-profile')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Save permissions' }));
  expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ canCreateThreads: false, ownProfile: false }));
});

it('lets the owner untick an existing grant\'s own sign-ins when the device check failed', async () => {
  vi.mocked(deviceOwnProfileSupport).mockRejectedValue(new Error('The device must be online.'));
  const grant = { id: 'g', deviceId: 'dev', scope: 'device', threadAccess: 'control', workspaceAccess: 'write', canCreateThreads: true, ownProfile: true,
    label: null, expiresAt: null, targetUsername: 'bob', workspaceId: null, workspaceScope: 'all', workspaceIds: [] } as unknown as RelayAccessGrantDto;
  const onSave = vi.fn();
  render(<MemoryRouter><GrantPermissionsDialog busy={false} error={null} grant={grant} onClose={() => {}} onSave={onSave} /></MemoryRouter>);
  const box = within(screen.getByTestId('share-own-profile')).getByRole('checkbox');
  await waitFor(() => expect(within(screen.getByTestId('share-own-profile')).getByRole('button', { name: 'Why it is unavailable' })).toBeInTheDocument());
  expect(box).toBeEnabled();
  fireEvent.click(box);
  expect(box).toBeDisabled();
  fireEvent.click(screen.getByRole('button', { name: 'Save permissions' }));
  expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ ownProfile: false }));
});
