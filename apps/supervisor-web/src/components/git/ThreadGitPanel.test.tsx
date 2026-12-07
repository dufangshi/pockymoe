import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { AppShellNavContext, type AppShellNavContextValue } from '@pockymoe/thread-ui';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import * as api from '../../lib/api';
import { clearDeviceResourceCache } from '../../lib/useDeviceResource';
import { ThreadGitPanel } from './ThreadGitPanel';
import * as git from '../../lib/gitApi';

const { ApiError } = api;

vi.mock('../../lib/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/api')>();
  return {
    ...actual,
    request: vi.fn(),
  };
});

vi.mock('../../lib/gitApi', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/gitApi')>();
  return {
    ...actual,
    fetchCheckpoints: vi.fn().mockResolvedValue({ turns: [] }),
    fetchGitBranches: vi.fn(),
    fetchGitStashes: vi.fn().mockResolvedValue({ workingCopyId: 'a', stashes: [], truncated: false }),
    gitWrite: vi.fn(),
    fetchThreadWorkingContext: vi.fn(),
    fetchThreadGitStatus: vi.fn(),
    fetchThreadGitDiff: vi.fn(),
    fetchThreadGitCommits: vi.fn(),
    fetchThreadGitGraph: vi.fn(),
    forgetMissingWorkingCopy: vi.fn().mockResolvedValue({ removed: true, workingCopyId: '' }),
  };
});

const context: git.ThreadWorkingContext = {
  configuredCwd: '/repo',
  primaryWorkingCopyId: 'a',
  workingCopies: [
    { id: 'a', repositoryId: 'repo', path: '/repo.worktrees/a', branch: 'feature/a', head: 'aaaaaaaa', managed: true, source: 'created', lastObservedAt: null },
    { id: 'b', repositoryId: 'repo', path: '/repo.worktrees/b', branch: 'feature/b', head: 'bbbbbbbb', managed: false, source: 'observed', lastObservedAt: null },
  ],
  observations: [{ workingCopyId: 'b', cwd: '/repo.worktrees/b/src', source: 'commandCwd', toolCallId: 'tool', agentId: null, observedAt: '2026-11-01T12:00:00Z' }],
};

const pending = <T,>() => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
};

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
  vi.mocked(git.fetchCheckpoints).mockResolvedValue({ turns: [] });
  vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue(context);
  vi.mocked(git.fetchThreadGitStatus).mockImplementation(async (_id, copy) => ({
    workingCopyId: copy,
    branch: `feature/${copy}`,
    head: 'abc',
    upstream: `origin/feature/${copy}`,
    ahead: 0,
    behind: 0,
    stashCount: 0,
    files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
    truncated: false,
  }));
  vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => ({
    workingCopyId: copy,
    area: input.area,
    patch: `diff ${copy}`,
    truncated: false,
  }));
  vi.mocked(git.fetchThreadGitCommits).mockResolvedValue({
    commits: [{ oid: 'abc123', subject: 'Fix worktree paths', author: 'Dev', authoredAt: '2026-11-01T12:00:00Z' }],
    hasMore: true,
  });
  vi.mocked(git.fetchThreadGitGraph).mockResolvedValue({
    workingCopyId: 'a',
    repositoryId: 'repo',
    defaultBranch: 'main',
    refsFilter: 'all',
    includeRemotes: false,
    commits: [
      { oid: 'abc1230000000000000000000000000000000000', parents: ['def4560000000000000000000000000000000000'], subject: 'Fix worktree paths', author: 'Dev', authoredAt: '2026-11-01T12:00:00Z' },
      { oid: 'def4560000000000000000000000000000000000', parents: [], subject: 'Initial commit', author: 'Dev', authoredAt: '2026-11-01T10:00:00Z' },
    ],
    refs: [
      { name: 'HEAD', kind: 'head', oid: 'abc1230000000000000000000000000000000000', current: true, upstream: null, ahead: 0, behind: 0, isDefault: false },
      { name: 'feature/a', kind: 'local', oid: 'abc1230000000000000000000000000000000000', current: true, upstream: 'origin/feature/a', ahead: 1, behind: 0, aheadOfDefault: 1, behindDefault: 0, isDefault: false, committerDate: '2026-11-01T12:00:00Z' },
      { name: 'main', kind: 'local', oid: 'def4560000000000000000000000000000000000', current: false, upstream: 'origin/main', ahead: 0, behind: 0, isDefault: true, committerDate: '2026-11-01T10:00:00Z' },
    ],
    workingCopies: [
      { id: 'a', path: '/repo.worktrees/a', branch: 'feature/a', head: 'abc1230000000000000000000000000000000000', dirty: { files: 1, additions: 4, deletions: 1 }, threads: [{ id: 'thread', title: 'Main thread', agentId: 'codex', provider: 'acp', status: 'idle' }] },
      { id: 'other-wc', path: '/repo.worktrees/other', branch: 'agent/other', head: 'def4560000000000000000000000000000000000', dirty: { files: 2, additions: 9, deletions: 0 }, threads: [{ id: 'thread-other', title: 'Delegate polish', agentId: 'claude', provider: 'claude', status: 'running' }] },
    ],
    nextCursor: null,
    hasMore: false,
    truncated: false,
  });
  vi.mocked(git.fetchGitBranches).mockResolvedValue({
    current: 'feature/a',
    detached: false,
    branches: [
      { name: 'feature/a', remote: false, ahead: 1, behind: 0 },
      { name: 'main', remote: false, ahead: 0, behind: 0 },
      { name: 'origin/release', remote: true, ahead: 0, behind: 0 },
    ],
  });
});

