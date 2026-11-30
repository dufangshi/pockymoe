import { fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { ThreadWorkingContext } from '../../lib/gitApi';
import { buildWorkingCopyGroups } from './gitModel';
import { WorkingCopySelectors } from './WorkingCopySelectors';

beforeEach(() => {
  setLocale('en');
});

describe('WorkingCopySelectors (G2-14)', () => {
  const context: ThreadWorkingContext = {
    configuredCwd: '/home/ubuntu/dev/remoteCodex.worktrees/settings-ui/.scratch/git-audit-round2/ws/acme-app',
    primaryWorkingCopyId: 'wc-main',
    workingCopies: [
      {
        id: 'wc-main',
        repositoryId: 'repo-acme',
        repositoryPath: '/home/ubuntu/dev/remoteCodex.worktrees/settings-ui/.scratch/git-audit-round2/ws/acme-app',
        repositoryName: 'acme-app',
        path: '/home/ubuntu/dev/remoteCodex.worktrees/settings-ui/.scratch/git-audit-round2/ws/acme-app',
        branch: 'feat/main',
        head: 'aaaa111000',
        defaultBranch: 'main',
        managed: true,
        source: 'configured',
        lastObservedAt: null,
        exists: true,
      },
      {
        id: 'wc-deleted',
        repositoryId: 'repo-acme',
        repositoryPath: '/home/ubuntu/dev/remoteCodex.worktrees/settings-ui/.scratch/git-audit-round2/ws/acme-app',
        repositoryName: 'acme-app',
        path: '/home/ubuntu/dev/remoteCodex.worktrees/settings-ui/.scratch/git-audit-round2/ws/acme-app.worktrees/wt-deleted',
        branch: 'feat/deleted',
        head: 'bbbb222000',
        defaultBranch: 'main',
        managed: true,
        source: 'observed',
        lastObservedAt: '2026-11-30T00:00:00Z',
        exists: false,
      },
      {
        id: 'wc-side',
        repositoryId: 'repo-side',
        repositoryPath: '/home/ubuntu/dev/remoteCodex.worktrees/settings-ui/.scratch/git-audit-round2/ws/side-tool',
        repositoryName: 'side-tool',
        path: '/home/ubuntu/dev/remoteCodex.worktrees/settings-ui/.scratch/git-audit-round2/ws/side-tool',
        branch: 'main',
        head: 'cccc333000',
        defaultBranch: 'main',
        managed: false,
        source: 'observed',
        lastObservedAt: '2026-11-30T00:00:00Z',
        exists: true,
      },
    ],
    observations: [],
  };

  it('keeps the leading separator and full final directory segment in repository paths via MiddleName', () => {
    const groups = buildWorkingCopyGroups(context, { includeMissing: true });
    const activeRepo = groups[0]!;
    const activeEntry = activeRepo.existingCopies[0]!;

    render(
      <WorkingCopySelectors
        groups={groups}
        activeRepo={activeRepo}
        activeEntry={activeEntry}
        canForgetMissing
        onSelectCopy={vi.fn()}
        onForgetMissing={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('git-repo-trigger'));
    const menu = screen.getByRole('menu', { name: 'Switch repository' });
    const sideRow = within(menu).getByRole('menuitemradio', { name: /side-tool/ });
    const tail = sideRow.querySelector('.middle-name-tail');
    expect(tail?.textContent).toBe('/side-tool');
  });

  it('shows the missing directory name as the bold title next to the missing badge', () => {
    const groups = buildWorkingCopyGroups(context, { includeMissing: true });
    const activeRepo = groups[0]!;
    const activeEntry = activeRepo.existingCopies[0]!;

    render(
      <WorkingCopySelectors
        groups={groups}
        activeRepo={activeRepo}
        activeEntry={activeEntry}
        canForgetMissing
        onSelectCopy={vi.fn()}
        onForgetMissing={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    const menu = screen.getByRole('menu', { name: 'Switch working directory' });
    const missingRow = menu.querySelector('.thread-git-missing-entry') as HTMLElement;
    expect(missingRow).toBeTruthy();

    const title = missingRow.querySelector('.thread-git-context-item-title');
    expect(title?.textContent).toBe('wt-deleted');
    expect(within(missingRow).getByText('Directory missing')).toBeVisible();
    expect(missingRow.querySelector('.middle-name-tail')?.textContent).toBe('/wt-deleted');
  });
});
