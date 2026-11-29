import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { deviceRequest, request } from '../lib/api';
import { automation } from '../lib/schedules/fixtures';
import { SchedulesContent } from './SchedulesPage';

vi.mock('../lib/api', () => {
  class ApiError extends Error {
    constructor(public statusCode: number, public payload: { message: string }) { super(payload.message); }
  }
  return {
    ApiError,
    relayModeActive: () => true,
    request: vi.fn(),
    deviceRequest: vi.fn(),
    fetchRelayPortal: vi.fn(async () => ({
      user: { id: 'me' },
      devices: [
        { id: 'mac', ownerUserId: 'me', name: 'Mac', connected: true },
        { id: 'pc', ownerUserId: 'me', name: 'Gaming PC', connected: false },
        { id: 'theirs', ownerUserId: 'someone', name: 'Not mine', connected: true },
      ],
    })),
  };
});

let pins: { deviceId: string; automationId: string }[];
beforeEach(() => {
  setLocale('en', false);
  localStorage.clear();
  pins = [{ deviceId: 'mac', automationId: 'b' }];
  vi.mocked(request).mockReset().mockImplementation(async (input, init) => {
    expect(input).toBe('relay/account/preferences');
    if (init?.method === 'PATCH') pins = JSON.parse(String(init.body)).pinnedSchedules;
    return { pinnedSchedules: pins } as never;
  });
  vi.mocked(deviceRequest).mockReset().mockImplementation(async (device, input, init) => {
    expect(device).toBe('mac');
    if (input === 'api/automations') return { automations: [
      automation('a', { definition: { name: 'Nightly report', trigger: { kind: 'cron', expression: '30 2 * * *', timeZone: 'America/New_York' }, action: { kind: 'prompt', text: 'x' } } }),
      automation('b', { definition: { name: 'Watch issues', trigger: { kind: 'interval', everySeconds: 1800 }, action: { kind: 'notifyInbox', subject: 's', text: '' } } }),
    ] } as never;
    if (String(input).endsWith('/cancel') && init?.method === 'POST') return {} as never;
    throw new Error(`unexpected ${String(input)}`);
  });
});

function renderPage() {
  return render(<MemoryRouter><SchedulesContent /></MemoryRouter>);
}

it('lists pinned schedules first, every device of the account, and an offline device as unavailable', async () => {
  renderPage();
  const pinned = await screen.findByTestId('schedules-pinned');
  expect(within(pinned).getByText('Watch issues')).toBeInTheDocument();
  expect(within(pinned).getByText('Mac')).toBeInTheDocument();
  const mac = document.querySelector('[data-device="mac"]') as HTMLElement;
  await waitFor(() => expect(within(mac).getByText('Nightly report')).toBeInTheDocument());
  expect(within(mac).getByText('Every day at 02:30 (America/New_York)')).toBeInTheDocument();
  expect(within(mac).getByText('2 schedules')).toBeInTheDocument();
  expect(within(mac).queryByText('Watch issues')).not.toBeInTheDocument();
  // The offline device keeps its section and says why nothing is listed.
  const pc = document.querySelector('[data-device="pc"]') as HTMLElement;
  expect(within(pc).getByText('Gaming PC')).toBeInTheDocument();
  expect(within(pc).getByText('Offline. Its schedules cannot be read until it reconnects.')).toBeInTheDocument();
  // Someone else's device is not part of this account's view.
  expect(document.querySelector('[data-device="theirs"]')).toBeNull();
  expect(vi.mocked(deviceRequest).mock.calls.every(([device]) => device === 'mac')).toBe(true);
  // The thread is a link to it on its device.
  expect(within(mac).getByRole('link', { name: 'Thread a' })).toHaveAttribute('href', '/devices/mac/threads/t-a');
});

it('pins to the account and unpins a cancelled schedule', async () => {
  renderPage();
  await screen.findByText('Nightly report');
  fireEvent.click(screen.getByRole('button', { name: 'Pin Nightly report' }));
  await waitFor(() => expect(pins).toEqual([{ deviceId: 'mac', automationId: 'b' }, { deviceId: 'mac', automationId: 'a' }]));
  const pinned = screen.getByTestId('schedules-pinned');
  await waitFor(() => expect(within(pinned).getByText('Nightly report')).toBeInTheDocument());

  fireEvent.click(screen.getByRole('button', { name: 'More actions for Watch issues' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Cancel schedule…' }));
  const dialog = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel schedule' }));
  await waitFor(() => expect(vi.mocked(deviceRequest)).toHaveBeenCalledWith('mac', 'api/threads/t-b/automations/b/cancel', { method: 'POST' }));
  await waitFor(() => expect(pins).toEqual([{ deviceId: 'mac', automationId: 'a' }]));
});
