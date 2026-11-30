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

it('cancels an orphaned deleted-thread row via POST /api/automations/cancel, disables its switch, and translates pluginSettingsDisabled', async () => {
  pins = [];
  macAutomations = [
    automation('orphan', {
      state: 'paused',
      nextRunAt: null,
      thread: null,
      error: 'targetUnavailable',
      definition: {
        name: 'Content Quality reply polishing',
        trigger: { kind: 'threadEnded', sourceThreadId: 't-gone' },
        action: { kind: 'pluginAction', pluginId: 'content-quality', action: 'polish' },
      },
    }),
    automation('plugin-off', {
      state: 'paused',
      nextRunAt: null,
      error: 'pluginSettingsDisabled',
      definition: {
        name: 'Auto polish',
        trigger: { kind: 'threadEnded', sourceThreadId: 't-live' },
        action: { kind: 'pluginAction', pluginId: 'content-quality', action: 'polish' },
      },
    }),
    automation('closed-row', {
      state: 'paused',
      nextRunAt: null,
      error: 'targetUnavailable',
      thread: { id: 't-closed', title: 'Old fix', workspaceId: 'w', workspaceLabel: 'repo', closed: true },
      definition: {
        name: 'Closed thread watch',
        trigger: { kind: 'threadEnded', sourceThreadId: 't-closed' },
        action: { kind: 'prompt', text: 'Check' },
      },
    }),
  ];

  const baseImpl = vi.mocked(deviceRequest).getMockImplementation()!;
  vi.mocked(deviceRequest).mockImplementation(async (device, input, init) => {
    if (String(input) === 'api/automations/cancel' && init?.method === 'POST') {
      const { ids } = JSON.parse(String(init.body)) as { ids: string[] };
      macAutomations = macAutomations.filter(item => !ids.includes(item.id));
      return { results: ids.map(id => ({ id, status: 'cancelled' })) } as never;
    }
    return baseImpl(device, input, init);
  });

  renderPage();
  await screen.findByText('Content Quality reply polishing');

  // pluginSettingsDisabled is translated, never shown as a raw code.
  expect(screen.getByText('Paused: plugin setting disabled')).toBeInTheDocument();
  expect(screen.queryByText(/pluginSettingsDisabled/)).toBeNull();

  // Orphan row and closed-thread paused row have disabled switches with clear unavailable reasons.
  const orphanRow = document.querySelector('[data-schedule-id="orphan"]') as HTMLElement;
  expect(within(orphanRow).getByRole('switch')).toBeDisabled();
  expect(within(orphanRow).getByRole('button', { name: 'Content Quality reply polishing: why this is unavailable' })).toBeInTheDocument();

  const closedRow = document.querySelector('[data-schedule-id="closed-row"]') as HTMLElement;
  expect(within(closedRow).getByRole('switch')).toBeDisabled();

  // Single-row menu on the deleted-thread row allows Cancel schedule… and uses POST api/automations/cancel.
  fireEvent.click(within(orphanRow).getByRole('button', { name: 'More actions for Content Quality reply polishing' }));
  expect(await screen.findByRole('menuitem', { name: 'Run now' })).toBeDisabled();
  expect(screen.getByRole('menuitem', { name: 'Open thread' })).toBeDisabled();
  const cancelItem = screen.getByRole('menuitem', { name: 'Cancel schedule…' });
  expect(cancelItem).not.toBeDisabled();
  fireEvent.click(cancelItem);

  const confirmDialog = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
  fireEvent.click(within(confirmDialog).getByRole('button', { name: 'Cancel schedule' }));

  await waitFor(() => expect(vi.mocked(deviceRequest)).toHaveBeenCalledWith(
    'mac',
    'api/automations/cancel',
    { method: 'POST', body: JSON.stringify({ ids: ['orphan'] }) },
  ));
  await waitFor(() => expect(screen.queryByText('Content Quality reply polishing')).toBeNull());
});

