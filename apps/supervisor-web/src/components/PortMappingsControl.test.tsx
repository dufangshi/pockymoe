import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { PortMappingsControl, parseLocalPreviewLink } from './PortMappingsControl';
import { AppShellNavContext, type AppShellNavContextValue } from './AppShellNavContext';
import { ApiError, fetchRuntimeConfig, request } from '../lib/api';
import { announcePortsChanged } from '../lib/portMappingCount';
import { clearDeviceResourceCache } from '../lib/useDeviceResource';

vi.mock('../lib/api', () => ({
  request: vi.fn(), fetchRuntimeConfig: vi.fn(), relayModeActive: () => true,
  ApiError: class extends Error { constructor(public statusCode: number, payload: { message: string }) { super(payload.message); } },
}));
type RuntimeConfig = Awaited<ReturnType<typeof fetchRuntimeConfig>>;
beforeEach(() => { vi.mocked(fetchRuntimeConfig).mockResolvedValue({ appVersion: '0.14.56' } as RuntimeConfig); });
afterEach(() => { cleanup(); clearDeviceResourceCache(); vi.restoreAllMocks(); vi.mocked(request).mockReset(); });

describe('device port mappings', () => {
  it('keeps the local path, query and fragment and rejects other origins/schemes', () => {
    expect(parseLocalPreviewLink('http://localhost:4013/a?q=1#b')).toEqual({ port: 4013, path: '/a?q=1#b' });
    expect(parseLocalPreviewLink('127.0.0.1:8080')).toEqual({ port: 8080, path: '/' });
    expect(parseLocalPreviewLink('http://[::1]:8080/')).toEqual({ port: 8080, path: '/' });
    for (const href of ['https://localhost:4013', 'http://localhost.evil:4013', 'http://user:pass@localhost:4013', 'http://localhost:0', 'http://192.168.1.1:4013', 'javascript:alert(1)', '/workspace/file']) {
      expect(parseLocalPreviewLink(href)).toBeNull();
    }
  });

  it('asks before enabling a chat link and uses the owner launch endpoint', async () => {
    const mapping = { id: 'a'.repeat(32), port: 4013, label: '', createdAt: new Date().toISOString() };
    vi.mocked(request).mockImplementation(async (url, init) => {
      if (String(url).endsWith('/config')) return { available: true };
      if (String(url).endsWith('/lease')) return { leaseId: 'test-lease', expiresAt: Date.now() + 10000 };
      if (String(url).includes('/open?')) return { url: 'https://p-preview.example/a?q=1#b' };
      if (init?.method === 'POST') return mapping;
      return { mappings: [] };
    });
    const replace = vi.fn();
    vi.spyOn(window, 'open').mockReturnValue({ opener: window, location: { replace }, close: vi.fn() } as unknown as Window);
    render(<><PortMappingsControl deviceId="device-1" /><div className="thread-timeline-surface"><a href="http://localhost:4013/a?q=1#b">Test website</a></div></>);
    fireEvent.click(screen.getByText('Test website'));
    expect(screen.getByRole('dialog', { name: 'Open device web service?' })).toBeVisible();
    expect(vi.mocked(request).mock.calls.some(([, init]) => init?.method === 'POST')).toBe(false);
    await waitFor(() => expect(screen.getByRole('button', { name: 'Enable and open' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: 'Enable and open' }));
    await waitFor(() => expect(replace).toHaveBeenCalledWith('https://p-preview.example/a?q=1#b'));
    expect(request).toHaveBeenCalledWith(`relay/devices/device-1/api/port-mappings/${mapping.id}/lease`, expect.objectContaining({ method: 'POST' }));
    expect(request).toHaveBeenCalledWith(`relay/devices/device-1/port-mappings/${mapping.id}/open?lease=test-lease`, expect.objectContaining({ method: 'POST', body: JSON.stringify({ path: '/a?q=1#b' }) }));
  });

  it('shows configuration failure without creating a mapping, and allows stopping an existing one', async () => {
    const mapping = { id: 'a'.repeat(32), port: 4013, label: 'Test website', createdAt: new Date().toISOString() };
    vi.mocked(request).mockImplementation(async (url, init) => String(url).endsWith('/config') ? { available: false } : init?.method === 'DELETE' ? {} : { mappings: [mapping] });
    render(<PortMappingsControl deviceId="device-1" embedded />);
    // The reason is a mark after the disabled Enable button; a tap shows it.
    fireEvent.click(await screen.findByRole('button', { name: 'Why it is unavailable' }));
    expect(screen.getByText('Port previews are not configured on this Relay yet.')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Enable' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
    const confirm = await screen.findByRole('dialog', { name: /Stop mapping/ });
    fireEvent.click(within(confirm).getByRole('button', { name: 'Stop' }));
    await waitFor(() => expect(screen.queryByText('Test website')).not.toBeInTheDocument());
    expect(request).toHaveBeenCalledWith(`relay/devices/device-1/api/port-mappings/${mapping.id}`, expect.objectContaining({ method: 'DELETE' }));
  });

  it('only shares on explicit submission, separates addresses and revokes without stopping', async () => {
    const mapping = { id: 'a'.repeat(32), port: 4013, label: 'Site', health: 'online', sharing: { canShare: true, mode: 'private' } };
    const guest = `https://p-${'b'.repeat(32)}.example.test/`;
    let listed: object[] = [mapping];
    vi.mocked(request).mockImplementation(async (url, init) => {
      if (String(url).endsWith('/config')) return { available: true, baseUrl: 'https://example.test/' };
      if (String(url).endsWith('/check')) { listed = []; return { stopped: true }; }
      if (String(url).endsWith('/share')) {
        const { mode } = JSON.parse(String(init?.body));
        listed = [mode === 'private' ? mapping : { ...mapping, sharing: { canShare: true, mode, url: guest } }];
        return listed[0];
      }
      return { mappings: listed };
    });
    render(<PortMappingsControl deviceId="sample" embedded />);
    fireEvent.click(await screen.findByRole('button', { name: 'Private' }));
    fireEvent.click(screen.getByRole('button', { name: 'Public' }));
    expect(screen.getByText(/Anyone with the link/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Passphrase' }));
    expect(screen.getByRole('button', { name: 'Create guest link' })).toBeDisabled();
    fireEvent.change(screen.getByLabelText(/at least 8/), { target: { value: 'temporary secret' } });
    expect(vi.mocked(request).mock.calls.every(([, init]) => !init?.method)).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Create guest link' }));
    expect(await screen.findByRole('link')).toHaveAttribute('href', guest);
    expect(screen.getByLabelText(/at least 8/)).toHaveValue('');
    expect(screen.getByRole('button', { name: 'Copy private address' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Copy guest link' })).toBeVisible();
    expect(request).toHaveBeenCalledWith(`relay/devices/sample/api/port-mappings/${mapping.id}/share`, expect.objectContaining({ method: 'POST', body: JSON.stringify({ mode: 'password', password: 'temporary secret' }) }));
    fireEvent.click(screen.getByRole('button', { name: 'Private' }));
    fireEvent.click(screen.getByRole('button', { name: 'Revoke guest link' }));
    await waitFor(() => expect(screen.queryByRole('link')).toBeNull());
    fireEvent.click(screen.getByRole('button', { name: 'Check now' }));
    await screen.findByText('No enabled ports.');
  });

  const legacy = { id: 'a'.repeat(32), port: 4013, label: 'Site', createdAt: 'now' };
  const current = { ...legacy, health: 'online', sharing: { canShare: true, mode: 'private' } };
  it.each([
    { name: 'mappings without health and sharing', mappings: [legacy], appVersion: '0.14.56', shown: true },
    { name: 'an empty list on 0.14.53', mappings: [], appVersion: '0.14.53', shown: true },
    { name: 'an empty list on 0.14.54', mappings: [], appVersion: '0.14.54', shown: false },
    { name: 'an empty list and an unreadable version', mappings: [], appVersion: 'dev', shown: false },
    { name: 'current mappings', mappings: [current], appVersion: '0.14.56', shown: false },
  ])('says an older device needs an update, and leads there: $name', async ({ mappings, appVersion, shown }) => {
    vi.mocked(fetchRuntimeConfig).mockResolvedValue({ appVersion } as RuntimeConfig);
    vi.mocked(request).mockImplementation(async url => String(url).endsWith('/config') ? { available: true } : { mappings });
    const openDeviceSettings = vi.fn();
    render(<AppShellNavContext.Provider value={{ openDeviceSettings } as unknown as AppShellNavContextValue}><PortMappingsControl deviceId="device-1" embedded /></AppShellNavContext.Provider>);
    await waitFor(() => expect(screen.getByRole('button', { name: 'Enable' })).toBeEnabled());
    if (!shown) {
      if (!mappings.length) await waitFor(() => expect(fetchRuntimeConfig).toHaveBeenCalledWith('device-1'));
      expect(screen.queryByTestId('ports-update-notice')).toBeNull();
      return;
    }
    expect(await screen.findByText('Update the device to enable public sharing and automatic health checks.')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Update device' }));
    expect(openDeviceSettings).toHaveBeenCalledWith('device-1', 'device');
  });

  it('says a device without port mappings needs an update', async () => {
    vi.mocked(request).mockImplementation(async url => {
      if (String(url).endsWith('/config')) return { available: true };
      throw new ApiError(404, { code: 'not_found', message: 'Not found' });
    });
    render(<PortMappingsControl deviceId="device-1" embedded />);
    expect(await screen.findByText('Update the device to enable port mappings.')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Enable' })).toBeDisabled();
    expect(screen.queryByRole('button', { name: 'Why it is unavailable' })).toBeNull();
  });

  const site = {
    id: 'a'.repeat(32), port: 4013, label: 'Site', createdAt: 'now', source: 'cli', health: 'online', forwarding: 'online', active: true,
    persistent: false, paused: null, sharing: { canShare: true, durable: true, mode: 'private' },
  };
  const guest = `https://p-${'b'.repeat(32)}.example.test/`;
  /** A device that answers each operation with `answers`, and lists what it last answered. */
  function device(first: object, answers: Record<string, (body: Record<string, unknown>) => object>) {
    let current = first;
    const sent: [string, Record<string, unknown>][] = [];
    vi.mocked(request).mockImplementation(async (url, init) => {
      const operation = String(url).split('/').pop()!;
      if (operation === 'config') return { available: true, baseUrl: 'https://example.test/' };
      if (init?.method !== 'POST') return { mappings: [current] };
      const body = init.body ? JSON.parse(String(init.body)) as Record<string, unknown> : {};
      sent.push([operation, body]);
      const result = answers[operation]!(body);
      if (!('confirmationRequired' in result)) current = result;
      return result;
    });
    return sent;
  }
  const grant = (body: Record<string, unknown>) => body.mode === 'private' ? site : {
    ...site, persistent: body.expiresInSeconds === null,
    sharing: { ...site.sharing, mode: body.mode, url: guest, expiresAt: body.expiresInSeconds === null ? null : Date.now() + Number(body.expiresInSeconds) * 1000 },
  };
  async function choose(label: string, option: string) {
    fireEvent.click(screen.getByRole('combobox', { name: label }));
    fireEvent.click(await screen.findByRole('option', { name: option }));
  }

  it('shares without an end unless one is chosen, says what that keeps, and changes only the date', async () => {
    const sent = device(site, { grant });
    render(<PortMappingsControl deviceId="device-1" embedded />);
    expect(await screen.findByText('Temporary')).toBeVisible();
    expect(screen.getByText('From the CLI')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Private' }));
    fireEvent.click(screen.getByRole('button', { name: 'Public' }));
    expect(screen.getByText(/until you revoke it, and this mapping becomes long-term/)).toBeVisible();
    expect(sent).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: 'Create guest link' }));
    expect(await screen.findByRole('link')).toHaveAttribute('href', guest);
    expect(sent).toEqual([['grant', { mode: 'public', expiresInSeconds: null }]]);
    expect(screen.getByText('Long-term')).toBeVisible();
    expect(screen.getAllByText('Guests until revoked')).toHaveLength(2);

    fireEvent.click(screen.getByRole('button', { name: 'Passphrase' }));
    fireEvent.change(screen.getByLabelText(/at least 8/), { target: { value: 'temporary secret' } });
    await choose('Lasts', 'Custom…');
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Duration' }), { target: { value: '0' } });
    expect(screen.getByRole('button', { name: 'Replace guest link' })).toBeDisabled();
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Duration' }), { target: { value: '3' } });
    await choose('Unit', 'days');
    fireEvent.click(screen.getByRole('button', { name: 'Replace guest link' }));
    await waitFor(() => expect(sent[1]).toEqual(['grant', { mode: 'password', password: 'temporary secret', expiresInSeconds: 259200 }]));
    // The passphrase stays when it is left blank.
    await waitFor(() => expect(screen.getByRole('button', { name: 'Save access' })).toBeEnabled());
    await choose('Lasts', '7 days');
    fireEvent.click(screen.getByRole('button', { name: 'Save access' }));
    await waitFor(() => expect(sent[2]).toEqual(['grant', { mode: 'password', expiresInSeconds: 604800 }]));
  });

  it.each([{ durable: undefined, words: /Update the device to choose/ }, { durable: false, words: /Update the Relay to choose/ }])('asks an older end ($durable) only for the eight hours it knows', async ({ durable, words }) => {
    const older = { ...site, sharing: { canShare: true, mode: 'private', ...(durable === undefined ? {} : { durable }) } };
    const sent = device(older, { share: () => older });
    render(<PortMappingsControl deviceId="device-1" embedded />);
    fireEvent.click(await screen.findByRole('button', { name: 'Private' }));
    fireEvent.click(screen.getByRole('button', { name: 'Public' }));
    expect(screen.queryByRole('combobox', { name: 'Lasts' })).toBeNull();
    expect(screen.getByText(/Valid for 8 hours/)).toBeVisible();
    expect(screen.getByText(words)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Create guest link' }));
    await waitFor(() => expect(sent).toEqual([['share', { mode: 'public' }]]));
  });

  it('keeps a temporary mapping long-term in place', async () => {
    const sent = device(site, { promote: () => ({ ...site, persistent: true }) });
    render(<PortMappingsControl deviceId="device-1" embedded />);
    fireEvent.click(await screen.findByRole('button', { name: 'Keep long-term' }));
    expect(await screen.findByText('Long-term')).toBeVisible();
    expect(sent).toEqual([['promote', {}]]);
    expect(screen.queryByRole('button', { name: 'Keep long-term' })).toBeNull();
  });

  const paused = {
    ...site, persistent: true, active: false, health: 'unreachable', forwarding: 'paused', paused: { reason: 'serviceChanged', since: 1 },
    sharing: { ...site.sharing, mode: 'public', url: guest, expiresAt: null },
  };
  it('binds a paused mapping again only after showing the new service and what opens', async () => {
    const resumed = { ...paused, active: true, health: 'online', forwarding: 'online', paused: null };
    const sent = device(paused, {
      rebind: body => body.confirm ? resumed : {
        confirmationRequired: true, confirm: 'token', service: { port: 4013, unit: null, processes: [{ pid: 42, name: 'node' }] },
        restores: { sharing: paused.sharing },
      },
    });
    render(<PortMappingsControl deviceId="device-1" embedded />);
    fireEvent.click(await screen.findByRole('button', { name: 'Paused' }));
    expect(screen.getByText(/Another service or process took this port/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Bind again' }));
    let dialog = await screen.findByRole('dialog', { name: 'Bind to the service running now?' });
    expect(dialog).toHaveTextContent('127.0.0.1:4013 is now served by node (PID 42).');
    expect(dialog).toHaveTextContent('The existing guest link (Public, until revoked) will open this service at once');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Bind again' })).toBeEnabled());
    expect(sent).toEqual([['rebind', {}]]);
    fireEvent.click(screen.getByRole('button', { name: 'Bind again' }));
    dialog = await screen.findByRole('dialog', { name: 'Bind to the service running now?' });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Bind again' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Bind again' })).toBeNull());
    expect(sent.slice(1)).toEqual([['rebind', {}], ['rebind', { confirm: 'token' }]]);
  });

  it('follows the device while open, and does not show an old state as the present one', async () => {
    device(site, {});
    render(<PortMappingsControl deviceId="device-1" embedded />);
    expect(await screen.findByText('Online')).toBeVisible();
    vi.mocked(request).mockResolvedValue({ mappings: [paused] });
    act(() => announcePortsChanged('device-1'));
    expect(await screen.findByRole('button', { name: 'Bind again' })).toBeVisible();
    vi.mocked(request).mockRejectedValue(new Error('offline'));
    act(() => announcePortsChanged('device-1'));
    expect(await screen.findByText('Unknown')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Bind again' })).toBeNull();
  });
});
