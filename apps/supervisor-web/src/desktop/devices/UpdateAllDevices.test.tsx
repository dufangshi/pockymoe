import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import {
  BatchUpdateSummary,
  DeviceCardUpdateStatus,
  UpdateAllDevicesButton,
  UpdateAllDevicesDialog,
} from './UpdateAllDevices';
import type { BatchClassification, BatchDeviceInput, BatchDeviceProgress } from './batchUpdate';
import type { BatchRunState } from './useBatchSupervisorUpdate';

const sampleOwned: BatchDeviceInput[] = [
  { id: 'd1', name: 'Mac Studio', connected: true, ownership: 'owner', runningTurns: 2 },
  { id: 'd2', name: 'Linux Box', connected: true, ownership: 'owner', runningTurns: 0 },
  { id: 'd3', name: 'Travel Laptop', connected: false, ownership: 'owner', runningTurns: 0 },
];

const sampleClassification: BatchClassification = {
  updatable: [
    {
      deviceId: 'd1',
      name: 'Mac Studio',
      runningVersion: '0.14.9',
      targetVersion: '0.14.10',
      nativeMigration: false,
      runningTurns: 2,
      runsLast: false,
      status: { runningVersion: '0.14.9', latestVersion: '0.14.10', canUpdate: true },
    },
    {
      deviceId: 'd2',
      name: 'Linux Box',
      runningVersion: '0.14.8',
      targetVersion: '0.14.10',
      nativeMigration: false,
      runningTurns: 0,
      runsLast: true,
      status: { runningVersion: '0.14.8', latestVersion: '0.14.10', canUpdate: true },
    },
  ],
  skipped: [
    {
      key: 'owned:d3',
      deviceId: 'd3',
      name: 'Travel Laptop',
      reasonKind: 'offline',
      reason: 'Offline',
    },
    {
      key: 'shared:s1',
      deviceId: 's1',
      name: 'Alice Mac',
      reasonKind: 'shared',
      reason: 'Shared by Alice — only the device owner can update',
    },
    {
      key: 'project:p1',
      deviceId: 'p1',
      name: 'CI Runner',
      reasonKind: 'project',
      reason: 'Project device (Web · Acme) — only the device owner can update',
    },
  ],
};

beforeEach(() => {
  setLocale('en', false);
});

afterEach(() => {
  cleanup();
  setLocale('en', false);
});

