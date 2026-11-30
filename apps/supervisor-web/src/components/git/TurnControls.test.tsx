import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { confirmAsync } from '@pockymoe/thread-ui';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import * as gitApi from '../../lib/gitApi';
import { TurnControls } from './TurnControls';

vi.mock('@pockymoe/thread-ui', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@pockymoe/thread-ui')>();
  return {
    ...actual,
    confirmAsync: vi.fn().mockResolvedValue(true),
  };
});

vi.mock('../../lib/gitApi', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/gitApi')>();
  return {
    ...actual,
    gitWrite: vi.fn(),
  };
});

const turns: gitApi.TurnCheckpoint[] = [
  {
    turnId: 'turn-1',
    turnIndex: 1,
    status: 'completed',
    startedAt: '2026-11-30T05:00:00Z',
    workingCopies: [{ workingCopyId: 'wc-1', available: true, files: 2, additions: 10, deletions: 4 }],
  },
];

beforeEach(() => {
  vi.clearAllMocks();
  setLocale('en');
  vi.mocked(confirmAsync).mockResolvedValue(true);
  vi.mocked(gitApi.gitWrite).mockResolvedValue({
    files: [
      { path: 'src/app.ts', change: 'M' },
      { path: 'src/keep.ts', change: 'M' },
    ],
    laterEdits: [{ path: 'src/keep.ts', change: 'M' }],
    patch: '',
  });
});

describe('TurnControls (G1-07)', () => {
  it('restores a single selected file from a turn and supports undo', async () => {
    const write = vi.fn().mockResolvedValue({ restored: true, undoId: 'turn-1:wc-1:undo-42' });
    render(
      <TurnControls
        turns={turns}
        turnId="turn-1"
        workingCopyId="wc-1"
        threadId="t1"
        selectedFilePath="src/keep.ts"
        write={write}
        canWrite
        busy={false}
      />,
    );

    const btn = screen.getByRole('button', { name: 'Restore keep.ts from this turn' });
    fireEvent.click(btn);

    await waitFor(() => expect(confirmAsync).toHaveBeenCalledWith(expect.objectContaining({
      title: 'Restore single file',
      tone: 'danger',
      description: expect.stringContaining('later edits'),
    })));
    await waitFor(() => expect(write).toHaveBeenCalledWith(
      'checkpoints/restore',
      { turnId: 'turn-1', phase: 'start', paths: ['src/keep.ts'] },
      { silent: true },
    ));
    expect(await screen.findByText('Restored “src/keep.ts”')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Undo restore' })).toBeVisible();
  });

  it('styles whole-directory restore as dangerous, lists later edits overwritten, and allows per-file restore in dialog', async () => {
    const write = vi.fn().mockResolvedValue({ restored: true, undoId: 'turn-1:wc-1:undo-99' });
    render(
      <TurnControls
        turns={turns}
        turnId="turn-1"
        workingCopyId="wc-1"
        threadId="t1"
        write={write}
        canWrite
        busy={false}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Restore…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Restore working directory' });

    const dangerBox = await within(dialog).findByTestId('git-restore-danger');
    expect(dangerBox).toHaveTextContent(/Dangerous: overwrites files/);
    expect(await within(dangerBox).findByText('Will overwrite these later edits made after this turn (1)')).toBeVisible();
    expect(within(dangerBox).getByText('src/keep.ts')).toBeVisible();

    // Whole-directory confirm button is styled as danger (never green relay-button-primary).
    const dangerSubmit = within(dialog).getByRole('button', { name: 'Overwrite & restore 2 files' });
    expect(dangerSubmit).toHaveClass('git-btn-danger');
    expect(dangerSubmit).not.toHaveClass('relay-button-primary');

    // Clicking per-file "Restore file" inside the dialog restores only that single file.
    const perFileButtons = within(dialog).getAllByRole('button', { name: 'Restore file' });
    expect(perFileButtons).toHaveLength(2);
    fireEvent.click(perFileButtons[0]!);
    await waitFor(() => expect(write).toHaveBeenCalledWith(
      'checkpoints/restore',
      { turnId: 'turn-1', phase: 'start', paths: ['src/app.ts'] },
      { silent: true },
    ));
  });
});
