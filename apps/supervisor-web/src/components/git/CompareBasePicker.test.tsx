import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { GitBranches } from '../../lib/gitApi';
import { CompareBasePicker, resolveDefaultCompareBase } from './CompareBasePicker';

beforeEach(() => {
  setLocale('en');
});

describe('CompareBasePicker (G1-19)', () => {
  it('defaults compare base to the repository default branch, falling back to upstream when already on default', () => {
    expect(resolveDefaultCompareBase({ defaultBranch: 'main', currentBranch: 'feat/x', upstream: 'origin/feat/x' })).toBe('main');
    expect(resolveDefaultCompareBase({ defaultBranch: 'main', currentBranch: 'main', upstream: 'origin/main' })).toBe('origin/main');
    expect(resolveDefaultCompareBase({ defaultBranch: null, currentBranch: 'feat/x', branches: [{ name: 'master', remote: false, ahead: 0, behind: 0 }] })).toBe('master');
    expect(resolveDefaultCompareBase({ defaultBranch: null, currentBranch: null, upstream: null })).toBe('HEAD');
  });

  it('opens a searchable branch menu, filters bare remote refs, supports keyboard navigation and custom SHA', async () => {
    const branches: GitBranches = {
      current: 'feat/ui',
      detached: false,
      branches: [
        { name: 'feat/ui', remote: false, ahead: 2, behind: 0 },
        { name: 'main', remote: false, ahead: 0, behind: 0 },
        { name: 'origin', remote: true, ahead: 0, behind: 0 },
        { name: 'origin/release', remote: true, ahead: 0, behind: 0 },
      ],
    };
    const loadBranches = vi.fn().mockResolvedValue(branches);
    const onSelectBase = vi.fn();

    render(
      <CompareBasePicker
        threadId="t1"
        workingCopyId="wc1"
        base="main"
        currentBranch="feat/ui"
        defaultBranch="main"
        onSelectBase={onSelectBase}
        loadBranches={loadBranches}
      />,
    );

    expect(screen.getByText('Includes committed and tracked uncommitted changes (excludes untracked files)')).toBeVisible();
    const trigger = screen.getByRole('button', { name: 'Base branch: main' });
    fireEvent.click(trigger);

    const menu = await screen.findByRole('menu', { name: 'Choose comparison base branch or commit' });
    await waitFor(() => expect(within(menu).getByRole('menuitemradio', { name: /origin\/release/ })).toBeVisible());
    // Bare `origin` symbolic ref must not appear as an option
    expect(within(menu).queryByRole('menuitemradio', { name: /^origin \(remote\)$/ })).toBeNull();
    expect(within(menu).getAllByRole('menuitemradio')).toHaveLength(3);

    // Selecting a branch calls onSelectBase and closes menu
    fireEvent.click(within(menu).getByRole('menuitemradio', { name: /origin\/release/ }));
    expect(onSelectBase).toHaveBeenCalledWith('origin/release');
    expect(screen.queryByRole('menu')).toBeNull();

    // Reopen and enter a custom commit hash
    fireEvent.click(trigger);
    const search = await screen.findByRole('textbox', { name: 'Filter branches or paste commit hash…' });
    fireEvent.change(search, { target: { value: 'a1b2c3d' } });
    const customOption = await screen.findByRole('menuitem', { name: 'Compare with “a1b2c3d”' });
    fireEvent.click(customOption);
    expect(onSelectBase).toHaveBeenLastCalledWith('a1b2c3d');

    // Escape closes menu and restores focus to trigger
    fireEvent.click(trigger);
    const searchAgain = await screen.findByRole('textbox', { name: 'Filter branches or paste commit hash…' });
    fireEvent.keyDown(searchAgain, { key: 'Escape' });
    expect(screen.queryByRole('menu')).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it('auto-resolves the default branch from /git/branches when working-copy defaultBranch is unknown', async () => {
    const loadBranches = vi.fn().mockResolvedValue({
      current: 'feature/payments',
      detached: false,
      branches: [
        { name: 'feature/payments', remote: false, ahead: 1, behind: 0 },
        { name: 'main', remote: false, ahead: 0, behind: 0 },
        { name: 'origin/feature/payments', remote: true, ahead: 0, behind: 0 },
      ],
    });
    const onResolveDefaultBase = vi.fn();

    render(
      <CompareBasePicker
        threadId="t1"
        workingCopyId="wc1"
        base="origin/feature/payments"
        currentBranch="feature/payments"
        upstream="origin/feature/payments"
        onSelectBase={vi.fn()}
        onResolveDefaultBase={onResolveDefaultBase}
        loadBranches={loadBranches}
      />,
    );

    await waitFor(() => expect(onResolveDefaultBase).toHaveBeenCalledWith('main'));
  });
});