describe('UpdateAllDevicesButton', () => {
  it('shows Update all (N) when updates are available and triggers open', () => {
    const onOpen = vi.fn();
    render(
      <UpdateAllDevicesButton
        ownedDevices={sampleOwned}
        classification={sampleClassification}
        checking={false}
        checkedAt={Date.now()}
        run={null}
        onOpenDialog={onOpen}
        onFocusSummary={vi.fn()}
        onCheckAgain={vi.fn()}
      />,
    );

    const btn = screen.getByRole('button', { name: 'Update all (2)' });
    expect(btn).toBeEnabled();
    fireEvent.click(btn);
    expect(onOpen).toHaveBeenCalledOnce();
  });

  it('disables Update all with an unavailable reason when all online devices are up to date', () => {
    const onCheckAgain = vi.fn();
    render(
      <UpdateAllDevicesButton
        ownedDevices={sampleOwned}
        classification={{
          updatable: [],
          skipped: [
            {
              key: 'owned:d1',
              deviceId: 'd1',
              name: 'Mac Studio',
              runningVersion: '0.14.10',
              reasonKind: 'up-to-date',
              reason: 'Already up to date (0.14.10)',
            },
          ],
        }}
        checking={false}
        checkedAt={Date.now()}
        run={null}
        onOpenDialog={vi.fn()}
        onFocusSummary={vi.fn()}
        onCheckAgain={onCheckAgain}
      />,
    );

    expect(screen.getByRole('button', { name: 'Update all' })).toBeDisabled();
    const mark = document.querySelector('.error-mark') as HTMLButtonElement;
    expect(mark).toBeTruthy();
    fireEvent.click(mark);
    expect(screen.getByText('All online devices are already up to date.')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Check again' }));
    expect(onCheckAgain).toHaveBeenCalledOnce();
  });
});

describe('UpdateAllDevicesDialog', () => {
  it('names each updatable device, versions, running turns, skipped reasons, and lets the owner untick', () => {
    const onConfirm = vi.fn();
    const onClose = vi.fn();
    render(
      <UpdateAllDevicesDialog
        open
        checking={false}
        classification={sampleClassification}
        onRecheck={vi.fn()}
        onConfirm={onConfirm}
        onClose={onClose}
      />,
    );

    const dialog = screen.getByRole('dialog', { name: 'Update online devices' });
    expect(within(dialog).getByText('0.14.9 → 0.14.10')).toBeVisible();
    expect(within(dialog).getByText('0.14.8 → 0.14.10')).toBeVisible();
    expect(within(dialog).getByText('2 turns will pause and resume')).toBeVisible();
    expect(within(dialog).getByText('Updates last (current connection)')).toBeVisible();

    // Non-updatable devices are listed with why.
    expect(within(dialog).getByText('Travel Laptop')).toBeVisible();
    expect(within(dialog).getByText('Offline')).toBeVisible();
    expect(within(dialog).getByText('Alice Mac')).toBeVisible();
    expect(within(dialog).getByText(/Shared by Alice/)).toBeVisible();
    expect(within(dialog).getByText('CI Runner')).toBeVisible();
    expect(within(dialog).getByText(/Web · Acme/)).toBeVisible();

    // Both devices start ticked.
    const checkboxes = within(dialog).getAllByRole('checkbox');
    expect(checkboxes).toHaveLength(2);
    expect(checkboxes[0]).toBeChecked();
    expect(checkboxes[1]).toBeChecked();

    // Untick Linux Box and confirm only Mac Studio.
    fireEvent.click(checkboxes[1]!);
    expect(checkboxes[1]).not.toBeChecked();
    const confirmBtn = within(dialog).getByRole('button', { name: 'Update 1 device' });
    expect(confirmBtn).toBeEnabled();
    fireEvent.click(confirmBtn);

    expect(onConfirm).toHaveBeenCalledOnce();
    const selected: ReadonlySet<string> = onConfirm.mock.calls[0]![0];
    expect([...selected]).toEqual(['d1']);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('disables confirm when every device is unticked', () => {
    render(
      <UpdateAllDevicesDialog
        open
        checking={false}
        classification={sampleClassification}
        onRecheck={vi.fn()}
        onConfirm={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const dialog = screen.getByRole('dialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Deselect all' }));
    expect(within(dialog).getByRole('button', { name: 'Update 0 devices' })).toBeDisabled();
  });
});

describe('BatchUpdateSummary & DeviceCardUpdateStatus', () => {
  it('renders live progress, completed summary, failures with reasons, and retry control', () => {
    const onRetry = vi.fn();
    const onDismiss = vi.fn();
    const devices: Record<string, BatchDeviceProgress> = {
      d1: {
        deviceId: 'd1',
        name: 'Mac Studio',
        phase: 'done',
        fromVersion: '0.14.9',
        targetVersion: '0.14.10',
        runningVersion: '0.14.10',
      },
      d2: {
        deviceId: 'd2',
        name: 'Linux Box',
        phase: 'failed',
        fromVersion: '0.14.8',
        targetVersion: '0.14.10',
        error: 'Checksum mismatch',
      },
    };
    const run: BatchRunState = {
      id: 1,
      active: false,
      startedAt: 1,
      finishedAt: 2,
      order: ['d1', 'd2'],
      devices,
      candidates: {},
      dismissed: false,
    };

    render(
      <>
        <BatchUpdateSummary run={run} onRetryFailed={onRetry} onDismiss={onDismiss} />
        <DeviceCardUpdateStatus progress={devices.d2!} onRetry={onRetry} />
      </>,
    );

    expect(screen.getByText('Updated 1 of 2 devices · 1 failed')).toBeVisible();
    expect(screen.getByText('Updated to 0.14.10')).toBeVisible();
    expect(screen.getAllByText(/Checksum mismatch/).length).toBeGreaterThanOrEqual(1);

    fireEvent.click(screen.getByRole('button', { name: 'Retry failed (1)' }));
    expect(onRetry).toHaveBeenCalledOnce();

    fireEvent.click(screen.getByRole('button', { name: 'Dismiss update summary' }));
    expect(onDismiss).toHaveBeenCalledOnce();
  });
});
