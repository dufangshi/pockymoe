import { test, expect } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';

const base = `http://127.0.0.1:${process.env.E2E_API_PORT ?? 19110}`;
const shots = process.env.E2E_GIT_SCREENSHOTS ?? 'test-results/git-parity-shots';

const longDelLine = `-    const legacyPayload = "${'legacy_segment_with_very_long_identifier_'.repeat(12)}end";`;
const longAddLine = `+    const payload = "${'segment_with_very_long_identifier_'.repeat(14)}end";`;
const worktreePatch = [
  'diff --git a/src/main.rs b/src/main.rs',
  'index abc..def 100644',
  '--- a/src/main.rs',
  '+++ b/src/main.rs',
  '@@ -1,5 +1,6 @@',
  ' fn main() {',
  '-    old();',
  longDelLine,
  '+    let count: usize = 42;',
  '+    new();',
  longAddLine,
  ' }',
  'diff --git a/src/panel.ts b/src/panel.ts',
  'index 111..222 100644',
  '--- a/src/panel.ts',
  '+++ b/src/panel.ts',
  '@@ -1,4 +1,5 @@',
  ' /* Highlight state across lines',
  '- * old closing comment */',
  '+ * still inside comment',
  '+ * closed here */',
  ' export function renderPanel(width: number): boolean { return width >= 720; }',
  '@@ -12000,3 +12000,3 @@',
  ' export const ROW_12000 = 12000;',
  '-export const ROW_12001 = 12001;',
  '+export const ROW_12001 = 12002;',
  ' export const ROW_12002 = 12003;',
  'diff --git a/scripts/check.py b/scripts/check.py',
  'index 333..444 100644',
  '--- a/scripts/check.py',
  '+++ b/scripts/check.py',
  '@@ -1,3 +1,4 @@',
  ' def summarize(items: list[str]) -> int:',
  '-    return len(items)',
  '+    # count non-empty items',
  '+    return sum(1 for item in items if item.strip())',
  'diff --git a/styles/diff.css b/styles/diff.css',
  'index 555..666 100644',
  '--- a/styles/diff.css',
  '+++ b/styles/diff.css',
  '@@ -1,3 +1,4 @@',
  ' .diff-view {',
  '-  color: inherit;',
  '+  color: var(--theme-fg);',
  '+  background: var(--theme-panel);',
  ' }',
  'diff --git a/docs/notes.md b/docs/notes.md',
  'index 777..888 100644',
  '--- a/docs/notes.md',
  '+++ b/docs/notes.md',
  '@@ -1,2 +1,3 @@',
  ' # Git Panel Notes',
  '-Plain diff rendering',
  '+Syntax-highlighted diffs with `shiki` and **theme tokens**.',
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
        { path: 'src/panel.ts', indexStatus: ' ', worktreeStatus: 'M' },
        { path: 'scripts/check.py', indexStatus: ' ', worktreeStatus: 'M' },
        { path: 'styles/diff.css', indexStatus: ' ', worktreeStatus: 'M' },
        { path: 'docs/notes.md', indexStatus: ' ', worktreeStatus: 'M' },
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
  let includeMissingCopy = true;
  const writes: { path: string; body: Record<string, unknown> }[] = [];
  const prActions: { action: string; body: Record<string, unknown> }[] = [];

  const longPrBody = [
    '## Release Highlights',
    '',
    'This pull request consolidates the Git inspector, diff syntax highlighting, and PR dock scrolling.',
    '',
    ...Array.from({ length: 24 }, (_, i) => `- Verification item ${i + 1}: ensure long PR details stay inside one scroll region without clipping the bottom composer.`),
    '',
    '```rust',
    'pub fn verify_scroll() -> bool { true }',
    '```',
  ].join('\n');

  await page.route(/\/api\/source-control\//, async route => {
    const url = new URL(route.request().url());
    if (url.pathname.endsWith('/source-control/settings')) {
      return route.fulfill({
        json: {
          hosts: [{ host: 'github.com', kind: 'github', enabled: true, hasToken: true, authenticated: true }],
          writingInstructions: '',
          generation: { source: 'auto', resolved: { kind: 'codex' } },
        },
      });
    }
    if (url.pathname.endsWith('/source-control/pull-requests')) {
      const state = url.searchParams.get('state') ?? 'open';
      return route.fulfill({
        json: {
          state,
          fetchedAt: '2026-11-30T05:00:00Z',
          viewers: { 'github.com': 'dev' },
          repositories: [{ repository: { host: 'github.com', owner: 'dufangshi', name: 'pockymoe', kind: 'github' }, workspaceId: workspace.id, workspaceLabel: 'pockymoe' }],
          pulls: [
            {
              url: 'https://github.com/dufangshi/pockymoe/pull/218',
              number: 218,
              title: 'Git panel highlighting, commit clarity, and scrollable PR view',
              state: state === 'merged' ? 'merged' : state === 'closed' ? 'closed' : 'open',
              draft: false,
              author: { login: 'dev' },
              repository: { host: 'github.com', owner: 'dufangshi', name: 'pockymoe', kind: 'github' },
              headRef: 'agent/git-panel3',
              baseRef: 'main',
              headSha: 'abc123456789',
              createdAt: '2026-11-29T10:00:00Z',
              updatedAt: '2026-11-30T04:00:00Z',
              checks: 'passed',
              reviewDecision: 'approved',
              requestedReviewers: [],
              additions: 120,
              deletions: 18,
              changedFiles: 6,
              comments: 3,
              labels: [{ name: 'ui', color: '0e8a16' }],
            },
          ],
        },
      });
    }
    if (url.pathname.endsWith('/source-control/pull-requests/detail')) {
      return route.fulfill({
        json: {
          detail: {
            url: 'https://github.com/dufangshi/pockymoe/pull/218',
            number: 218,
            title: 'Git panel highlighting, commit clarity, and scrollable PR view',
            body: longPrBody,
            state: 'open',
            draft: false,
            author: { login: 'dev' },
            repository: { host: 'github.com', owner: 'dufangshi', name: 'pockymoe', kind: 'github' },
            headRef: 'agent/git-panel3',
            baseRef: 'main',
            headSha: 'abc123456789',
            baseSha: '000000000000',
            nodeId: 'PR_kwDO218',
            createdAt: '2026-11-29T10:00:00Z',
            updatedAt: '2026-11-30T04:00:00Z',
            checks: 'passed',
            reviewDecision: 'approved',
            requestedReviewers: [],
            additions: 120,
            deletions: 18,
            changedFiles: 6,
            comments: 2,
            labels: [{ name: 'ui', color: '0e8a16' }],
            mergeable: true,
            mergeState: 'clean',
            autoMerge: null,
            reviewers: [{ login: 'reviewer', state: 'approved', team: false }],
            timeline: [
              { kind: 'comment', id: 'c1', author: { login: 'reviewer' }, body: 'Looks clean — checking scroll at narrow dock width.', createdAt: '2026-11-29T11:00:00Z', url: null, state: null, commit: null },
            ],
            threads: [],
            commits: [{ sha: 'abc123456789', message: 'feat: unify PR review in dock', author: 'Dev', login: 'dev', date: '2026-11-29T10:30:00Z', url: null }],
            checkRuns: [{ id: 'chk1', name: 'vitest + cargo test', state: 'passed', url: null, description: 'All green', startedAt: null, completedAt: null, rerun: null }],
            viewer: 'dev',
            mergeMethods: ['squash', 'merge', 'rebase'],
            capabilities: {
              submit: ['comment', 'approve', 'requestChanges'],
              lineComments: true, fileComments: true, reply: true, resolve: true, viewedNative: true,
              reviewers: true, convertToDraft: true, ready: true, close: true, reopen: true,
              autoMerge: true, merge: true, revert: true, rerun: true, removeCredits: true,
            },
          },
          drafts: [],
          guide: { guide: null, stale: false, run: null },
          linkedThreads: [],
          workspace: { id: workspace.id, label: 'pockymoe' },
          removeAgentCredits: true,
        },
      });
    }
    if (url.pathname.endsWith('/source-control/pull-requests/comment')) {
      const body = (route.request().postDataJSON?.() ?? {}) as Record<string, unknown>;
      prActions.push({ action: 'comment', body });
      return route.fulfill({ json: { ok: true } });
    }
    if (url.pathname.endsWith('/source-control/pull-request-views')) {
      return route.fulfill({ json: { views: [] } });
    }
    return route.fulfill({ json: {} });
  });

  await page.route(/\/api\/threads\/[^/]+\/(pull-requests|source-control\/)/, async route => {
    const url = new URL(route.request().url());
    if (url.pathname.endsWith('/pull-requests') && route.request().method() === 'GET') {
      return route.fulfill({
        json: {
          links: [
            {
              url: 'https://github.com/dufangshi/pockymoe/pull/218',
              number: 218,
              kind: 'pr',
              repository: { host: 'github.com', owner: 'dufangshi', name: 'pockymoe', kind: 'github' },
            },
          ],
        },
      });
    }
    const action = url.pathname.split('/source-control/')[1] ?? '';
    const body = (route.request().postDataJSON?.() ?? {}) as Record<string, unknown>;
    prActions.push({ action, body });
    if (action === 'list') {
      const state = String(body.state ?? 'open');
      if (state === 'merged') {
        return route.fulfill({
          json: {
            data: [
              { number: 217, title: 'Schedules bulk cleanup', state: 'closed', merged_at: '2026-11-29T08:00:00Z', html_url: 'https://github.com/dufangshi/pockymoe/pull/217', user: { login: 'dev' } },
              { number: 216, title: 'Commit graph polish', state: 'closed', merged_at: '2026-11-28T12:00:00Z', html_url: 'https://github.com/dufangshi/pockymoe/pull/216', user: { login: 'alice' } },
            ],
          },
        });
      }
      return route.fulfill({
        json: {
          data: [
            { number: 218, title: 'Git panel highlighting, commit clarity, and scrollable PR view', state: 'open', html_url: 'https://github.com/dufangshi/pockymoe/pull/218', user: { login: 'dev' } },
          ],
        },
      });
    }
    if (action === 'show') {
      return route.fulfill({
        json: {
          data: {
            number: 218,
            title: 'Git panel highlighting, commit clarity, and scrollable PR view',
            body: longPrBody,
            state: 'open',
            mergeable: true,
            node_id: 'PR_kwDO218',
            head: { sha: 'abc123456789' },
          },
        },
      });
    }
    if (action === 'watchStatus') return route.fulfill({ json: { state: { active: false } } });
    if (action === 'comments') {
      return route.fulfill({
        json: {
          data: [
            { user: { login: 'reviewer' }, body: 'Looks clean — checking scroll at narrow dock width.' },
            { user: { login: 'dev' }, body: 'Added Shiki highlighting across TS, Rust, Python, CSS, and Markdown.' },
          ],
        },
      });
    }
    if (action === 'checks') {
      return route.fulfill({ json: { data: { check_runs: [{ name: 'vitest + cargo test', conclusion: 'success' }] } } });
    }
    return route.fulfill({ json: { data: [] } });
  });

  await page.route(/\/api\/threads\/[^/]+\/(working-context|git\/|checkpoints)/, async route => {
    const url = new URL(route.request().url());
    if (route.request().method() === 'POST') {
      const body = (route.request().postDataJSON?.() ?? {}) as Record<string, unknown>;
      writes.push({ path: url.pathname, body });
      if (url.pathname.endsWith('/preview')) {
        return route.fulfill({ json: { files: [{ path: 'src/main.rs', change: 'modified' }], patch: worktreePatch } });
      }
      if (url.pathname.endsWith('/git/commitMessage')) {
        return route.fulfill({ json: { message: 'Refactor parser module', source: { kind: 'codex' } } });
      }
      if (url.pathname.endsWith('/git/forgetWorkingCopy')) {
        if (body.workingCopyId === 'wt-missing') includeMissingCopy = false;
        return route.fulfill({ json: { removed: true, workingCopyId: body.workingCopyId } });
      }
      return route.fulfill({ json: { status: statusFor(scenario), restored: true, undoId: 'undo-1' } });
    }
    if (url.pathname.endsWith('/working-context')) {
      const repoMainPath = '/home/ubuntu/dev/remoteCodex';
      const workingCopies = [
        {
          id: 'main',
          repositoryId: 'r',
          repositoryPath: repoMainPath,
          repositoryName: 'remoteCodex',
          path: `${repoMainPath}.worktrees/schedules-ui`,
          branch: statusFor(scenario).branch,
          head: 'abcdef0123456789',
          defaultBranch: 'main',
          managed: true,
          source: 'configured',
          lastObservedAt: null,
          exists: true,
        },
        {
          id: 'wt-main',
          repositoryId: 'r',
          repositoryPath: repoMainPath,
          repositoryName: 'remoteCodex',
          path: repoMainPath,
          branch: 'main',
          head: '1111111111111111',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T03:00:00Z',
          exists: true,
        },
        {
          id: 'wt-detached',
          repositoryId: 'r',
          repositoryPath: repoMainPath,
          repositoryName: 'remoteCodex',
          path: `${repoMainPath}.worktrees/audit-wt`,
          branch: null,
          head: '9876543210abcdef',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T04:00:00Z',
          exists: true,
        },
        ...(includeMissingCopy ? [{
          id: 'wt-missing',
          repositoryId: 'r',
          repositoryPath: repoMainPath,
          repositoryName: 'remoteCodex',
          path: '/tmp/audit-thread-ui',
          branch: null,
          head: null,
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T01:00:00Z',
          exists: false,
        }] : []),
        {
          id: 'ext-t3',
          repositoryId: 'repo-t3',
          repositoryPath: `${repoMainPath}/.scratch/t3code`,
          repositoryName: 't3code',
          path: `${repoMainPath}/.scratch/t3code`,
          branch: 'main',
          head: '2222222222222222',
          defaultBranch: 'main',
          managed: false,
          source: 'observed',
          lastObservedAt: '2026-11-30T02:00:00Z',
          exists: true,
        },
      ];
      return route.fulfill({
        json: {
          primaryWorkingCopyId: 'main',
          configuredCwd: `${repoMainPath}.worktrees/schedules-ui`,
          observations: [],
          workingCopies,
        },
      });
    }
    if (url.pathname.endsWith('/git/status')) {
      const wcId = url.searchParams.get('workingCopyId') ?? 'main';
      if (wcId === 'ext-t3') {
        return route.fulfill({
          json: {
            workingCopyId: 'ext-t3',
            branch: 'main',
            head: '2222222222222222',
            upstream: 'origin/main',
            ahead: 0,
            behind: 0,
            stashCount: 0,
            conflicted: [],
            files: [{ path: 'README.md', indexStatus: ' ', worktreeStatus: 'M' }],
            truncated: false,
          },
        });
      }
      if (wcId === 'wt-detached') {
        return route.fulfill({
          json: {
            workingCopyId: 'wt-detached',
            branch: null,
            head: '9876543210abcdef',
            upstream: null,
            ahead: 0,
            behind: 0,
            stashCount: 0,
            conflicted: [],
            files: [],
            truncated: false,
          },
        });
      }
      return route.fulfill({ json: { ...statusFor(scenario), workingCopyId: wcId } });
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
    if (!localStorage.getItem('remote-codex.locale')) localStorage.setItem('remote-codex.locale', 'en');
    if (!localStorage.getItem('pockymoe-theme-preset')) localStorage.setItem('pockymoe-theme-preset', 'classic');
    if (!localStorage.getItem('remote-codex-theme-mode')) localStorage.setItem('remote-codex-theme-mode', 'light');
    if (!localStorage.getItem('pockymoe.workbench.inspector')) localStorage.setItem('pockymoe.workbench.inspector', 'git');
    if (!localStorage.getItem('pockymoe.phoneDock')) localStorage.setItem('pockymoe.phoneDock', 'off');
    const tourKey = `pockymoe.onboarding.v1:${JSON.stringify([window.location.origin, 'local:owner'])}`;
    if (!localStorage.getItem(tourKey)) {
      localStorage.setItem(tourKey, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    }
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

  // 1. Dirty state: grouped Staged + Changes list (rename + modified + binary), header stays remote Sync ↓1 ↑2 (G1-10, G1-12), CommitBox is the sole commit control.
  await expect(files.getByText('Staged Changes')).toBeVisible();
  await expect(files.getByText('Changes', { exact: true })).toBeVisible();
  await expect(files.getByRole('button', { name: 'View diff for src/parser.rs' })).toBeVisible();
  await expect(files.getByRole('button', { name: 'View diff for assets/icon.png' })).toContainText('Binary');
  await expect(dock.getByRole('button', { name: 'Sync ↓1 ↑2', exact: true })).toBeVisible();
  await expect(dock.getByRole('button', { name: 'Commit…', exact: true })).toHaveCount(0);
  await expect(dock.getByText('+    new();', { exact: false })).toBeVisible();

  // Syntax highlighting present in diffs (Shiki tokens with color styles across languages, preserving add/del lines).
  await expect(dock.locator('pre[data-highlighted="true"]').first()).toBeVisible();
  const coloredTokenCount = await dock.locator('.thread-git-tok').evaluateAll(
    nodes => nodes.filter(node => Boolean((node as HTMLElement).style.color)).length,
  );
  expect(coloredTokenCount).toBeGreaterThan(5);

  // Self-explanatory commit box: scope text, placeholder, visible empty reason, resolved ✨ tooltip, post-gen attribution + Change link.
  await expect(dock.getByRole('button', { name: /^Changes scope:/ })).toContainText('Uncommitted changes (working directory)');
  await expect(dock.getByPlaceholder('Commit message — describe these changes; leave blank to generate with ✨')).toBeVisible();
  await expect(dock.getByText('Write a commit message first')).toBeVisible();
  await expect(dock.getByRole('button', { name: 'Generate commit message with Codex' })).toBeVisible();

  // No horizontal page scroll even with a very long line (wrap is default ON on narrow dock).
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(1);

  // G2-06 geometry check (unified): 5-digit line numbers (12,000-line file) never overlap adjacent column or sign.
  const unstagedReview = dock.getByTestId('git-all-unstaged-section').locator('.thread-git-review');
  const measure12kLines = () => unstagedReview.evaluate(el => {
    const section = el.querySelector<HTMLElement>('section[data-patch-file="src/panel.ts"]');
    const pre = section?.querySelector<HTMLElement>('pre');
    if (!section || !pre) return null;
    const textRect = (node: Element | null) => {
      if (!node || !node.firstChild) return null;
      const range = document.createRange();
      range.selectNodeContents(node.firstChild);
      return range.getBoundingClientRect().toJSON();
    };
    const ctxRow = Array.from(section.querySelectorAll<HTMLElement>('.thread-git-row[data-row-kind="ctx"]'))
      .find(row => row.querySelector('.thread-git-line-num[data-col="old"]')?.textContent === '12000');
    const delRow = Array.from(section.querySelectorAll<HTMLElement>('.thread-git-row[data-row-kind="del"]'))
      .find(row => row.querySelector('.thread-git-line-num[data-col="old"]')?.textContent === '12001');
    const addRow = Array.from(section.querySelectorAll<HTMLElement>('.thread-git-row[data-row-kind="add"]'))
      .find(row => row.querySelector('.thread-git-line-num[data-col="new"]')?.textContent === '12001');
    if (!ctxRow || !delRow || !addRow) return null;
    const ctxOld = ctxRow.querySelector<HTMLElement>('.thread-git-line-num[data-col="old"]');
    const ctxNew = ctxRow.querySelector<HTMLElement>('.thread-git-line-num[data-col="new"]');
    const ctxSign = ctxRow.querySelector<HTMLElement>('.thread-git-line-sign');
    const delNum = delRow.querySelector<HTMLElement>('.thread-git-line-num[data-col="old"]');
    const delSign = delRow.querySelector<HTMLElement>('.thread-git-line-sign');
    const addNum = addRow.querySelector<HTMLElement>('.thread-git-line-num[data-col="new"]');
    const addSign = addRow.querySelector<HTMLElement>('.thread-git-line-sign');
    return {
      digits: pre.dataset.lineDigits ?? '',
      ctxOldText: textRect(ctxOld),
      ctxNewText: textRect(ctxNew),
      ctxSignRect: ctxSign?.getBoundingClientRect().toJSON() ?? null,
      delNumText: textRect(delNum),
      delSignRect: delSign?.getBoundingClientRect().toJSON() ?? null,
      addNumText: textRect(addNum),
      addSignRect: addSign?.getBoundingClientRect().toJSON() ?? null,
    };
  });
  const unified12k = await measure12kLines();
  expect(unified12k).not.toBeNull();
  expect(unified12k!.digits).toBe('5');
  expect(unified12k!.ctxOldText!.x + unified12k!.ctxOldText!.width).toBeLessThanOrEqual(unified12k!.ctxNewText!.x - 1);
  expect(unified12k!.ctxNewText!.x + unified12k!.ctxNewText!.width).toBeLessThanOrEqual(unified12k!.ctxSignRect!.x + 0.5);
  expect(unified12k!.addNumText!.x + unified12k!.addNumText!.width).toBeLessThanOrEqual(unified12k!.addSignRect!.x + 0.5);

  // G1-03 + G2-06 geometry check (split): 480+ character lines never overlap columns and 12,000-line gutters never overlap signs.
  await dock.getByRole('button', { name: 'Toggle unified / split diff' }).click();
  const wrapBtn = dock.getByRole('button', { name: 'Wrap long lines' });
  if ((await wrapBtn.getAttribute('aria-pressed')) === 'true') {
    await wrapBtn.click();
  }
  await expect(unstagedReview).toHaveAttribute('data-split', 'true');
  await expect(unstagedReview).not.toHaveAttribute('data-wrap', 'true');
  const split12k = await measure12kLines();
  expect(split12k).not.toBeNull();
  expect(split12k!.digits).toBe('5');
  expect(split12k!.delNumText!.x + split12k!.delNumText!.width).toBeLessThanOrEqual(split12k!.delSignRect!.x + 0.5);
  expect(split12k!.addNumText!.x + split12k!.addNumText!.width).toBeLessThanOrEqual(split12k!.addSignRect!.x + 0.5);
  const splitGeom = await unstagedReview.evaluate(el => {
    const delLine = Array.from(el.querySelectorAll<HTMLElement>('.thread-git-line[data-kind="del"]'))
      .find(node => (node.dataset.text ?? '').length >= 480);
    const addLine = Array.from(el.querySelectorAll<HTMLElement>('.thread-git-line[data-kind="add"]'))
      .find(node => (node.dataset.text ?? '').length >= 480);
    if (!delLine || !addLine) return null;
    const delRow = delLine.closest<HTMLElement>('.thread-git-row')!;
    const addRow = addLine.closest<HTMLElement>('.thread-git-row')!;
    return {
      delLineRect: delLine.getBoundingClientRect().toJSON(),
      addLineRect: addLine.getBoundingClientRect().toJSON(),
      delRowRect: delRow.getBoundingClientRect().toJSON(),
      addRowRect: addRow.getBoundingClientRect().toJSON(),
      delLen: (delLine.dataset.text ?? '').length,
      addLen: (addLine.dataset.text ?? '').length,
    };
  });
  expect(splitGeom).not.toBeNull();
  expect(splitGeom!.delLen).toBeGreaterThanOrEqual(480);
  expect(splitGeom!.addLen).toBeGreaterThanOrEqual(480);
  expect(splitGeom!.delRowRect.x + splitGeom!.delRowRect.width).toBeLessThanOrEqual(splitGeom!.addRowRect.x + 1);
  expect(splitGeom!.delLineRect.x + splitGeom!.delLineRect.width).toBeLessThanOrEqual(splitGeom!.addLineRect.x + 1);
  // Restore unified + wrap for the remaining assertions
  await dock.getByRole('button', { name: 'Toggle unified / split diff' }).click();
  await wrapBtn.click();

  // Ctrl+F inside diff opens diff Find (not global thread search), and Esc returns focus inside the dock.
  const patchBox = dock.getByTestId('git-all-unstaged-section').locator('.thread-git-patch');
  await patchBox.focus();
  await page.keyboard.press('Control+f');
  const diffFindInput = dock.getByRole('textbox', { name: 'Find in diff' });
  await expect(diffFindInput).toBeVisible();
  await expect(page.locator('.workbench-search.is-open')).toHaveCount(0);
  await diffFindInput.fill('segment_with_very_long');
  await expect(dock.getByText('1 / 2')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(diffFindInput).toHaveCount(0);
  await expect(dock).toBeVisible();
  const focusAfterFindEsc = await page.evaluate(() => Boolean(document.activeElement?.closest('[data-testid="thread-git"]')));
  expect(focusAfterFindEsc).toBe(true);

  // Open BranchPicker, verify combobox semantics, visible "New branch…", badges, search and create a branch.
  await dock.getByRole('button', { name: 'Branch: feature/parser' }).click();
  const branchDialog = page.getByRole('dialog', { name: 'Switch or create branch' });
  await expect(branchDialog.getByText('current')).toBeVisible();
  await expect(branchDialog.getByText('default')).toBeVisible();
  await expect(branchDialog.getByText('remote')).toBeVisible();
  await expect(branchDialog.getByRole('button', { name: 'New branch…' })).toBeVisible();
  await branchDialog.getByRole('combobox', { name: 'Search or create branch…' }).fill('feat/clean-ui');
  await branchDialog.getByRole('option', { name: 'Create branch “feat/clean-ui”' }).click();
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/branchCreate'))).toBe(true);
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/checkout'))).toBe(true);

  // Clicking Sync ↓1 ↑2 opens the diverged strategy dialog instead of failing on ff-only (G1-02).
  await dock.getByRole('button', { name: 'Sync ↓1 ↑2', exact: true }).click();
  const divergedDialog = page.getByRole('dialog', { name: 'Branch has diverged' });
  await expect(divergedDialog.getByRole('button', { name: /Merge remote changes/ })).toBeVisible();
  await expect(divergedDialog.getByRole('button', { name: /Rebase onto remote/ })).toBeVisible();
  await expect(divergedDialog.getByRole('button', { name: /Fetch only/ })).toBeVisible();
  await divergedDialog.getByRole('button', { name: 'Cancel', exact: true }).click();

  // Generate commit message, verify attribution & Change -> Source control settings, then commit staged file.
  await dock.getByRole('button', { name: 'Generate commit message with Codex' }).click();
  await expect(dock.getByRole('textbox', { name: 'Commit message' })).toHaveValue('Refactor parser module');
  await expect(dock.getByText('Generated by Codex')).toBeVisible();
  await dock.getByRole('button', { name: 'Change', exact: true }).click();
  await expect(page.getByRole('dialog').getByText('Source control').first()).toBeVisible();
  await page.keyboard.press('Escape');
  await dock.getByRole('button', { name: 'Commit 1 file' }).click();
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/commit'))).toBe(true);

  // 2. Scope dropdown: Latest turn (no snapshot -> translated message), then Turn 1 (Restore… dialog).
  await dock.getByRole('button', { name: /^Changes scope:/ }).click();
  await page.getByRole('menuitemradio', { name: /Latest turn/ }).click();
  await expect(dock.getByText('No working-directory snapshot was recorded for this turn.')).toBeVisible();
  await expect(dock.getByText('Turn statistics unavailable')).toHaveCount(0);

  await dock.getByRole('button', { name: /^Changes scope:/ }).click();
  await page.getByRole('menuitemradio', { name: /Turn 1/ }).click();
  await dock.getByRole('button', { name: 'Restore…' }).click();
  const restoreDialog = page.getByRole('dialog', { name: 'Restore working directory' });
  await expect(restoreDialog.getByText('Restore before this turn')).toBeVisible();
  await expect(restoreDialog.getByText('Restore after this turn')).toBeVisible();
  await expect(restoreDialog.getByText('Affected files (1)')).toBeVisible();
  await restoreDialog.getByRole('button', { name: 'Cancel', exact: true }).click();

  // 3. Review quote from diff lines -> composer quote mark (G1-18).
  const addedLine = dock.locator('[data-kind="add"]').first();
  await addedLine.evaluate(node => {
    const selection = window.getSelection()!;
    const range = document.createRange();
    range.selectNodeContents(node);
    selection.removeAllRanges();
    selection.addRange(range);
  });
  await addedLine.dispatchEvent('mouseup');
  await dock.getByRole('button', { name: 'Quote in thread', exact: true }).click();
  await page.getByRole('textbox', { name: 'Comment', exact: true }).fill('Review this change');
  await page.getByRole('button', { name: 'Add to message', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(dock.getByTestId('git-quote-notice')).toContainText('Added to message');
  await page.getByTestId('workbench-close-inspector').click();
  await expect(page.locator('.composer-quote-mark')).toBeVisible();
  await expect(page.locator('.composer-quote-mark')).toContainText('main.rs:');

  // Reopen Git inspector to test History commit graph: worktree-led horizontal strip with
  // comparison base pill, real thread attribution / No thread, row ⋯ menu, wheel horizontal
  // scroll, stacked ref badges, commit open/back, phone sheet, uncommitted jump, and 404 fallback.
  await page.getByRole('button', { name: /^(Thread panel|Git)/ }).first().click();
  await expect(dock).toBeVisible();
  await dock.getByRole('button', { name: 'History', exact: true }).click();
  const graph = dock.getByTestId('git-graph');
  await expect(graph).toBeVisible();
  const wtOverview = graph.getByRole('region', { name: 'Working directories (worktrees)' });
  await expect(wtOverview.getByText('Working directories (worktrees) · 3')).toBeVisible();
  await expect(wtOverview.getByRole('button', { name: /Base branch main/ })).toBeVisible();
  // The cards (the list also holds the "Other working directories" toggle).
  const wtCards = wtOverview.locator('[role=listitem][data-worktree]');
  await expect(wtCards).toHaveCount(3);
  await expect(wtCards.nth(0)).toHaveAttribute('data-branch', 'feature/parser');
  await expect(wtCards.nth(0).getByText('This thread’s directory')).toBeVisible();
  // The thread's own card names only other threads; this one is alone there.
  await expect(wtCards.nth(0).getByText('No other thread works here')).toBeVisible();
  await expect(wtOverview.getByRole('button', { name: 'Other working directories · 2' })).toHaveAttribute('aria-expanded', 'true');
  await expect(wtOverview.getByText('Delegate polish')).toBeVisible();
  await expect(wtOverview.getByText('No thread works here').first()).toBeVisible();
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

  // Phone viewport: History graph collapses the worktree strip behind a "Working directories (N)" bottom sheet.
  await page.setViewportSize({ width: 390, height: 844 });
  const wtBtn = graph.getByRole('button', { name: /^Working directories \(\d+\)$/ });
  await expect(wtBtn).toBeVisible();
  await wtBtn.click();
  const phoneSheet = page.getByRole('dialog', { name: 'Working directories (worktrees) · 3' });
  await expect(phoneSheet).toBeVisible();
  await expect(phoneSheet.getByRole('button', { name: /Base branch main/ })).toBeVisible();
  await expect(phoneSheet.locator('[role=listitem][data-worktree]')).toHaveCount(3);
  await phoneSheet.getByRole('button', { name: 'Close working directory list' }).click();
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

  // Check action menu lists every named action (including pull modes and stash list).
  await dock.getByRole('button', { name: 'More Git actions' }).click();
  const actionMenu = page.getByRole('menu', { name: 'More Git actions' });
  for (const label of [
    'Fetch',
    'Pull (fast-forward)',
    'Pull (merge)',
    'Pull (rebase)',
    'Push',
    'Stash changes',
    'Stashes (0)…',
    'New branch…',
  ]) {
    await expect(actionMenu.getByRole('menuitem', { name: label, exact: true })).toBeVisible();
  }
  await page.keyboard.press('Escape');

  // 4. PR view: state filter + persistence, All PRs stays in dock + explicit Open in new page,
  // tidied detail (Merge split, ⋯ menu, body preview + Edit, tabs), and long detail scrolls to its last control.
  await dock.getByRole('button', { name: 'PR', exact: true }).click();
  await expect(dock.getByRole('link', { name: 'Open in new page' })).toHaveAttribute('href', '/pull-requests');

  // State filter defaults to Open, switches to Merged, persists per browser, sends state to host API, and shows count.
  await dock.getByRole('combobox', { name: 'State filter' }).click();
  await page.getByRole('option', { name: 'Merged' }).click();
  expect(await page.evaluate(() => localStorage.getItem('pockymoe.pr.listState'))).toBe('merged');
  await dock.getByRole('button', { name: 'Browse', exact: true }).click();
  await expect(dock.getByText('Merged · 2 PRs')).toBeVisible();
  expect(prActions.some(entry => entry.action === 'list' && entry.body.state === 'merged')).toBe(true);

  // Clicking "All PRs" stays inside the dock (URL stays on /threads/:id) and shows explicit "Open in new page".
  await dock.getByRole('button', { name: 'All PRs' }).click();
  const dockAll = dock.getByTestId('pr-dock-all');
  await expect(dockAll).toBeVisible();
  expect(page.url()).toContain(`/threads/${id}`);
  await expect(dockAll.getByRole('link', { name: 'Open in new page' })).toHaveAttribute('href', '/pull-requests');
  await expect(dockAll.getByText('Open · 1 PR')).toBeVisible();
  await expect(dockAll.locator('.pr-pills-strip.git-hscroll')).toBeVisible();
  await dockAll.getByRole('button', { name: 'Back' }).click();

  // Open a long PR detail at a compact viewport height -> enters the single unified PullRequestReview directly.
  await page.setViewportSize({ width: 1280, height: 720 });
  await dock.getByRole('button', { name: /#218.*Git panel highlighting/ }).click();
  const review = dock.getByTestId('pr-review');
  await expect(review.getByRole('heading', { name: /Git panel highlighting/ })).toBeVisible();
  await expect(dock.getByTestId('pr-detail-card')).toHaveCount(0);
  await expect(review.getByRole('button', { name: /^Merge$/ })).toBeVisible();
  await expect(review.getByRole('button', { name: /^Review/ })).toBeVisible();
  // All five review tabs keep their text labels visible even at narrow dock width.
  for (const label of ['Conversation', 'Code', 'Commits', 'Checks', 'Guide']) {
    const tabBtn = review.getByRole('tab', { name: new RegExp(label) });
    await expect(tabBtn.locator('.pr-tab-label')).toBeVisible();
  }

  // Switch to Checks tab and back to Conversation.
  await review.getByRole('tab', { name: /Checks/ }).click();
  await expect(review.getByText('vitest + cargo test')).toBeVisible();
  await review.getByRole('tab', { name: /Conversation/ }).click();

  // Verify the single scroll container (.pr-tab-panel) overflows and scrolls down to the final Comment submit button.
  const scrollContainer = review.locator('.pr-tab-panel');
  const scrollMetrics = await scrollContainer.evaluate(el => ({
    scrollHeight: el.scrollHeight,
    clientHeight: el.clientHeight,
  }));
  expect(scrollMetrics.scrollHeight).toBeGreaterThan(scrollMetrics.clientHeight);
  const lastSubmit = review.getByRole('button', { name: 'Comment', exact: true });
  await lastSubmit.scrollIntoViewIfNeeded();
  const reached = await Promise.all([scrollContainer.boundingBox(), lastSubmit.boundingBox()]);
  expect(reached[0]).toBeTruthy();
  expect(reached[1]).toBeTruthy();
  expect(reached[1]!.y + reached[1]!.height).toBeLessThanOrEqual(reached[0]!.y + reached[0]!.height + 2);
  await review.getByRole('textbox', { name: 'Comment' }).fill('Reached bottom control cleanly');
  await lastSubmit.click();
  await expect.poll(() => prActions.some(entry => entry.action === 'comment' && entry.body.body === 'Reached bottom control cleanly')).toBe(true);

  // On a phone, opening a PR collapses the outer Git header to a one-line back bar.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(dock.locator('.thread-git-where')).toBeHidden();
  await expect(dock.locator('.thread-git-action-line')).toBeHidden();
  await expect(dock.locator('.thread-git-nav-bar')).toBeHidden();
  const phoneBar = dock.getByTestId('pr-phone-bar');
  await expect(phoneBar).toBeVisible();
  expect((await phoneBar.boundingBox())!.height).toBeLessThanOrEqual(48);
  await phoneBar.getByRole('button', { name: 'Back to PRs' }).click();
  await expect(dock.locator('.thread-git-where')).toBeVisible();
  await page.setViewportSize({ width: 1280, height: 720 });

  // 4b. Repository & Working directory menus: verify separated menus, badges, missing remove, and no endless spinner on switch (including PR view).
  scenario = 'dirty';
  await dock.getByRole('button', { name: 'Refresh Git status' }).click();
  await expect(dock.getByRole('button', { name: 'Refresh Git status' })).toBeEnabled();
  await dock.getByTestId('git-working-dir-trigger').click();
  const dirMenu = page.getByRole('menu', { name: 'Switch working directory' });
  await expect(dirMenu.getByText('This thread’s directory')).toBeVisible();
  await expect(dirMenu.getByText('Default branch')).toBeVisible();
  await expect(dirMenu.getByText('Detached HEAD 9876543')).toBeVisible();
  await expect(dirMenu.getByText('Directory missing')).toBeVisible();
  await expect(dirMenu.getByText('t3code')).toHaveCount(0);
  await dirMenu.getByRole('menuitem', { name: /Remove missing directory entry/ }).click();
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/forgetWorkingCopy'))).toBe(true);
  await expect(dirMenu.getByText('Directory missing')).toHaveCount(0);
  await page.keyboard.press('Escape');

  // Switch repository while on PR tab -> must not spin forever, and switching back works cleanly.
  await dock.getByTestId('git-repo-trigger').click();
  const repoMenu = page.getByRole('menu', { name: 'Switch repository' });
  await expect(repoMenu.getByText('Workspace')).toBeVisible();
  await expect(repoMenu.getByText('Also touched by this thread')).toBeVisible();
  await repoMenu.getByRole('menuitemradio', { name: /t3code/ }).click();
  await expect(dock.getByTestId('git-repo-trigger')).toContainText('t3code');
  await expect(dock.getByRole('button', { name: 'Refresh Git status' })).toBeEnabled();
  await expect(dock.getByRole('button', { name: 'Refresh Git status' }).locator('.request-spin')).toHaveCount(0);

  // Switch back to remoteCodex before visual sweep (and re-enable missing copy for menu screenshots).
  includeMissingCopy = true;
  await dock.getByTestId('git-repo-trigger').click();
  await page.getByRole('menu', { name: 'Switch repository' }).getByRole('menuitemradio', { name: /^remoteCodex/ }).click();
  await dock.getByRole('button', { name: /改动|Changes/ }).first().click();

  // 5. Visual sweep across themes, modes, 560px/900px docks, and phone (Changes diffs + menus + PR view).
  scenario = 'dirty';
  const captureFullMatrix = process.env.E2E_GIT_FULL_SHOTS === '1';
  const themes = ['classic', 'plum-pocket', 'terminal'] as const;
  const modes = ['light', 'dark'] as const;
  for (const theme of themes) {
    for (const mode of modes) {
      await page.evaluate(({ theme, mode, locale }) => {
        localStorage.setItem('remote-codex.locale', locale);
        localStorage.setItem('pockymoe-theme-preset', theme);
        localStorage.setItem('remote-codex-theme-mode', mode);
        localStorage.setItem('remote-codex.explorer-width', '560');
      }, { theme, mode, locale: captureFullMatrix ? 'zh-CN' : 'en' });
      await page.reload();
      await expect.poll(() => page.evaluate(() => ({
        preset: document.documentElement.getAttribute('data-theme-preset') ?? 'classic',
        effective: document.documentElement.getAttribute('data-theme-effective'),
      }))).toEqual({ preset: theme, effective: mode });
      const dismiss = page.getByRole('button', { name: /Later|稍后/ });
      if (await dismiss.isVisible().catch(() => false)) await dismiss.click();

      const targets = captureFullMatrix
        ? [
          { width: 1440, height: 900, dockWidth: 560, tag: 'dock560' },
          { width: 1600, height: 1080, dockWidth: 900, tag: 'dock900' },
          { width: 390, height: 844, dockWidth: 560, tag: 'phone' },
        ]
        : [
          { width: 1440, height: 1000, dockWidth: 560, tag: 'desktop' },
          { width: 390, height: 844, dockWidth: 560, tag: 'phone' },
        ];

      for (const vp of targets) {
        await page.setViewportSize({ width: vp.width, height: vp.height });
        if (captureFullMatrix && vp.dockWidth !== 560) {
          await page.evaluate(w => localStorage.setItem('remote-codex.explorer-width', String(w)), vp.dockWidth);
          await page.reload();
          await expect.poll(() => page.evaluate(() => ({
            preset: document.documentElement.getAttribute('data-theme-preset') ?? 'classic',
            effective: document.documentElement.getAttribute('data-theme-effective'),
          }))).toEqual({ preset: theme, effective: mode });
          const dismiss2 = page.getByRole('button', { name: /Later|稍后/ });
          if (await dismiss2.isVisible().catch(() => false)) await dismiss2.click();
        }
        if (vp.width >= 640) {
          await expect(dock.locator('pre[data-highlighted="true"]').first()).toBeVisible({ timeout: 8000 });
        } else {
          await expect(dock.getByRole('complementary', { name: /改动的文件|Changed files/ })).toBeVisible({ timeout: 8000 });
        }
        const pageOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
        expect(pageOverflow).toBeLessThanOrEqual(1);
        await page.screenshot({ path: `${shots}/changes-${theme}-${mode}-${vp.tag}.png` });

        if (captureFullMatrix && vp.tag === 'dock560') {
          await dock.getByTestId('git-working-dir-trigger').click();
          await expect(page.getByRole('menu', { name: /切换工作目录|Switch working directory/ })).toBeVisible();
          await page.screenshot({ path: `${shots}/menu-dir-${theme}-${mode}.png` });
          await page.keyboard.press('Escape');

          await dock.getByTestId('git-repo-trigger').click();
          await expect(page.getByRole('menu', { name: /切换仓库|Switch repository/ })).toBeVisible();
          await page.screenshot({ path: `${shots}/menu-repo-${theme}-${mode}.png` });
          await page.keyboard.press('Escape');
        }

        if (captureFullMatrix) {
          await dock.getByRole('button', { name: 'PR', exact: true }).click();
          await dock.getByRole('button', { name: /#218.*Git panel highlighting/ }).click();
          await expect(dock.getByTestId('pr-review')).toBeVisible();
          const prOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
          expect(prOverflow).toBeLessThanOrEqual(1);
          await page.screenshot({ path: `${shots}/pr-${theme}-${mode}-${vp.tag}.png` });
          // Return to Changes before next viewport
          if (vp.width < 640) {
            await dock.getByTestId('pr-phone-bar').getByRole('button').first().click();
          }
          await dock.getByRole('button', { name: /改动|Changes/ }).first().click();
        }
      }
    }
  }
});

test('Git Round 2: conflicts, staged+unstaged all-changes, offline, errors, and 2-row phone header across themes', async ({ page, request }) => {
  const root = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', `git-r2-${randomUUID()}`);
  await mkdir(root, { recursive: true });
  await mkdir(shots, { recursive: true });

  const workspace = await (await request.post(`${base}/api/workspaces`, { data: { absPath: root, label: 'Git Round 2' } })).json();
  const started = await (await request.post(`${base}/api/threads/start`, {
    data: { workspaceId: workspace.id, provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo' },
  })).json();
  const id = started.thread?.id ?? started.id;

  const conflictPatch = [
    'diff --cc docs/guide.md',
    'index 1111111,2222222..0000000',
    '--- a/docs/guide.md',
    '+++ b/docs/guide.md',
    '@@@ -1,3 -1,3 +1,7 @@@',
    '  # Guide',
    '++<<<<<<< HEAD',
    '+ keep current behavior in HEAD',
    '++=======',
    ' +apply incoming behavior from feature branch',
    '++>>>>>>> feat/incoming',
    '  footer',
    '',
  ].join('\n');

  let modeState: 'allChanges' | 'conflicts' | 'offline' | 'afterCommitNoUpstream' = 'allChanges';
  let pushShouldFail = false;
  const writes: { path: string; body: Record<string, unknown> }[] = [];

  await page.route(/\/api\/source-control\//, async route => {
    const url = new URL(route.request().url());
    if (url.pathname.endsWith('/source-control/settings')) {
      return route.fulfill({
        json: {
          hosts: [],
          writingInstructions: '',
          generation: { source: 'auto', resolved: { kind: 'codex' } },
        },
      });
    }
    return route.fulfill({ json: {} });
  });

  await page.route(/\/api\/threads\/[^/]+\/(working-context|git\/|checkpoints)/, async route => {
    const url = new URL(route.request().url());
    if (modeState === 'offline') {
      return route.fulfill({ status: 503, json: { code: 'service_unavailable', message: 'Device is offline' } });
    }
    if (route.request().method() === 'POST') {
      const body = (route.request().postDataJSON?.() ?? {}) as Record<string, unknown>;
      writes.push({ path: url.pathname, body });
      if (url.pathname.endsWith('/git/abort')) {
        modeState = 'allChanges';
        return route.fulfill({
          json: {
            status: {
              workingCopyId: 'main',
              branch: 'agent/git-r2-state',
              head: 'abcdef0123456789',
              upstream: 'origin/agent/git-r2-state',
              ahead: 0,
              behind: 0,
              operation: null,
              conflicted: [],
              files: [],
              truncated: false,
            },
          },
        });
      }
      if (url.pathname.endsWith('/git/push') && pushShouldFail) {
        return route.fulfill({
          status: 400,
          json: {
            code: 'bad_request',
            message: 'Git operation failed: To git@github.com:org/repo.git\n ! [rejected] agent/git-r2-state -> agent/git-r2-state (non-fast-forward)',
          },
        });
      }
      if (url.pathname.endsWith('/git/commit')) {
        modeState = 'afterCommitNoUpstream';
        return route.fulfill({
          json: {
            status: {
              workingCopyId: 'main',
              branch: 'agent/git-r2-state',
              head: 'feedface12345678',
              upstream: null,
              ahead: 0,
              behind: 0,
              operation: null,
              conflicted: [],
              files: [],
              truncated: false,
            },
          },
        });
      }
      return route.fulfill({ json: { ok: true } });
    }
    if (url.pathname.endsWith('/working-context')) {
      return route.fulfill({
        json: {
          primaryWorkingCopyId: 'main',
          configuredCwd: '/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui',
          observations: [],
          workingCopies: [
            {
              id: 'main',
              repositoryId: 'repo-main',
              repositoryPath: '/home/ubuntu/dev/remoteCodex',
              repositoryName: 'remoteCodex',
              path: '/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui',
              branch: 'agent/git-r2-state',
              head: modeState === 'afterCommitNoUpstream' ? 'feedface12345678' : 'abcdef0123456789',
              defaultBranch: 'main',
              managed: true,
              source: 'configured',
              lastObservedAt: null,
              exists: true,
            },
            {
              id: 'wt-main',
              repositoryId: 'repo-main',
              repositoryPath: '/home/ubuntu/dev/remoteCodex',
              repositoryName: 'remoteCodex',
              path: '/home/ubuntu/dev/remoteCodex',
              branch: 'main',
              head: '1111111111111111',
              defaultBranch: 'main',
              managed: false,
              source: 'observed',
              lastObservedAt: '2026-11-30T03:00:00Z',
              exists: true,
            },
            {
              id: 'ext-ui',
              repositoryId: 'repo-ui',
              repositoryPath: '/home/ubuntu/dev/pockymoe-thread-ui',
              repositoryName: 'thread-ui',
              path: '/home/ubuntu/dev/pockymoe-thread-ui',
              branch: 'main',
              head: '2222222222222222',
              defaultBranch: 'main',
              managed: false,
              source: 'observed',
              lastObservedAt: '2026-11-30T02:00:00Z',
              exists: true,
            },
          ],
        },
      });
    }
    if (url.pathname.endsWith('/checkpoints')) {
      return route.fulfill({ json: { turns: [] } });
    }
    if (url.pathname.endsWith('/git/status')) {
      if (modeState === 'conflicts') {
        return route.fulfill({
          json: {
            workingCopyId: 'main',
            branch: 'agent/git-r2-state',
            head: 'abcdef0123456789',
            upstream: 'origin/agent/git-r2-state',
            ahead: 0,
            behind: 0,
            operation: 'merge',
            conflicted: ['docs/guide.md'],
            files: [
              { path: 'docs/guide.md', indexStatus: 'U', worktreeStatus: 'U' },
              { path: 'src/main.rs', indexStatus: ' ', worktreeStatus: 'M' },
            ],
            truncated: false,
          },
        });
      }
      if (modeState === 'afterCommitNoUpstream') {
        return route.fulfill({
          json: {
            workingCopyId: 'main',
            branch: 'agent/git-r2-state',
            head: 'feedface12345678',
            upstream: null,
            ahead: 0,
            behind: 0,
            operation: null,
            conflicted: [],
            files: [],
            truncated: false,
          },
        });
      }
      return route.fulfill({
        json: {
          workingCopyId: 'main',
          branch: 'agent/git-r2-state',
          head: 'abcdef0123456789',
          upstream: 'origin/agent/git-r2-state',
          ahead: 1,
          behind: 0,
          operation: null,
          conflicted: [],
          files: [
            { path: 'src/parser.rs', originalPath: 'src/old_parser.rs', indexStatus: 'R', worktreeStatus: ' ' },
            { path: 'src/main.rs', indexStatus: ' ', worktreeStatus: 'M' },
          ],
          truncated: false,
        },
      });
    }
    if (url.pathname.endsWith('/git/diff')) {
      const area = url.searchParams.get('area');
      const filePath = url.searchParams.get('path');
      if (modeState === 'conflicts') {
        if (filePath === 'docs/guide.md') {
          return route.fulfill({ json: { workingCopyId: 'main', area: 'worktree', patch: conflictPatch, truncated: false } });
        }
        return route.fulfill({
          json: {
            workingCopyId: 'main',
            area: 'worktree',
            patch: `${conflictPatch}\ndiff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old();\n+new();\n`,
            truncated: false,
          },
        });
      }
      if (area === 'index') {
        return route.fulfill({ json: { workingCopyId: 'main', area: 'index', patch: indexPatch, truncated: false } });
      }
      return route.fulfill({
        json: {
          workingCopyId: 'main',
          area: 'worktree',
          patch: 'diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,3 +1,4 @@\n fn main() {\n-    old();\n+    new();\n+    extra();\n }\n',
          truncated: false,
        },
      });
    }
    return route.fulfill({ json: {} });
  });

  await page.setViewportSize({ width: 1440, height: 960 });
  await page.addInitScript(() => {
    if (!localStorage.getItem('remote-codex.locale')) localStorage.setItem('remote-codex.locale', 'zh-CN');
    if (!localStorage.getItem('pockymoe-theme-preset')) localStorage.setItem('pockymoe-theme-preset', 'classic');
    if (!localStorage.getItem('remote-codex-theme-mode')) localStorage.setItem('remote-codex-theme-mode', 'light');
    if (!localStorage.getItem('pockymoe.workbench.inspector')) localStorage.setItem('pockymoe.workbench.inspector', 'git');
    if (!localStorage.getItem('pockymoe.phoneDock')) localStorage.setItem('pockymoe.phoneDock', 'off');
    if (!localStorage.getItem('remote-codex.explorer-width')) localStorage.setItem('remote-codex.explorer-width', '560');
    const tourKey = `pockymoe.onboarding.v1:${JSON.stringify([window.location.origin, 'local:owner'])}`;
    if (!localStorage.getItem(tourKey)) {
      localStorage.setItem(tourKey, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    }
  });
  await page.addLocatorHandler(page.locator('.pm-tour-welcome'), async () => {
    await page.locator('.pm-tour-welcome').getByRole('button', { name: /^(Later|稍后)$/ }).click();
  });
  await page.goto(`/threads/${id}`);

  const dock = page.getByTestId('thread-git');

  // 1. G1-04: All changes shows BOTH staged and unstaged sections simultaneously.
  await expect(dock.getByTestId('git-all-staged-section')).toBeVisible();
  await expect(dock.getByTestId('git-all-unstaged-section')).toBeVisible();
  await expect(dock.getByTestId('git-all-staged-section')).toContainText('已暂存的改动（1 个文件）');
  await expect(dock.getByTestId('git-all-unstaged-section')).toContainText('未暂存改动（1 个文件）');
  // Healthy state has zero notice banners (0 px slot).
  await expect(dock.locator('.git-notice')).toHaveCount(0);
  await page.screenshot({ path: `${shots}/r2-all-changes-classic-light.png` });

  // 2. G1-21: Details drawer shows truthful owner wording & HEAD copy.
  await dock.getByRole('button', { name: '工作目录详情' }).click();
  await expect(dock.locator('.thread-git-details')).toContainText('都会作用于所选工作目录');
  await expect(dock.locator('.thread-git-details')).toContainText('当前提交');
  await dock.getByRole('button', { name: '工作目录详情' }).click();

  // 3. G1-13: Failed push renders plain-language GitNotice with collapsible Details.
  pushShouldFail = true;
  await dock.getByRole('button', { name: '更多 Git 操作' }).click();
  await page.getByRole('menuitem', { name: /推送/ }).click();
  const errNotice = dock.getByTestId('git-notice-error');
  await expect(errNotice).toBeVisible();
  await expect(errNotice).toContainText('推送被远程拒绝');
  await expect(errNotice.getByText(/non-fast-forward/)).toHaveCount(0);
  await errNotice.getByRole('button', { name: '查看详情' }).click();
  await expect(errNotice.getByText(/non-fast-forward/)).toBeVisible();
  await page.screenshot({ path: `${shots}/r2-error-details-classic-light.png` });
  await errNotice.getByRole('button', { name: '关闭提示' }).click();
  await expect(errNotice).toHaveCount(0);
  pushShouldFail = false;

  // 4. G1-15: Commit updates HEAD & shows Publish branch immediately while Committed sits beside it.
  await dock.getByRole('textbox', { name: '提交说明' }).fill('Finish round 2 state fixes');
  await dock.getByRole('button', { name: '提交 1 个文件' }).click();
  await expect(dock.getByText('feedfac')).toBeVisible();
  await expect(dock.getByRole('button', { name: '发布分支' })).toBeEnabled();
  await expect(dock.getByTestId('git-action-feedback')).toContainText('已提交');

  // 5. G1-01: Merge conflicts group, notice, ConflictDiffView, and Abort merge confirmation.
  modeState = 'conflicts';
  await dock.getByRole('button', { name: '刷新 Git 状态' }).click();
  const conflictNotice = dock.getByTestId('git-notice-conflicts');
  await expect(conflictNotice).toBeVisible();
  await expect(conflictNotice).toContainText('合并冲突 · 1 个文件未解决');
  await expect(dock.getByTestId('git-conflict-group')).toBeVisible();
  await expect(dock.getByTestId('git-conflict-diff')).toBeVisible();
  await expect(dock.getByTestId('git-conflict-diff')).toContainText('当前改动 (HEAD)');
  await expect(dock.getByTestId('git-conflict-diff')).toContainText('传入改动 (feat/incoming)');
  await expect(dock.getByTestId('git-conflict-diff').locator('[data-kind="add"]')).toHaveCount(0);
  await expect(dock.getByRole('button', { name: /^提交/ }).first()).toBeDisabled();

  // Multi-theme & light/dark visual sweep of conflicts (desktop 560px) + 2-row phone header (390px)
  const themes = ['classic', 'plum-pocket', 'terminal'] as const;
  const modes = ['light', 'dark'] as const;
  for (const theme of themes) {
    for (const mode of modes) {
      await page.evaluate(({ theme, mode }) => {
        localStorage.setItem('pockymoe-theme-preset', theme);
        localStorage.setItem('remote-codex-theme-mode', mode);
        localStorage.setItem('remote-codex.explorer-width', '560');
      }, { theme, mode });
      await page.setViewportSize({ width: 1440, height: 960 });
      await page.reload();
      await expect.poll(() => page.evaluate(() => ({
        preset: document.documentElement.getAttribute('data-theme-preset') ?? 'classic',
        effective: document.documentElement.getAttribute('data-theme-effective'),
      }))).toEqual({ preset: theme, effective: mode });
      await expect(dock.getByTestId('git-notice-conflicts')).toBeVisible();
      await expect(dock.getByTestId('git-conflict-diff')).toBeVisible();
      const desktopOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      expect(desktopOverflow).toBeLessThanOrEqual(1);
      await page.screenshot({ path: `${shots}/r2-conflicts-${theme}-${mode}-desktop.png` });

      // G1-23: Phone 390px 2-row header geometry assertions
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(dock.getByTestId('git-repo-trigger')).toBeVisible();
      await expect(dock.getByTestId('git-working-dir-trigger')).toBeVisible();
      const headerBox = await dock.locator('.thread-git-where').boundingBox();
      const repoBox = await dock.getByTestId('git-repo-trigger').boundingBox();
      const dirBox = await dock.getByTestId('git-working-dir-trigger').boundingBox();
      const branchBox = await dock.locator('.thread-git-branch-button').boundingBox();
      expect(headerBox).toBeTruthy();
      expect(repoBox).toBeTruthy();
      expect(dirBox).toBeTruthy();
      expect(branchBox).toBeTruthy();
      // Row 1: repo and working-dir sit on the same line with readable widths
      expect(Math.abs(repoBox!.y - dirBox!.y)).toBeLessThanOrEqual(4);
      expect(repoBox!.width).toBeGreaterThanOrEqual(80);
      expect(dirBox!.width).toBeGreaterThanOrEqual(80);
      // Row 2: branch button sits below Row 1 with full readable width
      expect(branchBox!.y).toBeGreaterThan(repoBox!.y + 20);
      expect(branchBox!.width).toBeGreaterThanOrEqual(240);
      // Compact 2-row header height
      expect(headerBox!.height).toBeLessThanOrEqual(104);
      const phoneOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      expect(phoneOverflow).toBeLessThanOrEqual(1);
      await page.screenshot({ path: `${shots}/r2-conflicts-${theme}-${mode}-phone.png` });
    }
  }

  // Return to desktop classic light and test Abort merge dialog -> POST /git/abort
  await page.evaluate(() => {
    localStorage.setItem('pockymoe-theme-preset', 'classic');
    localStorage.setItem('remote-codex-theme-mode', 'light');
  });
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.reload();
  await dock.getByTestId('git-notice-conflicts').getByRole('button', { name: '中止合并' }).click();
  const abortDialog = page.getByRole('alertdialog').or(page.getByRole('dialog')).first();
  await expect(abortDialog).toBeVisible();
  await abortDialog.getByRole('button', { name: '中止合并' }).click();
  await expect.poll(() => writes.some(w => w.path.endsWith('/git/abort'))).toBe(true);
  await expect(dock.getByTestId('git-notice-conflicts')).toHaveCount(0);

  // 6. G1-09: Offline state hides disabled sync bar (G2-04), disables writes, shows notice, and recovers on Retry.
  modeState = 'offline';
  await dock.getByRole('button', { name: '刷新 Git 状态' }).click();
  const offlineNotice = dock.getByTestId('git-notice-offline');
  await expect(offlineNotice).toBeVisible();
  await expect(dock.getByRole('textbox', { name: '提交说明' })).toBeDisabled();
  await expect(dock.getByRole('button', { name: '更多 Git 操作' })).toHaveCount(0);
  await page.screenshot({ path: `${shots}/r2-offline-classic-light.png` });

  modeState = 'allChanges';
  await offlineNotice.getByRole('button', { name: '重试连接' }).click();
  await expect(dock.getByTestId('git-notice-offline')).toHaveCount(0);
  await expect(dock.getByRole('textbox', { name: '提交说明' })).toBeEnabled();
  await expect(dock.getByRole('button', { name: '更多 Git 操作' })).toBeEnabled();
});

test('Git round 3 state: header compaction geometry, details bar, conflict guard, phone triggers, zero-staged hint, and Terminal square notice buttons', async ({ page, request }) => {
  const root = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', `git-r3-${randomUUID()}`);
  await mkdir(root, { recursive: true });
  const r3Shots = path.resolve('.scratch/shots-r3-state');
  await mkdir(r3Shots, { recursive: true });
  const workspace = await (await request.post(`${base}/api/workspaces`, { data: { absPath: root, label: 'Git Round 3' } })).json();
  const started = await (await request.post(`${base}/api/threads/start`, {
    data: { workspaceId: workspace.id, provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo' },
  })).json();
  const id = started.thread?.id ?? started.id;
  const shots = r3Shots;

  type LayoutCase = 'single' | 'multi';
  type PanelMode = 'dirtyZeroStaged' | 'dirtyStagedAndUnstaged' | 'conflicts' | 'detached' | 'offline';
  let layoutCase: LayoutCase = 'single';
  let panelMode: PanelMode = 'dirtyZeroStaged';
  let stageRequests = 0;
  let commitShouldHookFail = false;

  const conflictPatch = [
    'diff --cc docs/guide.md',
    'index 1111111,2222222..0000000',
    '--- a/docs/guide.md',
    '+++ b/docs/guide.md',
    '@@@ -1,3 -1,3 +1,7 @@@',
    '  # Guide',
    '++<<<<<<< HEAD',
    '+ current line',
    '++=======',
    ' +incoming line',
    '++>>>>>>> feat/incoming',
    '  end',
  ].join('\n');

  const unstagedPatch = [
    'diff --git a/src/config.ts b/src/config.ts',
    '--- a/src/config.ts',
    '+++ b/src/config.ts',
    '@@ -1,2 +1,2 @@',
    '-export const TIMEOUT = 5000;',
    '+export const TIMEOUT = 12000;',
  ].join('\n');

  const stagedPatch = [
    'diff --git a/src/staged.ts b/src/staged.ts',
    '--- a/src/staged.ts',
    '+++ b/src/staged.ts',
    '@@ -1,1 +1,2 @@',
    ' export const ok = true;',
    '+export const ready = true;',
  ].join('\n');

  await page.route(/\/api\/automations(\?|$)/, route => route.fulfill({ json: { automations: [] } }));
  await page.route(/\/api\/(environments|environment-requests|threads\/[^/]+\/environment$)/, route => {
    const url = new URL(route.request().url());
    if (url.pathname.includes('/environment-requests')) return route.fulfill({ json: [] });
    if (url.pathname.endsWith('/environment')) return route.fulfill({ json: { environment: null, supportedHarnesses: ['codex'], limitations: [] } });
    return route.fulfill({ json: { connections: [], environments: [] } });
  });
  await page.route(/\/api\/source-control\/settings(\?|$)/, route => route.fulfill({
    json: { hosts: [], writingInstructions: '', generation: { source: 'auto', resolved: { kind: 'codex' } } },
  }));
  await page.route(/\/api\/threads\/[^/]+\/(working-context|git\/|checkpoints)/, async route => {
    const url = new URL(route.request().url());
    if (panelMode === 'offline') {
      return route.fulfill({ status: 503, json: { code: 'service_unavailable', message: 'Device is offline' } });
    }
    if (route.request().method() === 'POST') {
      if (url.pathname.endsWith('/git/stage')) {
        stageRequests += 1;
        return route.fulfill({
          json: {
            status: {
              workingCopyId: 'main',
              branch: 'feat/r3-compact',
              head: 'b788aec12345',
              upstream: 'origin/feat/r3-compact',
              ahead: 0,
              behind: 0,
              operation: 'merge',
              conflicted: [],
              files: [{ path: 'docs/guide.md', indexStatus: 'M', worktreeStatus: ' ' }],
              truncated: false,
            },
          },
        });
      }
      if (url.pathname.endsWith('/git/commit') && commitShouldHookFail) {
        return route.fulfill({
          status: 400,
          json: {
            code: 'git_failed',
            message: 'pre-commit hook failed (exit 1):\n  src/config.ts:1:1 error Unexpected console statement\nhusky - pre-commit script failed',
          },
        });
      }
      return route.fulfill({ json: { ok: true } });
    }
    if (url.pathname.endsWith('/checkpoints')) return route.fulfill({ json: { turns: [] } });
    if (url.pathname.endsWith('/working-context')) {
      const baseMain = {
        id: 'main',
        repositoryId: 'repo-acme',
        repositoryPath: '/dev/acme-app',
        repositoryName: 'acme-app',
        path: '/dev/acme-app',
        branch: panelMode === 'detached' ? null : 'feat/r3-compact',
        head: 'b788aec12345',
        defaultBranch: 'main',
        managed: false,
        source: 'configured',
        lastObservedAt: null,
        exists: true,
      };
      const workingCopies = layoutCase === 'single'
        ? [baseMain]
        : [
          baseMain,
          {
            id: 'wt-search',
            repositoryId: 'repo-acme',
            repositoryPath: '/dev/acme-app',
            repositoryName: 'acme-app',
            path: '/dev/acme-app.worktrees/wt-search',
            branch: 'feat/search',
            head: '222222222222',
            defaultBranch: 'main',
            managed: true,
            source: 'created',
            lastObservedAt: null,
            exists: true,
          },
          {
            id: 'side-tool',
            repositoryId: 'repo-side',
            repositoryPath: '/dev/side-tool',
            repositoryName: 'side-tool',
            path: '/dev/side-tool',
            branch: 'main',
            head: '333333333333',
            defaultBranch: 'main',
            managed: false,
            source: 'observed',
            lastObservedAt: null,
            exists: true,
          },
        ];
      return route.fulfill({
        json: { configuredCwd: '/dev/acme-app', primaryWorkingCopyId: 'main', workingCopies, observations: [] },
      });
    }
    if (url.pathname.endsWith('/git/status')) {
      if (panelMode === 'conflicts') {
        return route.fulfill({
          json: {
            workingCopyId: 'main',
            branch: 'feat/r3-compact',
            head: 'b788aec12345',
            upstream: 'origin/feat/r3-compact',
            ahead: 0,
            behind: 0,
            operation: 'merge',
            conflicted: ['docs/guide.md'],
            files: [
              { path: 'docs/guide.md', indexStatus: 'U', worktreeStatus: 'U' },
              { path: 'src/config.ts', indexStatus: ' ', worktreeStatus: 'M' },
            ],
            truncated: false,
          },
        });
      }
      if (panelMode === 'detached') {
        return route.fulfill({
          json: {
            workingCopyId: 'main',
            branch: null,
            head: '1e35ea299999',
            upstream: null,
            ahead: 0,
            behind: 0,
            operation: null,
            conflicted: [],
            files: [{ path: 'src/config.ts', indexStatus: ' ', worktreeStatus: 'M' }],
            truncated: false,
          },
        });
      }
      if (panelMode === 'dirtyStagedAndUnstaged') {
        return route.fulfill({
          json: {
            workingCopyId: 'main',
            branch: 'feat/r3-compact',
            head: 'b788aec12345',
            upstream: 'origin/feat/r3-compact',
            ahead: 1,
            behind: 0,
            operation: null,
            conflicted: [],
            files: [
              { path: 'src/staged.ts', indexStatus: 'M', worktreeStatus: ' ' },
              { path: 'src/config.ts', indexStatus: ' ', worktreeStatus: 'M' },
            ],
            truncated: false,
          },
        });
      }
      return route.fulfill({
        json: {
          workingCopyId: 'main',
          branch: 'feat/r3-compact',
          head: 'b788aec12345',
          upstream: 'origin/feat/r3-compact',
          ahead: 1,
          behind: 0,
          operation: null,
          conflicted: [],
          files: [{ path: 'src/config.ts', indexStatus: ' ', worktreeStatus: 'M' }],
          truncated: false,
        },
      });
    }
    if (url.pathname.endsWith('/git/diff')) {
      const area = url.searchParams.get('area');
      const filePath = url.searchParams.get('path');
      if (panelMode === 'conflicts') {
        if (filePath === 'docs/guide.md') {
          return route.fulfill({ json: { workingCopyId: 'main', area: 'worktree', patch: conflictPatch, truncated: false } });
        }
        return route.fulfill({ json: { workingCopyId: 'main', area: 'worktree', patch: `${conflictPatch}\n${unstagedPatch}`, truncated: false } });
      }
      if (area === 'index') {
        return route.fulfill({
          json: { workingCopyId: 'main', area: 'index', patch: panelMode === 'dirtyStagedAndUnstaged' ? stagedPatch : '', truncated: false },
        });
      }
      return route.fulfill({ json: { workingCopyId: 'main', area: 'worktree', patch: unstagedPatch, truncated: false } });
    }
    if (url.pathname.endsWith('/git/graph')) {
      return route.fulfill({
        json: {
          workingCopyId: 'main',
          repositoryId: 'repo-acme',
          repositoryRoot: '/dev/acme-app',
          defaultBranch: 'main',
          refsFilter: 'all',
          includeRemotes: false,
          commits: [
            { oid: 'b788aec123450000000000000000000000000000', parents: ['1111111111110000000000000000000000000000'], subject: 'feat: compact header', author: 'Dev', authoredAt: '2026-11-30T04:00:00Z' },
            { oid: '1111111111110000000000000000000000000000', parents: [], subject: 'init', author: 'Dev', authoredAt: '2026-11-29T04:00:00Z' },
          ],
          refs: [
            { name: 'feat/r3-compact', kind: 'local', oid: 'b788aec123450000000000000000000000000000', current: true, upstream: 'origin/feat/r3-compact', ahead: 1, behind: 0, aheadOfDefault: 1, behindDefault: 0, isDefault: false },
            { name: 'main', kind: 'local', oid: '1111111111110000000000000000000000000000', current: false, upstream: 'origin/main', ahead: 0, behind: 0, isDefault: true },
          ],
          workingCopies: [
            { id: 'main', path: '/dev/acme-app', branch: 'feat/r3-compact', head: 'b788aec123450000000000000000000000000000', dirty: { files: 1, additions: 1, deletions: 1 }, threads: [] },
            { id: 'wt-search', path: '/dev/acme-app.worktrees/wt-search', branch: 'feat/search', head: '1111111111110000000000000000000000000000', dirty: null, threads: [] },
          ],
          nextCursor: null,
          hasMore: false,
          truncated: false,
        },
      });
    }
    return route.fulfill({ json: {} });
  });

  await page.setViewportSize({ width: 1440, height: 960 });
  await page.addInitScript(() => {
    if (!localStorage.getItem('remote-codex.locale')) localStorage.setItem('remote-codex.locale', 'zh-CN');
    if (!localStorage.getItem('pockymoe-theme-preset')) localStorage.setItem('pockymoe-theme-preset', 'classic');
    if (!localStorage.getItem('remote-codex-theme-mode')) localStorage.setItem('remote-codex-theme-mode', 'light');
    if (!localStorage.getItem('pockymoe.workbench.inspector')) localStorage.setItem('pockymoe.workbench.inspector', 'git');
    if (!localStorage.getItem('pockymoe.phoneDock')) localStorage.setItem('pockymoe.phoneDock', 'off');
    if (!localStorage.getItem('remote-codex.explorer-width')) localStorage.setItem('remote-codex.explorer-width', '560');
    const tourKey = `pockymoe.onboarding.v1:${JSON.stringify([window.location.origin, 'local:owner'])}`;
    if (!localStorage.getItem(tourKey)) {
      localStorage.setItem(tourKey, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    }
  });
  await page.addLocatorHandler(page.locator('.pm-tour-welcome'), async () => {
    await page.locator('.pm-tour-welcome').getByRole('button', { name: /^(Later|稍后)$/ }).click();
  });

  await page.goto(`/threads/${id}`);
  const inspector = page.getByTestId('workbench-inspector');
  const dock = page.getByTestId('thread-git');

  const measureHeaderStack = async () => {
    const inspBox = (await inspector.boundingBox())!;
    const firstFileBox = (await dock.locator('.thread-git-file-item').first().boundingBox())!;
    return Math.round(firstFileBox.y - inspBox.y);
  };

  // 1. G2-04 & G2-11 & G2-13: Single repo & single dir healthy dirty state (560px dock)
  await expect(dock.locator('.thread-git-file-item').first()).toBeVisible();
  const singleDesktopH = await measureHeaderStack();
  expect(singleDesktopH).toBeLessThanOrEqual(230);

  // Merged dock header: one row, no CSS order backwards jump on Tab (G2-13)
  const dockHeader = inspector.locator('> header');
  const headerRect = (await dockHeader.boundingBox())!;
  expect(headerRect.height).toBeLessThanOrEqual(46);
  const gitSwitchBtn = dockHeader.locator('[data-dock-view="git"]');
  const closeBtn = dockHeader.getByTestId('workbench-close-inspector');
  const gitSwitchBox = (await gitSwitchBtn.boundingBox())!;
  const closeBox = (await closeBtn.boundingBox())!;
  expect(Math.abs(gitSwitchBox.y - closeBox.y)).toBeLessThanOrEqual(8);
  expect(closeBox.x).toBeGreaterThan(gitSwitchBox.x);
  // Tab through dock header controls: Git -> Environments -> Schedules -> Close stays on one row (no 44px jump)
  await gitSwitchBtn.focus();
  let prevBox = gitSwitchBox;
  for (let step = 0; step < 3; step += 1) {
    await page.keyboard.press('Tab');
    const focusedBox = await page.evaluate(() => {
      const el = document.activeElement as HTMLElement | null;
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { x: r.x, y: r.y, testid: el.dataset.testid ?? el.dataset.dockView ?? '' };
    });
    expect(focusedBox).toBeTruthy();
    expect(Math.abs(focusedBox!.y - prevBox.y)).toBeLessThanOrEqual(8);
    expect(focusedBox!.x).toBeGreaterThanOrEqual(prevBox.x);
    prevBox = { ...prevBox, x: focusedBox!.x, y: focusedBox!.y };
  }
  await expect(closeBtn).toBeFocused();

  // G2-11: zero staged -> unstaged section says included when committing all
  const unstagedSection = dock.getByTestId('git-all-unstaged-section');
  await expect(unstagedSection).toContainText('未单独暂存 · 提交时将一并包含');
  await expect(unstagedSection).not.toContainText('不含在本次提交中');

  // G2-07: Hook failure expands details with ZERO .git-notice-details-bar and CopyButton inline with 收起详情
  commitShouldHookFail = true;
  await dock.getByRole('textbox', { name: '提交说明' }).fill('Test hook output');
  await dock.getByRole('button', { name: '提交全部 1 个文件' }).click();
  const commitNotice = dock.getByTestId('git-commit-notice');
  await expect(commitNotice).toBeVisible();
  await expect(commitNotice.getByText(/Unexpected console statement/)).toBeVisible();
  await expect(commitNotice.locator('.git-notice-details-bar')).toHaveCount(0);
  const hideBtnBox = (await commitNotice.getByRole('button', { name: '收起详情' }).boundingBox())!;
  const copyDetailsBox = (await commitNotice.getByRole('button', { name: '复制详情' }).boundingBox())!;
  expect(Math.abs(hideBtnBox.y - copyDetailsBox.y)).toBeLessThanOrEqual(6);
  await page.screenshot({ path: `${shots}/r3-hook-details-classic-light-560.png` });
  await commitNotice.getByRole('button', { name: '关闭提示' }).click();
  commitShouldHookFail = false;

  // 2. G2-04 & G2-09: Phone 390px single repo & single dir healthy dirty <= 270px (1 static control + branch on 1 row)
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(dock.locator('.thread-git-file-item').first()).toBeVisible();
  const singlePhoneH = await measureHeaderStack();
  expect(singlePhoneH).toBeLessThanOrEqual(270);
  await expect(dock.getByTestId('git-repo-static')).toBeVisible();
  await expect(dock.getByTestId('git-working-dir-static')).toHaveCount(0);
  const staticRepoBox = (await dock.getByTestId('git-repo-static').boundingBox())!;
  const singleBranchBox = (await dock.locator('.thread-git-branch-button').boundingBox())!;
  expect(Math.abs(staticRepoBox.y - singleBranchBox.y)).toBeLessThanOrEqual(6);
  // Phone History worktree overview starts collapsed
  await dock.getByRole('button', { name: '历史' }).click();
  await expect(dock.getByRole('button', { name: /工作目录 \(2\)/ })).toBeVisible();
  await expect(page.locator('.git-wt-sheet')).toHaveCount(0);
  await dock.getByRole('button', { name: /^改动/ }).click();

  // 3. G2-04 & G2-09: Multi-repo & multi-dir where activeRepo.name === activeDirName ("acme-app")
  layoutCase = 'multi';
  panelMode = 'dirtyStagedAndUnstaged';
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.reload();
  await expect(dock.locator('.thread-git-file-item').first()).toBeVisible();
  const multiDesktopH = await measureHeaderStack();
  expect(multiDesktopH).toBeLessThanOrEqual(230);

  // Switch to 390px phone: <= 270px AND two triggers have DISTINCT visible text ("仓库 acme-app" vs "目录 acme-app")
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(dock.locator('.thread-git-file-item').first()).toBeVisible();
  const multiPhoneH = await measureHeaderStack();
  expect(multiPhoneH).toBeLessThanOrEqual(270);
  const repoTrigger = dock.getByTestId('git-repo-trigger');
  const dirTrigger = dock.getByTestId('git-working-dir-trigger');
  const repoVisibleText = (await repoTrigger.innerText()).replace(/\s+/g, ' ').trim();
  const dirVisibleText = (await dirTrigger.innerText()).replace(/\s+/g, ' ').trim();
  expect(repoVisibleText).not.toBe(dirVisibleText);
  expect(repoVisibleText).toContain('仓库');
  expect(dirVisibleText).toContain('目录');

  // 4. G2-08: Conflict view — single primary CTA, disabled sync bar hidden, conflict-marker guard blocks direct stage
  panelMode = 'conflicts';
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.reload();
  const conflictNotice = dock.getByTestId('git-notice-conflicts');
  await expect(conflictNotice).toBeVisible();
  await expect(dock.locator('.thread-git-action-line')).toHaveCount(0);
  const conflictDesktopH = await measureHeaderStack();
  expect(conflictDesktopH).toBeLessThanOrEqual(285);
  await expect(dock.locator('[data-action-tone="primary"]')).toHaveCount(1);
  // Click Mark as resolved while markers remain -> refusal dialog opens, Cancel does not stage, Mark anyway stages
  await dock.getByTestId('git-conflict-diff').getByRole('button', { name: '将 docs/guide.md 标记为已解决' }).click();
  const guardDialog = page.getByRole('alertdialog').or(page.getByRole('dialog')).first();
  await expect(guardDialog).toContainText('文件仍包含冲突标记');
  expect(stageRequests).toBe(0);
  await guardDialog.getByRole('button', { name: '取消' }).click();
  await expect(guardDialog).toHaveCount(0);
  expect(stageRequests).toBe(0);
  await dock.getByTestId('git-conflict-diff').getByRole('button', { name: '将 docs/guide.md 标记为已解决' }).click();
  await page.getByRole('alertdialog').or(page.getByRole('dialog')).first().getByRole('button', { name: '仍然标记' }).click();
  await expect.poll(() => stageRequests).toBe(1);

  // 5. Multi-theme sweep (Classic light, Plum Pocket light, Terminal dark) at 560px dock & 390px phone + G2-14 Terminal square corners
  const themeCases = [
    { theme: 'classic', mode: 'light' },
    { theme: 'plum-pocket', mode: 'light' },
    { theme: 'terminal', mode: 'dark' },
  ] as const;

  // Healthy multi-repo dirty sweep
  panelMode = 'dirtyStagedAndUnstaged';
  for (const { theme, mode } of themeCases) {
    await page.evaluate(({ theme, mode }) => {
      localStorage.setItem('pockymoe-theme-preset', theme);
      localStorage.setItem('remote-codex-theme-mode', mode);
      localStorage.setItem('remote-codex.explorer-width', '560');
    }, { theme, mode });
    await page.setViewportSize({ width: 1440, height: 960 });
    await page.reload();
    await expect.poll(() => page.evaluate(() => ({
      preset: document.documentElement.getAttribute('data-theme-preset') ?? 'classic',
      effective: document.documentElement.getAttribute('data-theme-effective'),
    }))).toEqual({ preset: theme, effective: mode });
    await expect(dock.locator('.thread-git-file-item').first()).toBeVisible();
    expect(await measureHeaderStack()).toBeLessThanOrEqual(230);
    await page.screenshot({ path: `${shots}/r3-dirty-${theme}-${mode}-560.png` });

    await page.setViewportSize({ width: 390, height: 844 });
    await expect(dock.locator('.thread-git-file-item').first()).toBeVisible();
    expect(await measureHeaderStack()).toBeLessThanOrEqual(270);
    await page.screenshot({ path: `${shots}/r3-dirty-${theme}-${mode}-390.png` });
  }

  // Detached HEAD & Conflicts under Terminal dark & light (G2-14 square .git-notice-btn assertion + compact notice)
  panelMode = 'detached';
  for (const mode of ['dark', 'light'] as const) {
    await page.evaluate(({ mode }) => {
      localStorage.setItem('pockymoe-theme-preset', 'terminal');
      localStorage.setItem('remote-codex-theme-mode', mode);
      localStorage.setItem('remote-codex.explorer-width', '560');
    }, { mode });
    await page.setViewportSize({ width: 1440, height: 960 });
    await page.reload();
    const detachedNotice = dock.getByTestId('git-notice-detached');
    await expect(detachedNotice).toBeVisible();
    await expect(dock.locator('.thread-git-action-line')).toHaveCount(0);
    const noticeBtn = detachedNotice.locator('.git-notice-btn').first();
    expect(await noticeBtn.evaluate(el => getComputedStyle(el).borderRadius)).toBe('0px');
    if (mode === 'dark') {
      await page.screenshot({ path: `${shots}/r3-detached-terminal-dark-560.png` });
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(detachedNotice).toBeVisible();
      await page.screenshot({ path: `${shots}/r3-detached-terminal-dark-390.png` });
    }
  }

  // Conflicts screenshot in Classic light & Terminal dark (560px + 390px)
  panelMode = 'conflicts';
  for (const { theme, mode } of themeCases) {
    await page.evaluate(({ theme, mode }) => {
      localStorage.setItem('pockymoe-theme-preset', theme);
      localStorage.setItem('remote-codex-theme-mode', mode);
      localStorage.setItem('remote-codex.explorer-width', '560');
    }, { theme, mode });
    await page.setViewportSize({ width: 1440, height: 960 });
    await page.reload();
    await expect(dock.getByTestId('git-notice-conflicts')).toBeVisible();
    if (theme === 'terminal') {
      const cardBtn = dock.getByTestId('git-conflict-diff').locator('.git-notice-btn').first();
      expect(await cardBtn.evaluate(el => getComputedStyle(el).borderRadius)).toBe('0px');
    }
    await page.screenshot({ path: `${shots}/r3-conflicts-${theme}-${mode}-560.png` });
  }
});

test('Workspace repositories: repo workspace, non-repo folder with deleted sub-repo, and untouched thread', async ({ page, request }) => {
  const wsShots = path.resolve('.scratch/shots/workspace-repos');
  await mkdir(wsShots, { recursive: true });

  const initGitRepo = async (dir: string, fileName: string, initial: string, modified: string) => {
    await mkdir(path.dirname(path.join(dir, fileName)), { recursive: true });
    const gitEnv = { ...process.env, GIT_TERMINAL_PROMPT: '0' };
    delete gitEnv.GIT_DIR;
    delete gitEnv.GIT_WORK_TREE;
    delete gitEnv.GIT_COMMON_DIR;
    delete gitEnv.GIT_INDEX_FILE;
    const run = (args: string[]) => execFileSync('git', [
      '-c', 'core.hooksPath=',
      '-c', 'commit.gpgsign=false',
      '-c', 'user.name=E2E Test',
      '-c', 'user.email=e2e@example.invalid',
      ...args,
    ], { cwd: dir, env: gitEnv, stdio: 'pipe' });
    run(['init', '-q', '-b', 'main']);
    await writeFile(path.join(dir, fileName), initial);
    run(['add', fileName]);
    run(['commit', '-qm', `init ${path.basename(dir)}`]);
    await writeFile(path.join(dir, fileName), modified);
  };

  // --- Scenario 3 (REAL Supervisor, zero Git API mocking): non-repo workspace folder, untouched thread ---
  const folderName = `reverse-${randomUUID().slice(0, 6)}`;
  const realFolder = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', folderName);
  await mkdir(realFolder, { recursive: true });
  await initGitRepo(path.join(realFolder, 'alpha'), 'README.md', '# Alpha v1\n', '# Alpha v2\n');
  await initGitRepo(path.join(realFolder, 'beta'), 'src/app.ts', 'export const v = 1;\n', 'export const v = 2;\n');
  await initGitRepo(path.join(realFolder, 'group', 'gamma'), 'notes.md', 'gamma 1\n', 'gamma 2\n');
  await initGitRepo(path.join(realFolder, 'node_modules', 'ignored-pkg'), 'index.js', '1\n', '2\n');
  await initGitRepo(path.join(realFolder, '.hidden', 'secret-repo'), 'secret.txt', 'a\n', 'b\n');

  const realWs = await (await request.post(`${base}/api/workspaces`, {
    data: { absPath: realFolder, label: folderName },
  })).json();
  const realStarted = await (await request.post(`${base}/api/threads/start`, {
    data: { workspaceId: realWs.id, provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo' },
  })).json();
  const untouchedThreadId = realStarted.thread?.id ?? realStarted.id;

  await page.addInitScript(() => {
    if (!localStorage.getItem('remote-codex.locale')) localStorage.setItem('remote-codex.locale', 'zh-CN');
    if (!localStorage.getItem('pockymoe-theme-preset')) localStorage.setItem('pockymoe-theme-preset', 'classic');
    if (!localStorage.getItem('remote-codex-theme-mode')) localStorage.setItem('remote-codex-theme-mode', 'light');
    if (!localStorage.getItem('pockymoe.workbench.inspector')) localStorage.setItem('pockymoe.workbench.inspector', 'git');
    if (!localStorage.getItem('pockymoe.phoneDock')) localStorage.setItem('pockymoe.phoneDock', 'off');
    if (!localStorage.getItem('remote-codex.explorer-width')) localStorage.setItem('remote-codex.explorer-width', '560');
    const tourKey = `pockymoe.onboarding.v1:${JSON.stringify([window.location.origin, 'local:owner'])}`;
    if (!localStorage.getItem(tourKey)) {
      localStorage.setItem(tourKey, JSON.stringify({ welcomeDismissed: true, completed: [], resume: {} }));
    }
  });
  await page.addLocatorHandler(page.locator('.pm-tour-welcome'), async () => {
    await page.locator('.pm-tour-welcome').getByRole('button', { name: /^(Later|稍后)$/ }).click();
  });

  const applyTheme = async (theme: 'classic' | 'plum-pocket' | 'terminal', mode: 'light' | 'dark') => {
    await page.evaluate(({ theme, mode }) => {
      localStorage.setItem('pockymoe-theme-preset', theme);
      localStorage.setItem('remote-codex-theme-mode', mode);
      localStorage.setItem('remote-codex.explorer-width', '560');
    }, { theme, mode });
    await page.reload();
    await expect.poll(() => page.evaluate(() => ({
      preset: document.documentElement.getAttribute('data-theme-preset') ?? 'classic',
      effective: document.documentElement.getAttribute('data-theme-effective'),
    }))).toEqual({ preset: theme, effective: mode });
  };

  await page.setViewportSize({ width: 1440, height: 960 });
  await page.goto(`/threads/${untouchedThreadId}`);
  const dock = page.getByTestId('thread-git');
  await expect(dock.getByTestId('git-repo-trigger')).toContainText('alpha');
  await expect(dock.locator('.thread-git-file-item').first()).toContainText('README.md');

  // Open menu and verify real bounded scan results (alpha, beta, gamma; no hidden/node_modules; no Workspace badge).
  await dock.getByTestId('git-repo-trigger').click();
  const realMenu = page.getByRole('menu', { name: '切换仓库' });
  await expect(realMenu.getByTestId('git-workspace-not-repo-note')).toHaveText(`工作区 ${folderName} · 不是 Git 仓库`);
  await expect(realMenu.getByText('此工作区中的仓库')).toBeVisible();
  await expect(realMenu.getByRole('menuitemradio', { name: /alpha/ })).toBeVisible();
  await expect(realMenu.getByRole('menuitemradio', { name: /beta/ })).toBeVisible();
  await expect(realMenu.getByRole('menuitemradio', { name: /gamma/ })).toBeVisible();
  await expect(realMenu.getByText('ignored-pkg')).toHaveCount(0);
  await expect(realMenu.getByText('secret-repo')).toHaveCount(0);
  await expect(realMenu.locator('.thread-git-context-badge', { hasText: '工作区' })).toHaveCount(0);

  // Screenshot untouched thread menu (desktop + phone in Classic light & Terminal dark)
  await page.screenshot({ path: `${wsShots}/untouched-classic-light-1440.png` });
  await page.keyboard.press('Escape');
  await expect(realMenu).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(dock.getByTestId('git-repo-trigger')).toBeVisible();
  await dock.getByTestId('git-repo-trigger').click();
  await expect(realMenu).toBeVisible();
  const realPhoneTriggerBox = (await dock.getByTestId('git-repo-trigger').boundingBox())!;
  const realPhoneMenuBox = (await realMenu.boundingBox())!;
  expect(Math.abs(realPhoneMenuBox.y - (realPhoneTriggerBox.y + realPhoneTriggerBox.height + 4))).toBeLessThanOrEqual(8);
  await page.screenshot({ path: `${wsShots}/untouched-classic-light-390.png` });

  // Switch to beta and verify REAL Supervisor serves beta's diff (`src/app.ts`).
  await page.keyboard.press('Escape');
  await page.setViewportSize({ width: 1440, height: 960 });
  await dock.getByTestId('git-repo-trigger').click();
  await realMenu.getByRole('menuitemradio', { name: /beta/ }).click();
  await expect(dock.getByTestId('git-repo-trigger')).toContainText('beta');
  await expect(dock.locator('.thread-git-file-item').first()).toContainText('app.ts');

  await applyTheme('plum-pocket', 'dark');
  await expect(dock.getByTestId('git-repo-trigger')).toBeVisible();
  await dock.getByTestId('git-repo-trigger').click();
  await expect(page.getByRole('menu', { name: '切换仓库' })).toBeVisible();
  await page.screenshot({ path: `${wsShots}/untouched-plum-pocket-dark-1440.png` });

  await applyTheme('terminal', 'dark');
  await expect(dock.getByTestId('git-repo-trigger')).toBeVisible();
  await dock.getByTestId('git-repo-trigger').click();
  await expect(page.getByRole('menu', { name: '切换仓库' })).toBeVisible();
  await page.screenshot({ path: `${wsShots}/untouched-terminal-dark-1440.png` });

  // --- Scenarios 1 & 2: repo workspace & non-repo folder with deleted sub-repo across ALL 3 themes x light/dark x 1440/390 ---
  type MenuScenario = 'repoWorkspace' | 'folderWithDeleted';
  let scenario: MenuScenario = 'repoWorkspace';
  const scenarioRoot = path.resolve(process.env.E2E_WORKSPACE_ROOT ?? '.local/e2e-playwright', `ws-menu-${randomUUID().slice(0, 6)}`);
  await mkdir(scenarioRoot, { recursive: true });
  const mockWs = await (await request.post(`${base}/api/workspaces`, {
    data: { absPath: scenarioRoot, label: 'reverse' },
  })).json();
  const mockStarted = await (await request.post(`${base}/api/threads/start`, {
    data: { workspaceId: mockWs.id, provider: 'acp', agentId: 'codex', model: 'ios-e2e-stream', approvalMode: 'yolo' },
  })).json();
  const scenarioThreadId = mockStarted.thread?.id ?? mockStarted.id;

  const vpPatch = [
    'diff --git a/pipeline.py b/pipeline.py',
    '--- a/pipeline.py',
    '+++ b/pipeline.py',
    '@@ -1,2 +1,3 @@',
    ' def run():',
    '-    return 1',
    '+    return 2',
  ].join('\n');
  const toolsPatch = [
    'diff --git a/tool.sh b/tool.sh',
    '--- a/tool.sh',
    '+++ b/tool.sh',
    '@@ -1,1 +1,2 @@',
    ' #!/bin/sh',
    '+echo ready',
  ].join('\n');

  await page.route(new RegExp(`/api/threads/${scenarioThreadId}/(working-context|git/|checkpoints)`), async route => {
    const url = new URL(route.request().url());
    const copyId = url.searchParams.get('workingCopyId') ?? 'wc-vp';
    if (url.pathname.endsWith('/checkpoints')) return route.fulfill({ json: { turns: [] } });
    if (url.pathname.endsWith('/working-context')) {
      if (scenario === 'repoWorkspace') {
        return route.fulfill({
          json: {
            configuredCwd: '/home/u/dev/remoteCodex',
            workspacePath: '/home/u/dev/remoteCodex',
            workspaceIsGitRepo: true,
            workspaceRepositoryId: 'repo-rc',
            primaryWorkingCopyId: 'wc-rc',
            workingCopies: [
              {
                id: 'wc-rc',
                repositoryId: 'repo-rc',
                repositoryPath: '/home/u/dev/remoteCodex',
                repositoryName: 'remoteCodex',
                path: '/home/u/dev/remoteCodex',
                branch: 'main',
                head: '111122223333',
                defaultBranch: 'main',
                managed: false,
                source: 'configured',
                lastObservedAt: null,
                exists: true,
              },
              {
                id: 'wc-t3',
                repositoryId: 'repo-t3',
                repositoryPath: '/tmp/t3code',
                repositoryName: 't3code',
                path: '/tmp/t3code',
                branch: 'main',
                head: '444455556666',
                defaultBranch: 'main',
                managed: false,
                source: 'observed',
                lastObservedAt: '2026-12-01T08:00:00Z',
                exists: true,
              },
            ],
            workspaceRepositories: [
              {
                id: 'wc-ui',
                repositoryId: 'repo-ui',
                repositoryPath: '/home/u/dev/remoteCodex/pockymoe-thread-ui',
                repositoryName: 'pockymoe-thread-ui',
                path: '/home/u/dev/remoteCodex/pockymoe-thread-ui',
                branch: 'main',
                head: '777788889999',
                defaultBranch: 'main',
                managed: false,
                source: 'workspace',
                lastObservedAt: null,
                exists: true,
              },
            ],
            observations: [],
          },
        });
      }
      return route.fulfill({
        json: {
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
              head: 'aaaa1111bbbb',
              defaultBranch: 'main',
              managed: false,
              source: 'observed',
              lastObservedAt: '2026-12-01T08:00:00Z',
              exists: true,
            },
            {
              id: 'wc-ext',
              repositoryId: 'repo-ext',
              repositoryPath: '/home/u/dev/external-lib',
              repositoryName: 'external-lib',
              path: '/home/u/dev/external-lib',
              branch: 'main',
              head: 'cccc2222dddd',
              defaultBranch: 'main',
              managed: false,
              source: 'observed',
              lastObservedAt: '2026-12-01T06:00:00Z',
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
              head: 'eeee3333ffff',
              defaultBranch: 'main',
              managed: false,
              source: 'workspace',
              lastObservedAt: null,
              exists: true,
            },
          ],
          observations: [],
        },
      });
    }
    if (url.pathname.endsWith('/git/status')) {
      const isTools = copyId === 'wc-tools';
      return route.fulfill({
        json: {
          workingCopyId: copyId,
          branch: 'main',
          head: isTools ? 'eeee3333ffff' : 'aaaa1111bbbb',
          upstream: 'origin/main',
          ahead: 0,
          behind: 0,
          files: [{ path: isTools ? 'tool.sh' : 'pipeline.py', indexStatus: ' ', worktreeStatus: 'M' }],
          truncated: false,
        },
      });
    }
    if (url.pathname.endsWith('/git/diff')) {
      const area = url.searchParams.get('area');
      const isTools = copyId === 'wc-tools';
      return route.fulfill({
        json: {
          workingCopyId: copyId,
          area: area ?? 'worktree',
          patch: area === 'index' ? '' : (isTools ? toolsPatch : vpPatch),
          truncated: false,
        },
      });
    }
    if (url.pathname.endsWith('/git/branches')) {
      return route.fulfill({
        json: { current: 'main', detached: false, branches: [{ name: 'main', remote: false, ahead: 0, behind: 0 }] },
      });
    }
    if (url.pathname.endsWith('/git/stashes')) {
      return route.fulfill({ json: { workingCopyId: copyId, stashes: [], truncated: false } });
    }
    return route.fulfill({ json: {} });
  });

  // Scenario 1: Workspace = Git repo
  scenario = 'repoWorkspace';
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.goto(`/threads/${scenarioThreadId}`);
  await applyTheme('classic', 'light');
  await expect(dock.getByTestId('git-repo-trigger')).toContainText('remoteCodex');
  await dock.getByTestId('git-repo-trigger').click();
  const repoWsMenu = page.getByRole('menu', { name: '切换仓库' });
  await expect(repoWsMenu.locator('.thread-git-context-badge', { hasText: '工作区' })).toHaveCount(1);
  await expect(repoWsMenu.getByText('此工作区中的仓库')).toBeVisible();
  await expect(repoWsMenu.getByText('此线程还在这些仓库里工作过')).toBeVisible();
  await expect(repoWsMenu.getByTestId('git-workspace-not-repo-note')).toHaveCount(0);
  await page.screenshot({ path: `${wsShots}/repo-ws-classic-light-1440.png` });

  await applyTheme('terminal', 'dark');
  await dock.getByTestId('git-repo-trigger').click();
  await expect(page.getByRole('menu', { name: '切换仓库' })).toBeVisible();
  await page.screenshot({ path: `${wsShots}/repo-ws-terminal-dark-1440.png` });

  // Scenario 2: Workspace = folder of repos with one deleted (`reverse`) across ALL 6 theme x mode combos at 1440 & 390
  scenario = 'folderWithDeleted';
  const allThemes: Array<{ theme: 'classic' | 'plum-pocket' | 'terminal'; mode: 'light' | 'dark' }> = [
    { theme: 'classic', mode: 'light' },
    { theme: 'classic', mode: 'dark' },
    { theme: 'plum-pocket', mode: 'light' },
    { theme: 'plum-pocket', mode: 'dark' },
    { theme: 'terminal', mode: 'light' },
    { theme: 'terminal', mode: 'dark' },
  ];
  for (const { theme, mode } of allThemes) {
    await page.setViewportSize({ width: 1440, height: 960 });
    await applyTheme(theme, mode);
    await expect(dock.getByTestId('git-repo-trigger')).toContainText('vision-pipeline');
    await dock.getByTestId('git-repo-trigger').click();
    const menu = page.getByRole('menu', { name: '切换仓库' });
    await expect(menu.getByTestId('git-workspace-not-repo-note')).toHaveText('工作区 reverse · 不是 Git 仓库');
    await expect(menu.getByText('此工作区中的仓库')).toBeVisible();
    await expect(menu.getByText('此线程还在这些仓库里工作过')).toBeVisible();
    await expect(menu.locator('.thread-git-context-badge', { hasText: '工作区' })).toHaveCount(0);
    const cs2 = menu.getByRole('menuitemradio', { name: /cs2radar/ });
    await expect(cs2.getByText('目录已不存在')).toBeVisible();
    await page.screenshot({ path: `${wsShots}/folder-deleted-${theme}-${mode}-1440.png` });

    // Phone width 390px: close desktop menu, switch viewport, and open cleanly as on a phone
    await page.keyboard.press('Escape');
    await expect(menu).toHaveCount(0);
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(dock.getByTestId('git-repo-trigger')).toBeVisible();
    await dock.getByTestId('git-repo-trigger').click();
    await expect(menu).toBeVisible();
    const phoneTriggerBox = (await dock.getByTestId('git-repo-trigger').boundingBox())!;
    const phoneMenuBox = (await menu.boundingBox())!;
    expect(Math.abs(phoneMenuBox.y - (phoneTriggerBox.y + phoneTriggerBox.height + 4))).toBeLessThanOrEqual(8);
    await page.screenshot({ path: `${wsShots}/folder-deleted-${theme}-${mode}-390.png` });
  }

  // Click untouched workspace repo `tools` and verify Git view opens
  await page.keyboard.press('Escape');
  await page.setViewportSize({ width: 1440, height: 960 });
  const finalMenu = page.getByRole('menu', { name: '切换仓库' });
  await dock.getByTestId('git-repo-trigger').click();
  await finalMenu.getByRole('menuitemradio', { name: /tools/ }).click();
  await expect(dock.getByTestId('git-repo-trigger')).toContainText('tools');
  await expect(dock.locator('.thread-git-file-item').first()).toContainText('tool.sh');
});
