import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { AutomationRunDto, DeviceAutomationDto } from '@pockymoe/shared';
import { deviceRequest, fetchRelayPortal, relayModeActive, request } from '../lib/api';
import { automation } from '../lib/schedules/fixtures';
import { SchedulesContent } from './SchedulesPage';

vi.mock('../lib/api', () => {
  class ApiError extends Error {
    constructor(public statusCode: number, public payload: { message: string }) { super(payload.message); }
  }
  return {
    ApiError,
    relayModeActive: vi.fn(() => true),
    request: vi.fn(),
    deviceRequest: vi.fn(),
    fetchRelayPortal: vi.fn(),
  };
});

let pins: { deviceId: string; automationId: string }[];
let macAutomations: DeviceAutomationDto[];
let runsByAutomation: Record<string, AutomationRunDto[]>;

beforeEach(() => {
  setLocale('en', false);
  localStorage.clear();
  vi.mocked(relayModeActive).mockReturnValue(true);
  vi.mocked(fetchRelayPortal).mockReset().mockResolvedValue({
    user: { id: 'me' },
    devices: [
      { id: 'mac', ownerUserId: 'me', name: 'Mac', connected: true },
      { id: 'pc', ownerUserId: 'me', name: 'Gaming PC', connected: false },
      { id: 'theirs', ownerUserId: 'someone', name: 'Not mine', connected: true },
    ],
  } as never);
  pins = [{ deviceId: 'mac', automationId: 'b' }];
  macAutomations = [
    automation('a', {
      definition: {
        name: 'Nightly report',
        trigger: { kind: 'cron', expression: '30 2 * * *', timeZone: 'America/New_York' },
        action: { kind: 'prompt', text: 'Summarize nightly checks.' },
      },
      statistics: {
        triggerCount: 12, runCount: 10, executedActionCount: 9, runningActionCount: 0,
        promptTurnCount: 9, ambiguousTurnCount: 0, missingTurnCount: 0, unattributedRunCount: 0,
        usageTurnCount: 9, pricedTurnCount: 9, tokenUsage: null, priceEstimate: null,
      },
    }),
    automation('b', {
      definition: {
        name: 'Watch issues',
        trigger: { kind: 'interval', everySeconds: 1800 },
        action: { kind: 'notifyInbox', subject: 'Open issues', text: 'Review triage queue.' },
      },
    }),
  ];
  runsByAutomation = {
    a: [
      {
        id: 'run-1', automationId: 'a', occurrenceKey: 'k1', state: 'completed',
        scheduledAt: '2026-11-29T07:30:00Z', observedAt: '2026-11-29T07:30:00Z',
        missedCount: 0, pendingSteerId: null, turnId: 'turn-1', commandId: null,
        startedAt: '2026-11-29T07:30:01Z', completedAt: '2026-11-29T07:30:15Z',
        deliveryReceipt: null, error: null, attemptCount: 1,
      },
    ],
  };

  vi.mocked(request).mockReset().mockImplementation(async (input, init) => {
    expect(input).toBe('relay/account/preferences');
    if (init?.method === 'PATCH') pins = JSON.parse(String(init.body)).pinnedSchedules;
    return { pinnedSchedules: pins } as never;
  });

  vi.mocked(deviceRequest).mockReset().mockImplementation(async (device, input, init) => {
    const path = String(input);
    if (path === 'api/automations') return { automations: macAutomations } as never;
    if (path.includes('/runs?limit=5')) {
      const id = path.split('/automations/')[1]!.split('/')[0]!;
      return { runs: runsByAutomation[id] ?? [] } as never;
    }
    if (path.endsWith('/pause') && init?.method === 'POST') {
      const id = path.split('/automations/')[1]!.split('/')[0]!;
      macAutomations = macAutomations.map(item => item.id === id ? { ...item, state: 'paused', nextRunAt: null } : item);
      return macAutomations.find(item => item.id === id) as never;
    }
    if (path.endsWith('/resume') && init?.method === 'POST') {
      const id = path.split('/automations/')[1]!.split('/')[0]!;
      macAutomations = macAutomations.map(item => item.id === id ? { ...item, state: 'enabled' } : item);
      return macAutomations.find(item => item.id === id) as never;
    }
    if (path.endsWith('/run') && init?.method === 'POST') {
      return { alreadyPending: false } as never;
    }
    if (path.endsWith('/cancel') && init?.method === 'POST') {
      const id = path.split('/automations/')[1]!.split('/')[0]!;
      macAutomations = macAutomations.filter(item => item.id !== id);
      return {} as never;
    }
    if (path === 'api/threads') {
      return [{ id: 't-a', workspaceId: 'w', title: 'Thread a', createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-11-29T00:00:00Z' }] as never;
    }
    if (path === 'api/workspaces') {
      return [{ id: 'w', label: 'repo' }] as never;
    }
    if (path.endsWith('/preview')) {
      return { nextRuns: ['2030-01-01T07:30:00Z', '2030-01-02T07:30:00Z'] } as never;
    }
    throw new Error(`unexpected ${String(device)} ${path}`);
  });
});

function renderPage() {
  return render(<MemoryRouter><SchedulesContent /></MemoryRouter>);
}

it('lists pinned schedules first with quiet info mark, every device of the account, and an offline device', async () => {
  renderPage();
  const pinned = await screen.findByTestId('schedules-pinned');
  expect(within(pinned).getByText('Watch issues')).toBeInTheDocument();
  expect(within(pinned).getByText('Mac')).toBeInTheDocument();
  // Pin storage note moved out of toolbar onto the Pinned heading info mark.
  expect(screen.getByRole('button', { name: 'Where pins are saved' })).toHaveAttribute('title', 'Pins are saved to your account.');

  const mac = document.querySelector('[data-device="mac"]') as HTMLElement;
  await waitFor(() => expect(within(mac).getByText('Nightly report')).toBeInTheDocument());
  expect(within(mac).getByText('Every day at 02:30 · America/New_York')).toBeInTheDocument();
  expect(within(mac).getByText('2 schedules')).toBeInTheDocument();
  expect(within(mac).queryByText('Watch issues')).not.toBeInTheDocument();
  // The thread link includes workspace label · title.
  expect(within(mac).getByRole('link', { name: 'repo · Thread a' })).toHaveAttribute('href', '/devices/mac/threads/t-a');

  const pc = document.querySelector('[data-device="pc"]') as HTMLElement;
  expect(within(pc).getByText('Gaming PC')).toBeInTheDocument();
  expect(within(pc).getByText('Offline. Its schedules cannot be read until it reconnects.')).toBeInTheDocument();
  expect(document.querySelector('[data-device="theirs"]')).toBeNull();
});

it('omits the redundant single-device heading in local mode', async () => {
  vi.mocked(relayModeActive).mockReturnValue(false);
  pins = [];
  renderPage();
  await screen.findByText('Nightly report');
  expect(screen.queryByRole('heading', { name: /This device/ })).toBeNull();
});

it('toggles enable switch optimistically, reverts with ErrorMark on failure, and shows inline feedback after Run now', async () => {
  renderPage();
  await screen.findByText('Nightly report');

  const sw = screen.getByRole('switch', { name: 'Enable Nightly report' });
  expect(sw).toHaveAttribute('aria-checked', 'true');
  fireEvent.click(sw);
  expect(sw).toHaveAttribute('aria-checked', 'false');
  await waitFor(() => expect(vi.mocked(deviceRequest)).toHaveBeenCalledWith('mac', 'api/threads/t-a/automations/a/pause', { method: 'POST' }));

  // Make the next resume fail: switch should flip back to false and expose an ErrorMark.
  const baseImpl = vi.mocked(deviceRequest).getMockImplementation()!;
  vi.mocked(deviceRequest).mockImplementationOnce(async () => { throw new Error('device busy'); });
  fireEvent.click(sw);
  await waitFor(() => expect(sw).toHaveAttribute('aria-checked', 'false'));
  expect(await screen.findByRole('alert')).toHaveTextContent('device busy');
  vi.mocked(deviceRequest).mockImplementation(baseImpl);

  // Run now on Watch issues shows "Requested…" in place inside the last-run cell.
  fireEvent.click(screen.getByRole('button', { name: 'More actions for Watch issues' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Run now' }));
  const pinnedRow = screen.getByTestId('schedules-pinned').querySelector('[data-schedule-id="b"]') as HTMLElement;
  expect(await within(pinnedRow).findByTestId('schedule-last')).toHaveTextContent('Requested…');
});

it('expands one row at a time with prompt text, CopyButton, fetched runs, and statistics', async () => {
  renderPage();
  await screen.findByText('Nightly report');

  fireEvent.click(screen.getByRole('button', { name: 'Nightly report' }));
  const details = await screen.findByTestId('schedule-details');
  expect(within(details).getByText('Summarize nightly checks.')).toBeInTheDocument();
  expect(within(details).getByRole('button', { name: 'Copy prompt' })).toBeInTheDocument();
  expect(within(details).getByText('30 2 * * *')).toBeInTheDocument();
  await waitFor(() => expect(vi.mocked(deviceRequest)).toHaveBeenCalledWith(
    'mac',
    'api/threads/t-a/automations/a/runs?limit=5',
    expect.objectContaining({ cache: 'no-store' }),
  ));
  expect(await within(details).findByText('Completed')).toBeInTheDocument();
  expect(within(details).getByText('10')).toBeInTheDocument();
  expect(within(details).getByText('9')).toBeInTheDocument();

  // Opening a second row closes the first (accordion).
  fireEvent.click(screen.getByRole('button', { name: 'Watch issues' }));
  await waitFor(() => expect(screen.queryByText('Summarize nightly checks.')).toBeNull());
  expect(screen.getByText('Open issues')).toBeInTheDocument();
});

it('filters by state, omits zero segments, shows search when > 5 schedules, and clears filters', async () => {
  pins = [];
  macAutomations = [
    automation('1', { definition: { name: 'Alpha check', trigger: { kind: 'interval', everySeconds: 600 }, action: { kind: 'prompt', text: 'a' } } }),
    automation('2', { definition: { name: 'Beta sync', trigger: { kind: 'interval', everySeconds: 1200 }, action: { kind: 'prompt', text: 'b' } } }),
    automation('3', { definition: { name: 'Gamma job', trigger: { kind: 'interval', everySeconds: 1800 }, action: { kind: 'prompt', text: 'c' } } }),
    automation('4', { definition: { name: 'Delta run', trigger: { kind: 'interval', everySeconds: 2400 }, action: { kind: 'prompt', text: 'd' } } }),
    automation('5', { definition: { name: 'Epsilon alert', trigger: { kind: 'interval', everySeconds: 3000 }, action: { kind: 'prompt', text: 'e' } }, state: 'paused', nextRunAt: null, error: 'userStop' }),
    automation('6', { definition: { name: 'Zeta report', trigger: { kind: 'interval', everySeconds: 3600 }, action: { kind: 'prompt', text: 'f' } } }),
  ];
  renderPage();
  await screen.findByText('Alpha check');

  // Filter segments show counts.
  const filterGroup = screen.getByRole('group', { name: 'Filter schedules' });
  expect(within(filterGroup).getByRole('button', { name: /All\s*6/ })).toBeInTheDocument();
  expect(within(filterGroup).getByRole('button', { name: /Enabled\s*5/ })).toBeInTheDocument();
  expect(within(filterGroup).getByRole('button', { name: /Paused\s*1/ })).toBeInTheDocument();
  expect(within(filterGroup).getByRole('button', { name: /Needs attention\s*1/ })).toBeInTheDocument();

  fireEvent.click(within(filterGroup).getByRole('button', { name: /Needs attention/ }));
  expect(screen.getByText('Epsilon alert')).toBeInTheDocument();
  expect(screen.queryByText('Alpha check')).toBeNull();

  // Search box appears because there are > 5 schedules.
  const search = screen.getByRole('searchbox', { name: 'Search schedules' });
  fireEvent.change(search, { target: { value: 'no-such-rule' } });
  expect(screen.getByTestId('schedules-no-match')).toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: 'Clear filters' }));
  expect(screen.getByText('Alpha check')).toBeInTheDocument();
});

it('pins to the account, duplicates as a new schedule, and unpins a cancelled schedule', async () => {
  renderPage();
  await screen.findByText('Nightly report');
  fireEvent.click(screen.getByRole('button', { name: 'Pin Nightly report' }));
  await waitFor(() => expect(pins).toEqual([{ deviceId: 'mac', automationId: 'b' }, { deviceId: 'mac', automationId: 'a' }]));
  const pinned = screen.getByTestId('schedules-pinned');
  await waitFor(() => expect(within(pinned).getByText('Nightly report')).toBeInTheDocument());

  // Duplicate opens the new-schedule window prefilled as Daily 02:30.
  fireEvent.click(screen.getByRole('button', { name: 'More actions for Nightly report' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Duplicate as new schedule' }));
  const createDialog = await screen.findByRole('dialog', { name: 'New schedule' });
  expect(within(createDialog).getByLabelText('Name')).toHaveValue('Nightly report copy');
  expect(within(createDialog).getByLabelText('Prompt')).toHaveValue('Summarize nightly checks.');
  expect(within(createDialog).getByRole('button', { name: 'Daily' })).toHaveAttribute('aria-pressed', 'true');
  fireEvent.click(within(createDialog).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'New schedule' })).toBeNull());

  // Cancel unpins.
  fireEvent.click(screen.getByRole('button', { name: 'More actions for Watch issues' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Cancel schedule…' }));
  const confirmDialog = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
  fireEvent.click(within(confirmDialog).getByRole('button', { name: 'Cancel schedule' }));
  await waitFor(() => expect(vi.mocked(deviceRequest)).toHaveBeenCalledWith('mac', 'api/threads/t-b/automations/b/cancel', { method: 'POST' }));
  await waitFor(() => expect(pins).toEqual([{ deviceId: 'mac', automationId: 'a' }]));
});

it('gives every row control an accessible name with the schedule name, wires expand button ARIA, and keeps Tab order', async () => {
  macAutomations = [
    ...macAutomations,
    automation('c', {
      definition: {
        name: 'Failed job',
        trigger: { kind: 'cron', expression: '@daily', timeZone: 'UTC' },
        action: { kind: 'prompt', text: 'Retry' },
      },
      lastRun: {
        id: 'r-fail', automationId: 'c', occurrenceKey: 'kf', state: 'failed',
        scheduledAt: '2026-11-29T00:00:00Z', observedAt: '2026-11-29T00:00:00Z',
        missedCount: 0, pendingSteerId: null, turnId: null, commandId: null,
        startedAt: '2026-11-29T00:00:00Z', completedAt: '2026-11-29T00:01:00Z',
        deliveryReceipt: null, error: 'provider timeout', attemptCount: 1,
      },
    }),
  ];
  renderPage();
  await screen.findByText('Nightly report');

  const row = document.querySelector('[data-schedule-id="a"]') as HTMLElement;
  const expand = within(row).getByRole('button', { name: 'Nightly report' });
  const threadLink = within(row).getByRole('link', { name: 'repo · Thread a' });
  const toggle = within(row).getByRole('switch', { name: 'Enable Nightly report' });
  const pin = within(row).getByRole('button', { name: 'Pin Nightly report' });
  const menu = within(row).getByRole('button', { name: 'More actions for Nightly report' });

  // Expand control is a real button with aria-expanded and aria-controls referencing an existing element.
  expect(expand.tagName).toBe('BUTTON');
  expect(expand).toHaveAttribute('aria-expanded', 'false');
  const detailsId = expand.getAttribute('aria-controls');
  expect(detailsId).toBeTruthy();
  const detailsRegion = document.getElementById(detailsId!);
  expect(detailsRegion).not.toBeNull();
  expect(detailsRegion).toHaveAttribute('hidden');

  // Thread link exposes full text in title for ellipsis truncation.
  expect(threadLink).toHaveAttribute('title', 'repo · Thread a');

  // Exact DOM Tab order inside a row: expand, thread link, switch, pin, menu.
  const tabbable = Array.from(row.querySelectorAll<HTMLElement>('button:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])'))
    .filter(el => !el.closest('[hidden]'));
  expect(tabbable).toEqual([expand, threadLink, toggle, pin, menu]);

  // Clicking expand flips aria-expanded and reveals the referenced details element.
  fireEvent.click(expand);
  expect(expand).toHaveAttribute('aria-expanded', 'true');
  expect(detailsRegion).not.toHaveAttribute('hidden');

  // Row-level ErrorMark on a failed run also includes the schedule's name in its accessible name.
  const failedRow = document.querySelector('[data-schedule-id="c"]') as HTMLElement;
  expect(within(failedRow).getByRole('button', { name: 'Failed job: why this failed' })).toBeInTheDocument();
  expect(within(failedRow).getByText('Every day at 00:00 · UTC')).toBeInTheDocument();
});