it('handles bulk selection across two devices, Shift+click range, Esc exit, offline disabled checkboxes, and 404 partial failures', async () => {
  pins = [];
  vi.mocked(fetchRelayPortal).mockResolvedValue({
    user: { id: 'me' },
    devices: [
      { id: 'mac', ownerUserId: 'me', name: 'Mac', connected: true },
      { id: 'old', ownerUserId: 'me', name: 'Old Linux', connected: true },
      { id: 'pc', ownerUserId: 'me', name: 'Gaming PC', connected: false },
    ],
  } as never);
  localStorage.setItem('pockymoe.schedules.lastSeen.v1', JSON.stringify({
    me: { pc: { at: '2026-11-29T00:00:00Z', automations: [automation('cached-1', { definition: { name: 'Cached job', trigger: { kind: 'interval', everySeconds: 3600 }, action: { kind: 'prompt', text: '' } } })] } },
  }));

  let oldAutomations: DeviceAutomationDto[] = [
    automation('old-1', { state: 'paused', nextRunAt: null, thread: null, definition: { name: 'Legacy orphan', trigger: { kind: 'interval', everySeconds: 3600 }, action: { kind: 'prompt', text: 'x' } } }),
  ];
  macAutomations = [
    automation('m1', { definition: { name: 'Mac one', trigger: { kind: 'interval', everySeconds: 600 }, action: { kind: 'prompt', text: '1' } } }),
    automation('m2', { definition: { name: 'Mac two', trigger: { kind: 'interval', everySeconds: 1200 }, action: { kind: 'prompt', text: '2' } } }),
    automation('m3', { state: 'paused', nextRunAt: null, thread: null, definition: { name: 'Mac orphan', trigger: { kind: 'interval', everySeconds: 1800 }, action: { kind: 'prompt', text: '3' } } }),
  ];

  const { ApiError } = await import('../lib/api');
  vi.mocked(deviceRequest).mockImplementation(async (device, input, init) => {
    const path = String(input);
    if (path === 'api/automations') {
      return { automations: device === 'mac' ? macAutomations : oldAutomations } as never;
    }
    if (path === 'api/automations/cancel' && init?.method === 'POST') {
      if (device === 'old') throw new ApiError(404, { message: 'Not Found' } as never);
      const { ids } = JSON.parse(String(init.body)) as { ids: string[] };
      macAutomations = macAutomations.filter(item => !ids.includes(item.id));
      return { results: ids.map(id => ({ id, status: 'cancelled' })) } as never;
    }
    if (path === 'api/automations/pause' && init?.method === 'POST') {
      const { ids } = JSON.parse(String(init.body)) as { ids: string[] };
      macAutomations = macAutomations.map(item => ids.includes(item.id) ? { ...item, state: 'paused', nextRunAt: null } : item);
      return { results: ids.map(id => ({ id, status: 'paused' })) } as never;
    }
    throw new Error(`unexpected ${String(device)} ${path}`);
  });

  renderPage();
  await screen.findByText('Mac one');
  await screen.findByText('Legacy orphan');
  await screen.findByText('Cached job');

  // Orphan suggestion banner appears with count across online devices (m3 + old-1 = 2).
  const banner = screen.getByTestId('schedules-orphan-banner');
  expect(banner).toHaveTextContent("2 schedules' threads no longer exist");

  // Enter selection mode via toolbar Select button.
  const selectBtn = screen.getByTestId('schedules-select-toggle');
  fireEvent.click(selectBtn);
  const toolbar = screen.getByRole('toolbar', { name: 'Bulk schedule actions' });
  expect(within(toolbar).getByTestId('schedules-selected-count')).toHaveTextContent('0 selected');

  // Offline cached row checkbox is disabled.
  expect(screen.getByRole('checkbox', { name: 'Select Cached job' })).toBeDisabled();

  // Select m1, then Shift+click m3 -> selects m1, m2, m3 in range!
  fireEvent.click(screen.getByRole('checkbox', { name: 'Select Mac one' }));
  const m3Row = document.querySelector('[data-schedule-id="m3"] .schedule-row-bar') as HTMLElement;
  fireEvent.click(m3Row, { shiftKey: true });
  expect(within(toolbar).getByTestId('schedules-selected-count')).toHaveTextContent('3 selected');

  // Also select old-1 across the second device.
  fireEvent.click(screen.getByRole('checkbox', { name: 'Select Legacy orphan' }));
  expect(within(toolbar).getByTestId('schedules-selected-count')).toHaveTextContent('4 selected');

  // Cancel schedules… shows one shared confirmation listing count and both devices.
  fireEvent.click(within(toolbar).getByRole('button', { name: 'Cancel schedules…' }));
  const confirmDialog = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
  expect(confirmDialog).toHaveTextContent('4 schedules across 2 devices (Mac: 3, Old Linux: 1)');
  fireEvent.click(within(confirmDialog).getByRole('button', { name: 'Cancel 4 schedules' }));

  // Mac's 3 rows succeed and disappear; Old Linux's row fails with 404, stays selected with ErrorMark!
  await waitFor(() => expect(screen.queryByText('Mac one')).toBeNull());
  expect(screen.queryByText('Mac two')).toBeNull();
  expect(screen.queryByText('Mac orphan')).toBeNull();
  expect(screen.getByText('Legacy orphan')).toBeInTheDocument();
  expect(screen.getByRole('checkbox', { name: 'Select Legacy orphan' })).toBeChecked();
  expect(await screen.findByRole('alert')).toHaveTextContent('Update this device to cancel schedules whose thread was deleted.');

  // Esc exits selection mode and restores focus to the Select button.
  fireEvent.keyDown(window, { key: 'Escape' });
  await waitFor(() => expect(screen.queryByTestId('schedules-bulk-bar')).toBeNull());
  await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('schedules-select-toggle')));
});