describe('thread Git inspection', () => {
  it('loads for its thread and keeps the working-copy facts on one line, with details on request', async () => {
    render(<ThreadGitPanel threadId="thread" deviceId="device" />);
    await screen.findByRole('button', { name: 'View diff for src/app.rs' }, { timeout: 5000 });
    expect(git.fetchThreadGitStatus).toHaveBeenCalledWith('thread', 'a', 'device', expect.any(AbortSignal));
    expect(screen.getAllByText('feature/a')).toHaveLength(1);
    expect(screen.getByText('abc')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Copy HEAD commit hash' })).toBeVisible();
    expect(screen.queryByText('Primary working directory')).toBeNull();
    expect(screen.queryByText('Selecting a working directory here only changes this view.')).toBeNull();
    const details = screen.getByRole('button', { name: 'Working directory details' });
    fireEvent.click(details);
    expect(details).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('Primary working directory')).toBeVisible();
    expect(screen.getByText('Created by Pockymoe')).toBeVisible();
    expect(screen.getByText('Selecting a working directory here only changes this view.')).toBeVisible();
    expect(screen.getAllByRole('button', { name: 'Copy absolute path' })).toHaveLength(2);
    expect(screen.getByRole('note')).toHaveTextContent('Latest operation in feature/b');
    fireEvent.click(screen.getByRole('button', { name: 'View diff for src/app.rs' }));
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith('thread', 'a', { area: 'worktree', path: 'src/app.rs' }, 'device', expect.any(AbortSignal)));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('discards a late diff response after selecting another worktree', async () => {
    const first = pending<git.GitDiff>();
    vi.mocked(git.fetchThreadGitDiff).mockImplementationOnce(() => first.promise);
    render(<ThreadGitPanel threadId="thread" />);
    const selector = await screen.findByTestId('git-working-dir-trigger');
    fireEvent.click(selector);
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /feature\/b/ }));
    await screen.findByText('diff b');
    await act(async () => first.resolve({ workingCopyId: 'a', area: 'worktree', patch: 'stale patch from a', truncated: false }));
    expect(screen.queryByText('stale patch from a')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Working directory details' }));
    expect(screen.getByText('Viewing this working directory')).toBeVisible();
  });

  it.each([403, 404])('shows an unavailable explanation when the device returns %s', async code => {
    vi.mocked(git.fetchThreadWorkingContext).mockRejectedValue(new ApiError(code, { code: 'service_unavailable', message: 'Device refused' }));
    render(<ThreadGitPanel threadId="thread" />);
    await screen.findByRole('button', { name: 'Why it is unavailable' });
    expect(git.fetchThreadGitDiff).not.toHaveBeenCalled();
    expect(screen.queryByText('Loading Git data…')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Why it is unavailable' }));
    expect(await screen.findByText(code === 403 ? 'Git inspection needs owner access or write access to the whole device.' : 'Git inspection is unavailable on this Supervisor.')).toBeVisible();
  });

  it('defers hidden-tab invalidations, then refreshes once visible', async () => {
    const view = render(<ThreadGitPanel threadId="thread" refreshKey="one" />);
    await screen.findByText('diff a');
    const count = vi.mocked(git.fetchThreadWorkingContext).mock.calls.length;
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' });
    fireEvent(document, new Event('visibilitychange'));
    view.rerender(<ThreadGitPanel threadId="thread" refreshKey="two" />);
    await act(async () => {});
    expect(git.fetchThreadWorkingContext).toHaveBeenCalledTimes(count);
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' });
    fireEvent(document, new Event('visibilitychange'));
    await waitFor(() => expect(git.fetchThreadWorkingContext).toHaveBeenCalledTimes(count + 1));
  });

  it('falls back to paged flat commits when /git/graph is unsupported without an error mark, and translates cleanly', async () => {
    vi.mocked(git.fetchThreadGitGraph).mockRejectedValue(new ApiError(404, { code: 'not_found', message: 'Not found' }));
    render(<ThreadGitPanel threadId="thread" />);
    await screen.findByText('diff a');
    expect(git.fetchThreadGitCommits).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'History' }));
    await screen.findByText('Fix worktree paths');
    expect(screen.queryByRole('button', { name: 'Why it failed' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Next page' }));
    await waitFor(() => expect(git.fetchThreadGitCommits).toHaveBeenLastCalledWith('thread', 'a', 30, undefined, expect.any(AbortSignal)));
    act(() => setLocale('zh-CN'));
    expect(screen.getByRole('button', { name: '历史' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: '下一页' })).toBeVisible();
    expect(screen.getByRole('note')).toHaveTextContent('最近一次操作在 feature/b');
  });

  it('shows GitGraph in History, opens a commit diff, returns with selection kept, and routes uncommitted changes', async () => {
    const onOpenThread = vi.fn();
    render(<ThreadGitPanel threadId="thread" onOpenThread={onOpenThread} />);
    await screen.findByText('diff a');
    fireEvent.click(screen.getByRole('button', { name: 'History' }));
    await screen.findByTestId('git-graph');
    expect(git.fetchThreadGitCommits).not.toHaveBeenCalled();

    // Selecting a commit in the graph opens its commit diff
    fireEvent.click(await screen.findByRole('option', { name: /Fix worktree paths/ }));
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith('thread', 'a', { area: 'commit', base: 'abc1230000000000000000000000000000000000' }, undefined, expect.any(AbortSignal)));
    const copyCommitBtn = await screen.findByRole('button', { name: 'Copy commit hash' });
    expect(copyCommitBtn).toBeVisible();
    expect(within(copyCommitBtn.closest('.thread-git-commit-bar') as HTMLElement).getByText('abc1230')).toBeVisible();
    expect(screen.getByRole('button', { name: 'History' })).toHaveAttribute('aria-pressed', 'true');

    // Clicking Back returns to GitGraph with the commit still marked selected
    fireEvent.click(screen.getByRole('button', { name: 'Back to history' }));
    const returnedRow = await screen.findByRole('option', { name: /Fix worktree paths/ });
    expect(returnedRow).toHaveAttribute('data-selected', 'true');

    // Clicking another thread's uncommitted changes shows a notice with Open thread
    fireEvent.click(screen.getByRole('option', { name: /Uncommitted changes, agent\/other/ }));
    expect(await screen.findByText(/belongs to thread “Delegate polish”/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Open thread' }));
    expect(onOpenThread).toHaveBeenCalledWith('thread-other');

    // Clicking the current thread's uncommitted row jumps to Changes -> Uncommitted changes
    fireEvent.click(screen.getByRole('option', { name: /Uncommitted changes, feature\/a/ }));
    await waitFor(() => expect(within(screen.getByRole('group', { name: 'Git view' })).getByRole('button', { name: /^Changes/ })).toHaveAttribute('aria-pressed', 'true'));
  });

  it('has no chooser, source tag or explanation for a single working copy, and no zero counts', async () => {
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({ ...context, workingCopies: [{ ...context.workingCopies[0]!, source: 'configured' }], observations: [] });
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => ({
      workingCopyId: copy,
      area: input.area,
      truncated: false,
      patch: 'diff --git a/src/app.rs b/src/app.rs\n--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1 +1,2 @@\n line\n+new line\n',
    }));
    render(<ThreadGitPanel threadId="thread" />);
    await screen.findByText('feature/a');
    expect(screen.queryByRole('combobox', { name: 'Working copy' })).toBeNull();
    expect(screen.queryByRole('note')).toBeNull();
    expect(screen.getByRole('button', { name: 'Refresh Git status' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Working directory details' }));
    expect(screen.queryByText('Selecting a working directory here only changes this view.')).toBeNull();
    expect(screen.queryByText('Primary working directory')).toBeNull();
    expect(screen.getByRole('button', { name: 'Copy absolute path' })).toBeVisible();
    const files = within(screen.getByRole('complementary', { name: 'Changed files' }));
    await waitFor(() => expect(files.getByRole('button', { name: 'View diff for src/app.rs' })).toHaveTextContent('+1'));
    expect(files.getByRole('button', { name: 'View diff for src/app.rs' })).not.toHaveTextContent('−0');
  });

  it('groups staged and unstaged files in one list and loads the matching diff area', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc',
      truncated: false,
      files: [
        { path: 'src/app.rs', indexStatus: 'M', worktreeStatus: ' ' },
        { path: 'docs/new.md', indexStatus: '?', worktreeStatus: '?' },
      ],
    });
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => ({
      workingCopyId: copy,
      area: input.area,
      truncated: false,
      patch: input.area === 'index'
        ? 'diff --git a/src/app.rs b/src/app.rs\n--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1 +1 @@\n-old line\n+new line\n'
        : 'diff --git a/docs/new.md b/docs/new.md\n--- /dev/null\n+++ b/docs/new.md\n@@ -0,0 +1 @@\n+# hello\n',
    }));
    render(<ThreadGitPanel threadId="thread" />);
    const files = within(await screen.findByRole('complementary', { name: 'Changed files' }));
    await waitFor(() => expect(files.getByRole('button', { name: 'View diff for docs/new.md' })).toBeVisible());
    expect(files.getByRole('button', { name: 'View diff for src/app.rs' })).toBeVisible();
    expect(files.getByText('Staged Changes')).toBeVisible();
    expect(files.getByText('Changes')).toBeVisible();

    fireEvent.click(files.getByRole('button', { name: 'View diff for src/app.rs' }));
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith('thread', 'a', { area: 'index', path: 'src/app.rs' }, undefined, expect.any(AbortSignal)));
    await waitFor(() => {
      const addLine = document.querySelector('[data-kind="add"][data-text="new line"]');
      const delLine = document.querySelector('[data-kind="del"][data-text="old line"]');
      expect(addLine).toBeTruthy();
      expect(delLine).toBeTruthy();
      expect(addLine?.textContent?.trim()).toBe('+new line');
      expect(delLine?.textContent?.trim()).toBe('-old line');
    });
  });

  it('jumps to the working copy of a recent operation without changing the thread', async () => {
    render(<ThreadGitPanel threadId="thread" />);
    await screen.findByText('diff a');
    fireEvent.click(screen.getByRole('button', { name: 'View that working directory' }));
    await screen.findByText('diff b');
    expect(screen.getByTestId('git-working-dir-trigger')).toHaveTextContent('b');
    expect(screen.queryByRole('button', { name: 'View that working directory' })).toBeNull();
    expect(screen.getByRole('note')).toHaveTextContent('Latest operation was here');
    expect(git.fetchThreadGitStatus).toHaveBeenLastCalledWith('thread', 'b', undefined, expect.any(AbortSignal));
  });

  it('shows a binary file and an untracked file each under its own name', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc',
      truncated: false,
      files: [
        { path: 'docs/diagram.png', indexStatus: '?', worktreeStatus: '?' },
        { path: 'sup2.pid', indexStatus: '?', worktreeStatus: '?' },
      ],
    });
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => ({
      workingCopyId: copy,
      area: input.area,
      truncated: false,
      patch: input.path === 'sup2.pid'
        ? ''
        : '--- /dev/null\n+++ b/docs/diagram.png\nBinary files /dev/null and b/docs/diagram.png differ\n--- /dev/null\n+++ b/sup2.pid\n@@ -0,0 +1 @@\n+1087690\n',
    }));
    render(<ThreadGitPanel threadId="thread" />);
    const files = within(await screen.findByRole('complementary', { name: 'Changed files' }));
    await waitFor(() => expect(files.getByRole('button', { name: 'View diff for docs/diagram.png' })).toHaveTextContent('Binary'));
    expect(files.getByRole('button', { name: 'View diff for sup2.pid' })).toHaveTextContent('+1');
    expect(files.getByText('2 files')).toBeVisible();
    expect(screen.getByTestId('thread-git')).not.toHaveAttribute('data-opened');
    const diff = within(screen.getByRole('region', { name: 'All files' }));
    const diagramSection = diff.getByRole('button', { name: 'View diff for docs/diagram.png' }).closest('section')!;
    expect(within(diagramSection as HTMLElement).getByText('Binary')).toBeVisible();
    expect(diff.getByText('New binary file; contents are not shown as text')).toBeVisible();
    const pid = diff.getByRole('button', { name: 'View diff for sup2.pid' }).closest('section')!;
    expect(pid.querySelector('[data-kind="add"]')?.textContent?.trim()).toBe('+1087690');
    fireEvent.click(diff.getByRole('button', { name: 'View diff for sup2.pid' }));
    expect(screen.getByTestId('thread-git')).toHaveAttribute('data-opened', 'true');
    expect(await screen.findByText('Empty file')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'All diffs' }));
    expect(screen.getByTestId('thread-git')).not.toHaveAttribute('data-opened');
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith('thread', 'a', { area: 'worktree' }, undefined, expect.any(AbortSignal)));
  });

  it('steps through files from the diff and returns to the list', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc',
      truncated: false,
      files: [
        { path: 'a.txt', indexStatus: ' ', worktreeStatus: 'M' },
        { path: 'b.txt', indexStatus: ' ', worktreeStatus: 'M' },
      ],
    });
    render(<ThreadGitPanel threadId="thread" />);
    fireEvent.click(await screen.findByRole('button', { name: 'View diff for a.txt' }));
    expect(screen.getByTestId('thread-git')).toHaveAttribute('data-opened', 'true');
    expect(screen.getByRole('button', { name: 'Previous file' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: 'Next file' }));
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith('thread', 'a', { area: 'worktree', path: 'b.txt' }, undefined, expect.any(AbortSignal)));
    expect(screen.getByRole('button', { name: 'Next file' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: 'Back to files' }));
    expect(screen.getByTestId('thread-git')).not.toHaveAttribute('data-opened');
    expect(screen.getByRole('button', { name: 'View diff for b.txt' })).toHaveFocus();
  });

  it('says a clean working tree is clean', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({ workingCopyId: 'a', branch: 'feature/a', head: 'abc', upstream: 'origin/feature/a', ahead: 0, behind: 0, files: [], truncated: false });
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_id, copy, input) => ({ workingCopyId: copy, area: input.area, truncated: false, patch: '' }));
    render(<ThreadGitPanel threadId="thread" canWrite />);
    expect(await screen.findByText('Working directory clean')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'All diffs' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Up to date' })).toBeDisabled();
  });
});

