import { fireEvent, render, screen } from '@testing-library/react';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import type { RelayDeviceDto } from '@pockymoe/shared';
import { DevicesPageTabs, AccountHubTabs, UnprotectedDevicesButton } from './DevicesNavigation';

const state = vi.hoisted(() => ({
  protection: 'protected',
  orgs: { orgs: [{ id: 'o1', name: 'Acme', awaitingGenesis: false }], invitations: [{ id: 'i1', status: 'sent' }] },
  portal: { devices: [{ id: 'd1' }, { id: 'd2' }], sharedWithMe: [], sharedByMe: [], sharedDevicesWithMe: [], sharedDevicesByMe: [] },
}));
vi.mock('../../lib/useDeviceProtection', () => ({ useDeviceProtection: () => state.protection }));
vi.mock('../../lib/relayTransport', () => ({ getTransportStatus: () => undefined }));
vi.mock('../../components/RemoteProtectionControls', () => ({ ProtectDevicesButton: () => <button>Protect all</button> }));
vi.mock('../../components/sharedAccess/useAccountShareAttention', () => ({
  useAccountShareAttention: () => ({ portal: state.portal, attention: new Map([['s1', 'pending']]) }),
}));
vi.mock('../../pages/orgs/useOrgs', () => ({
  useOrgList: () => ({ data: state.orgs, error: null, reload: vi.fn() }),
  orgAttention: (list: { invitations: { status: string }[] } | null) => list?.invitations.filter(i => i.status === 'sent').length ?? 0,
}));

beforeEach(() => {
  setLocale('en', false);
});

it.each([['protected', false], ['unknown', false], ['not-protected', true], ['certificate-missing', true], ['pending', true]] as const)('offers batch protection only for known unprotected devices (%s)', async (protection, visible) => {
  state.protection = protection;
  render(<UnprotectedDevicesButton devices={[{ id: 'one' } as RelayDeviceDto]} />);
  if (visible) expect(await screen.findByRole('button', { name: 'Protect all' })).toBeVisible();
  else expect(screen.queryByRole('button')).toBeNull();
});

function LocationEcho() {
  const location = useLocation();
  return <output data-testid="location">{location.pathname + location.search}</output>;
}

function renderHub(initialPath: string) {
  return render(
    <MemoryRouter initialEntries={[initialPath]}>
      <Routes>
        <Route
          path="/desktop/devices"
          element={<><DevicesPageTabs devices={2} shared={1} pending={1} orgs={3} orgsWaiting={2} /><LocationEcho /></>}
        />
        <Route
          path="/desktop/orgs"
          element={<><DevicesPageTabs devices={2} shared={1} pending={1} orgs={3} orgsWaiting={2} /><LocationEcho /></>}
        />
      </Routes>
    </MemoryRouter>,
  );
}

it('shows Devices, Sharing and Organizations tabs and navigates cleanly between Devices and Organizations', () => {
  renderHub('/desktop/devices');
  const devicesTab = screen.getByRole('tab', { name: /Devices/ });
  const sharingTab = screen.getByRole('tab', { name: /Sharing/ });
  const orgsTab = screen.getByRole('tab', { name: /Organizations/ });
  expect(devicesTab).toHaveAttribute('aria-selected', 'true');
  expect(sharingTab).toHaveAttribute('aria-selected', 'false');
  expect(orgsTab).toHaveAttribute('aria-selected', 'false');
  expect(orgsTab).toHaveTextContent('3');
  expect(orgsTab).toHaveTextContent('2');

  fireEvent.click(sharingTab);
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/devices?tab=shared');
  expect(screen.getByRole('tab', { name: /Sharing/ })).toHaveAttribute('aria-selected', 'true');

  fireEvent.click(orgsTab);
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/orgs');
  expect(screen.getByRole('tab', { name: /Organizations/ })).toHaveAttribute('aria-selected', 'true');

  fireEvent.click(screen.getByRole('tab', { name: /Devices/ }));
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/devices');
  expect(screen.getByRole('tab', { name: /Devices/ })).toHaveAttribute('aria-selected', 'true');
});

it('supports arrow, Home and End keyboard navigation across Devices, Sharing and Organizations', () => {
  renderHub('/desktop/devices');
  fireEvent.keyDown(screen.getByRole('tab', { name: /Devices/ }), { key: 'ArrowRight' });
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/devices?tab=shared');
  fireEvent.keyDown(screen.getByRole('tab', { name: /Sharing/ }), { key: 'ArrowRight' });
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/orgs');
  fireEvent.keyDown(screen.getByRole('tab', { name: /Organizations/ }), { key: 'Home' });
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/devices');
  fireEvent.keyDown(screen.getByRole('tab', { name: /Devices/ }), { key: 'End' });
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/orgs');
});

it('hydrates AccountHubTabs on /desktop/orgs and returns cleanly to Devices', () => {
  render(
    <MemoryRouter initialEntries={['/desktop/orgs']}>
      <Routes>
        <Route path="/desktop/orgs" element={<><AccountHubTabs /><LocationEcho /></>} />
        <Route path="/desktop/devices" element={<><AccountHubTabs /><LocationEcho /></>} />
      </Routes>
    </MemoryRouter>,
  );
  expect(screen.getByRole('tab', { name: /Organizations/ })).toHaveAttribute('aria-selected', 'true');
  expect(screen.getByRole('tab', { name: /Devices/ })).toHaveTextContent('2');
  expect(screen.getByRole('tab', { name: /Sharing/ })).toHaveTextContent('1 to review');
  expect(screen.getByRole('tab', { name: /Organizations/ })).toHaveTextContent('1');
  fireEvent.click(screen.getByRole('tab', { name: /Devices/ }));
  expect(screen.getByTestId('location')).toHaveTextContent('/desktop/devices');
});
