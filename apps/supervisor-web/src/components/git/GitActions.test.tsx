import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { createRef } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { confirmAsync } from '@pockymoe/thread-ui';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import * as gitApi from '../../lib/gitApi';
import { CommitBox, GitSplitAction, type GitWriteState } from './GitActions';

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
    fetchGitStashes: vi.fn(),
  };
});

function makeWriteState(overrides: Partial<GitWriteState> = {}): GitWriteState {
  return {
    write: vi.fn().mockResolvedValue({ ok: true }),
    busy: false,
    busyLabel: null,
    successNote: null,
    error: null,
    errorRecord: null,
    commitError: null,
    lastFetchedAt: null,
    clearError: vi.fn(),
    clearCommitError: vi.fn(),
    clearFeedback: vi.fn(),
    setFeedback: vi.fn(),
    setFailed: vi.fn(),
    setCommitFailed: vi.fn(),
    markFetched: vi.fn(),
    ...overrides,
  };
}

function makeStatus(overrides: Partial<gitApi.GitStatus> = {}): gitApi.GitStatus {
  return {
    workingCopyId: 'wc-1',
    branch: 'feat/demo',
    head: 'abc123456789',
    headSubject: 'Initial feature commit',
    headMessage: 'Initial feature commit\n\nWith body text',
    upstream: 'origin/feat/demo',
    ahead: 0,
    behind: 0,
    stashCount: 0,
    files: [],
    truncated: false,
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  setLocale('en');
  vi.mocked(confirmAsync).mockResolvedValue(true);
});

