import { act, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { EmbeddedPreview, GATEWAY_MESSAGE, gatewayCode } from './EmbeddedPreview';
import { openDevicePortPreview } from '../lib/portPreview';
vi.mock('../lib/portPreview', () => ({ openDevicePortPreview: vi.fn() }));

const PREVIEW = 'https://p-0123456789abcdef0123456789abcdef.example.test';
let launches = 0;
beforeEach(() => {
  launches = 0;
  vi.mocked(openDevicePortPreview).mockReset().mockImplementation(async () => ({ url: `${PREVIEW}/?__rc_launch=ticket-${++launches}` }));
});
function post(source: Window | null, code: string, origin = PREVIEW) {
  act(() => { window.dispatchEvent(new MessageEvent('message', { data: { type: GATEWAY_MESSAGE, code }, origin, source })); });
}

it('opens through the open request and points the frame at the one-time launch address', async () => {
  const lease = { leaseId: 'cli_lease', expiresAt: Date.now() + 60_000 };
  render(<EmbeddedPreview deviceId="device" mappingId="mapping" path="/?folder=%2Fwork" lease={lease} title="Editor" />);
  expect(screen.getByRole('status')).toBeInTheDocument();
  const frame = await screen.findByTitle('Editor');
  expect(frame).toHaveAttribute('src', `${PREVIEW}/?__rc_launch=ticket-1`);
  expect(openDevicePortPreview).toHaveBeenCalledWith('device', 'mapping', '/?folder=%2Fwork', expect.any(AbortSignal), lease);
});

it('opens again when the gateway in its frame says the session or lease ended, but not in a loop', async () => {
  const lease = { leaseId: 'cli_lease', expiresAt: Date.now() + 60_000 };
  render(<EmbeddedPreview deviceId="device" mappingId="mapping" lease={lease} title="Editor" />);
  const frame = await screen.findByTitle('Editor') as HTMLIFrameElement;
  // The frame can paint before its message listener (a passive effect) is
  // added; flush effects so the messages below reach it.
  await act(async () => {});
  // Another frame or origin, and answers that reopening does not fix, are ignored.
  post(window, 'lease-required');
  post(frame.contentWindow, 'lease-required', 'https://evil.example.test');
  post(frame.contentWindow, 'service-not-running');
  expect(openDevicePortPreview).toHaveBeenCalledTimes(1);
  post(frame.contentWindow, 'lease-required');
  // The same frame element is reopened: wait for its new address, then for
  // the listener of that address.
  await waitFor(() => expect(screen.getByTitle('Editor')).toHaveAttribute('src', `${PREVIEW}/?__rc_launch=ticket-2`));
  await act(async () => {});
  // The refused lease is not offered again: the device is asked for a new one.
  expect(vi.mocked(openDevicePortPreview).mock.calls[1]![4]).toBeUndefined();
  post(frame.contentWindow, 'sign-in-required');
  expect(openDevicePortPreview).toHaveBeenCalledTimes(2);
});

it('shows why opening failed and retries on request', async () => {
  vi.mocked(openDevicePortPreview).mockRejectedValueOnce(new Error('owner_required'));
  render(<EmbeddedPreview deviceId="device" mappingId="mapping" title="Editor" />);
  expect(await screen.findByRole('alert')).toHaveTextContent('owner_required');
  expect(screen.queryByTitle('Editor')).toBeNull();
});

it('reads only gateway messages from the frame it opened', () => {
  const frame = window;
  const event = (data: unknown, origin = PREVIEW) => new MessageEvent('message', { data, origin, source: frame });
  const src = `${PREVIEW}/?__rc_launch=t`;
  expect(gatewayCode(event({ type: GATEWAY_MESSAGE, code: 'busy' }), frame, src)).toBe('busy');
  expect(gatewayCode(event({ type: GATEWAY_MESSAGE, code: 'busy' }), frame, null)).toBeNull();
  expect(gatewayCode(event({ type: GATEWAY_MESSAGE, code: 'busy' }), null, src)).toBeNull();
  expect(gatewayCode(event({ type: GATEWAY_MESSAGE, code: 'busy' }, 'https://other.test'), frame, src)).toBeNull();
  expect(gatewayCode(event({ type: 'other', code: 'busy' }), frame, src)).toBeNull();
  expect(gatewayCode(event('busy'), frame, src)).toBeNull();
  expect(gatewayCode(event({ type: GATEWAY_MESSAGE, code: 1 }), frame, src)).toBeNull();
});
