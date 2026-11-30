import { test, expect } from '@playwright/test';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';

const base = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 19110}`;
const shots = process.env.E2E_GIT_SCREENSHOTS ?? 'test-results/git-parity-shots';

const longLine = `+    const payload = "${'segment_with_very_long_identifier_'.repeat(6)}end";`;
const worktreePatch = [
  'diff --git a/src/main.rs b/src/main.rs',
  'index abc..def 100644',
  '--- a/src/main.rs',
  '+++ b/src/main.rs',
  '@@ -1,3 +1,4 @@',
  ' fn main() {',
  '-    old();',
  '+    new();',
  longLine,
  ' }',
  'diff --git a/assets/icon.png b/assets/icon.png',
  'new file mode 100644',
  'Binary files /dev/null and b/assets/icon.png differ',
  '',
].join('\n');

const indexPatch = [
  'diff --git a/src/old_parser.rs b/src/parser.rs',
  'similarity index 88%',
  'rename from src/old_parser.rs',
  'rename to src/parser.rs',
  '--- a/src/old_parser.rs',
  '+++ b/src/parser.rs',
  '@@ -1,2 +1,2 @@',
  '-pub fn parse_v1() {}',
  '+pub fn parse_v2() {}',
  '',
].join('\n');

type MockScenario = 'dirty' | 'diverged' | 'noUpstream' | 'upToDate';

function statusFor(scenario: MockScenario) {
  if (scenario === 'dirty') {
    return {
      workingCopyId: 'main',
      branch: 'feature/parser',
      head: 'abcdef0123456789',
      upstream: 'origin/feature/parser',
      ahead: 2,
      behind: 1,
      stashCount: 1,
      conflicted: [],
      files: [
        { path: 'src/parser.rs', originalPath: 'src/old_parser.rs', indexStatus: 'R', worktreeStatus: ' ' },
        { path: 'src/main.rs', indexStatus: ' ', worktreeStatus: 'M' },
        { path: 'assets/icon.png', indexStatus: '?', worktreeStatus: '?' },
      ],
      truncated: false,
    };
  }
  if (scenario === 'diverged') {
    return {
      workingCopyId: 'main',
      branch: 'feature/parser',
      head: 'abcdef0123456789',
      upstream: 'origin/feature/parser',
      ahead: 2,
      behind: 1,
      stashCount: 0,
      conflicted: [],
      files: [],
      truncated: false,
    };
  }
  if (scenario === 'noUpstream') {
    return {
      workingCopyId: 'main',
      branch: 'feature/local-only',
      head: 'abcdef0123456789',
      upstream: null,
      ahead: 0,
      behind: 0,
      stashCount: 0,
      conflicted: [],
      files: [],
      truncated: false,
    };
  }
  return {
    workingCopyId: 'main',
    branch: 'main',
    head: 'abcdef0123456789',
    upstream: 'origin/main',
    ahead: 0,
    behind: 0,
    stashCount: 0,
    conflicted: [],
    files: [],
    truncated: false,
  };
}

test('Git panel workflows, scopes, action states, and themes', async ({ page, request }) => {
  const root = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', `git-parity-${randomUUID()}`);
  await mkdir(root, { recursive: true });
  await mkdir(shots, { recursive: true });

  const workspace = await (await request.post(`${base}/api/workspaces`, { data: { absPath: root, label: 'Git parity' } })).json();
  const started = await (await request.post(`${base}/api/threads/start`, {
    data: { workspaceId: workspace.id, provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo' },
  })).json();
  const id = started.thread?.id ?? started.id;

  let scenario: MockScenario = 'dirty';
  let graphSupported = true;
  const writes: { path: string; body: Record<string, unknown> }[] = [];

  await page.route(/\/api\/threads\/[^/]+\/(working-context|git\/|checkpoints)/, async route => {
    const url = new URL(route.request().url());
    if (route.request().method() === 'POST') {
      const body = (route.request().postDataJSON?.() ?? {}) as Record<string, unknown>;
      writes.push({ path: url.pathname, body });
      if (url.pathname.endsWith('/preview')) {
        return route.fulfill({ json: { files: [{ path: 'src/main.rs', change: 'modified' }], patch: worktreePatch } });
      }
      if (url.pathname.endsWith('/git/commitMessage')) {
        return route.fulfill({ json: { message: 'Refactor parser module' } });
      }
      return route.fulfill({ json: { status: statusFor(scenario), restored: true, undoId: 'undo-1' } });
    }
    if (url.pathname.endsWith('/working-context')) {
      return route.fulfill({
        json: {
          primaryWorkingCopyId: 'main',
          configuredCwd: root,
          observations: [],
          workingCopies: [{ id: 'main', repositoryId: 'r', path: root, branch: statusFor(scenario).branch, head: 'abcdef0123456789', managed: false, source: 'configured' }],
        },
      });
    }
    if (url.pathname.endsWith('/git/status')) {
      return route.fulfill({ json: statusFor(scenario) });
    }
    if (url.pathname.endsWith('/git/branches')) {
      return route.fulfill({
        json: {
          current: statusFor(scenario).branch,
          branches: [
            { name: 'feature/parser', remote: false, ahead: 2, behind: 1 },
            { name: 'main', remote: false, ahead: 0, behind: 0 },
            { name: 'origin/release', remote: true, ahead: 0, behind: 0 },
          ],
        },
      });
    }
    if (url.pathname.endsWith('/checkpoints')) {
      return route.fulfill({
        json: {
          turns: [
            { turnId: 'turn-one', turnIndex: 1, status: 'completed', startedAt: '2026-11-26T04:00:00Z', workingCopies: [{ workingCopyId: 'main', available: true, files: 2, additions: 3, deletions: 1 }] },
            { turnId: 'turn-two', turnIndex: 2, status: 'completed', startedAt: '2026-11-26T05:15:00Z', workingCopies: [{ workingCopyId: 'main', available: false, files: 0, additions: 0, deletions: 0, reason: 'Turn statistics unavailable' }] },
          ],
        },
      });
    }
    if (url.pathname.endsWith('/git/diff')) {
      const area = url.searchParams.get('area');
      const filePath = url.searchParams.get('path');
      const patch = area === 'index' || filePath === 'src/parser.rs' ? indexPatch : worktreePatch;
      return route.fulfill({ json: { workingCopyId: 'main', patch, truncated: false, area } });
    }
    if (url.pathname.endsWith('/git/graph')) {
      if (!graphSupported) {
        return route.fulfill({ status: 404, json: { code: 'not_found', message: 'Not found' } });
      }
      return route.fulfill({
        json: {
          workingCopyId: 'main',
          repositoryId: 'r',
          repositoryRoot: root,
          defaultBranch: 'main',
          refsFilter: url.searchParams.get('refs') === 'current' ? 'current' : 'all',
          includeRemotes: url.searchParams.get('remotes') === '1',
          commits: [
            { oid: 'abcdef0123456789abcdef0123456789abcdef01', parents: ['1111111111111111111111111111111111111111', '2222222222222222222222222222222222222222'], subject: 'Merge branch agent/delegate into feature/parser', author: 'Dev', authoredAt: '2026-11-26T05:00:00Z' },
            { oid: '2222222222222222222222222222222222222222', parents: ['0000000000000000000000000000000000000001'], subject: 'Add delegate helper tests', author: 'Alice', authoredAt: '2026-11-26T04:30:00Z' },
            { oid: '1111111111111111111111111111111111111111', parents: ['0000000000000000000000000000000000000001'], subject: 'Rename parser module and update main', author: 'Dev', authoredAt: '2026-11-26T04:00:00Z' },
            { oid: '0000000000000000000000000000000000000001', parents: [], subject: 'Initial commit', author: 'Dev', authoredAt: '2026-11-26T03:00:00Z' },
          ],
          refs: [
            { name: 'HEAD', kind: 'head', oid: 'abcdef0123456789abcdef0123456789abcdef01', current: true, upstream: null, ahead: 0, behind: 0, isDefault: false },
            { name: 'feature/parser', kind: 'local', oid: 'abcdef0123456789abcdef0123456789abcdef01', current: true, upstream: 'origin/feature/parser', ahead: 2, behind: 1, aheadOfDefault: 3, behindDefault: 0, isDefault: false, committerDate: '2026-11-26T05:00:00Z' },
            { name: 'agent/delegate', kind: 'local', oid: '2222222222222222222222222222222222222222', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 1, behindDefault: 0, isDefault: false, committerDate: '2026-11-26T04:30:00Z' },
            { name: 'feat/manual-orphan', kind: 'local', oid: '1111111111111111111111111111111111111111', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 1, behindDefault: 0, isDefault: false, committerDate: '2026-11-26T04:00:00Z' },
            { name: 'main', kind: 'local', oid: '0000000000000000000000000000000000000001', current: false, upstream: 'origin/main', ahead: 0, behind: 0, isDefault: true, committerDate: '2026-11-26T03:00:00Z' },
            { name: 'origin/main', kind: 'remote', oid: '0000000000000000000000000000000000000001', current: false, upstream: null, ahead: 0, behind: 0, isDefault: true, committerDate: '2026-11-26T03:00:00Z' },
            { name: 'agent/extra-tip', kind: 'local', oid: '0000000000000000000000000000000000000001', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 0, behindDefault: 0, isDefault: false, committerDate: '2026-11-26T02:55:00Z' },
          ],
          workingCopies: [
            { id: 'main', path: root, branch: 'feature/parser', head: 'abcdef0123456789abcdef0123456789abcdef01', dirty: scenario === 'dirty' ? { files: 3, additions: 3, deletions: 2 } : null, threads: [{ id, title: 'Parser thread', agentId: 'codex', provider: 'acp', status: 'idle' }] },
            { id: 'delegate-wc', path: `${root}.worktrees/delegate`, branch: 'agent/delegate', head: '2222222222222222222222222222222222222222', dirty: { files: 1, additions: 5, deletions: 0 }, threads: [{ id: 'thread-delegate', title: 'Delegate polish', agentId: 'claude', provider: 'claude', status: 'running' }] },
            { id: 'orphan-wc', path: `${root}.worktrees/orphan`, branch: 'feat/manual-orphan', head: '1111111111111111111111111111111111111111', dirty: null, threads: [] },
          ],
          nextCursor: null,
          hasMore: false,
          truncated: false,
        },
      });
    }
    if (url.pathname.endsWith('/git/commits')) {
      return route.fulfill({
        json: {
          commits: [
            { oid: 'abcdef0123456789', subject: 'Rename parser module and update main', author: 'Dev', authoredAt: '2026-11-26T04:00:00Z' },
          ],
          hasMore: false,
        },
      });
    }
    return route.fulfill({ json: {} });
  });

  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.addInitScript(() => {
    localStorage.setItem('remote-codex.locale', 'en');
    localStorage.setItem('pockymoe-theme-preset', 'classic');
    localStorage.setItem('remote-codex-theme-mode', 'light');
    localStorage.setItem('pockymoe.workbench.inspector', 'git');
    localStorage.setItem('pockymoe.phoneDock', 'off');
  });
  await page.addLocatorHandler(page.locator('.pm-tour-welcome'), async () => {
    await page.locator('.pm-tour-welcome').getByRole('button', { name: /^(Later|稍后)$/ }).click();
  });
  await page.goto(`/threads/${id}`);

  const later = page.getByRole('button', { name: 'Later', exact: true });
  await later.waitFor({ timeout: 3000 }).catch(() => {});
  if (await later.isVisible()) await later.click();

  const dock = page.getByTestId('thread-git');
  const files = dock.getByRole('complementary', { name: 'Changed files' });

  // 1. Dirty state: grouped Staged + Changes list (rename + modified + binary), Commit… split button, CommitBox visible.
  await expect(files.getByText('Staged Changes')).toBeVisible();
  await expect(files.getByText('Changes', { exact: true })).toBeVisible();
  await expect(files.getByRole('button', { name: 'View diff for src/parser.rs' })).toBeVisible();
  await expect(files.getByRole('button', { name: 'View diff for assets/icon.png' })).toContainText('Binary');
  await expect(dock.getByRole('button', { name: 'Commit…', exact: true })).toBeVisible();
  await expect(dock.getByText('+    new();', { exact: false })).toBeVisible();

  // No horizontal page scroll even with a very long line (wrap is default ON on narrow dock).
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(1);

  // Toggle Find in diff toolbar and check match count.
  await dock.getByRole('button', { name: 'Find in diff' }).click();
  await dock.getByRole('textbox', { name: 'Find in diff' }).fill('segment_with_very_long');
  await expect(dock.getByText('1 / 1')).toBeVisible();
  await dock.getByRole('button', { name: 'Close find' }).click();

  // Open BranchPicker, verify badges, search and create a branch.
  await dock.getByRole('button', { name: 'Branch: feature/parser' }).click();
  const branchDialog = page.getByRole('dialog', { name: 'Switch or create branch' });
  await expect(branchDialog.getByText('current')).toBeVisible();
  await expect(branchDialog.getByText('default')).toBeVisible();
  await expect(branchDialog.getByText('remote')).toBeVisible();
  await branchDialog.getByRole('searchbox', { name: 'Search or create branch…' }).fill('feat/clean-ui');
  await branchDialog.getByRole('option', { name: 'Create branch “feat/clean-ui”' }).click();
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/branchCreate'))).toBe(true);
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/checkout'))).toBe(true);

  // Generate commit message and commit staged file.
  await dock.getByRole('button', { name: 'Generate commit message' }).click();
  await expect(dock.getByRole('textbox', { name: 'Commit message' })).toHaveValue('Refactor parser module');
  await dock.getByRole('button', { name: 'Commit 1 file' }).click();
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/commit'))).toBe(true);

  // 2. Scope dropdown: Latest turn (no snapshot -> translated message), then Turn 1 (Restore… dialog).
  await dock.getByRole('button', { name: 'Changes scope' }).click();
  await page.getByRole('menuitemradio', { name: /Latest turn/ }).click();
  await expect(dock.getByText('No working-copy snapshot was recorded for this turn.')).toBeVisible();
  await expect(dock.getByText('Turn statistics unavailable')).toHaveCount(0);

  await dock.getByRole('button', { name: 'Changes scope' }).click();
  await page.getByRole('menuitemradio', { name: /Turn 1/ }).click();
  await dock.getByRole('button', { name: 'Restore…' }).click();
  const restoreDialog = page.getByRole('dialog', { name: 'Restore working copy' });
  await expect(restoreDialog.getByText('Restore before this turn')).toBeVisible();
  await expect(restoreDialog.getByText('Restore after this turn')).toBeVisible();
  await expect(restoreDialog.getByText('Affected files (1)')).toBeVisible();
  await restoreDialog.getByRole('button', { name: 'Cancel', exact: true }).click();

  // 3. Review quote from diff lines -> composer quote mark.
  const addedLine = dock.locator('[data-kind="add"]').first();
  await addedLine.evaluate(node => {
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.selectNodeContents(node);
    selection.removeAllRanges();
    selection.addRange(range);
  });
  await addedLine.dispatchEvent('mouseup');
  await dock.getByRole('button', { name: 'Comment', exact: true }).click();
  await page.getByRole('textbox', { name: 'Comment', exact: true }).fill('Review this change');
  await page.getByRole('button', { name: 'Add comment', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.getByTestId('workbench-close-inspector').click();
  await expect(page.locator('.composer-quote-mark')).toBeVisible();

  // Reopen Git inspector to test History commit graph: worktree-led horizontal strip with
  // comparison base pill, real thread attribution / No thread, row ⋯ menu, wheel horizontal
  // scroll, stacked ref badges, commit open/back, phone sheet, uncommitted jump, and 404 fallback.
  await page.getByRole('button', { name: /^Git/ }).first().click();
  await dock.getByRole('button', { name: 'History', exact: true }).click();
  const graph = dock.getByTestId('git-graph');
  await expect(graph).toBeVisible();
  const wtOverview = graph.getByRole('region', { name: 'Working directories (worktrees)' });
  await expect(wtOverview.getByText('Working directories (worktrees) · 3')).toBeVisible();
  await expect(wtOverview.getByRole('button', { name: /Base branch main/ })).toBeVisible();
  const wtCards = wtOverview.getByRole('listitem');
  await expect(wtCards).toHaveCount(3);
  await expect(wtCards.nth(0)).toHaveAttribute('data-branch', 'feature/parser');
  await expect(wtCards.nth(0).getByText('This thread')).toBeVisible();
  await expect(wtOverview.getByText('Parser thread')).toBeVisible();
  await expect(wtOverview.getByText('Delegate polish')).toBeVisible();
  await expect(wtOverview.getByText('No thread').first()).toBeVisible();
  await expect(wtOverview.getByText(/Uncommitted: files vs that directory/)).toBeVisible();

  // Open ⋯ menu on the delegate worktree card: Copy branch name + Open thread + View changes.
  await wtCards.nth(1).getByRole('button', { name: 'More actions for delegate' }).click();
  const wtMenu = page.getByRole('menu', { name: 'More actions for delegate' });
  await expect(wtMenu.getByRole('menuitem', { name: 'Copy branch name' })).toBeVisible();
  await expect(wtMenu.getByRole('menuitem', { name: 'Open thread' })).toBeVisible();
  await expect(wtMenu.getByRole('menuitem', { name: 'View changes in Git' })).toBeVisible();
  await page.keyboard.press('Escape');

  // Stacked ref badges on Initial commit show all 3 refs without "+N" hiding them.
  const initialCommitRow = graph.getByRole('option', { name: /Initial commit/ });
  await expect(initialCommitRow).toHaveAttribute('data-stacked', 'true');
  await expect(initialCommitRow.locator('.git-graph-ref[title="main"]')).toBeVisible();
  await expect(initialCommitRow.locator('.git-graph-ref[title="origin/main"]')).toBeVisible();
  await expect(initialCommitRow.locator('.git-graph-ref[title="agent/extra-tip"]')).toBeVisible();

  await expect(graph.getByRole('option', { name: /Merge branch agent\/delegate into feature\/parser/ })).toBeVisible();
  await expect(graph.getByRole('option', { name: /Add delegate helper tests/ })).toBeVisible();

  // Clicking a commit in the graph opens its diff and Back returns with selection preserved.
  await graph.getByRole('option', { name: /Rename parser module and update main/ }).click();
  await expect(dock.locator('.thread-git-commit-bar').getByText('1111111')).toBeVisible();
  await dock.getByRole('button', { name: 'Back to history' }).click();
  await expect(graph.getByRole('option', { name: /Rename parser module and update main/ })).toHaveAttribute('data-selected', 'true');

  // Phone viewport: History graph collapses the worktree strip behind a "Worktrees (N)" bottom sheet.
  await page.setViewportSize({ width: 390, height: 844 });
  const wtBtn = graph.getByRole('button', { name: /^Worktrees \(\d+\)$/ });
  await expect(wtBtn).toBeVisible();
  await wtBtn.click();
  const phoneSheet = page.getByRole('dialog', { name: 'Working directories (worktrees) · 3' });
  await expect(phoneSheet).toBeVisible();
  await expect(phoneSheet.getByRole('button', { name: /Base branch main/ })).toBeVisible();
  await expect(phoneSheet.getByRole('listitem')).toHaveCount(3);
  await phoneSheet.getByRole('button', { name: 'Close worktree list' }).click();
  await expect(phoneSheet).toHaveCount(0);
  await page.setViewportSize({ width: 1440, height: 1000 });

  // Clicking the current working copy's uncommitted row jumps to Changes -> Uncommitted changes.
  await graph.getByRole('option', { name: /Uncommitted changes, feature\/parser/ }).click();
  await expect(dock.getByRole('group', { name: 'Git view' }).getByRole('button', { name: /^Changes/ })).toHaveAttribute('aria-pressed', 'true');

  // Older device 404 on /git/graph falls back cleanly to the flat commit list with no error mark.
  graphSupported = false;
  await page.reload();
  const dismissAfterReload = page.getByRole('button', { name: 'Later', exact: true });
  if (await dismissAfterReload.isVisible().catch(() => false)) await dismissAfterReload.click();
  await dock.getByRole('button', { name: 'History', exact: true }).click();
  await expect(dock.getByText('Rename parser module and update main')).toBeVisible();
  await expect(dock.getByTestId('git-graph')).toHaveCount(0);
  await expect(dock.getByRole('button', { name: 'Why it failed' })).toHaveCount(0);
  graphSupported = true;

  // Diverged: Sync ↓1 ↑2
  scenario = 'diverged';
  await dock.getByRole('button', { name: 'Refresh Git status' }).click();
  await expect(dock.getByRole('button', { name: 'Sync ↓1 ↑2' })).toBeVisible();

  // No upstream: Publish branch
  scenario = 'noUpstream';
  await dock.getByRole('button', { name: 'Refresh Git status' }).click();
  await expect(dock.getByRole('button', { name: 'Publish branch' })).toBeVisible();

  // Clean & up to date: Up to date (disabled)
  scenario = 'upToDate';
  await dock.getByRole('button', { name: 'Refresh Git status' }).click();
  await expect(dock.getByRole('button', { name: 'Up to date' })).toBeDisabled();

  // Check action menu lists every named action.
  await dock.getByRole('button', { name: 'More Git actions' }).click();
  const actionMenu = page.getByRole('menu', { name: 'More Git actions' });
  for (const label of ['Fetch', 'Pull', 'Push', 'Stash changes', 'Pop stash', 'New branch…']) {
    await expect(actionMenu.getByRole('menuitem', { name: new RegExp(label) })).toBeVisible();
  }
  await page.keyboard.press('Escape');

  // 4. Visual sweep across themes & modes at desktop & phone widths.
  scenario = 'dirty';
  for (const theme of ['classic', 'plum-pocket', 'terminal']) {
    for (const mode of ['light', 'dark']) {
      await page.evaluate(({ theme, mode }) => {
        localStorage.setItem('pockymoe-theme-preset', theme);
        localStorage.setItem('remote-codex-theme-mode', mode);
      }, { theme, mode });
      await page.reload();
      const dismiss = page.getByRole('button', { name: 'Later', exact: true });
      if (await dismiss.isVisible().catch(() => false)) await dismiss.click();
      for (const viewport of [{ width: 1440, height: 1000, tag: 'desktop' }, { width: 390, height: 844, tag: 'phone' }]) {
        await page.setViewportSize({ width: viewport.width, height: viewport.height });
        await expect(files.getByRole('button', { name: 'View diff for src/main.rs' })).toBeVisible();
        const pageOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
        expect(pageOverflow).toBeLessThanOrEqual(1);
        await page.screenshot({ path: `${shots}/${theme}-${mode}-${viewport.tag}.png` });
      }
    }
  }
});
