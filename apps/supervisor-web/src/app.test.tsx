import { fireEvent, render, screen } from '@testing-library/react';
import { fetchRelaySession } from './lib/api';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
  surface: 'browser' as 'browser' | 'desktop' | 'mobile' | 'pending',
  relayMode: true,
  session: { authenticated: false, user: null } as { authenticated: boolean; user: { id: string; username: string; role?: string } | null },
}));

vi.mock('./desktop/surface', () => ({
  useHostSurface: () => state.surface,
  hostSurface: () => state.surface,
  mobileHost: () => undefined,
  playHaptic: vi.fn(),
  useHostCapabilities: () => undefined,
}));

vi.mock('./lib/api', async (original) => ({
  ...(await original<typeof import('./lib/api')>()),
  relayModeActive: () => state.relayMode,
  fetchRelaySession: vi.fn(async () => state.session),
}));

import { RelayGate, RootRoute } from './app';
import WebDevicesRoute from './desktop/WebDevicesRoute';

function LocationEcho() {
  const location = useLocation();
  return <output data-testid="location">{location.pathname + location.search}</output>;
}

beforeEach(() => {
  state.surface = 'browser';
  state.relayMode = true;
  state.session = { authenticated: false, user: null };
});

describe('RootRoute', () => {
  it('redirects / directly to /desktop/devices in Relay mode on browser and mobile surfaces', async () => {
    for (const surface of ['browser', 'mobile'] as const) {
      state.surface = surface;
      state.relayMode = true;
      const view = render(
        <MemoryRouter initialEntries={['/']}>
          <Routes>
            <Route path="/" element={<RootRoute />} />
            <Route path="/desktop/devices" element={<LocationEcho />} />
          </Routes>
        </MemoryRouter>,
      );
      expect(await screen.findByTestId('location')).toHaveTextContent('/desktop/devices');
      view.unmount();
    }
  });

  it('redirects / to /workspaces in local mode', async () => {
    state.surface = 'browser';
    state.relayMode = false;
    render(
      <MemoryRouter initialEntries={['/']}>
        <Routes>
          <Route path="/" element={<RootRoute />} />
          <Route path="/workspaces" element={<LocationEcho />} />
        </Routes>
      </MemoryRouter>,
    );
    expect(await screen.findByTestId('location')).toHaveTextContent('/workspaces');
  });

  it('renders nothing on desktop surface so DesktopShell owns the root map route', () => {
    state.surface = 'desktop';
    state.relayMode = true;
    const { container } = render(
      <MemoryRouter initialEntries={['/']}>
        <Routes>
          <Route path="/" element={<RootRoute />} />
        </Routes>
      </MemoryRouter>,
    );
    expect(container).toBeEmptyDOMElement();
  });
});

describe('unauthenticated Relay redirects', () => {
  it.each(['gate', 'devices', 'mobile'])('waits for a confirmed session result after disconnection at %s', async scenario => {
    if (scenario === 'mobile') state.surface = 'mobile';
    vi.mocked(fetchRelaySession).mockRejectedValueOnce(new TypeError('network unavailable'));
    render(<MemoryRouter initialEntries={['/desktop/devices']}><Routes>
      <Route path="/relay-portal" element={<LocationEcho />} />
      <Route path="/desktop/devices" element={scenario === 'gate' ? <RelayGate>Protected content</RelayGate> : <WebDevicesRoute />} />
    </Routes></MemoryRouter>);
    await screen.findByRole('button', { name: /retry connection/i });
    expect(screen.queryByTestId('location')).toBeNull();
    expect(screen.queryByText('Protected content')).toBeNull();
    fireEvent(window, new Event('online'));
    expect(await screen.findByTestId('location')).toHaveTextContent('/relay-portal?returnTo=%2Fdesktop%2Fdevices');
  });

  it('redirects /desktop/devices cleanly to /relay-portal through RelayGate without mounting children', async () => {
    render(
      <MemoryRouter initialEntries={['/desktop/devices']}>
        <Routes>
          <Route path="/relay-portal" element={<LocationEcho />} />
          <Route path="/desktop/devices" element={<RelayGate><p>Protected Devices</p></RelayGate>} />
        </Routes>
      </MemoryRouter>,
    );
    expect(screen.queryByText('Protected Devices')).toBeNull();
    expect(await screen.findByTestId('location')).toHaveTextContent('/relay-portal?returnTo=%2Fdesktop%2Fdevices');
  });

  it('redirects admin sessions on /desktop/devices to /relay-portal', async () => {
    state.session = { authenticated: true, user: { id: 'admin-1', username: 'root', role: 'admin' } };
    render(
      <MemoryRouter initialEntries={['/desktop/devices']}>
        <Routes>
          <Route path="/relay-portal" element={<LocationEcho />} />
          <Route path="/desktop/devices" element={<RelayGate><p>Protected Devices</p></RelayGate>} />
        </Routes>
      </MemoryRouter>,
    );
    expect(await screen.findByTestId('location')).toHaveTextContent('/relay-portal?returnTo=%2Fdesktop%2Fdevices');
  });

  it('redirects unauthenticated standalone WebDevicesRoute cleanly to /relay-portal without flashing Devices UI', async () => {
    render(
      <MemoryRouter initialEntries={['/desktop/devices']}>
        <Routes>
          <Route path="/relay-portal" element={<LocationEcho />} />
          <Route path="/desktop/devices" element={<WebDevicesRoute />} />
        </Routes>
      </MemoryRouter>,
    );
    expect(screen.queryByTestId('desktop-devices')).toBeNull();
    expect(await screen.findByTestId('location')).toHaveTextContent('/relay-portal?returnTo=%2Fdesktop%2Fdevices');
  });
});
