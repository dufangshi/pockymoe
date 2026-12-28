import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { PortMappingsControl, parseLocalPreviewLink } from './PortMappingsControl';
import { AppShellNavContext, type AppShellNavContextValue } from './AppShellNavContext';
import { ApiError, fetchRuntimeConfig, request } from '../lib/api';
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
    vi.mocked(request).mockImplementation(async (url, init) => {
      if (String(url).endsWith('/config')) return { available: true, baseUrl: 'https://example.test/' };
      if (String(url).endsWith('/check')) return { stopped: true };
      if (String(url).endsWith('/share')) {
        const { mode } = JSON.parse(String(init?.body));
        return mode === 'private' ? mapping : { ...mapping, sharing: { canShare: true, mode, url: guest } };
      }
      return { mappings: [mapping] };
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
});