it('reaches Needs attention cleanup in three clicks (filter -> Select all -> Cancel schedules)', async () => {
  pins = [];
  macAutomations = [
    automation('ok', { definition: { name: 'Healthy job', trigger: { kind: 'interval', everySeconds: 600 }, action: { kind: 'prompt', text: 'ok' } } }),
    automation('bad-1', { state: 'paused', nextRunAt: null, error: 'pluginSettingsDisabled', definition: { name: 'Polish 1', trigger: { kind: 'threadEnded', sourceThreadId: 't1' }, action: { kind: 'pluginAction', pluginId: 'content-quality', action: 'polish' } } }),
    automation('bad-2', { state: 'paused', nextRunAt: null, thread: null, definition: { name: 'Polish 2', trigger: { kind: 'threadEnded', sourceThreadId: 't2' }, action: { kind: 'pluginAction', pluginId: 'content-quality', action: 'polish' } } }),
  ];
  const baseImpl = vi.mocked(deviceRequest).getMockImplementation()!;
  vi.mocked(deviceRequest).mockImplementation(async (device, input, init) => {
    if (String(input) === 'api/automations/cancel' && init?.method === 'POST') {
      const { ids } = JSON.parse(String(init.body)) as { ids: string[] };
      macAutomations = macAutomations.filter(item => !ids.includes(item.id));
      return { results: ids.map(id => ({ id, status: 'cancelled' })) } as never;
    }
    return baseImpl(device, input, init);
  });

  renderPage();
  await screen.findByText('Healthy job');

  // Click 1: Needs attention filter.
  fireEvent.click(within(screen.getByRole('group', { name: 'Filter schedules' })).getByRole('button', { name: /Needs attention/ }));
  // Click 2: Select all (enters selection mode with all 2 attention rows selected).
  fireEvent.click(screen.getByTestId('schedules-attention-select-all'));
  // Click 3: Cancel schedules… opens confirmation.
  fireEvent.click(within(screen.getByTestId('schedules-bulk-bar')).getByRole('button', { name: 'Cancel schedules…' }));
  const confirmDialog = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
  expect(confirmDialog).toHaveTextContent('Cancel 2 schedules?');
  fireEvent.click(within(confirmDialog).getByRole('button', { name: 'Cancel 2 schedules' }));

  await waitFor(() => expect(screen.queryByText('Polish 1')).toBeNull());
  expect(screen.queryByText('Polish 2')).toBeNull();
  expect(screen.getByText('Healthy job')).toBeInTheDocument();
});

