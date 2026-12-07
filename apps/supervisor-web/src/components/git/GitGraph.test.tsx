import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { ApiError } from '../../lib/api';
import type { GitGraphQuery, GitGraphResponse } from '../../lib/gitApi';
import { WORKTREE_LIST_OPEN_STORAGE_KEY } from './gitWorktreeListModel';
import { GitGraph } from './GitGraph';

function makeFixtureResponse(overrides: Partial<GitGraphResponse> = {}): GitGraphResponse {
  const now = Date.UTC(2026, 10, 29, 20, 0, 0);
  const iso = (minutesAgo: number) => new Date(now - minutesAgo * 60_000).toISOString();
  return {
    workingCopyId: 'wc-main',
    repositoryId: 'repo-1',
    repositoryRoot: '/repo',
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
      { name: 'feat/settings-polish', kind: 'local', oid: '8cd7cce111111111111111111111111111111111', current: true, upstream: 'origin/feat/settings-polish', ahead: 3, behind: 0, aheadOfDefault: 15, behindDefault: 2, isDefault: false, committerDate: iso(3) },
      { name: 'agent/token-stats', kind: 'local', oid: 'b644a01333333333333333333333333333333333', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 8, behindDefault: 0, isDefault: false, committerDate: iso(12) },
      { name: 'feat/manual-orphan', kind: 'local', oid: '073a425444444444444444444444444444444444', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 1, behindDefault: 0, isDefault: false, committerDate: iso(60) },
      { name: 'main', kind: 'local', oid: '176601d555555555555555555555555555555555', current: false, upstream: 'origin/main', ahead: 0, behind: 1, isDefault: true, committerDate: iso(300) },
      { name: 'origin/main', kind: 'remote', oid: '176601d555555555555555555555555555555555', current: false, upstream: null, ahead: 0, behind: 0, isDefault: true, committerDate: iso(300) },
      { name: 'agent/branch-only', kind: 'local', oid: '176601d555555555555555555555555555555555', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 0, behindDefault: 0, isDefault: false, committerDate: iso(310) },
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
      {
        id: 'wc-orphan',
        path: '/repo.worktrees/manual-orphan',
        branch: 'feat/manual-orphan',
        head: '073a425444444444444444444444444444444444',
        dirty: null,
        threads: [],
      },
    ],
    nextCursor: null,
    hasMore: false,
    truncated: false,
    ...overrides,
  };
}

// The list's items are the worktree cards (or phone rows) plus the "other directories" toggle.
function worktreeCards(container: HTMLElement): HTMLElement[] {
  return within(container).getAllByRole('listitem').filter(item => item.hasAttribute('data-worktree'));
}

beforeEach(() => {
  localStorage.clear();
  setLocale('zh-CN');
});

afterEach(() => {
  setLocale('en');
  vi.restoreAllMocks();
});

