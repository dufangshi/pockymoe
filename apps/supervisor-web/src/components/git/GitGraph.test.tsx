import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { ApiError } from '../../lib/api';
import type { GitGraphQuery, GitGraphResponse } from '../../lib/gitApi';
import { GitGraph } from './GitGraph';

function makeFixtureResponse(overrides: Partial<GitGraphResponse> = {}): GitGraphResponse {
  const now = Date.UTC(2026, 10, 29, 20, 0, 0);
  const iso = (minutesAgo: number) => new Date(now - minutesAgo * 60_000).toISOString();
  return {
    workingCopyId: 'wc-main',
    repositoryId: 'repo-1',
    defaultBranch: 'main',
    refsFilter: 'all',
    includeRemotes: false,
    commits: [
      { oid: '8cd7cce111111111111111111111111111111111', parents: ['4f1e2aa222222222222222222222222222222222'], subject: 'E2E: wait for the settings tab transition', author: 'Alice', authoredAt: iso(3) },
      { oid: 'b644a01333333333333333333333333333333333', parents: ['073a425444444444444444444444444444444444'], subject: 'Emit RequestEnd at Claude message_delta', author: 'Bob', authoredAt: iso(12) },
      { oid: '4f1e2aa222222222222222222222222222222222', parents: ['176601d555555555555555555555555555555555', '073a425444444444444444444444444444444444'], subject: 'Merge agent/token-stats: corrected turn speed', author: 'Alice', authoredAt: iso(41) },
      { oid: '073a425444444444444444444444444444444444', parents: ['176601d555555555555555555555555555555555'], subject: 'Keep model clock aligned with tools', author: 'Bob', authoredAt: iso(60) },
      { oid: '176601d555555555555555555555555555555555', parents: [], subject: 'Merge pull request #209 from dufangshi/feat/org-cli-readonly', author: 'Carol', authoredAt: iso(300) },
    ],
    refs: [
      { name: 'HEAD', kind: 'head', oid: '8cd7cce111111111111111111111111111111111', current: true, upstream: null, ahead: 0, behind: 0, isDefault: false },
      { name: 'feat/settings-polish', kind: 'local', oid: '8cd7cce111111111111111111111111111111111', current: true, upstream: 'origin/feat/settings-polish', ahead: 3, behind: 0, aheadOfDefault: 15, behindDefault: 0, isDefault: false, committerDate: iso(3) },
      { name: 'agent/token-stats', kind: 'local', oid: 'b644a01333333333333333333333333333333333', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 8, behindDefault: 0, isDefault: false, committerDate: iso(12) },
      { name: 'main', kind: 'local', oid: '176601d555555555555555555555555555555555', current: false, upstream: 'origin/main', ahead: 0, behind: 0, isDefault: true, committerDate: iso(300) },
      { name: 'origin/main', kind: 'remote', oid: '176601d555555555555555555555555555555555', current: false, upstream: null, ahead: 0, behind: 0, isDefault: true, committerDate: iso(300) },
    ],
    workingCopies: [
      {
        id: 'wc-main',
        path: '/repo',
        branch: 'feat/settings-polish',
        head: '8cd7cce111111111111111111111111111111111',
        dirty: { files: 7, additions: 283, deletions: 99 },
        threads: [{ id: 'th-lead', title: 'thread ui优化', agentId: 'claude', provider: 'claude', status: 'idle' }],
      },
      {
        id: 'wc-token',
        path: '/repo.worktrees/token-stats',
        branch: 'agent/token-stats',
        head: 'b644a01333333333333333333333333333333333',
        dirty: null,
        threads: [{ id: 'th-token', title: 'token-stats', agentId: 'antigravity', provider: 'acp', status: 'running' }],
      },
    ],
    nextCursor: null,
    hasMore: false,
    truncated: false,
    ...overrides,
  };
}

beforeEach(() => {
  setLocale('zh-CN');
});

afterEach(() => {
  setLocale('en');
  vi.restoreAllMocks();
});

