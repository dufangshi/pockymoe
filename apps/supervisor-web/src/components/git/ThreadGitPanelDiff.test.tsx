import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import * as api from '../../lib/api';
import { clearDeviceResourceCache } from '../../lib/useDeviceResource';
import * as git from '../../lib/gitApi';
import { ThreadGitPanel } from './ThreadGitPanel';

vi.mock('../../lib/api', async importOriginal => {
  const actual = await importOriginal<typeof import('../../lib/api')>();
  return { ...actual, request: vi.fn() };
});

vi.mock('../../lib/gitApi', async importOriginal => {
  const actual = await importOriginal<typeof import('../../lib/gitApi')>();
  return {
    ...actual,
    fetchGitBranches: vi.fn(),
    gitWrite: vi.fn(),
    fetchThreadWorkingContext: vi.fn(),
    fetchThreadGitStatus: vi.fn(),
    fetchThreadGitDiff: vi.fn(),
    fetchThreadGitCommits: vi.fn(),
    fetchThreadGitGraph: vi.fn(),
    forgetMissingWorkingCopy: vi.fn().mockResolvedValue({ removed: true, workingCopyId: '' }),
  };
});

const pending = <T,>() => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
};

const PATCH_A = 'diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,2 +1,2 @@\n-const a = 1;\n+const a = 2;\n';
const PATCH_B = 'diff --git a/src/b.ts b/src/b.ts\n--- a/src/b.ts\n+++ b/src/b.ts\n@@ -1,2 +1,2 @@\n-const b = 1;\n+const b = 2;\n';

const PATCH_BINARY = 'diff --git a/assets/logo.png b/assets/logo.png\nnew file mode 100644\nBinary files /dev/null and b/assets/logo.png differ\n';

beforeEach(() => {
  vi.clearAllMocks();
  clearDeviceResourceCache();
  localStorage.clear();
  sessionStorage.clear();
  setLocale('en');
  Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' });
  vi.mocked(api.request).mockResolvedValue({
    hosts: [],
    writingInstructions: '',
    generation: { source: 'auto', resolved: { kind: 'codex' } },
  });
  vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({
    configuredCwd: '/repo',
    primaryWorkingCopyId: 'wc-1',
    workingCopies: [
      {
        id: 'wc-1',
        repositoryId: 'repo',
        repositoryPath: '/repo',
        repositoryName: 'repo',
        path: '/repo',
        branch: 'feat/diff',
        head: 'abc1234000',
        defaultBranch: 'main',
        managed: true,
        source: 'configured',
        lastObservedAt: null,
        exists: true,
      },
    ],
    observations: [],
  });
  vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
    workingCopyId: 'wc-1',
    branch: 'feat/diff',
    head: 'abc1234000',
    upstream: 'origin/feat/diff',
    ahead: 1,
    behind: 0,
    stashCount: 0,
    files: [
      { path: 'src/a.ts', indexStatus: ' ', worktreeStatus: 'M' },
      { path: 'src/b.ts', indexStatus: ' ', worktreeStatus: 'M' },
    ],
    truncated: false,
  });
  vi.mocked(git.fetchGitBranches).mockResolvedValue({
    current: 'feat/diff',
    detached: false,
    branches: [
      { name: 'feat/diff', remote: false, ahead: 1, behind: 0 },
      { name: 'main', remote: false, ahead: 0, behind: 0 },
      { name: 'origin/release', remote: true, ahead: 0, behind: 0 },
    ],
  });
  vi.mocked(git.fetchThreadGitGraph).mockResolvedValue({
    workingCopyId: 'wc-1',
    repositoryId: 'repo',
    defaultBranch: 'main',
    refsFilter: 'all',
    includeRemotes: false,
    commits: [
      {
        oid: '9999999000000000000000000000000000000000',
        parents: ['bdec1f4000000000000000000000000000000000', '498eb25000000000000000000000000000000000'],
        subject: 'Merge feat/diff into main',
        author: 'Dev',
        authoredAt: '2026-11-29T12:00:00Z',
      },
      {
        oid: 'bdec1f4000000000000000000000000000000000',
        parents: [],
        subject: 'Base commit',
        author: 'Dev',
        authoredAt: '2026-11-29T11:00:00Z',
      },
    ],
    refs: [],
    workingCopies: [],
    nextCursor: null,
    hasMore: false,
    truncated: false,
  });
});