describe('GitGraph', () => {
  it('renders the worktree-led strip with comparison base header, distinct labelled figures, legend, and stacked ref badges', async () => {
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    const onSelectCommit = vi.fn();
    const onOpenChanges = vi.fn();
    const onOpenThread = vi.fn();

    render(
      <GitGraph
        threadId="th-lead"
        loadGraph={loadGraph}
        onSelectCommit={onSelectCommit}
        onOpenChanges={onOpenChanges}
        onOpenThread={onOpenThread}
      />,
    );

    await screen.findByText('未提交的改动 · 7 个文件');

    const overview = screen.getByRole('region', { name: '工作目录 (worktree)' });
    expect(within(overview).getByText('工作目录 (worktree) · 3 个')).toBeInTheDocument();
    // Default branch appears once in the top comparison base pill, NOT as a fake worktree card.
    const baseBtn = within(overview).getByRole('button', { name: /基准分支 main/ });
    expect(baseBtn).toBeInTheDocument();
    expect(within(baseBtn).getByText('↑0 ↓1')).toBeInTheDocument();

    expect(
      within(overview).getByText('改动：未提交的文件，相对该工作目录的 HEAD · 相对 main：提交数 · 上游：与远程分支的差'),
    ).toBeInTheDocument();

    // Strictly the 3 live worktrees — neither `main` nor `agent/branch-only` is a card.
    const cards = worktreeCards(overview);
    expect(cards).toHaveLength(3);

    // Card 0: viewer's own worktree (`repo`), highlighted and badged "当前线程的目录", with labelled metrics.
    expect(cards[0]).toHaveAttribute('data-worktree', 'repo');
    expect(cards[0]).toHaveAttribute('data-branch', 'feat/settings-polish');
    expect(cards[0]).toHaveAttribute('data-viewer', 'true');
    expect(within(cards[0]!).getByText('当前线程的目录')).toBeInTheDocument();
    // Its thread line names only the other threads; this thread is the only one there.
    expect(within(cards[0]!).getByText('没有其他线程在这里工作')).toBeInTheDocument();
    expect(within(cards[0]!).queryByRole('button', { name: 'thread ui优化' })).toBeNull();
    expect(within(cards[0]!).getByText('相对 main')).toBeInTheDocument();
    expect(within(cards[0]!).getByText('+15 / −2')).toBeInTheDocument();
    expect(within(cards[0]!).getByText('上游')).toBeInTheDocument();
    expect(within(cards[0]!).getByText('↑3 ↓0')).toBeInTheDocument();
    expect(within(cards[0]!).getByText('未提交')).toBeInTheDocument();
    expect(within(cards[0]!).getByText('7 个文件')).toBeInTheDocument();

    // The other directories follow under one labelled toggle.
    expect(within(overview).getByRole('button', { name: '其他工作目录 · 2 个' })).toHaveAttribute('aria-expanded', 'true');

    // Card 1: delegate worktree (`token-stats`), NOT badged, shows its own running thread under a label.
    expect(cards[1]).toHaveAttribute('data-worktree', 'token-stats');
    expect(cards[1]).toHaveAttribute('data-branch', 'agent/token-stats');
    expect(cards[1]).not.toHaveAttribute('data-viewer');
    expect(within(cards[1]!).queryByText('当前线程的目录')).toBeNull();
    expect(within(cards[1]!).getByText('在这里工作：')).toBeInTheDocument();
    expect(within(cards[1]!).getByRole('button', { name: 'token-stats' })).toBeInTheDocument();
    expect(within(cards[1]!).getByText('+8')).toBeInTheDocument();
    expect(within(cards[1]!).getByText('未发布')).toBeInTheDocument();
    expect(within(cards[1]!).getByText('干净')).toBeInTheDocument();

    // Card 2: orphan worktree (`manual-orphan`) says no thread works there.
    expect(cards[2]).toHaveAttribute('data-worktree', 'manual-orphan');
    expect(within(cards[2]!).getByText('没有线程在这里工作')).toBeInTheDocument();

    // Shared AgentChip marks render inside cards.
    expect(overview.querySelectorAll('.thread-map-agent').length).toBe(1);

    // Clicking a thread link opens that thread.
    fireEvent.click(within(cards[1]!).getByRole('button', { name: 'token-stats' }));
    expect(onOpenThread).toHaveBeenCalledWith('th-token');

    // Clicking the uncommitted row or a worktree card's uncommitted count opens Changes.
    const uncommittedRow = screen.getByRole('option', { name: /未提交的改动/ });
    fireEvent.click(uncommittedRow);
    expect(onOpenChanges).toHaveBeenCalledWith('wc-main');

    fireEvent.click(within(cards[0]!).getByRole('button', { name: '打开 feat/settings-polish 的未提交改动' }));
    expect(onOpenChanges).toHaveBeenCalledTimes(2);
    expect(onOpenChanges).toHaveBeenLastCalledWith('wc-main');

    // Commit with 3 refs stacks them horizontally without "+2" hiding them silently.
    const baseCommitRow = screen.getByRole('option', { name: /Merge pull request #209/ });
    expect(baseCommitRow).toHaveAttribute('data-stacked', 'true');
    expect(within(baseCommitRow).getByTitle('main')).toBeInTheDocument();
    expect(within(baseCommitRow).getByTitle('origin/main')).toBeInTheDocument();
    expect(within(baseCommitRow).getByTitle('agent/branch-only')).toBeInTheDocument();
    expect(within(baseCommitRow).queryByText(/^\+\d+$/)).toBeNull();

    // Every graph SVG wrapper is decorative.
    const svgWrappers = document.querySelectorAll('.git-graph-lanes-wrap');
    expect(svgWrappers.length).toBeGreaterThanOrEqual(6);
    svgWrappers.forEach(node => expect(node).toHaveAttribute('aria-hidden', 'true'));

    // Commit row opens commit diff on click.
    const tipRow = screen.getByRole('option', { name: /E2E: wait for the settings tab transition, feat\/settings-polish,/ });
    fireEvent.click(tipRow);
    expect(onSelectCommit).toHaveBeenCalledWith(expect.objectContaining({ oid: '8cd7cce111111111111111111111111111111111' }));
  });

  it('names the other threads in the thread\'s own directory under a label and folds the other directories', async () => {
    const base = makeFixtureResponse();
    const others = Array.from({ length: 16 }, (_, i) => ({ id: `th-o${i}`, title: `other ${i + 1}`, agentId: 'codex', provider: 'codex', status: 'idle' }));
    const loadGraph = vi.fn(async () => makeFixtureResponse({
      workingCopies: [
        { ...base.workingCopies[0]!, threads: [base.workingCopies[0]!.threads[0]!, { id: 'th-setup', title: 'setup', agentId: 'codex', provider: 'codex', status: 'idle' }, ...others] },
        ...base.workingCopies.slice(1),
      ],
    }));
    const onOpenThread = vi.fn();
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} onOpenThread={onOpenThread} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    const overview = screen.getByRole('region', { name: '工作目录 (worktree)' });
    const own = worktreeCards(overview)[0]!;
    expect(within(own).getByText('也在这里工作：')).toBeInTheDocument();
    expect(within(own).getByRole('button', { name: 'setup' })).toBeInTheDocument();
    const more = within(own).getByRole('button', { name: '也在 repo 工作的线程：17 个' });
    expect(more).toHaveTextContent('等 17 个线程');

    fireEvent.click(more);
    const list = await screen.findByRole('dialog', { name: '也在 repo 工作的线程：17 个' });
    expect(within(list).getAllByRole('button')).toHaveLength(17);
    expect(within(list).queryByRole('button', { name: 'thread ui优化' })).toBeNull();
    fireEvent.click(within(list).getByRole('button', { name: 'other 16' }));
    expect(onOpenThread).toHaveBeenCalledWith('th-o15');
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '也在 repo 工作的线程：17 个' })).toBeNull());

    // Folding the other directories leaves the thread's own card and remembers it.
    fireEvent.click(within(overview).getByRole('button', { name: '其他工作目录 · 2 个' }));
    expect(worktreeCards(overview)).toHaveLength(1);
    expect(localStorage.getItem('pockymoe.git.worktreeList.othersOpen')).toBe('0');
  });

  it('persists collapsed state, opens full-name worktree card, and offers valid ⋯ menu actions', async () => {
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    const onOpenThread = vi.fn();
    const onOpenChanges = vi.fn();

    const { unmount } = render(
      <GitGraph
        threadId="th-lead"
        loadGraph={loadGraph}
        onOpenThread={onOpenThread}
        onOpenChanges={onOpenChanges}
      />,
    );
    await screen.findByText('未提交的改动 · 7 个文件');

    const overview = screen.getByRole('region', { name: '工作目录 (worktree)' });
    const cards = worktreeCards(overview);

    // Inspect button pins the detail card with full selectable/copyable branch name and absolute path.
    fireEvent.click(within(cards[0]!).getByRole('button', { name: '查看完整分支名与路径' }));
    const detailDialog = await screen.findByRole('dialog', { name: 'feat/settings-polish' });
    expect(within(detailDialog).getByText('feat/settings-polish')).toBeInTheDocument();
    expect(within(detailDialog).getByRole('button', { name: '复制分支名' })).toBeInTheDocument();

    // Card 1 (`token-stats`) ⋯ menu offers Copy branch name, Copy absolute path, Open thread, View changes.
    fireEvent.click(within(cards[1]!).getByRole('button', { name: 'token-stats 的更多操作' }));
    const tokenMenu = await screen.findByRole('menu', { name: 'token-stats 的更多操作' });
    expect(within(tokenMenu).getByRole('menuitem', { name: '复制分支名' })).toBeInTheDocument();
    expect(within(tokenMenu).getByRole('menuitem', { name: '在 Git 中查看改动' })).toBeInTheDocument();
    fireEvent.click(within(tokenMenu).getByRole('menuitem', { name: '打开线程' }));
    expect(onOpenThread).toHaveBeenCalledWith('th-token');

    // Card 2 (`manual-orphan`, no thread) omits Open thread.
    fireEvent.click(within(cards[2]!).getByRole('button', { name: 'manual-orphan 的更多操作' }));
    const orphanMenu = await screen.findByRole('menu', { name: 'manual-orphan 的更多操作' });
    expect(within(orphanMenu).queryByRole('menuitem', { name: '打开线程' })).toBeNull();
    fireEvent.click(within(orphanMenu).getByRole('menuitem', { name: '在 Git 中查看改动' }));
    expect(onOpenChanges).toHaveBeenCalledWith('wc-orphan');

    // Collapsing remembers its state in localStorage across remounts.
    fireEvent.click(within(overview).getByRole('button', { name: '收起工作目录列表' }));
    expect(localStorage.getItem(WORKTREE_LIST_OPEN_STORAGE_KEY)).toBe('0');
    expect(within(overview).queryAllByRole('listitem')).toHaveLength(0);

    unmount();
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} />);
    await screen.findByText('未提交的改动 · 7 个文件');
    expect(within(screen.getByRole('region', { name: '工作目录 (worktree)' })).queryAllByRole('listitem')).toHaveLength(0);
  });

  it('focuses a worktree card or the comparison base pill to dim unrelated commits and toggles focus off', async () => {
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    const tokenBtn = screen.getByRole('button', { name: '聚焦分支 agent/token-stats' });
    fireEvent.click(tokenBtn);

    expect(tokenBtn).toHaveAttribute('aria-pressed', 'true');
    const leadTipRow = screen.getByRole('option', { name: /E2E: wait for the settings tab transition/ });
    const tokenTipRow = screen.getByRole('option', { name: /Emit RequestEnd at Claude message_delta/ });
    expect(leadTipRow).toHaveAttribute('data-dimmed', 'true');
    expect(tokenTipRow).not.toHaveAttribute('data-dimmed');

    fireEvent.click(screen.getByRole('button', { name: '取消聚焦分支 agent/token-stats' }));
    expect(leadTipRow).not.toHaveAttribute('data-dimmed');

    // Focusing the header's "基准分支 main" pill dims feature tips and keeps main reachable.
    const baseBtn = screen.getByRole('button', { name: /基准分支 main/ });
    fireEvent.click(baseBtn);
    expect(baseBtn).toHaveAttribute('aria-pressed', 'true');
    expect(leadTipRow).toHaveAttribute('data-dimmed', 'true');
    expect(screen.getByRole('option', { name: /Merge pull request #209/ })).not.toHaveAttribute('data-dimmed');
  });

  it('renders a "工作目录 (N)" button opening a bottom sheet on phone viewports', async () => {
    vi.spyOn(window, 'matchMedia').mockImplementation((query: string) => ({
      matches: query.includes('639px') || query.includes('640px'),
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    const loadGraph = vi.fn(async () => makeFixtureResponse());
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    expect(screen.queryByRole('region', { name: '工作目录 (worktree)' })).toBeNull();
    const trigger = screen.getByRole('button', { name: '工作目录 (3)' });
    fireEvent.click(trigger);

    const sheet = await screen.findByRole('dialog', { name: '工作目录 (worktree) · 3 个' });
    expect(worktreeCards(sheet)).toHaveLength(3);
    expect(within(sheet).getByRole('button', { name: '其他工作目录 · 2 个' })).toBeInTheDocument();
    expect(within(sheet).getByRole('button', { name: /基准分支 main/ })).toBeInTheDocument();

    fireEvent.click(within(sheet).getByRole('button', { name: '聚焦分支 agent/token-stats' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '工作目录 (worktree) · 3 个' })).toBeNull());
    expect(screen.getByRole('option', { name: /E2E: wait for the settings tab transition/ })).toHaveAttribute('data-dimmed', 'true');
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

    const inspectButtons = screen.getAllByRole('button', { name: '查看提交详情' });
    fireEvent.click(inspectButtons[0]!);
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText('Alice')).toBeInTheDocument();
    expect(within(dialog).getByText('8cd7cce111111111111111111111111111111111')).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: '复制完整提交哈希' })).toBeInTheDocument();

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

    await screen.findByText('CLI: read-only device projects');
    expect(loadGraph).toHaveBeenCalledWith(expect.objectContaining({ cursor: 'page-2' }), undefined);

    fireEvent.click(screen.getByRole('button', { name: '仅当前分支' }));
    await waitFor(() => expect(loadGraph).toHaveBeenCalledWith(expect.objectContaining({ refs: 'current', remotes: false }), expect.any(AbortSignal)));

    fireEvent.click(screen.getByRole('button', { name: '含远程' }));
    await waitFor(() => expect(loadGraph).toHaveBeenCalledWith(expect.objectContaining({ refs: 'all', remotes: true }), expect.any(AbortSignal)));

    fireEvent.click(screen.getByRole('button', { name: '查找提交' }));
    const input = screen.getByRole('textbox', { name: '查找提交' });
    expect(input).toHaveAttribute('type', 'text');
    fireEvent.change(input, { target: { value: 'Bob' } });
    expect(screen.getByText('Emit RequestEnd at Claude message_delta')).toBeInTheDocument();
    expect(screen.queryByText('E2E: wait for the settings tab transition')).not.toBeInTheDocument();
    // Filtered view hides dangling multi-lane SVGs and omits redundant unlabelled match number
    expect(document.querySelector('.git-graph-find-count')).toBeNull();
    expect(document.querySelectorAll('.git-graph-lanes-wrap')).toHaveLength(0);
    expect(document.querySelectorAll('.git-graph-filtered-dot').length).toBeGreaterThan(0);
    expect(screen.getByText('2 条匹配')).toBeInTheDocument();
  });

  it('renders lane-colored refs and clickable merge parent links in commit detail popover (G1-25)', async () => {
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    const onSelectCommit = vi.fn();
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} onSelectCommit={onSelectCommit} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    // Open popover on the non-lane-0 branch tip (agent/token-stats) and verify ref pill keeps its lane color
    const tokenRow = screen.getByRole('option', { name: /Emit RequestEnd at Claude message_delta/ });
    const rowRefColor = (tokenRow.querySelector('.git-graph-ref') as HTMLElement).style.getPropertyValue('--ref-color');
    fireEvent.click(within(tokenRow).getByRole('button', { name: '查看提交详情' }));
    const tokenDialog = await screen.findByRole('dialog', { name: 'Emit RequestEnd at Claude message_delta' });
    const popRefColor = (tokenDialog.querySelector('.git-graph-popover-ref') as HTMLElement).style.getPropertyValue('--ref-color');
    expect(popRefColor).toBe(rowRefColor);
    expect(popRefColor).toMatch(/^var\(--git-lane-\d+\)$/);

    // Open popover on the merge commit and click its second parent hash button
    const mergeRow = screen.getByRole('option', { name: /Merge agent\/token-stats/ });
    fireEvent.click(within(mergeRow).getByRole('button', { name: '查看提交详情' }));
    const mergeDialog = await screen.findByRole('dialog', { name: 'Merge agent/token-stats: corrected turn speed' });
    const parent1Btn = within(mergeDialog).getByRole('button', { name: '跳转到父提交 176601d' });
    const parent2Btn = within(mergeDialog).getByRole('button', { name: '跳转到父提交 073a425' });
    expect(parent1Btn).toBeVisible();
    expect(parent2Btn).toBeVisible();
    fireEvent.click(parent2Btn);
    expect(onSelectCommit).toHaveBeenCalledWith(expect.objectContaining({ oid: '073a425444444444444444444444444444444444' }));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('uses a two-line row layout on phone viewports so the subject spans full width (G1-23)', async () => {
    vi.spyOn(window, 'matchMedia').mockImplementation((query: string) => ({
      matches: query.includes('639px') || query.includes('640px'),
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));
    const loadGraph = vi.fn(async () => makeFixtureResponse());
    render(<GitGraph threadId="th-lead" loadGraph={loadGraph} />);
    await screen.findByText('未提交的改动 · 7 个文件');

    const commitRow = screen.getByRole('option', { name: /E2E: wait for the settings tab transition/ });
    expect(commitRow).toHaveAttribute('data-phone-row', 'true');
    const phoneBody = commitRow.querySelector('.git-graph-phone-body');
    expect(phoneBody?.querySelector('.git-graph-subject')?.textContent).toBe('E2E: wait for the settings tab transition');
    const phoneSub = phoneBody?.querySelector('.git-graph-phone-sub');
    expect(phoneSub?.querySelector('.git-graph-meta-hash')?.textContent).toBe('8cd7cce');
    expect(phoneSub?.querySelector('.git-graph-ref')).toBeTruthy();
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
