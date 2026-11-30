import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { ThreadDto, WorkspaceDto } from '@pockymoe/shared';
import { deviceRequest } from '../../lib/api';
import type { ScheduleDevice } from '../../lib/schedules/model';
import { ScheduleCreateDialog } from './ScheduleCreateDialog';

vi.mock('../../lib/api', () => {
  class ApiError extends Error {
    constructor(public statusCode: number, public payload: { message: string }) { super(payload.message); }
  }
  return {
    ApiError,
    relayModeActive: () => false,
    request: vi.fn(),
    deviceRequest: vi.fn(),
    fetchRelayPortal: vi.fn(),
  };
});

const localDevice: ScheduleDevice = { id: null, key: 'local', name: 'This device', online: true };
const secondDevice: ScheduleDevice = { id: 'dev2', key: 'dev2', name: 'Workstation', online: true };

function makeThread(id: string, title: string, workspaceId: string, updatedAt: string): ThreadDto {
  return {
    id, workspaceId, provider: 'codex', providerSessionId: null, source: 'supervisor', title,
    model: 'gpt-5', reasoningEffort: null, collaborationMode: 'default', approvalMode: 'yolo',
    status: 'idle', summaryText: null, lastError: null, activeTurnId: null, isLoaded: false,
    isPinned: false, createdAt: updatedAt, updatedAt, lastTurnStartedAt: null, lastTurnCompletedAt: updatedAt,
  };
}

let threads: ThreadDto[];
let workspaces: WorkspaceDto[];

beforeEach(() => {
  setLocale('en', false);
  threads = [
    makeThread('t-old', 'Older thread', 'w1', '2026-11-28T08:00:00Z'),
    makeThread('t-new', 'Release check', 'w2', '2026-11-29T10:00:00Z'),
  ];
  workspaces = [
    { id: 'w1', hostId: 'h', label: 'alpha', absPath: '/alpha', isFavorite: false, createdAt: '2026-01-01T00:00:00Z', lastOpenedAt: null },
    { id: 'w2', hostId: 'h', label: 'pockymoe', absPath: '/pockymoe', isFavorite: false, createdAt: '2026-01-01T00:00:00Z', lastOpenedAt: null },
  ];
  vi.mocked(deviceRequest).mockReset().mockImplementation(async (_device, input, init) => {
    const path = String(input);
    if (path === 'api/threads') return threads as never;
    if (path === 'api/workspaces') return workspaces as never;
    if (path.endsWith('/preview')) {
      const body = JSON.parse(String(init?.body));
      if (body.trigger.kind === 'cron' && body.trigger.expression === 'bad') {
        throw new Error('invalidCron: expected 5 fields');
      }
      return {
        definition: body,
        nextRunAt: '2030-01-01T09:00:00Z',
        nextRuns: [
          '2030-01-01T09:00:00Z',
          '2030-01-02T09:00:00Z',
          '2030-01-03T09:00:00Z',
          '2030-01-04T09:00:00Z',
          '2030-01-05T09:00:00Z',
        ],
      } as never;
    }
    if (path.endsWith('/automations') && init?.method === 'POST') {
      return { id: 'created-1' } as never;
    }
    throw new Error(`unexpected ${path}`);
  });
});

it('defaults to Daily 09:00, hides Device for a single device, sorts threads most-recent first with workspace label, and previews 5 runs', async () => {
  const onCreated = vi.fn();
  render(<ScheduleCreateDialog devices={[localDevice]} onClose={vi.fn()} onCreated={onCreated} />);

  const dialog = screen.getByRole('dialog', { name: 'New schedule' });
  expect(within(dialog).queryByRole('combobox', { name: 'Device' })).toBeNull();
  expect(within(dialog).getByRole('button', { name: 'Daily' })).toHaveAttribute('aria-pressed', 'true');
  expect(within(dialog).getByLabelText('Time')).toHaveValue('09:00');

  // Most recently active thread is selected first, labelled "workspace · title".
  const threadSelect = within(dialog).getByRole('combobox', { name: 'Thread' });
  await waitFor(() => expect(threadSelect).toHaveTextContent('pockymoe · Release check'));

  // Live summary panel shows the sentence and 5 preview runs even before prompt is filled.
  expect(within(dialog).getByTestId('schedule-summary-sentence')).toHaveTextContent(/Every day at 09:00.*wake “Release check”/);
  const preview = within(dialog).getByTestId('schedule-next-runs');
  await waitFor(() => expect(preview.querySelectorAll('li')).toHaveLength(5));

  // Toggling "Weekdays only" creates cron `0 9 * * 1-5`.
  fireEvent.click(within(dialog).getByLabelText('Weekdays only'));
  expect(within(dialog).getByTestId('schedule-summary-sentence')).toHaveTextContent(/Every weekday at 09:00/);

  fireEvent.change(within(dialog).getByLabelText('Prompt'), { target: { value: 'Run daily check' } });
  fireEvent.click(within(dialog).getByRole('button', { name: 'Create' }));
  await waitFor(() => expect(onCreated).toHaveBeenCalledWith(localDevice, 'created-1', true));
  const postCall = vi.mocked(deviceRequest).mock.calls.find(([, path, init]) => String(path).endsWith('/automations') && init?.method === 'POST');
  expect(JSON.parse(String(postCall?.[2]?.body)).definition.trigger).toMatchObject({ kind: 'cron', expression: '0 9 * * 1-5' });
});

it('shows Device selector when >1 device, thread filter only when >8 threads, and enforces at least one weekday in Weekly mode', async () => {
  threads = Array.from({ length: 10 }, (_, index) =>
    makeThread(`t-${index}`, `Task ${index}`, 'w1', `2026-11-${String(10 + index).padStart(2, '0')}T09:00:00Z`),
  );
  render(<ScheduleCreateDialog devices={[localDevice, secondDevice]} onClose={vi.fn()} onCreated={vi.fn()} />);

  const dialog = screen.getByRole('dialog', { name: 'New schedule' });
  expect(within(dialog).getByRole('combobox', { name: 'Device' })).toBeInTheDocument();
  const filter = await within(dialog).findByRole('searchbox', { name: 'Filter threads…' });
  expect(filter).toBeInTheDocument();

  // Switch to Weekly and verify multi-select chips keep at least one active.
  fireEvent.click(within(dialog).getByRole('button', { name: 'Weekly' }));
  const mon = within(dialog).getByRole('button', { name: 'Monday' });
  const wed = within(dialog).getByRole('button', { name: 'Wednesday' });
  expect(mon).toHaveAttribute('aria-pressed', 'true');
  // Clicking the sole active chip keeps it selected.
  fireEvent.click(mon);
  expect(mon).toHaveAttribute('aria-pressed', 'true');
  // Adding Wednesday and removing Monday leaves only Wednesday.
  fireEvent.click(wed);
  expect(wed).toHaveAttribute('aria-pressed', 'true');
  fireEvent.click(mon);
  expect(mon).toHaveAttribute('aria-pressed', 'false');

  // Switch to Cron: carries the weekly expression over, and invalid cron disables Create.
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cron' }));
  const expr = within(dialog).getByLabelText('Cron expression');
  expect(expr).toHaveValue('0 9 * * 3');
  fireEvent.change(expr, { target: { value: 'bad' } });
  await waitFor(() => expect(within(dialog).getByTestId('schedule-next-runs')).toHaveTextContent('expected 5 fields'));
  expect(within(dialog).getByRole('button', { name: 'Create' })).toBeDisabled();
});