describe('owner write controls, branch picker, split action, commit box, and turns', () => {
  it('stages a file via row button or Space, switches to Turn scope, and opens the Restore dialog', async () => {
    vi.mocked(git.fetchCheckpoints).mockResolvedValue({
      turns: [
        { turnId: 'turn-1', turnIndex: 1, startedAt: '2026-11-01T12:00:00Z', status: 'completed', workingCopies: [{ workingCopyId: 'a', available: true, files: 1, additions: 2, deletions: 1 }] },
        { turnId: 'turn-2', turnIndex: 2, startedAt: '2026-11-01T12:05:00Z', status: 'completed', workingCopies: [{ workingCopyId: 'a', available: false, files: 0, additions: 0, deletions: 0, reason: 'Turn statistics unavailable' }] },
      ],
    });
    vi.mocked(git.gitWrite).mockImplementation(async (_tid, action) => {
      if (action === 'checkpoints/preview') return { files: ['src/app.rs'] };
      if (action === 'git/stage') {
        return {
          status: {
            workingCopyId: 'a',
            branch: 'feature/a',
            head: 'abc',
            files: [{ path: 'src/app.rs', indexStatus: 'M', worktreeStatus: ' ' }],
            truncated: false,
          },
        };
      }
      return { status: { workingCopyId: 'a', branch: 'feature/a', head: 'abc', files: [], truncated: false }, undoId: 'undo-1' };
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByRole('button', { name: 'View diff for src/app.rs' });

    // Row stage icon
    fireEvent.click(screen.getByRole('button', { name: 'Stage: src/app.rs' }));
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/stage', { workingCopyId: 'a', paths: ['src/app.rs'], confirmRunning: false }, undefined));

    // Keyboard Space on the now-staged row unstages it immediately
    const stagedRow = await screen.findByRole('button', { name: 'View diff for src/app.rs' });
    fireEvent.keyDown(stagedRow, { key: ' ' });
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/unstage', { workingCopyId: 'a', paths: ['src/app.rs'], confirmRunning: false }, undefined));

    // Switch scope to Latest turn (unavailable snapshot -> translated message, never raw English)
    fireEvent.click(screen.getByRole('button', { name: /^Changes scope:/ }));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /Latest turn/ }));
    expect(await screen.findByText('No working-directory snapshot was recorded for this turn.')).toBeVisible();
    expect(screen.queryByText('Turn statistics unavailable')).toBeNull();

    // Switch scope to Turn 1 (available snapshot -> Restore… dialog with both choices)
    fireEvent.click(screen.getByRole('button', { name: /^Changes scope:/ }));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /Turn 1/ }));
    await waitFor(() => expect(git.fetchThreadGitDiff).toHaveBeenLastCalledWith('thread', 'a', { area: 'turn', turnId: 'turn-1' }, undefined, expect.any(AbortSignal)));
    fireEvent.click(screen.getByRole('button', { name: 'Restore…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Restore working directory' });
    expect(within(dialog).getByText('Restore before this turn')).toBeVisible();
    expect(within(dialog).getByText('Restore after this turn')).toBeVisible();
    expect(await within(dialog).findByText('Affected files (1)')).toBeVisible();
  });

  it('opens the searchable BranchPicker and creates + switches to a new branch inline', async () => {
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({ ...context, workingCopies: [context.workingCopies[0]!], observations: [] });
    vi.mocked(git.gitWrite).mockResolvedValue({ ok: true });
    render(<ThreadGitPanel threadId="thread" canWrite />);
    const picker = await screen.findByRole('button', { name: 'Branch: feature/a' });
    fireEvent.click(picker);
    const search = await screen.findByRole('combobox', { name: 'Search or create branch…' });
    expect(screen.getByText('current')).toBeVisible();
    expect(screen.getByText('default')).toBeVisible();
    expect(screen.getByText('remote')).toBeVisible();

    fireEvent.change(search, { target: { value: 'feat/polish' } });
    fireEvent.click(await screen.findByRole('option', { name: 'Create branch “feat/polish”' }));
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/branchCreate', { workingCopyId: 'a', name: 'feat/polish', confirmRunning: false }, undefined));
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/checkout', { workingCopyId: 'a', branch: 'feat/polish', confirmRunning: false }, undefined));
  });

  it('explains the commit box, shows resolved generation source, and opens Source control settings on Change', async () => {
    const openSettingsSection = vi.fn();
    vi.mocked(git.gitWrite).mockImplementation(async (_tid, action) => {
      if (action === 'git/commitMessage') return { message: 'Update app logic', source: { kind: 'codex' } };
      return { ok: true };
    });
    render(
      <AppShellNavContext.Provider value={{ openSettingsSection } as unknown as AppShellNavContextValue}>
        <ThreadGitPanel threadId="thread" deviceId="dev-1" canWrite />
      </AppShellNavContext.Provider>,
    );
    await screen.findByRole('button', { name: 'View diff for src/app.rs' });

    // Scope trigger ARIA label includes active scope and file count; commit box has self-explanatory placeholder and visible empty reason
    expect(screen.getByRole('button', { name: 'Changes scope: Uncommitted changes (working directory), 1 file' })).toHaveTextContent('Uncommitted changes (working directory)');
    expect(screen.getByPlaceholderText('Commit message — describe these changes; leave blank to generate with ✨')).toBeVisible();
    expect(screen.getByText('Write a commit message first')).toBeVisible();

    // Header stays remote sync only (never a second Commit button), with dirty hint beside it (G1-10, G1-12).
    expect(screen.getByText('1 changed file')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Commit…' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Up to date' })).toBeVisible();

    // Generate button names the resolved source and passes all: true because nothing is staged
    const generateBtn = await screen.findByRole('button', { name: 'Generate commit message with Codex' });
    fireEvent.click(generateBtn);
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/commitMessage', { workingCopyId: 'a', all: true }, 'dev-1'));
    expect(screen.getByRole('textbox', { name: 'Commit message' })).toHaveValue('Update app logic');
    expect(screen.queryByText('Write a commit message first')).toBeNull();
    expect(await screen.findByText('Generated by Codex')).toBeVisible();

    // "Change" link opens Device settings -> Source control for this device
    fireEvent.click(screen.getByRole('button', { name: 'Change' }));
    expect(openSettingsSection).toHaveBeenCalledWith('sourceControl', 'dev-1');

    fireEvent.click(screen.getByRole('button', { name: 'Commit all 1 file' }));
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/commit', { workingCopyId: 'a', message: 'Update app logic', amend: false, all: true, confirmRunning: false }, 'dev-1'));
  });

  it('opens the diverged strategy dialog on Sync and stops before pushing if pull fails', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc',
      upstream: 'origin/feature/a',
      ahead: 2,
      behind: 1,
      stashCount: 0,
      files: [],
      truncated: false,
    });
    vi.mocked(git.gitWrite).mockRejectedValueOnce(new Error('CONFLICT (content): Merge conflict in src/app.rs'));
    render(<ThreadGitPanel threadId="thread" canWrite />);
    const syncBtn = await screen.findByRole('button', { name: 'Sync ↓1 ↑2' });
    fireEvent.click(syncBtn);
    const dialog = await screen.findByRole('dialog', { name: 'Branch has diverged' });
    fireEvent.click(within(dialog).getByRole('button', { name: /Merge remote changes/ }));
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/pull', { workingCopyId: 'a', mode: 'merge', confirmRunning: false }, undefined));
    // Must NOT have called git/push after failed pull
    expect(git.gitWrite).not.toHaveBeenCalledWith('thread', 'git/push', expect.anything(), expect.anything());
  });

  it('refreshes GitGraph when a header write succeeds (e.g. fetch/push/checkout)', async () => {
    vi.mocked(git.gitWrite).mockResolvedValue({ ok: true });
    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff a');
    fireEvent.click(screen.getByRole('button', { name: 'History' }));
    await screen.findByTestId('git-graph');
    const callsBefore = vi.mocked(git.fetchThreadGitGraph).mock.calls.length;

    fireEvent.click(screen.getByRole('button', { name: 'More Git actions' }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Fetch' }));
    await waitFor(() => expect(vi.mocked(git.fetchThreadGitGraph).mock.calls.length).toBeGreaterThan(callsBefore));
  });

  it('shows one compact static name (no duplicate labels or menus) for a single repo and single checkout with equal names', async () => {
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({
      configuredCwd: '/home/ubuntu/dev/remoteCodex',
      primaryWorkingCopyId: 'only',
      workingCopies: [
        {
          id: 'only',
          repositoryId: 'repo-main',
          repositoryPath: '/home/ubuntu/dev/remoteCodex',
          repositoryName: 'remoteCodex',
          path: '/home/ubuntu/dev/remoteCodex',
          branch: 'main',
          head: 'abcdef1234',
          defaultBranch: 'main',
          managed: false,
          source: 'configured',
          lastObservedAt: null,
          exists: true,
        },
      ],
      observations: [],
    });
    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff only');
    expect(screen.getByTestId('git-repo-static')).toHaveTextContent('remoteCodex');
    expect(screen.queryByTestId('git-working-dir-static')).toBeNull();
    expect(screen.queryByTestId('git-repo-trigger')).toBeNull();
    expect(screen.queryByTestId('git-working-dir-trigger')).toBeNull();
    expect(document.querySelector('.thread-git-where')?.hasAttribute('data-single-context')).toBe(true);
  });

  it('separates Repository and Working directory menus, shows badges and missing remove, resets scope, and shows skeleton while switching', async () => {
    const multiContext: git.ThreadWorkingContext = {
      configuredCwd: '/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui',
      primaryWorkingCopyId: 'wc-main-wt',
      workingCopies: [
        {
          id: 'wc-main-wt',
          repositoryId: 'repo-main',
          repositoryPath: '/home/ubuntu/dev/remoteCodex',
          repositoryName: 'remoteCodex',
          path: '/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui',
          branch: 'agent/git-panel3',
          head: '1111111abc',
          defaultBranch: 'main',
          managed: true,
          source: 'configured',
          lastObservedAt: null,
          exists: true,
        },
        {
          id: 'wc-detached',
          repositoryId: 'repo-main',
          repositoryPath: '/home/ubuntu/dev/remoteCodex',
          repositoryName: 'remoteCodex',
          path: '/home/ubuntu/dev/remoteCodex.worktrees/audit-wt',
          branch: null,
          head: 'abc1234999',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T03:00:00Z',
          exists: true,
        },
        {
          id: 'wc-gone',
          repositoryId: 'repo-main',
          repositoryPath: '/home/ubuntu/dev/remoteCodex',
          repositoryName: 'remoteCodex',
          path: '/home/ubuntu/dev/remoteCodex.worktrees/deleted-wt',
          branch: null,
          head: null,
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T02:00:00Z',
          exists: false,
        },
        {
          id: 'wc-other-repo',
          repositoryId: 'repo-t3',
          repositoryPath: '/home/ubuntu/dev/remoteCodex/.scratch/t3code',
          repositoryName: 't3code',
          path: '/home/ubuntu/dev/remoteCodex/.scratch/t3code',
          branch: 'main',
          head: '9999999fff',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T04:00:00Z',
          exists: true,
        },
      ],
      observations: [],
    };
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue(multiContext);
    const slowStatus = pending<git.GitStatus>();
    vi.mocked(git.fetchThreadGitStatus).mockImplementation(async (_id, copy) => {
      if (copy === 'wc-other-repo') return slowStatus.promise;
      return {
        workingCopyId: copy,
        branch: copy === 'wc-detached' ? null : 'agent/git-panel3',
        head: copy === 'wc-detached' ? 'abc1234999' : '1111111abc',
        files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
        truncated: false,
      };
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff wc-main-wt');

    // Switch scope away from Uncommitted to Compare first, so we verify switching copy resets scope back to Uncommitted.
    fireEvent.click(screen.getByRole('button', { name: /^Changes scope:/ }));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /Compare with base/ }));
    expect(screen.getByRole('button', { name: 'Changes scope: Compare with main' })).toHaveTextContent('Compare with main');

    // Open Working directory menu: scoped strictly to remoteCodex (no t3code), with badges and missing entry last.
    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    const dirMenu = await screen.findByRole('menu', { name: 'Switch working directory' });
    expect(within(dirMenu).getByText('This thread’s directory')).toBeVisible();
    expect(within(dirMenu).getByText('1 uncommitted')).toBeVisible();
    expect(within(dirMenu).getByText('Detached HEAD abc1234')).toBeVisible();
    expect(within(dirMenu).getByText('Directory missing')).toBeVisible();
    expect(within(dirMenu).queryByText('t3code')).toBeNull();

    // Remove the missing entry via forgetMissingWorkingCopy.
    fireEvent.click(within(dirMenu).getByRole('menuitem', { name: /Remove missing directory entry/ }));
    await waitFor(() => expect(git.forgetMissingWorkingCopy).toHaveBeenCalledWith('thread', 'wc-gone', undefined));

    // Open Repository menu: Workspace repo first, then other touched repositories under heading.
    fireEvent.click(screen.getByTestId('git-repo-trigger'));
    const repoMenu = await screen.findByRole('menu', { name: 'Switch repository' });
    expect(within(repoMenu).getByText('Workspace')).toBeVisible();
    expect(within(repoMenu).getByText('Also touched by this thread')).toBeVisible();

    // Switch to t3code: header updates immediately, scope resets to Uncommitted, and skeleton shows while loading.
    fireEvent.click(within(repoMenu).getByRole('menuitemradio', { name: /t3code/ }));
    expect(screen.getByTestId('git-repo-trigger')).toHaveTextContent('t3code');
    expect(screen.getByRole('button', { name: /^Changes scope: Uncommitted changes/ })).toHaveTextContent('Uncommitted changes (working directory)');
    expect(await screen.findByTestId('git-list-skeleton')).toBeVisible();
    expect(screen.getByTestId('git-diff-skeleton')).toBeVisible();

    // Resolve slow status: skeleton clears and t3code diff renders cleanly.
    await act(async () => {
      slowStatus.resolve({
        workingCopyId: 'wc-other-repo',
        branch: 'main',
        head: '9999999fff',
        files: [{ path: 'README.md', indexStatus: ' ', worktreeStatus: 'M' }],
        truncated: false,
      });
    });
    await screen.findByText('diff wc-other-repo');
    expect(screen.queryByTestId('git-list-skeleton')).toBeNull();
  });

  it('defaults away from a deleted repo in a non-repo workspace folder and opens untouched workspace repositories', async () => {
    setLocale('zh-CN');
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({
      configuredCwd: '/home/u/dev/reverse',
      workspacePath: '/home/u/dev/reverse',
      workspaceIsGitRepo: false,
      workspaceRepositoryId: null,
      primaryWorkingCopyId: null,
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
          head: '2222222abc',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T03:00:00Z',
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
          head: '3333333def',
          defaultBranch: 'main',
          managed: false,
          source: 'workspace',
          lastObservedAt: null,
          exists: true,
        },
      ],
      observations: [],
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);
    // Never defaults to deleted cs2radar; opens existing vision-pipeline directly.
    await screen.findByText('diff wc-vp');
    expect(screen.getByTestId('git-repo-trigger')).toHaveTextContent('vision-pipeline');

    fireEvent.click(screen.getByTestId('git-repo-trigger'));
    const repoMenu = await screen.findByRole('menu', { name: '切换仓库' });
    expect(within(repoMenu).getByText('工作区 reverse · 不是 Git 仓库')).toBeVisible();
    expect(within(repoMenu).getByText('此工作区中的仓库')).toBeVisible();
    expect(within(repoMenu).queryByText('工作区')).toBeNull();
    expect(within(repoMenu).queryByText('此线程还在这些仓库里工作过')).toBeNull();

    // Choosing the untouched discovered workspace repo opens its Git view.
    fireEvent.click(within(repoMenu).getByRole('menuitemradio', { name: /tools/ }));
    await screen.findByText('diff wc-tools');
    expect(screen.getByTestId('git-repo-trigger')).toHaveTextContent('tools');
  });

  it('offers discovered workspace repositories when a thread has never touched any repository', async () => {
    setLocale('zh-CN');
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({
      configuredCwd: '/home/u/dev/reverse',
      workspacePath: '/home/u/dev/reverse',
      workspaceIsGitRepo: false,
      workspaceRepositoryId: null,
      primaryWorkingCopyId: null,
      workingCopies: [],
      workspaceRepositories: [
        {
          id: 'wc-alpha',
          repositoryId: 'repo-alpha',
          repositoryPath: '/home/u/dev/reverse/alpha',
          repositoryName: 'alpha',
          path: '/home/u/dev/reverse/alpha',
          branch: 'main',
          head: 'aaaa1111',
          defaultBranch: 'main',
          managed: false,
          source: 'workspace',
          lastObservedAt: null,
          exists: true,
        },
        {
          id: 'wc-beta',
          repositoryId: 'repo-beta',
          repositoryPath: '/home/u/dev/reverse/beta',
          repositoryName: 'beta',
          path: '/home/u/dev/reverse/beta',
          branch: 'dev',
          head: 'bbbb2222',
          defaultBranch: 'main',
          managed: false,
          source: 'workspace',
          lastObservedAt: null,
          exists: true,
        },
      ],
      observations: [],
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff wc-alpha');
    expect(screen.queryByText(/不是 Git 仓库$/)).toBeNull();
    expect(screen.getByTestId('git-repo-trigger')).toHaveTextContent('alpha');

    fireEvent.click(screen.getByTestId('git-repo-trigger'));
    const repoMenu = await screen.findByRole('menu', { name: '切换仓库' });
    expect(within(repoMenu).getByText('工作区 reverse · 不是 Git 仓库')).toBeVisible();
    expect(within(repoMenu).getByText('此工作区中的仓库')).toBeVisible();

    fireEvent.click(within(repoMenu).getByRole('menuitemradio', { name: /beta/ }));
    await screen.findByText('diff wc-beta');
    expect(screen.getByTestId('git-repo-trigger')).toHaveTextContent('beta');
  });

  it('never leaves an endless spinner when switching working copy or refreshing on the PR view', async () => {
    const renderedProps: Array<{ workingCopyId?: string | undefined }> = [];
    render(
      <ThreadGitPanel
        threadId="thread"
        canWrite
        renderPullRequests={props => {
          renderedProps.push({ workingCopyId: props.workingCopyId });
          return <div data-testid="mock-pr-view">PR for {props.workingCopyId}</div>;
        }}
      />,
    );
    await screen.findByText('diff a');
    fireEvent.click(screen.getByRole('button', { name: 'PR' }));
    expect(await screen.findByTestId('mock-pr-view')).toHaveTextContent('PR for a');

    // Switch working directory while on PR view: stays on PR view, rebinds workingCopyId, and refresh stops spinning.
    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /feature\/b/ }));
    expect(await screen.findByTestId('mock-pr-view')).toHaveTextContent('PR for b');
    const refreshBtn = screen.getByRole('button', { name: 'Refresh Git status' });
    await waitFor(() => expect(refreshBtn).not.toBeDisabled());
    expect(refreshBtn.querySelector('.request-spin')).toBeNull();

    // Manual refresh while on PR view also settles cleanly (no endless spinner).
    fireEvent.click(refreshBtn);
    await waitFor(() => expect(refreshBtn).not.toBeDisabled());
    expect(refreshBtn.querySelector('.request-spin')).toBeNull();
    expect(renderedProps.at(-1)?.workingCopyId).toBe('b');
  });

  it('surfaces a visible error with Retry and Back to thread working directory when switching fails (deleted directory or error)', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockImplementation(async (_id, copy) => {
      if (copy === 'b') {
        throw new ApiError(400, { code: 'bad_request', message: 'working_copy_missing: directory no longer exists: /repo.worktrees/b' });
      }
      return {
        workingCopyId: copy,
        branch: 'feature/a',
        head: 'abc',
        files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
        truncated: false,
      };
    });
    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff a');

    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /feature\/b/ }));

    // Stops spinning and shows explicit missing-directory error with Remove, Back, and Retry actions.
    const missingBox = await screen.findByTestId('git-missing-state');
    expect(within(missingBox).getByText('This working directory no longer exists')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Refresh Git status' })).not.toBeDisabled();

    // User can jump right back to the thread's working directory.
    fireEvent.click(within(missingBox).getByRole('button', { name: 'Back to thread working directory' }));
    await screen.findByText('diff a');
  });

  it('stops spinning with a timeout error and Retry when a switched working copy request never settles', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockImplementation(async (_id, copy) => {
      if (copy === 'b') return new Promise<git.GitStatus>(() => {});
      return {
        workingCopyId: copy,
        branch: 'feature/a',
        head: 'abc',
        files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
        truncated: false,
      };
    });
    render(<ThreadGitPanel threadId="thread" canWrite requestTimeoutMs={80} />);
    await screen.findByText('diff a');

    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /feature\/b/ }));

    const errorBox = await screen.findByTestId('git-error-state', {}, { timeout: 2000 });
    expect(within(errorBox).getByText('Timed out reading this working directory.')).toBeVisible();
    expect(within(errorBox).getByRole('button', { name: 'Retry' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Refresh Git status' })).not.toBeDisabled();
  });

  it('does not abort and loop a slow large-repo switch when background refreshKey updates arrive', async () => {
    const slowLarge = pending<git.GitStatus>();
    let statusCallsForB = 0;
    vi.mocked(git.fetchThreadGitStatus).mockImplementation(async (_id, copy, _dev, signal) => {
      if (copy === 'b') {
        statusCallsForB += 1;
        return new Promise<git.GitStatus>((resolve, reject) => {
          signal?.addEventListener('abort', () => reject(new DOMException('Aborted', 'AbortError')));
          void slowLarge.promise.then(resolve, reject);
        });
      }
      return {
        workingCopyId: copy,
        branch: 'feature/a',
        head: 'abc',
        files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
        truncated: false,
      };
    });
    const { rerender } = render(<ThreadGitPanel threadId="thread" canWrite refreshKey="rev-1" />);
    await screen.findByText('diff a');

    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /feature\/b/ }));
    await waitFor(() => expect(statusCallsForB).toBe(1));

    // Simulate active thread events arriving while the large repo is still loading.
    rerender(<ThreadGitPanel threadId="thread" canWrite refreshKey="rev-2" />);
    rerender(<ThreadGitPanel threadId="thread" canWrite refreshKey="rev-3" />);
    await waitFor(() => expect(git.fetchThreadWorkingContext).toHaveBeenCalledTimes(3));

    // Must NOT have aborted and restarted status for 'b'.
    expect(statusCallsForB).toBe(1);

    await act(async () => {
      slowLarge.resolve({
        workingCopyId: 'b',
        branch: 'feature/b',
        head: 'bbbbbbb',
        files: [{ path: 'src/large.rs', indexStatus: ' ', worktreeStatus: 'M' }],
        truncated: false,
      });
    });
    await screen.findByText('diff b');
    expect(screen.getByRole('button', { name: 'Refresh Git status' })).not.toBeDisabled();
  });

  it('recovers via Retry when switching to a detached-HEAD checkout fails with a transient 500 error', async () => {
    let attempts = 0;
    vi.mocked(git.fetchThreadGitStatus).mockImplementation(async (_id, copy) => {
      if (copy === 'b') {
        attempts += 1;
        if (attempts === 1) throw new ApiError(500, { code: 'service_unavailable', message: 'Git status failed' });
        return {
          workingCopyId: 'b',
          branch: null,
          head: 'def987654321',
          files: [{ path: 'src/detached.rs', indexStatus: ' ', worktreeStatus: 'M' }],
          truncated: false,
        };
      }
      return {
        workingCopyId: copy,
        branch: 'feature/a',
        head: 'abc',
        files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
        truncated: false,
      };
    });
    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff a');

    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /feature\/b/ }));

    const errorBox = await screen.findByTestId('git-error-state');
    expect(within(errorBox).getByText('Git status failed')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Refresh Git status' })).not.toBeDisabled();

    fireEvent.click(within(errorBox).getByRole('button', { name: 'Retry' }));
    await screen.findByText('diff b');
    expect(screen.queryByTestId('git-error-state')).toBeNull();
  });

  it('keeps narrow DOM order aligned with visual order (files -> diff -> commit box) without CSS order jumps', async () => {
    const { container } = render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByRole('button', { name: 'View diff for src/app.rs' });
    const changes = container.querySelector('.thread-git-changes')!;
    const childClasses = Array.from(changes.children, node => node.className);
    const filesIndex = childClasses.findIndex(cls => cls.includes('thread-git-files'));
    const diffIndex = childClasses.findIndex(cls => cls.includes('thread-git-diff'));
    const commitIndex = childClasses.findIndex(cls => cls.includes('thread-git-commit-slot'));
    expect(filesIndex).toBeGreaterThanOrEqual(0);
    expect(diffIndex).toBeGreaterThan(filesIndex);
    expect(commitIndex).toBeGreaterThan(diffIndex);
  });

  it('asks running-agent confirmation per action kind with action and directory names, and skips Fetch', async () => {
    vi.mocked(git.gitWrite).mockResolvedValue({ ok: true });
    render(<ThreadGitPanel threadId="thread" canWrite running />);
    await screen.findByRole('button', { name: 'View diff for src/app.rs' });

    // Fetch does not touch working-tree files -> runs without prompting, still sending confirmRunning: true.
    fireEvent.click(screen.getByRole('button', { name: 'More Git actions' }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Fetch' }));
    await waitFor(() =>
      expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/fetch', { workingCopyId: 'a', confirmRunning: true }, undefined),
    );
    expect(screen.queryByRole('dialog')).toBeNull();

    // Stage prompts with title naming running edit, directory name and "Stage" action.
    fireEvent.click(screen.getByRole('button', { name: 'Stage: src/app.rs' }));
    const stageDialog = await screen.findByRole('dialog');
    expect(within(stageDialog).getByText('Agent is editing this working directory')).toBeVisible();
    expect(within(stageDialog).getByText(/The agent is currently running in “feature\/a”\. Running “Stage”/)).toBeVisible();
    fireEvent.click(within(stageDialog).getByRole('button', { name: 'Continue Stage' }));
    await waitFor(() =>
      expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/stage', { workingCopyId: 'a', paths: ['src/app.rs'], confirmRunning: true }, undefined),
    );

    // Confirming Stage must NOT cache permission for a different action kind like Commit.
    fireEvent.change(screen.getByRole('textbox', { name: 'Commit message' }), { target: { value: 'Ship fix' } });
    fireEvent.click(screen.getByRole('button', { name: 'Commit all 1 file' }));
    const commitDialog = await screen.findByRole('dialog');
    expect(within(commitDialog).getByText(/Running “Commit”/)).toBeVisible();
    fireEvent.click(within(commitDialog).getByRole('button', { name: 'Continue Commit' }));
    await waitFor(() =>
      expect(git.gitWrite).toHaveBeenCalledWith('thread', 'git/commit', { workingCopyId: 'a', message: 'Ship fix', amend: false, all: true, confirmRunning: true }, undefined),
    );
  });
});