describe('GitGraph', () => {
  it('renders branch cards, agent chips, uncommitted row, decorative SVGs, and commit badges', async () => {
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    const onSelectCommit = vi.fn();
    const onOpenChanges = vi.fn();

    render(
      <GitGraph
        threadId="th-lead"
        loadGraph={loadGraph}
        onSelectCommit={onSelectCommit}
        onOpenChanges={onOpenChanges}
      />,
    );

    await screen.findByText('未提交的改动 · 7 个文件');

    // Branch overview cards show thread title, agent mark, status, distance and dirty count.
    const overview = screen.getByRole('region', { name: '分支总览' });
    expect(within(overview).getByText('feat/settings-polish')).toBeInTheDocument();
    expect(within(overview).getByText('thread ui优化')).toBeInTheDocument();
    expect(within(overview).getByText('↑3 ↓0')).toBeInTheDocument();
    expect(within(overview).getByText('7 处改动')).toBeInTheDocument();

    expect(within(overview).getByText('agent/token-stats')).toBeInTheDocument();
    expect(within(overview).getByText('token-stats')).toBeInTheDocument();
    expect(within(overview).getByText('运行中')).toBeInTheDocument();
    expect(within(overview).getByText('main +8')).toBeInTheDocument();
    expect(within(overview).getByText('干净')).toBeInTheDocument();

    // Shared AgentChip marks are rendered inside cards.
    expect(overview.querySelectorAll('.thread-map-agent').length).toBe(2);

    // Every graph SVG wrapper is decorative.
    const svgWrappers = document.querySelectorAll('.git-graph-lanes-wrap');
    expect(svgWrappers.length).toBeGreaterThanOrEqual(6);
    svgWrappers.forEach(node => expect(node).toHaveAttribute('aria-hidden', 'true'));

    // Clicking the uncommitted row or a branch card's dirty count opens Changes for its working copy.
    const uncommittedRow = screen.getByRole('option', { name: /未提交的改动/ });
    fireEvent.click(uncommittedRow);
    expect(onOpenChanges).toHaveBeenCalledWith('wc-main');

    fireEvent.click(within(overview).getByRole('button', { name: '打开 feat/settings-polish 的未提交改动' }));
    expect(onOpenChanges).toHaveBeenCalledTimes(2);
    expect(onOpenChanges).toHaveBeenLastCalledWith('wc-main');

    // Commit row carries accessible name with subject, branch badge, and relative time, and opens commit diff on click.
    const tipRow = screen.getByRole('option', { name: /E2E: wait for the settings tab transition, feat\/settings-polish,/ });
    fireEvent.click(tipRow);
    expect(onSelectCommit).toHaveBeenCalledWith(expect.objectContaining({ oid: '8cd7cce111111111111111111111111111111111' }));
  });

  it('focuses a branch card to dim unrelated commits and toggles focus back off', async () => {
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    const tokenCard = screen.getByRole('button', { name: '聚焦分支 agent/token-stats' });
    fireEvent.click(tokenCard);

    expect(tokenCard).toHaveAttribute('aria-pressed', 'true');
    const leadTipRow = screen.getByRole('option', { name: /E2E: wait for the settings tab transition/ });
    const tokenTipRow = screen.getByRole('option', { name: /Emit RequestEnd at Claude message_delta/ });
    expect(leadTipRow).toHaveAttribute('data-dimmed', 'true');
    expect(tokenTipRow).not.toHaveAttribute('data-dimmed');

    fireEvent.click(screen.getByRole('button', { name: '取消聚焦分支 agent/token-stats' }));
    expect(leadTipRow).not.toHaveAttribute('data-dimmed');
  });

  it('supports keyboard navigation (ArrowDown, ArrowUp, End, Home, Enter) and detail popover with CopyButton', async () => {
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    const onSelectCommit = vi.fn();
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} onSelectCommit={onSelectCommit} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    const listbox = screen.getByRole('listbox', { name: '提交图' });
    fireEvent.keyDown(listbox, { key: 'ArrowDown' });
    fireEvent.keyDown(listbox, { key: 'Enter' });
    expect(onSelectCommit).toHaveBeenCalledWith(expect.objectContaining({ oid: '8cd7cce111111111111111111111111111111111' }));

    fireEvent.keyDown(listbox, { key: 'End' });
    fireEvent.keyDown(listbox, { key: 'Enter' });
    expect(onSelectCommit).toHaveBeenLastCalledWith(expect.objectContaining({ oid: '176601d555555555555555555555555555555555' }));

    fireEvent.keyDown(listbox, { key: 'Home' });
    fireEvent.keyDown(listbox, { key: 'ArrowDown' });
    fireEvent.keyDown(listbox, { key: 'ArrowUp' });

    // Open detail popover via the row's inspect button (touch/click accessible).
    const inspectButtons = screen.getAllByRole('button', { name: '查看提交详情' });
    fireEvent.click(inspectButtons[0]!);
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText('Alice')).toBeInTheDocument();
    expect(within(dialog).getByText('8cd7cce111111111111111111111111111111111')).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: '复制完整提交 ID' })).toBeInTheDocument();

    fireEvent.keyDown(listbox, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });

  it('switches branch scope filters, filters commits via Find, and loads next pages incrementally', async () => {
    const page2: GitGraphResponse = makeFixtureResponse({
      commits: [
        { oid: 'f2b6be4666666666666666666666666666666666', parents: [], subject: 'CLI: read-only device projects', author: 'Dana', authoredAt: '2026-11-29T12:00:00Z' },
      ],
      hasMore: false,
      nextCursor: null,
    });
    const loadGraph = vi.fn(async (query: GitGraphQuery) => {
      if (query.cursor === 'page-2') return page2;
      return makeFixtureResponse({ hasMore: true, nextCursor: 'page-2' });
    });

    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    // Page 2 loads incrementally and appends the older commit.
    await screen.findByText('CLI: read-only device projects');
    expect(loadGraph).toHaveBeenCalledWith(expect.objectContaining({ cursor: 'page-2' }), undefined);

    // Filter chips reload with expected refs/remotes query params.
    fireEvent.click(screen.getByRole('button', { name: '仅当前分支' }));
    await waitFor(() => expect(loadGraph).toHaveBeenCalledWith(expect.objectContaining({ refs: 'current', remotes: false }), expect.any(AbortSignal)));

    fireEvent.click(screen.getByRole('button', { name: '含远程' }));
    await waitFor(() => expect(loadGraph).toHaveBeenCalledWith(expect.objectContaining({ refs: 'all', remotes: true }), expect.any(AbortSignal)));

    // Find filters by author, subject, or hash.
    fireEvent.click(screen.getByRole('button', { name: '查找提交' }));
    const input = screen.getByRole('searchbox', { name: '查找提交' });
    fireEvent.change(input, { target: { value: 'Bob' } });
    expect(screen.getByText('Emit RequestEnd at Claude message_delta')).toBeInTheDocument();
    expect(screen.queryByText('E2E: wait for the settings tab transition')).not.toBeInTheDocument();
  });

  it('notifies caller when an older device returns 404 for /git/graph', async () => {
    const onUnsupported = vi.fn();
    const loadGraph = vi.fn(async () => {
      throw new ApiError(404, { code: 'not_found', message: 'Not found' });
    });
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} onUnsupported={onUnsupported} />);
    await waitFor(() => expect(onUnsupported).toHaveBeenCalledTimes(1));
  });
});