describe('ThreadGitPanel Round 2 diff, compare & merge history flows', () => {
  it('locates a delivered change and inserts just that patch into the draft', async () => {
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => ({
      workingCopyId:copy, area:input.area, patch:input.path === 'src/b.ts' ? PATCH_B : PATCH_A, truncated:false,
    }));
    const add = vi.fn();
    render(<ThreadGitPanel threadId="t1" deliveryTarget={{path:'src/b.ts'}} canWrite onAskAgent={add} />);
    await waitFor(() => expect(document.querySelector('[data-text="const b = 2;"]')).toBeTruthy());
    fireEvent.click(screen.getByRole('button',{name:'Add diff to draft'}));
    expect(add).toHaveBeenCalledWith(`Git diff · src/b.ts\n\n${PATCH_B}`);
  });

  it('goes back to the uncommitted changes when they are asked for, from any other view', async () => {
    vi.mocked(git.fetchThreadGitDiff).mockResolvedValue({ workingCopyId: 'wc-1', area: 'worktree', patch: PATCH_A, truncated: false });
    const view = render(<ThreadGitPanel threadId="t1" canWrite />);
    await waitFor(() => expect(document.querySelector('.thread-git-file-item')).toBeTruthy());
    fireEvent.click(screen.getByRole('button', { name: 'History' }));
    await waitFor(() => expect(document.querySelector('.thread-git-file-item')).toBeNull());
    view.rerender(<ThreadGitPanel threadId="t1" canWrite deliveryTarget={{ path: '' }} />);
    await waitFor(() => expect(document.querySelectorAll('.thread-git-file-item')).toHaveLength(2));
    expect(document.querySelector('.thread-git-panel')!.hasAttribute('data-opened')).toBe(false);
  });

  it('clears the previous file and shows loading text when switching files, while keeping same-file ignore-whitespace refreshes inline (G2-12, G1-17)', async () => {
    const slowFileB = pending<git.GitDiff>();
    const slowWsDiff = pending<git.GitDiff>();
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => {
      if (input.ignoreWhitespace) return slowWsDiff.promise;
      if (input.path === 'src/b.ts') return slowFileB.promise;
      return { workingCopyId: copy, area: input.area, patch: PATCH_A, truncated: false };
    });

    render(<ThreadGitPanel threadId="t1" canWrite />);
    await waitFor(() => expect(document.querySelector('[data-text="const a = 2;"]')).toBeTruthy());
    expect(git.fetchThreadGitStatus).toHaveBeenCalledTimes(1);

    // Click src/b.ts: previous file's diff clears immediately, loading skeleton + text shows, zero extra git/status call
    fireEvent.click(screen.getByRole('button', { name: 'View diff for src/b.ts' }));
    expect(document.querySelector('[data-text="const a = 2;"]')).toBeNull();
    const skeleton = screen.getByTestId('git-diff-skeleton');
    expect(skeleton).toBeVisible();
    expect(skeleton).toHaveAttribute('role', 'status');
    expect(skeleton).toHaveTextContent('Loading diff…');
    expect(git.fetchThreadGitStatus).toHaveBeenCalledTimes(1);

    await act(async () => {
      slowFileB.resolve({ workingCopyId: 'wc-1', area: 'worktree', patch: PATCH_B, truncated: false });
    });
    await waitFor(() => expect(document.querySelector('[data-text="const b = 2;"]')).toBeTruthy());
    expect(screen.queryByTestId('git-diff-skeleton')).toBeNull();
    expect(git.fetchThreadGitStatus).toHaveBeenCalledTimes(1);

    // Toggle Ignore whitespace on the SAME file: current diff stays visible, zero extra git/status call, then reason bar appears
    fireEvent.click(screen.getByRole('button', { name: 'Diff options' }));
    fireEvent.click(await screen.findByRole('menuitemcheckbox', { name: 'Ignore whitespace' }));
    expect(document.querySelector('[data-text="const b = 2;"]')).toBeVisible();
    expect(screen.queryByTestId('git-diff-skeleton')).toBeNull();
    expect(document.querySelector('.thread-git-review')).toHaveAttribute('data-refreshing', 'true');
    expect(git.fetchThreadGitStatus).toHaveBeenCalledTimes(1);

    await act(async () => {
      slowWsDiff.resolve({ workingCopyId: 'wc-1', area: 'worktree', patch: PATCH_B, truncated: false });
    });
    const notice = await screen.findByTestId('git-hunk-disabled-notice');
    expect(notice).toHaveTextContent('Ignore whitespace is on — per-hunk stage and discard are unavailable.');
    expect(screen.queryByRole('button', { name: /^Stage hunk/ })).toBeNull();

    // Quick recovery button turns ignore whitespace off and restores Stage hunk button
    fireEvent.click(within(notice).getByRole('button', { name: 'Turn off ignore whitespace' }));
    await waitFor(() => expect(screen.queryByTestId('git-hunk-disabled-notice')).toBeNull());
    expect(git.fetchThreadGitStatus).toHaveBeenCalledTimes(1);
  });

  it('never leaves a binary placeholder under a newly selected large text file while loading (G2-12)', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'wc-1',
      branch: 'feat/diff',
      head: 'abc1234000',
      upstream: 'origin/feat/diff',
      ahead: 1,
      behind: 0,
      stashCount: 0,
      files: [
        { path: 'assets/logo.png', indexStatus: '?', worktreeStatus: '?' },
        { path: 'data/big-table.ts', indexStatus: ' ', worktreeStatus: 'M' },
      ],
      truncated: false,
    });
    const slowBig = pending<git.GitDiff>();
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => {
      if (input.path === 'assets/logo.png') {
        return { workingCopyId: copy, area: input.area, patch: PATCH_BINARY, truncated: false };
      }
      if (input.path === 'data/big-table.ts') return slowBig.promise;
      return { workingCopyId: copy, area: input.area, patch: `${PATCH_BINARY}${PATCH_B.replaceAll('src/b.ts', 'data/big-table.ts')}`, truncated: false };
    });

    render(<ThreadGitPanel threadId="t1" canWrite />);
    await waitFor(() => expect(document.querySelector('[data-file-key="worktree:assets/logo.png"]')).toBeTruthy());

    // Open binary file first and confirm its binary notice renders
    fireEvent.click(document.querySelector('[data-file-key="worktree:assets/logo.png"]')!);
    await waitFor(() => expect(screen.getByText(/New binary file/i)).toBeVisible());

    // Switch to slow large text file: binary notice must vanish immediately and loading text must show
    fireEvent.click(document.querySelector('[data-file-key="worktree:data/big-table.ts"]')!);
    expect(screen.queryByText(/New binary file/i)).toBeNull();
    const skeleton = screen.getByTestId('git-diff-skeleton');
    expect(skeleton).toBeVisible();
    expect(skeleton).toHaveTextContent('Loading diff…');
    expect(document.querySelector('.thread-git-diff-title')).toHaveTextContent('data/big-table.ts');

    await act(async () => {
      slowBig.resolve({
        workingCopyId: 'wc-1',
        area: 'worktree',
        patch: PATCH_B.replaceAll('src/b.ts', 'data/big-table.ts'),
        truncated: false,
      });
    });
    await waitFor(() => expect(document.querySelector('[data-text="const b = 2;"]')).toBeTruthy());
    expect(screen.queryByTestId('git-diff-skeleton')).toBeNull();
  });

  it('defaults Compare scope to the default branch and switches base via the searchable branch picker (G1-19)', async () => {
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => ({
      workingCopyId: copy,
      area: input.area,
      patch: PATCH_A,
      truncated: false,
    }));

    render(<ThreadGitPanel threadId="t1" canWrite />);
    await waitFor(() => expect(document.querySelector('[data-text="const a = 2;"]')).toBeTruthy());

    fireEvent.click(screen.getByRole('button', { name: /^Changes scope:/ }));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /Compare with base/ }));
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith(
      't1',
      'wc-1',
      { area: 'branch', base: 'main' },
      undefined,
      expect.any(AbortSignal),
    ));

    // Open searchable base picker and select origin/release
    fireEvent.click(screen.getByRole('button', { name: 'Base branch: main' }));
    const menu = await screen.findByRole('menu', { name: 'Choose comparison base branch or commit' });
    fireEvent.click(await within(menu).findByRole('menuitemradio', { name: /origin\/release/ }));
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith(
      't1',
      'wc-1',
      { area: 'branch', base: 'origin/release' },
      undefined,
      expect.any(AbortSignal),
    ));
  });

  it('notes the first parent in the commit diff header when inspecting a merge commit (G1-25)', async () => {
    vi.mocked(git.fetchThreadGitDiff).mockResolvedValue({
      workingCopyId: 'wc-1',
      area: 'commit',
      patch: PATCH_A,
      truncated: false,
    });

    render(<ThreadGitPanel threadId="t1" />);
    await waitFor(() => expect(document.querySelector('[data-text="const a = 2;"]')).toBeTruthy());
    fireEvent.click(screen.getByRole('button', { name: 'History' }));
    const mergeRow = await screen.findByRole('option', { name: /Merge feat\/diff into main/ });
    fireEvent.click(mergeRow);
    expect(await screen.findByText('vs first parent bdec1f4')).toBeVisible();
  });
});