it('scopes to the current thread by default in dock mode, toggles to all devices, keeps other pins intact, and preselects device + thread in New schedule', async () => {
  pins = [{ deviceId: 'mac', automationId: 'other-t' }];
  macAutomations = [
    automation('mine', {
      threadId: 't-cur',
      thread: { id: 't-cur', workspaceId: 'w', workspaceLabel: 'repo', title: 'Current thread', closed: false },
      definition: { name: 'Current thread check', trigger: { kind: 'interval', everySeconds: 1800 }, action: { kind: 'prompt', text: 'Check this thread.' } },
    }),
    automation('other-t', {
      threadId: 't-other',
      thread: { id: 't-other', workspaceId: 'w', workspaceLabel: 'repo', title: 'Other thread', closed: false },
      definition: { name: 'Other thread job', trigger: { kind: 'interval', everySeconds: 3600 }, action: { kind: 'prompt', text: 'Check other.' } },
    }),
  ];
  const baseImpl = vi.mocked(deviceRequest).getMockImplementation()!;
  vi.mocked(deviceRequest).mockImplementation(async (device, input, init) => {
    if (String(input) === 'api/threads') {
      return [
        { id: 't-other', workspaceId: 'w', title: 'Other thread', createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-11-29T00:00:00Z' },
        { id: 't-cur', workspaceId: 'w', title: 'Current thread', createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-11-28T00:00:00Z' },
      ] as never;
    }
    return baseImpl(device, input, init);
  });

  render(<MemoryRouter><SchedulesContent dock contextDeviceId="mac" contextThreadId="t-cur" /></MemoryRouter>);
  await screen.findByText('Current thread check');

  // Scoped to "This thread" by default: hides other threads' schedules and omits redundant thread link.
  const scope = screen.getByTestId('schedules-scope');
  expect(within(scope).getByRole('button', { name: /This thread/ })).toHaveAttribute('aria-pressed', 'true');
  expect(screen.queryByText('Other thread job')).toBeNull();
  expect(screen.queryByRole('link', { name: 'repo · Current thread' })).toBeNull();

  // Stale-pin cleanup must NEVER delete pins belonging to other threads!
  expect(pins).toEqual([{ deviceId: 'mac', automationId: 'other-t' }]);

  // One click switches to "All devices" showing both schedules and pinned section.
  fireEvent.click(within(scope).getByRole('button', { name: /All devices/ }));
  expect(await screen.findByText('Other thread job')).toBeInTheDocument();
  expect(screen.getByText('Current thread check')).toBeInTheDocument();

  // "New schedule" preselects current device and current thread.
  fireEvent.click(screen.getByRole('button', { name: 'New schedule' }));
  const dlg = await screen.findByRole('dialog', { name: 'New schedule' });
  await waitFor(() => expect(within(dlg).getByRole('combobox', { name: 'Thread' })).toHaveTextContent('repo · Current thread'));
  expect(within(dlg).getByRole('combobox', { name: 'Device' })).toHaveTextContent('Mac');
});

it('shows scoped empty state in dock mode when this thread has no schedules and keeps only one primary New schedule CTA (G2-13)', async () => {
  pins = [];
  render(<MemoryRouter><SchedulesContent dock contextDeviceId="mac" contextThreadId="t-empty" /></MemoryRouter>);
  const empty = await screen.findByTestId('schedules-thread-empty');
  expect(empty).toHaveTextContent('No schedules for this thread yet');
  // Exactly one "New schedule" primary action on screen (inside the empty card, not duplicated in the toolbar).
  expect(screen.getAllByRole('button', { name: 'New schedule' })).toHaveLength(1);
  fireEvent.click(within(empty).getByTestId('schedules-view-all'));
  expect(await screen.findByText('Nightly report')).toBeInTheDocument();
  // Once rows are visible, the toolbar New schedule button returns.
  expect(screen.getAllByRole('button', { name: 'New schedule' })).toHaveLength(1);
});

it('shows only one primary New schedule CTA when all schedules are empty in dock and page modes (G2-13)', async () => {
  pins = [];
  macAutomations = [];
  vi.mocked(fetchRelayPortal).mockResolvedValue({
    user: { id: 'me' },
    devices: [{ id: 'mac', ownerUserId: 'me', name: 'Mac', connected: true }],
  } as never);
  const { unmount } = render(<MemoryRouter><SchedulesContent dock contextDeviceId="mac" contextThreadId="t-empty" /></MemoryRouter>);
  await screen.findByTestId('schedules-empty');
  expect(screen.getAllByRole('button', { name: 'New schedule' })).toHaveLength(1);
  unmount();

  render(<MemoryRouter><SchedulesContent /></MemoryRouter>);
  await screen.findByTestId('schedules-empty');
  expect(screen.getAllByRole('button', { name: 'New schedule' })).toHaveLength(1);
});

it('intercepts Escape in dock selection mode so it exits selection without closing the enclosing dock', async () => {
  pins = [];
  const onOuterKeyDown = vi.fn();
  render(
    <MemoryRouter>
      <div onKeyDown={onOuterKeyDown}>
        <SchedulesContent dock contextDeviceId="mac" contextThreadId="t-a" />
      </div>
    </MemoryRouter>,
  );
  await screen.findByText('Nightly report');
  fireEvent.click(screen.getByTestId('schedules-select-toggle'));
  expect(screen.getByTestId('schedules-bulk-bar')).toBeVisible();

  fireEvent.keyDown(screen.getByTestId('schedules-page'), { key: 'Escape' });
  await waitFor(() => expect(screen.queryByTestId('schedules-bulk-bar')).toBeNull());
  expect(onOuterKeyDown).not.toHaveBeenCalled();
});
