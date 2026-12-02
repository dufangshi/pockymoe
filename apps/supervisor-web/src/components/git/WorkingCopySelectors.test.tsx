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

  it('shows a non-repo workspace header, groups workspace repos under 此工作区中的仓库, and omits Workspace badge on sub-repos', () => {
    setLocale('zh-CN');
    const folderContext: ThreadWorkingContext = {
      configuredCwd: '/home/u/dev/reverse',
      workspacePath: '/home/u/dev/reverse',
      workspaceIsGitRepo: false,
      workspaceRepositoryId: null,
      primaryWorkingCopyId: 'wc-vp',
      workingCopies: [
        {
          id: 'wc-cs2',
          repositoryId: 'repo-cs2',
          repositoryPath: '/home/u/dev/reverse/cs2radar',
          repositoryName: 'cs2radar',
          path: '/home/u/dev/reverse/cs2radar',
          branch: null,
          head: null,
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T01:00:00Z',
          exists: false,
        },
        {
          id: 'wc-vp',
          repositoryId: 'repo-vp',
          repositoryPath: '/home/u/dev/reverse/vision-pipeline',
          repositoryName: 'vision-pipeline',
          path: '/home/u/dev/reverse/vision-pipeline',
          branch: 'main',
          head: '2222222',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T03:00:00Z',
          exists: true,
        },
        {
          id: 'wc-ext',
          repositoryId: 'repo-ext',
          repositoryPath: '/home/u/dev/external-lib',
          repositoryName: 'external-lib',
          path: '/home/u/dev/external-lib',
          branch: 'main',
          head: '4444444',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T02:00:00Z',
          exists: true,
        },
      ],
      workspaceRepositories: [
        {
          id: 'wc-tools',
          repositoryId: 'repo-tools',
          repositoryPath: '/home/u/dev/reverse/tools',
          repositoryName: 'tools',
          path: '/home/u/dev/reverse/tools',
          branch: 'main',
          head: '3333333',
          defaultBranch: 'main',
          managed: false,
          source: 'workspace',
          lastObservedAt: null,
          exists: true,
        },
      ],
      observations: [],
    };
    const groups = buildWorkingCopyGroups(folderContext, { includeMissing: true });
    const activeRepo = groups.find(g => g.name === 'vision-pipeline')!;
    const activeEntry = activeRepo.existingCopies[0]!;
    const onSelectCopy = vi.fn();

    render(
      <WorkingCopySelectors
        groups={groups}
        activeRepo={activeRepo}
        activeEntry={activeEntry}
        workspacePath={folderContext.workspacePath}
        workspaceIsGitRepo={false}
        canForgetMissing
        onSelectCopy={onSelectCopy}
        onForgetMissing={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('git-repo-trigger'));
    const menu = screen.getByRole('menu', { name: '切换仓库' });
    expect(within(menu).getByTestId('git-workspace-not-repo-note')).toHaveTextContent('工作区 reverse · 不是 Git 仓库');
    expect(within(menu).getByText('此工作区中的仓库')).toBeVisible();
    expect(within(menu).getByText('此线程还在这些仓库里工作过')).toBeVisible();
    // No sub-repository gets the "工作区" badge.
    expect(within(menu).queryByText('工作区')).toBeNull();
    const cs2Item = within(menu).getByRole('menuitemradio', { name: /cs2radar/ });
    expect(within(cs2Item).getByText('目录已不存在')).toBeVisible();
    expect(within(cs2Item).queryByText('工作区')).toBeNull();

    // Choosing an untouched discovered workspace repository calls onSelectCopy.
    fireEvent.click(within(menu).getByRole('menuitemradio', { name: /tools/ }));
    expect(onSelectCopy).toHaveBeenCalledWith('wc-tools');
  });

  it('keeps the Repository menu openable for a single repo inside a non-repo workspace folder', () => {
    setLocale('en');
    const singleInFolder: ThreadWorkingContext = {
      configuredCwd: '/home/u/dev/reverse',
      workspacePath: '/home/u/dev/reverse',
      workspaceIsGitRepo: false,
      workspaceRepositoryId: null,
      primaryWorkingCopyId: null,
      workingCopies: [],
      workspaceRepositories: [
        {
          id: 'wc-only',
          repositoryId: 'repo-only',
          repositoryPath: '/home/u/dev/reverse/vision-pipeline',
          repositoryName: 'vision-pipeline',
          path: '/home/u/dev/reverse/vision-pipeline',
          branch: 'main',
          head: '2222222',
          defaultBranch: 'main',
          managed: false,
          source: 'workspace',
          lastObservedAt: null,
          exists: true,
        },
      ],
      observations: [],
    };
    const groups = buildWorkingCopyGroups(singleInFolder, { includeMissing: true });
    render(
      <WorkingCopySelectors
        groups={groups}
        activeRepo={groups[0]!}
        activeEntry={groups[0]!.existingCopies[0]!}
        workspacePath={singleInFolder.workspacePath}
        workspaceIsGitRepo={false}
        canForgetMissing
        onSelectCopy={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('git-repo-trigger'));
    const menu = screen.getByRole('menu', { name: 'Switch repository' });
    expect(within(menu).getByTestId('git-workspace-not-repo-note')).toHaveTextContent('Workspace reverse · not a Git repository');
    expect(within(menu).getByText('Repositories in this workspace')).toBeVisible();
    expect(within(menu).queryByText('Workspace')).toBeNull();
  });
});