describe('Round 2: panel state, conflicts, offline, errors, and post-write flow', () => {
  it('G1-01: groups conflicts at top, blocks commit, renders ConflictDiffView, marks resolved, and aborts via ConfirmDialog', async () => {
    const onAskAgent = vi.fn();
    const conflictPatch = [
      'diff --cc docs/guide.md',
      'index 1111111,2222222..0000000',
      '--- a/docs/guide.md',
      '+++ b/docs/guide.md',
      '@@@ -1,2 -1,2 +1,6 @@@',
      '  # Guide',
      '++<<<<<<< HEAD',
      '+ current change line',
      '++=======',
      ' +incoming change line',
      '++>>>>>>> feat/incoming',
    ].join('\n');

    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc1234',
      upstream: 'origin/feature/a',
      ahead: 0,
      behind: 0,
      operation: 'merge',
      conflicted: ['docs/guide.md'],
      files: [
        { path: 'docs/guide.md', indexStatus: 'U', worktreeStatus: 'U' },
        { path: 'src/clean.ts', indexStatus: ' ', worktreeStatus: 'M' },
      ],
      truncated: false,
    });
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_tid, _wc, input) => {
      if (input.path === 'docs/guide.md') {
        return { workingCopyId: 'a', area: 'worktree', patch: conflictPatch, truncated: false };
      }
      return {
        workingCopyId: 'a',
        area: input.area,
        patch: `${conflictPatch}\ndiff --git a/src/clean.ts b/src/clean.ts\n--- a/src/clean.ts\n+++ b/src/clean.ts\n@@ -1 +1 @@\n-old\n+new\n`,
        truncated: false,
      };
    });
    vi.mocked(git.gitWrite).mockImplementation(async (_tid, action) => {
      if (action === 'git/abort') {
        return {
          status: {
            workingCopyId: 'a',
            branch: 'feature/a',
            head: 'abc1234',
            upstream: 'origin/feature/a',
            ahead: 0,
            behind: 0,
            operation: null,
            conflicted: [],
            files: [],
            truncated: false,
          },
        };
      }
      return {
        status: {
          workingCopyId: 'a',
          branch: 'feature/a',
          head: 'abc1234',
          upstream: 'origin/feature/a',
          ahead: 0,
          behind: 0,
          operation: 'merge',
          conflicted: [],
          files: [
            { path: 'docs/guide.md', indexStatus: 'M', worktreeStatus: ' ' },
            { path: 'src/clean.ts', indexStatus: ' ', worktreeStatus: 'M' },
          ],
          truncated: false,
        },
      };
    });

    render(<ThreadGitPanel threadId="thread" canWrite onAskAgent={onAskAgent} />);

    // Top notice banner for merge conflicts with Ask agent + Abort merge
    const notice = await screen.findByTestId('git-notice-conflicts');
    expect(notice).toHaveTextContent('Merge conflict · 1 unresolved file');
    fireEvent.click(within(notice).getByRole('button', { name: 'Ask agent to resolve' }));
    expect(onAskAgent).toHaveBeenCalledWith(expect.stringContaining('docs/guide.md'));

    // Conflicts live ONLY in the top conflict group, never duplicated into Staged/Changes
    const conflictGroup = screen.getByTestId('git-conflict-group');
    expect(within(conflictGroup).getByRole('button', { name: 'View diff for docs/guide.md' })).toBeVisible();
    expect(screen.getAllByRole('button', { name: 'View diff for docs/guide.md' })).toHaveLength(1);

    // Commit box and header primary button are both blocked with visible reason
    expect(screen.getByText('1 conflicted file remains unresolved; resolve it before committing.')).toBeVisible();
    for (const btn of screen.getAllByRole('button', { name: /^Commit/ })) {
      expect(btn).toBeDisabled();
    }

    // G2-04: disabled sync row is hidden while merge conflicts block sync
    expect(screen.queryByRole('button', { name: 'More Git actions' })).toBeNull();

    // Selecting conflicted file shows ConflictDiffView with Current vs Incoming bands (not green additions)
    fireEvent.click(within(conflictGroup).getByRole('button', { name: 'View diff for docs/guide.md' }));
    const conflictDiff = await screen.findByTestId('git-conflict-diff');
    expect(conflictDiff).toHaveTextContent('Current change (HEAD)');
    expect(conflictDiff).toHaveTextContent('current change line');
    expect(conflictDiff).toHaveTextContent('Incoming change (feat/incoming)');
    expect(conflictDiff).toHaveTextContent('incoming change line');

    // G2-08: per-file "Mark as resolved" is secondary (only "Ask agent to resolve" is primary)
    const markBtn = within(conflictDiff).getByRole('button', { name: 'Mark docs/guide.md as resolved' });
    expect(markBtn).not.toHaveAttribute('data-action-tone', 'primary');
    expect(document.querySelectorAll('[data-action-tone="primary"]')).toHaveLength(1);

    // G2-08: refuses direct git/stage while conflict markers remain; Cancel keeps it unstaged
    fireEvent.click(markBtn);
    const guardDialog = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
    expect(guardDialog).toHaveTextContent('Conflict markers remain');
    expect(git.gitWrite).not.toHaveBeenCalled();
    fireEvent.click(within(guardDialog).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(screen.queryByText('Conflict markers remain')).toBeNull());
    expect(git.gitWrite).not.toHaveBeenCalled();

    // Explicit second step ("Mark anyway") proceeds to git/stage
    fireEvent.click(markBtn);
    const confirmAnyway = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
    fireEvent.click(within(confirmAnyway).getByRole('button', { name: 'Mark anyway' }));
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith(
      'thread',
      'git/stage',
      { workingCopyId: 'a', paths: ['docs/guide.md'], confirmRunning: false },
      undefined,
    ));

    // Operation is still merge (now ready to commit) -> Abort merge opens ConfirmDialog -> calls git/abort
    const readyNotice = await screen.findByTestId('git-notice-conflicts');
    expect(readyNotice).toHaveTextContent('Merge in progress · conflicts resolved');
    fireEvent.click(within(readyNotice).getByRole('button', { name: 'Abort merge' }));
    const dialog = await screen.findByRole('alertdialog').catch(() => screen.findByRole('dialog'));
    fireEvent.click(within(dialog).getByRole('button', { name: 'Abort merge' }));
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith(
      'thread',
      'git/abort',
      { workingCopyId: 'a', confirmRunning: false },
      undefined,
    ));
    await waitFor(() => expect(screen.queryByTestId('git-notice-conflicts')).toBeNull());
  }, 20_000); // A long user flow (group, block, mark, abort); 5 s was too tight on loaded CI runners.

  it('G1-04: shows BOTH staged and unstaged labelled sections in All changes with matching totals', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc',
      upstream: 'origin/feature/a',
      files: [
        { path: 'src/staged.ts', indexStatus: 'M', worktreeStatus: ' ' },
        { path: 'src/unstaged.ts', indexStatus: ' ', worktreeStatus: 'M' },
      ],
      truncated: false,
    });
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_tid, _wc, input) => {
      if (input.area === 'index') {
        return {
          workingCopyId: 'a',
          area: 'index',
          patch: 'diff --git a/src/staged.ts b/src/staged.ts\n--- a/src/staged.ts\n+++ b/src/staged.ts\n@@ -1,1 +1,3 @@\n keep\n+staged line one\n+staged line two\n',
          truncated: false,
        };
      }
      return {
        workingCopyId: 'a',
        area: 'worktree',
        patch: 'diff --git a/src/unstaged.ts b/src/unstaged.ts\n--- a/src/unstaged.ts\n+++ b/src/unstaged.ts\n@@ -1,2 +1,2 @@\n-removed unstaged\n+added unstaged\n keep\n',
        truncated: false,
      };
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);

    const stagedSection = await screen.findByTestId('git-all-staged-section');
    const unstagedSection = await screen.findByTestId('git-all-unstaged-section');
    expect(stagedSection).toHaveTextContent('Staged changes (1 file)');
    expect(stagedSection).toHaveTextContent('Included in the next commit');
    expect(stagedSection).toHaveTextContent('staged line one');
    expect(unstagedSection).toHaveTextContent('Unstaged changes (1 file)');
    expect(unstagedSection).toHaveTextContent('Not included in the next commit');
    expect(unstagedSection).toHaveTextContent('added unstaged');

    // Header summary totals equal staged (+2 −0) + unstaged (+1 −1) = +3 −1
    expect(screen.getAllByTitle('3 lines added, 1 removed').length).toBeGreaterThan(0);
  });

  it('G1-08: shows missing-directory GitNotice for a single deleted working copy and never shows Up to date', async () => {
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({
      configuredCwd: '/repo.worktrees/deleted',
      primaryWorkingCopyId: 'gone',
      workingCopies: [
        {
          id: 'gone',
          repositoryId: 'repo',
          repositoryPath: '/repo',
          repositoryName: 'repo',
          path: '/repo.worktrees/deleted',
          branch: null,
          head: null,
          managed: true,
          source: 'configured',
          lastObservedAt: null,
          exists: false,
        },
      ],
      observations: [],
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);

    const missingNotice = await screen.findByTestId('git-missing-state');
    expect(missingNotice).toHaveTextContent('This working directory no longer exists');
    expect(screen.queryByRole('button', { name: 'Up to date' })).toBeNull();
    expect(git.fetchThreadGitStatus).not.toHaveBeenCalled();
  });

  it('G1-09: shows offline GitNotice, clears loading, disables writes, and auto-recovers when back online', async () => {
    const { rerender } = render(
      <ThreadGitPanel threadId="thread" canWrite deviceOffline deviceLabel="MacBook Pro" />,
    );

    const offlineNotice = await screen.findByTestId('git-notice-offline');
    expect(offlineNotice).toHaveTextContent('Device “MacBook Pro” is offline');
    expect(screen.queryByText('Loading Git data')).toBeNull();
    expect(git.fetchThreadWorkingContext).not.toHaveBeenCalled();

    // Flip online -> auto-recovers and loads fresh context + diff
    rerender(<ThreadGitPanel threadId="thread" canWrite deviceOffline={false} deviceLabel="MacBook Pro" />);
    await screen.findByText('diff a');
    expect(screen.queryByTestId('git-notice-offline')).toBeNull();

    // 503 during a refresh flips into offline notice, disables commit controls, and recovers on online event
    vi.mocked(git.fetchThreadWorkingContext).mockRejectedValueOnce(new ApiError(503, { code: 'service_unavailable', message: 'Device is offline' }));
    vi.mocked(git.fetchThreadGitStatus).mockRejectedValueOnce(new ApiError(503, { code: 'service_unavailable', message: 'Device is offline' }));
    fireEvent.click(screen.getByRole('button', { name: 'Refresh Git status' }));
    await screen.findByTestId('git-notice-offline');
    expect(screen.getByRole('textbox', { name: 'Commit message' })).toBeDisabled();
    // G2-04: disabled sync action row is hidden while offline
    expect(screen.queryByRole('button', { name: 'More Git actions' })).toBeNull();

    // Browser / reconnect event automatically recovers
    act(() => { window.dispatchEvent(new Event('online')); });
    await waitFor(() => expect(screen.queryByTestId('git-notice-offline')).toBeNull());
    expect(screen.getByRole('textbox', { name: 'Commit message' })).not.toBeDisabled();
    expect(screen.getByRole('button', { name: 'More Git actions' })).toBeEnabled();
  });

  it('G1-13: shows plain-language errors with collapsible Details, clears on copy switch, and puts CommitBox errors inline', async () => {
    const openSettingsSection = vi.fn();
    const navValue = {
      openSettingsSection,
    } as unknown as AppShellNavContextValue;
    vi.mocked(git.gitWrite).mockRejectedValueOnce(new Error('Provider error: missing API key'));

    render(
      <AppShellNavContext.Provider value={navValue}>
        <ThreadGitPanel threadId="thread" deviceId="dev-1" canWrite />
      </AppShellNavContext.Provider>,
    );
    await screen.findByText('diff a');

    // Healthy state has zero header notices (0 px slot)
    expect(screen.queryByTestId('git-notice-error')).toBeNull();
    expect(screen.queryByTestId('git-notice-offline')).toBeNull();
    expect(screen.queryByTestId('git-notice-conflicts')).toBeNull();
    expect(screen.queryByTestId('git-notice-detached')).toBeNull();

    // Generate failure renders inline inside CommitBox with Check settings button
    fireEvent.click(screen.getByRole('button', { name: 'Generate commit message with Codex' }));
    const commitNotice = await screen.findByTestId('git-commit-notice');
    expect(commitNotice).toHaveTextContent('Could not generate commit message');
    fireEvent.click(within(commitNotice).getByRole('button', { name: 'Check settings' }));
    expect(openSettingsSection).toHaveBeenCalledWith('sourceControl', 'dev-1');

    // Commit & push partial success (commit succeeds with new SHA, push rejected non-fast-forward)
    vi.mocked(git.gitWrite)
      .mockResolvedValueOnce({
        status: {
          workingCopyId: 'a',
          branch: 'feature/a',
          head: 'deadbeef1234',
          upstream: 'origin/feature/a',
          ahead: 1,
          behind: 0,
          files: [],
          truncated: false,
        },
      })
      .mockRejectedValueOnce(new Error('To git@github.com:org/repo.git\n ! [rejected] feature/a -> feature/a (non-fast-forward)'));

    fireEvent.change(screen.getByRole('textbox', { name: 'Commit message' }), { target: { value: 'Ship feature' } });
    fireEvent.click(screen.getByRole('button', { name: 'Commit options' }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Commit & push now' }));

    const partialNotice = await screen.findByTestId('git-commit-notice');
    expect(partialNotice).toHaveTextContent('Local commit succeeded (deadbee), but push was rejected');
    expect(within(partialNotice).queryByText(/non-fast-forward/)).toBeNull();
    fireEvent.click(within(partialNotice).getByRole('button', { name: 'Details' }));
    // The details open on the next render; on a loaded CI runner that is not synchronous.
    expect(await within(await screen.findByTestId('git-commit-notice')).findByText(/non-fast-forward/)).toBeVisible();

    // Header action error clears automatically when switching working copies
    vi.mocked(git.gitWrite).mockRejectedValueOnce(new Error('fatal: Not possible to fast-forward, aborting.'));
    fireEvent.click(screen.getByRole('button', { name: 'More Git actions' }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Pull (fast-forward)' }));
    const headerErr = await screen.findByTestId('git-notice-error');
    expect(headerErr).toHaveTextContent('Cannot fast-forward pull');

    fireEvent.click(screen.getByTestId('git-working-dir-trigger'));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: /feature\/b/ }));
    await screen.findByText('diff b');
    expect(screen.queryByTestId('git-notice-error')).toBeNull();
    expect(screen.queryByTestId('git-commit-notice')).toBeNull();
  });

  it('G1-15: applies server status immediately after commit without redundant working-context/status race or covering Publish branch', async () => {
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'oldhead1111',
      upstream: null,
      ahead: 0,
      behind: 0,
      files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
      truncated: false,
    });
    vi.mocked(git.gitWrite).mockResolvedValueOnce({
      status: {
        workingCopyId: 'a',
        branch: 'feature/a',
        head: 'newhead9999',
        upstream: null,
        ahead: 0,
        behind: 0,
        files: [],
        truncated: false,
      },
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff a');
    const contextCallsBefore = vi.mocked(git.fetchThreadWorkingContext).mock.calls.length;
    const statusCallsBefore = vi.mocked(git.fetchThreadGitStatus).mock.calls.length;

    fireEvent.change(screen.getByRole('textbox', { name: 'Commit message' }), { target: { value: 'Finish work' } });
    fireEvent.click(screen.getByRole('button', { name: 'Commit all 1 file' }));

    // Immediately shows new HEAD and keeps "Publish branch" visible while "Committed" sits beside it
    await screen.findByText('newhead');
    expect(screen.getByRole('button', { name: 'Publish branch' })).toBeEnabled();
    expect(screen.getByTestId('git-action-feedback')).toHaveTextContent('Committed');

    // No redundant working-context or git/status refetch triggered after write returned status
    expect(vi.mocked(git.fetchThreadWorkingContext).mock.calls.length).toBe(contextCallsBefore);
    expect(vi.mocked(git.fetchThreadGitStatus).mock.calls.length).toBe(statusCallsBefore);

    // Manual refresh clears stale feedback
    fireEvent.click(screen.getByRole('button', { name: 'Refresh Git status' }));
    await waitFor(() => expect(screen.queryByTestId('git-action-feedback')).toBeNull());
  });

  it('G1-21 & G1-23: shows truthful owner wording and HEAD copy in Details drawer, keeping view-only text for shares', async () => {
    const { unmount } = render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('diff a');
    fireEvent.click(screen.getByRole('button', { name: 'Working directory details' }));
    const ownerDetails = document.querySelector('.thread-git-details')!;
    expect(ownerDetails.textContent).toContain('Git views and actions in this panel apply to the selected working directory');
    expect(ownerDetails.textContent).toContain('HEAD');
    expect(within(ownerDetails as HTMLElement).getByRole('button', { name: 'Copy HEAD commit hash' })).toBeVisible();
    unmount();

    // Read-only share still displays view-only explanation
    render(<ThreadGitPanel threadId="thread" canWrite={false} />);
    await screen.findByText('diff a');
    fireEvent.click(screen.getByRole('button', { name: 'Working directory details' }));
    const shareDetails = document.querySelector('.thread-git-details')!;
    expect(shareDetails.textContent).toContain('Selecting a working directory here only changes this view.');
  });

  it('G2-04 & G2-08 & G2-09 & G2-11: hides blocked sync row, stages resolved conflicts directly, disambiguates equal triggers, and corrects zero-staged hint', async () => {
    // 1. G2-11: zero staged + 1 unstaged shows truthful "included when committing all" copy
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc1234',
      files: [{ path: 'src/unstaged.ts', indexStatus: ' ', worktreeStatus: 'M' }],
      truncated: false,
    });
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_tid, _wc, input) => ({
      workingCopyId: 'a',
      area: input.area,
      patch: input.area === 'index'
        ? ''
        : 'diff --git a/src/unstaged.ts b/src/unstaged.ts\n--- a/src/unstaged.ts\n+++ b/src/unstaged.ts\n@@ -1 +1 @@\n-old\n+new\n',
      truncated: false,
    }));
    const { unmount } = render(<ThreadGitPanel threadId="thread" canWrite />);
    const unstagedSection = await screen.findByTestId('git-all-unstaged-section');
    expect(unstagedSection).toHaveTextContent('Not staged separately · included when committing all');
    expect(unstagedSection).not.toHaveTextContent('Not included in the next commit');
    act(() => setLocale('zh-CN'));
    expect(unstagedSection).toHaveTextContent('未单独暂存 · 提交时将一并包含');
    expect(unstagedSection).not.toHaveTextContent('不含在本次提交中');
    act(() => setLocale('en'));
    unmount();

    // 2. G2-04: detached HEAD hides disabled sync bar and folds notice body behind Details
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: null,
      head: 'deadbeef1234',
      files: [{ path: 'src/app.rs', indexStatus: ' ', worktreeStatus: 'M' }],
      truncated: false,
    });
    const detachedView = render(<ThreadGitPanel threadId="thread" canWrite />);
    const detachedNotice = await screen.findByTestId('git-notice-detached');
    expect(screen.queryByRole('button', { name: 'More Git actions' })).toBeNull();
    expect(within(detachedNotice).queryByText(/belong to no branch/)).toBeNull();
    fireEvent.click(within(detachedNotice).getByRole('button', { name: 'Details' }));
    expect(within(detachedNotice).getByText(/belong to no branch/)).toBeVisible();
    detachedView.unmount();

    // 3. G2-08: resolved file with no remaining conflict markers stages directly without confirmation dialog
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'abc1234',
      operation: 'merge',
      conflicted: ['docs/clean.md'],
      files: [{ path: 'docs/clean.md', indexStatus: 'U', worktreeStatus: 'U' }],
      truncated: false,
    });
    vi.mocked(git.fetchThreadGitDiff).mockResolvedValue({
      workingCopyId: 'a',
      area: 'worktree',
      patch: 'diff --git a/docs/clean.md b/docs/clean.md\n--- a/docs/clean.md\n+++ b/docs/clean.md\n@@ -1 +1 @@\n-old\n+merged clean line\n',
      truncated: false,
    });
    vi.mocked(git.gitWrite).mockResolvedValueOnce({
      status: {
        workingCopyId: 'a',
        branch: 'feature/a',
        head: 'abc1234',
        operation: 'merge',
        conflicted: [],
        files: [{ path: 'docs/clean.md', indexStatus: 'M', worktreeStatus: ' ' }],
        truncated: false,
      },
    });
    const resolvedView = render(<ThreadGitPanel threadId="thread" canWrite />);
    const resolveBtns = await screen.findAllByRole('button', { name: 'Mark docs/clean.md as resolved' });
    fireEvent.click(resolveBtns[0]!);
    await waitFor(() => expect(git.gitWrite).toHaveBeenCalledWith(
      'thread',
      'git/stage',
      { workingCopyId: 'a', paths: ['docs/clean.md'], confirmRunning: false },
      undefined,
    ));
    expect(screen.queryByText('Conflict markers remain')).toBeNull();
    resolvedView.unmount();

    // 4. G2-09: multi-repo + multi-dir with equal names keeps distinct visible short/full labels;
    //    single-repo + multi-dir with equal names renders only the single working-dir trigger.
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({
      configuredCwd: '/dev/acme-app',
      primaryWorkingCopyId: 'wc-main',
      workingCopies: [
        { id: 'wc-main', repositoryId: 'r1', repositoryPath: '/dev/acme-app', repositoryName: 'acme-app', path: '/dev/acme-app', branch: 'main', head: '1111111', managed: false, source: 'configured', lastObservedAt: null, exists: true },
        { id: 'wc-wt', repositoryId: 'r1', repositoryPath: '/dev/acme-app', repositoryName: 'acme-app', path: '/dev/acme-app.wt/feat', branch: 'feat/x', head: '2222222', managed: true, source: 'created', lastObservedAt: null, exists: true },
        { id: 'wc-r2', repositoryId: 'r2', repositoryPath: '/dev/side-tool', repositoryName: 'side-tool', path: '/dev/side-tool', branch: 'main', head: '3333333', managed: false, source: 'observed', lastObservedAt: null, exists: true },
      ],
      observations: [],
    });
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'wc-main',
      branch: 'main',
      head: '1111111',
      files: [],
      truncated: false,
    });
    const bothMenus = render(<ThreadGitPanel threadId="thread" canWrite />);
    const repoTrigger = await screen.findByTestId('git-repo-trigger');
    const dirTrigger = screen.getByTestId('git-working-dir-trigger');
    expect(repoTrigger.querySelector('.thread-git-field-label .is-short')?.textContent).toBe('Repo');
    expect(dirTrigger.querySelector('.thread-git-field-label .is-short')?.textContent).toBe('Dir');
    expect(repoTrigger.getAttribute('aria-label')).not.toBe(dirTrigger.getAttribute('aria-label'));
    bothMenus.unmount();

    // Single repo + multi-dir where active dir name === repo name: only 1 control rendered
    vi.mocked(git.fetchThreadWorkingContext).mockResolvedValue({
      configuredCwd: '/dev/acme-app',
      primaryWorkingCopyId: 'wc-main',
      workingCopies: [
        { id: 'wc-main', repositoryId: 'r1', repositoryPath: '/dev/acme-app', repositoryName: 'acme-app', path: '/dev/acme-app', branch: 'main', head: '1111111', managed: false, source: 'configured', lastObservedAt: null, exists: true },
        { id: 'wc-wt', repositoryId: 'r1', repositoryPath: '/dev/acme-app', repositoryName: 'acme-app', path: '/dev/acme-app.wt/feat', branch: 'feat/x', head: '2222222', managed: true, source: 'created', lastObservedAt: null, exists: true },
      ],
      observations: [],
    });
    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByTestId('git-working-dir-trigger');
    expect(screen.queryByTestId('git-repo-static')).toBeNull();
    expect(screen.queryByTestId('git-repo-trigger')).toBeNull();
  });

  it('G2-03: stash, pull, restore with stash pop conflict refreshes real status, shows conflict state and stash-safe notice, never working tree clean', async () => {
    let stage: 'dirty' | 'conflicted' = 'dirty';
    vi.mocked(git.fetchThreadGitStatus).mockImplementation(async () => (
      stage === 'dirty'
        ? {
            workingCopyId: 'a',
            branch: 'feature/a',
            head: 'aaaa1111',
            upstream: 'origin/feature/a',
            ahead: 0,
            behind: 1,
            files: [{ path: 'src/app.ts', indexStatus: ' ', worktreeStatus: 'M' }],
            truncated: false,
            stashCount: 0,
          }
        : {
            workingCopyId: 'a',
            branch: 'feature/a',
            head: 'bbbb2222',
            upstream: 'origin/feature/a',
            ahead: 0,
            behind: 0,
            files: [{ path: 'src/app.ts', indexStatus: 'U', worktreeStatus: 'U' }],
            conflicted: ['src/app.ts'],
            truncated: false,
            stashCount: 1,
          }
    ));
    vi.mocked(git.fetchThreadGitDiff).mockImplementation(async (_thread, _copy, input) => ({
      workingCopyId: 'a',
      area: input.area,
      patch: stage === 'conflicted'
        ? 'diff --cc src/app.ts\nindex 111,222..333\n--- a/src/app.ts\n+++ b/src/app.ts\n@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< Updated upstream\n +remote\n++=======\n+ local\n++>>>>>>> Stashed changes\n'
        : 'diff --git a/src/app.ts b/src/app.ts\n@@ -1 +1 @@\n-base\n+local\n',
      truncated: false,
    }));
    vi.mocked(git.fetchGitStashes).mockResolvedValue({
      workingCopyId: 'a',
      stashes: [{ oid: 'st1', name: 'stash@{0}', subject: 'On feature/a: Auto-stash before pull', createdAt: '2026-01-01T00:00:00Z' }],
      truncated: false,
    });
    vi.mocked(git.gitWrite).mockImplementation(async (_thread, action) => {
      if (action === 'git/stashPush') {
        return {
          status: {
            workingCopyId: 'a',
            branch: 'feature/a',
            head: 'aaaa1111',
            upstream: 'origin/feature/a',
            ahead: 0,
            behind: 1,
            files: [],
            truncated: false,
            stashCount: 1,
          },
        };
      }
      if (action === 'git/pull') {
        return {
          status: {
            workingCopyId: 'a',
            branch: 'feature/a',
            head: 'bbbb2222',
            upstream: 'origin/feature/a',
            ahead: 0,
            behind: 0,
            files: [],
            truncated: false,
            stashCount: 1,
          },
        };
      }
      if (action === 'git/stashPop') {
        stage = 'conflicted';
        throw new Error('Git operation failed: Auto-merging src/app.ts\nCONFLICT (content): Merge conflict in src/app.ts\nThe stash entry is kept in case you need it again.');
      }
      return {};
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);
    await screen.findByText('local');

    // Click Pull ↓1 on dirty tree -> opens dirty-pull choice dialog -> click Stash, pull, restore
    fireEvent.click(screen.getByRole('button', { name: /Pull/ }));
    const stashBtn = await screen.findByRole('button', { name: /Stash, pull, restore/ });
    fireEvent.click(stashBtn);

    // Notice explains changes are safe in stash AND applied with conflicts, with Open stashes button
    const notice = await screen.findByTestId('git-notice-conflicts');
    expect(notice).toHaveTextContent(/safely kept in the stash/i);
    expect(within(notice).getByRole('button', { name: 'Open stashes' })).toBeVisible();
    // Raw stdout conflict details are accessible in Details
    fireEvent.click(within(notice).getByRole('button', { name: 'Details' }));
    expect(within(notice).getByText(/CONFLICT \(content\)/)).toBeVisible();
    // Never falsely says Working tree clean; conflict group is shown
    expect(screen.queryByText(/Working tree clean/i)).toBeNull();
    expect(screen.getByTestId('git-conflict-group')).toBeVisible();
  });

  it('G2-05: passes originalPath when fetching a single-file diff of a staged rename', async () => {
    const renamePatch = [
      'diff --git a/src/old_router.ts b/src/router.ts',
      'similarity index 92%',
      'rename from src/old_router.ts',
      'rename to src/router.ts',
      '--- a/src/old_router.ts',
      '+++ b/src/router.ts',
      '@@ -1,2 +1,3 @@',
      ' const keep = 1;',
      '-const oldName = true;',
      '+const newName = true;',
      '+const extra = 2;',
    ].join('\n');
    vi.mocked(git.fetchThreadGitStatus).mockResolvedValue({
      workingCopyId: 'a',
      branch: 'feature/a',
      head: 'aaaa1111',
      upstream: null,
      ahead: 0,
      behind: 0,
      files: [{ path: 'src/router.ts', indexStatus: 'R', worktreeStatus: ' ', originalPath: 'src/old_router.ts' }],
      truncated: false,
    });
    vi.mocked(git.fetchThreadGitDiff).mockResolvedValue({
      workingCopyId: 'a',
      area: 'index',
      patch: renamePatch,
      truncated: false,
    });

    render(<ThreadGitPanel threadId="thread" canWrite />);
    const [fileBtn] = await screen.findAllByRole('button', { name: 'View diff for src/router.ts' });
    vi.mocked(git.fetchThreadGitDiff).mockClear();

    fireEvent.click(fileBtn!);
    await waitFor(() => {
      expect(git.fetchThreadGitDiff).toHaveBeenCalledWith(
        'thread',
        'a',
        expect.objectContaining({
          area: 'index',
          path: 'src/router.ts',
          originalPath: 'src/old_router.ts',
        }),
        undefined,
        expect.any(AbortSignal),
      );
    });
  });
});