describe('GitSplitAction (G1-02, G1-10, G1-12, G1-14, G1-27)', () => {
  it('shows remote sync on a dirty diverged branch and asks merge / rebase / fetch strategy', async () => {
    const writeState = makeWriteState();
    const status = makeStatus({
      ahead: 1,
      behind: 2,
      files: [{ path: 'src/a.ts', indexStatus: ' ', worktreeStatus: 'M' }],
    });
    render(
      <GitSplitAction
        threadId="t1"
        workingCopyId="wc-1"
        hasRepository
        status={status}
        gitWriteState={writeState}
        spinner={null}
        onOpenNewBranch={vi.fn()}
      />,
    );

    // Header button is remote Sync, NOT a duplicate Commit button, and dirty count stays beside it.
    const syncBtn = screen.getByRole('button', { name: 'Sync ↓2 ↑1' });
    expect(syncBtn).toBeVisible();
    expect(screen.getByText('1 changed file')).toBeVisible();

    fireEvent.click(syncBtn);
    const dialog = await screen.findByRole('dialog', { name: 'Branch has diverged' });
    expect(within(dialog).getByRole('button', { name: /Merge remote changes/ })).toBeVisible();
    expect(within(dialog).getByRole('button', { name: /Rebase onto remote/ })).toBeVisible();
    expect(within(dialog).getByRole('button', { name: /Fetch only/ })).toBeVisible();

    // Choosing Rebase on a dirty tree with auto-stash checked runs stash -> pull(rebase) -> pop -> push.
    fireEvent.click(within(dialog).getByRole('button', { name: /Rebase onto remote/ }));
    await waitFor(() => expect(writeState.write).toHaveBeenCalledWith('git/stashPush', expect.any(Object), { silent: true }));
    await waitFor(() => expect(writeState.write).toHaveBeenCalledWith('git/pull', { mode: 'rebase' }, { silent: true }));
    await waitFor(() => expect(writeState.write).toHaveBeenCalledWith('git/stashPop', { index: 0 }, { silent: true }));
    await waitFor(() => expect(writeState.write).toHaveBeenCalledWith('git/push', {}, { silent: true }));
  });

  it('offers "Stash, pull, restore" when pulling on a dirty tree and keeps stash on pull conflict', async () => {
    const write = vi.fn().mockImplementation(async (action: string) => {
      if (action === 'git/pull') {
        throw new Error('Git operation failed: CONFLICT (content): Merge conflict in src/a.ts\nAutomatic merge failed');
      }
      return { ok: true };
    });
    const writeState = makeWriteState({ write });
    const onRefresh = vi.fn();
    render(
      <GitSplitAction
        threadId="t1"
        workingCopyId="wc-1"
        hasRepository
        status={makeStatus({ behind: 2, files: [{ path: 'src/a.ts', indexStatus: ' ', worktreeStatus: 'M' }] })}
        gitWriteState={writeState}
        spinner={null}
        onOpenNewBranch={vi.fn()}
        onRefresh={onRefresh}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Pull ↓2' }));
    const dialog = await screen.findByRole('dialog', { name: 'Working directory has uncommitted changes' });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Stash, pull, restore' }));

    await waitFor(() => expect(write).toHaveBeenCalledWith('git/stashPush', expect.any(Object), { silent: true }));
    await waitFor(() => expect(write).toHaveBeenCalledWith('git/pull', { mode: 'ffOnly' }, { silent: true }));
    // Must NOT pop stash on top of conflicts, and must refresh so state delegate renders conflict state.
    expect(write).not.toHaveBeenCalledWith('git/stashPop', expect.anything(), expect.anything());
    expect(onRefresh).toHaveBeenCalled();
    expect(writeState.setFailed).toHaveBeenCalled();
  });

  it('opens the stash list with apply, pop, and confirmed drop, and requires confirmation for --force-with-lease', async () => {
    vi.mocked(gitApi.fetchGitStashes).mockResolvedValue({
      workingCopyId: 'wc-1',
      truncated: false,
      stashes: [{ oid: '111', name: 'stash@{0}', subject: 'WIP parser work', createdAt: '2026-11-30T05:00:00Z' }],
    });
    const writeState = makeWriteState();
    render(
      <GitSplitAction
        threadId="t1"
        workingCopyId="wc-1"
        hasRepository
        status={makeStatus({ ahead: 1, stashCount: 1 })}
        gitWriteState={writeState}
        spinner={null}
        forcePushSuggested
        onOpenNewBranch={vi.fn()}
      />,
    );

    // Force push with lease requires explicit confirmation.
    fireEvent.click(screen.getByRole('button', { name: 'More Git actions' }));
    vi.mocked(confirmAsync).mockResolvedValueOnce(false);
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Force push (--force-with-lease)' }));
    await waitFor(() => expect(confirmAsync).toHaveBeenCalledWith(expect.objectContaining({ tone: 'danger' })));
    expect(writeState.write).not.toHaveBeenCalledWith('git/push', expect.anything());

    // Confirming executes --force-with-lease.
    fireEvent.click(screen.getByRole('button', { name: 'More Git actions' }));
    vi.mocked(confirmAsync).mockResolvedValueOnce(true);
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Force push (--force-with-lease)' }));
    await waitFor(() => expect(writeState.write).toHaveBeenCalledWith('git/push', { forceWithLease: true }));

    // Open Stashes (1)… dialog and verify Apply & confirmed Drop.
    fireEvent.click(screen.getByRole('button', { name: 'More Git actions' }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Stashes (1)…' }));
    const stashDialog = await screen.findByRole('dialog', { name: 'Stashes' });
    expect(await within(stashDialog).findByText('WIP parser work')).toBeVisible();
    fireEvent.click(within(stashDialog).getByRole('button', { name: 'Drop' }));
    await waitFor(() => expect(confirmAsync).toHaveBeenCalledWith(expect.objectContaining({
      title: 'Drop stash permanently',
      tone: 'danger',
    })));
    await waitFor(() => expect(writeState.write).toHaveBeenCalledWith('git/stashDrop', { index: 0 }));
  });
});

describe('CommitBox (G1-05, G1-10, G1-11, G1-14)', () => {
  it('collapses to one line on a clean tree and pre-fills Amend with pushed warning', async () => {
    const onMessageChange = vi.fn();
    const onModeChange = vi.fn();
    const { rerender } = render(
      <CommitBox
        stagedCount={0}
        unstagedCount={0}
        status={makeStatus({ ahead: 0, upstream: 'origin/feat/demo' })}
        message=""
        onMessageChange={onMessageChange}
        mode="commit"
        onModeChange={onModeChange}
        textareaRef={createRef()}
        busy={false}
        generating={false}
        onGenerate={vi.fn()}
        onSubmit={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    expect(screen.getByTestId('git-commit-collapsed')).toHaveTextContent('Nothing to commit');
    expect(screen.queryByRole('textbox', { name: 'Commit message' })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Amend last commit' }));
    expect(onModeChange).toHaveBeenCalledWith('amend');
    expect(onMessageChange).toHaveBeenCalledWith('Initial feature commit\n\nWith body text');

    rerender(
      <CommitBox
        stagedCount={0}
        unstagedCount={0}
        status={makeStatus({ ahead: 0, upstream: 'origin/feat/demo' })}
        message="Initial feature commit"
        onMessageChange={onMessageChange}
        mode="amend"
        onModeChange={onModeChange}
        textareaRef={createRef()}
        busy={false}
        generating={false}
        onGenerate={vi.fn()}
        onSubmit={vi.fn().mockResolvedValue(undefined)}
      />,
    );
    const amendBanner = screen.getByTestId('git-amend-banner');
    expect(amendBanner).toHaveTextContent('Amending commit abc1234');
    expect(amendBanner).toHaveTextContent('Initial feature commit');
    expect(amendBanner).toHaveTextContent('--force-with-lease');
  });

  it('warns on detached HEAD with "Create a branch here" first and shows readable hook output beside CommitBox', () => {
    const onCreateBranchHere = vi.fn();
    render(
      <CommitBox
        stagedCount={0}
        unstagedCount={1}
        status={makeStatus({ branch: null, head: 'deadbeef1234' })}
        message="Detached commit"
        onMessageChange={vi.fn()}
        mode="commit"
        onModeChange={vi.fn()}
        textareaRef={createRef()}
        busy={false}
        generating={false}
        commitError={{ error: new Error('Git operation failed: pre-commit: forbidden console.log'), action: 'git/commit' }}
        onClearCommitError={vi.fn()}
        onCreateBranchHere={onCreateBranchHere}
        onGenerate={vi.fn()}
        onSubmit={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    const warn = screen.getByTestId('git-detached-warning');
    expect(warn).toHaveTextContent('Detached HEAD (deadbee)');
    fireEvent.click(within(warn).getByRole('button', { name: 'Create a branch here' }));
    expect(onCreateBranchHere).toHaveBeenCalledTimes(1);

    expect(screen.getByRole('button', { name: 'Commit on detached HEAD' })).toBeVisible();
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent('Blocked by repository Git hook');
    expect(alert).toHaveTextContent('pre-commit: forbidden console.log');
  });

  it('suppresses duplicate detached warning when the panel GitNotice slot already displays it', () => {
    render(
      <CommitBox
        stagedCount={0}
        unstagedCount={1}
        status={makeStatus({ branch: null, head: 'deadbeef1234' })}
        message="Detached commit"
        onMessageChange={vi.fn()}
        mode="commit"
        onModeChange={vi.fn()}
        textareaRef={createRef()}
        busy={false}
        generating={false}
        detachedNoticeShown
        onCreateBranchHere={vi.fn()}
        onGenerate={vi.fn()}
        onSubmit={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    expect(screen.queryByTestId('git-detached-warning')).toBeNull();
    expect(screen.getByRole('button', { name: 'Commit on detached HEAD' })).toBeVisible();
  });

  it('visibly distinguishes Modes (radio) from Actions (immediate submit) in the commit menu', async () => {
    const onModeChange = vi.fn();
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <CommitBox
        stagedCount={1}
        unstagedCount={0}
        status={makeStatus()}
        message="feat: update"
        onMessageChange={vi.fn()}
        mode="commit"
        onModeChange={onModeChange}
        textareaRef={createRef()}
        busy={false}
        generating={false}
        onGenerate={vi.fn()}
        onSubmit={onSubmit}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Commit options' }));
    const menu = await screen.findByRole('menu', { name: 'Commit options' });
    expect(within(menu).getByText('Mode')).toBeVisible();
    expect(within(menu).getByText('Actions')).toBeVisible();

    // Selecting Amend (mode) only changes mode and does NOT submit.
    fireEvent.click(within(menu).getByRole('menuitemradio', { name: 'Amend last commit' }));
    expect(onModeChange).toHaveBeenCalledWith('amend');
    expect(onSubmit).not.toHaveBeenCalled();

    // Selecting "Commit & push now" (action) executes immediately without mutating mode.
    fireEvent.click(screen.getByRole('button', { name: 'Commit options' }));
    const menu2 = await screen.findByRole('menu', { name: 'Commit options' });
    fireEvent.click(within(menu2).getByRole('menuitem', { name: 'Commit & push now' }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith({ mode: 'commit', pushAfter: true, forceWithLease: false }));
  });
});
