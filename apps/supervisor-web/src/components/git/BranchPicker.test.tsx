import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import * as gitApi from '../../lib/gitApi';
import { BranchPicker } from './BranchPicker';

vi.mock('../../lib/gitApi', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/gitApi')>();
  return {
    ...actual,
    fetchGitBranches: vi.fn(),
  };
});

beforeEach(() => {
  vi.clearAllMocks();
  setLocale('en');
  vi.mocked(gitApi.fetchGitBranches).mockResolvedValue({
    current: 'feat/auth',
    detached: false,
    branches: [
      { name: 'feat/auth', remote: false, ahead: 1, behind: 0 },
      { name: 'main', remote: false, ahead: 0, behind: 0 },
      {
        name: 'feat/search',
        remote: false,
        ahead: 0,
        behind: 0,
        checkedOutIn: {
          path: '/repo.worktrees/search',
          directoryName: 'search',
          workingCopyId: 'wc-search',
          threadId: 'thread-search',
          threadTitle: 'Search refactor',
        },
      },
      { name: 'origin', remote: true, ahead: 0, behind: 0 },
      { name: 'origin/HEAD', remote: true, ahead: 0, behind: 0 },
      { name: 'origin/release', remote: true, ahead: 0, behind: 0 },
    ],
  });
});

describe('BranchPicker (G1-16, G1-27)', () => {
  it('omits origin symbolic ref, marks other-worktree branches as disabled, and wires ARIA combobox + useMenuKeyboard', async () => {
    const onCheckout = vi.fn().mockResolvedValue(undefined);
    const onOpenThread = vi.fn();
    render(
      <BranchPicker
        threadId="t1"
        workingCopyId="wc-1"
        branch="feat/auth"
        head="abc123456789"
        canWrite
        busy={false}
        onCheckout={onCheckout}
        onCreateBranch={vi.fn().mockResolvedValue(undefined)}
        onOpenThread={onOpenThread}
      />,
    );

    const trigger = screen.getByRole('button', { name: 'Branch: feat/auth' });
    fireEvent.click(trigger);

    const combobox = await screen.findByRole('combobox', { name: 'Search or create branch…' });
    expect(combobox).toHaveAttribute('aria-expanded', 'true');
    const listbox = screen.getByRole('listbox', { name: 'Branch' });
    expect(combobox).toHaveAttribute('aria-controls', listbox.id);

    // No bare "origin" or "origin/HEAD" symbolic ref.
    const optionTitles = within(listbox).getAllByRole('option').map(el => el.getAttribute('title'));
    expect(optionTitles).not.toContain('origin');
    expect(optionTitles).not.toContain('origin/HEAD');
    expect(within(listbox).getByRole('option', { name: /origin\/release/ })).toBeVisible();

    // Branch checked out in another worktree is marked, disabled for switching, and offers Open thread.
    const lockedOption = within(listbox).getByRole('option', { name: /feat\/search/ });
    expect(lockedOption).toHaveAttribute('aria-disabled', 'true');
    expect(lockedOption).toHaveTextContent('Checked out in Search refactor');
    fireEvent.click(lockedOption);
    expect(onCheckout).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Open thread' }));
    expect(onOpenThread).toHaveBeenCalledWith('thread-search');
  });

  it('warns when switching with a dirty working tree and offers "Bring changes along" or "Stash & switch"', async () => {
    const onCheckout = vi.fn().mockResolvedValue(undefined);
    render(
      <BranchPicker
        threadId="t1"
        workingCopyId="wc-1"
        branch="feat/auth"
        dirtyCount={4}
        canWrite
        busy={false}
        onCheckout={onCheckout}
        onCreateBranch={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Branch: feat/auth' }));
    fireEvent.click(await screen.findByRole('option', { name: /main/ }));

    const dialog = await screen.findByRole('dialog', { name: 'Switch branch with uncommitted changes?' });
    expect(dialog).toHaveTextContent('4 uncommitted files');
    expect(dialog).toHaveTextContent('brings those changes along');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Stash & switch' }));
    await waitFor(() => expect(onCheckout).toHaveBeenCalledWith('main', false, { stashFirst: true }));
  });

  it('shows a visible "New branch…" button that opens a base-branch dialog', async () => {
    const onCreateBranch = vi.fn().mockResolvedValue(undefined);
    render(
      <BranchPicker
        threadId="t1"
        workingCopyId="wc-1"
        branch="feat/auth"
        canWrite
        busy={false}
        onCheckout={vi.fn().mockResolvedValue(undefined)}
        onCreateBranch={onCreateBranch}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Branch: feat/auth' }));
    const newBtn = await screen.findByRole('button', { name: 'New branch…' });
    expect(newBtn).toBeVisible();
    fireEvent.click(newBtn);

    const dialog = await screen.findByRole('dialog', { name: 'New branch' });
    fireEvent.change(within(dialog).getByRole('textbox', { name: 'New branch name' }), { target: { value: 'hotfix/urgent' } });
    fireEvent.click(within(dialog).getByRole('combobox', { name: 'Base branch' }));
    fireEvent.click(await screen.findByRole('option', { name: /main/ }));
    fireEvent.click(within(dialog).getByRole('button', { name: 'Create & switch' }));

    await waitFor(() => expect(onCreateBranch).toHaveBeenCalledWith('hotfix/urgent', 'main'));
  });
});
