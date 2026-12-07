import type { GitGraphQuery, GitGraphResponse } from '../lib/gitApi';

export interface GitGraphPreviewScenario {
  id: string;
  title: string;
  threadId: string;
  load: (query: GitGraphQuery) => GitGraphResponse;
}

const BASE_TIME = Date.now();
const minsAgo = (m: number) => new Date(BASE_TIME - m * 60_000).toISOString();

function agentsScenario(query: GitGraphQuery): GitGraphResponse {
  const allCommits = [
    { oid: '8cd7cce4a10e9b3f2c11d084a55f6b91c3a04110', parents: ['73bdbc5918f0a4e21c07d2a1b4f90e8d21a39011'], subject: 'E2E: wait for the settings tab transition before comparing tab styles', author: 'Fonsh', authoredAt: minsAgo(3) },
    { oid: '73bdbc5918f0a4e21c07d2a1b4f90e8d21a39011', parents: ['4f1e2aa88b21c903e4d71055a2c6b8e910f33422'], subject: 'Merge agent/agy-usage: Antigravity steering and deleting unloaded native children', author: 'Fonsh', authoredAt: minsAgo(21) },
    { oid: 'b644a017c91e3a02d84f6510b3a2e7d904c18833', parents: ['073a4256e20b1f93c48a7712d5e0f4b823c91144'], subject: 'Emit RequestEnd at Claude message_delta to separate tool-less requests', author: 'token-stats', authoredAt: minsAgo(38) },
    { oid: '4f1e2aa88b21c903e4d71055a2c6b8e910f33422', parents: ['176601d3b4e9a7c201f85644e3a2d9c105b77288', '073a4256e20b1f93c48a7712d5e0f4b823c91144'], subject: 'Merge agent/token-stats: corrected turn speed and timing statistics', author: 'Fonsh', authoredAt: minsAgo(41) },
    { oid: 'b8e8abc45f12d7a903e681c2b4a5d0e192f44555', parents: ['1279fac60e3a2d81f4c795b0a1e8d3c274b66166'], subject: 'Fix Relay desktop Schedules layout, fixed dialog footer, single-line meta', author: 'schedules-ui', authoredAt: minsAgo(58) },
    { oid: '073a4256e20b1f93c48a7712d5e0f4b823c91144', parents: ['82ea8849d1c3e5a702b684f1c9a0d2e384b55177'], subject: 'Keep model clock aligned with tools, waits, and streaming inputs', author: 'token-stats', authoredAt: minsAgo(64) },
    { oid: '1279fac60e3a2d81f4c795b0a1e8d3c274b66166', parents: ['176601d3b4e9a7c201f85644e3a2d9c105b77288'], subject: 'Rebuild Schedules page and New-schedule window', author: 'schedules-ui', authoredAt: minsAgo(75) },
    { oid: '82ea8849d1c3e5a702b684f1c9a0d2e384b55177', parents: ['176601d3b4e9a7c201f85644e3a2d9c105b77288'], subject: 'Separate request and turn usage scope and parent output speed', author: 'token-stats', authoredAt: minsAgo(118) },
    { oid: '176601d3b4e9a7c201f85644e3a2d9c105b77288', parents: ['f2b6be41a8c0e3d592b764f0c1a8d2e943b11299'], subject: 'Merge pull request #209 from dufangshi/feat/org-cli-readonly', author: 'Fonsh', authoredAt: minsAgo(300) },
    { oid: 'f2b6be41a8c0e3d592b764f0c1a8d2e943b11299', parents: ['e2c5f6920c4a8d17b3e659f0a2c1d8e473b22300'], subject: 'CLI: read-only device projects and project list/show (#193)', author: 'Fonsh', authoredAt: minsAgo(360) },
    { oid: 'e2c5f6920c4a8d17b3e659f0a2c1d8e473b22300', parents: [], subject: 'Merge pull request #208 from dufangshi/feat/vscode-panel', author: 'Fonsh', authoredAt: minsAgo(480) },
  ];

  const remoteCommit = {
    oid: '91a4d7c2b0e5f813c6a924d1e7b0f3a852c64112',
    parents: ['176601d3b4e9a7c201f85644e3a2d9c105b77288'],
    subject: 'chore: upstream release notes draft (origin/release/0.15)',
    author: 'Release Bot',
    authoredAt: minsAgo(150),
  };

  let commits = query.refs === 'current'
    ? allCommits.filter(c => ![
      'b644a017c91e3a02d84f6510b3a2e7d904c18833',
      'b8e8abc45f12d7a903e681c2b4a5d0e192f44555',
      '1279fac60e3a2d81f4c795b0a1e8d3c274b66166',
    ].includes(c.oid))
    : allCommits;
  if (query.remotes && query.refs !== 'current') {
    commits = [...commits.slice(0, 8), remoteCommit, ...commits.slice(8)];
  }

  return {
    workingCopyId: 'wc-polish',
    repositoryId: 'repo-pockymoe',
    defaultBranch: 'main',
    refsFilter: query.refs ?? 'all',
    includeRemotes: Boolean(query.remotes),
    commits,
    refs: [
      { name: 'HEAD', kind: 'head', oid: '8cd7cce4a10e9b3f2c11d084a55f6b91c3a04110', current: true, upstream: null, ahead: 0, behind: 0, isDefault: false },
      { name: 'feat/settings-polish', kind: 'local', oid: '8cd7cce4a10e9b3f2c11d084a55f6b91c3a04110', current: true, upstream: 'origin/feat/settings-polish', ahead: 3, behind: 0, aheadOfDefault: 15, behindDefault: 0, isDefault: false, committerDate: minsAgo(3) },
      { name: 'agent/token-stats', kind: 'local', oid: 'b644a017c91e3a02d84f6510b3a2e7d904c18833', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 8, behindDefault: 0, isDefault: false, committerDate: minsAgo(38) },
      { name: 'agent/schedules-ui', kind: 'local', oid: 'b8e8abc45f12d7a903e681c2b4a5d0e192f44555', current: false, upstream: null, ahead: 0, behind: 0, aheadOfDefault: 4, behindDefault: 0, isDefault: false, committerDate: minsAgo(58) },
      { name: 'main', kind: 'local', oid: '176601d3b4e9a7c201f85644e3a2d9c105b77288', current: false, upstream: 'origin/main', ahead: 0, behind: 0, isDefault: true, committerDate: minsAgo(300) },
      { name: 'origin/main', kind: 'remote', oid: '176601d3b4e9a7c201f85644e3a2d9c105b77288', current: false, upstream: null, ahead: 0, behind: 0, isDefault: true, committerDate: minsAgo(300) },
      ...(query.remotes ? [{ name: 'origin/release/0.15', kind: 'remote' as const, oid: remoteCommit.oid, current: false, upstream: null, ahead: 0, behind: 0, isDefault: false, committerDate: minsAgo(150) }] : []),
      { name: 'v0.14.6', kind: 'tag', oid: 'f2b6be41a8c0e3d592b764f0c1a8d2e943b11299', current: false, upstream: null, ahead: 0, behind: 0, isDefault: false, committerDate: minsAgo(360) },
    ],
    workingCopies: [
      {
        id: 'wc-polish',
        path: '/home/ubuntu/dev/remoteCodex',
        branch: 'feat/settings-polish',
        head: '8cd7cce4a10e9b3f2c11d084a55f6b91c3a04110',
        dirty: { files: 7, additions: 283, deletions: 99 },
        threads: [{ id: 'th-lead', title: 'thread ui优化', agentId: 'claude', provider: 'claude', status: 'idle' }],
      },
      {
        id: 'wc-token',
        path: '/home/ubuntu/dev/remoteCodex.worktrees/token-stats',
        branch: 'agent/token-stats',
        head: 'b644a017c91e3a02d84f6510b3a2e7d904c18833',
        dirty: null,
        threads: [{ id: 'th-token', title: 'token-stats', agentId: 'antigravity', provider: 'acp', status: 'running' }],
      },
      {
        id: 'wc-sched',
        path: '/home/ubuntu/dev/remoteCodex.worktrees/schedules-ui',
        branch: 'agent/schedules-ui',
        head: 'b8e8abc45f12d7a903e681c2b4a5d0e192f44555',
        dirty: { files: 2, additions: 48, deletions: 12 },
        threads: [{ id: 'th-sched', title: 'schedules-ui', agentId: 'codex', provider: 'codex', status: 'idle' }],
      },
    ],
    nextCursor: null,
    hasMore: false,
    truncated: false,
  };
}

function wideBranchesScenario(): GitGraphResponse {
  const base = '0000000000000000000000000000000000000001';
  const branchCommits = [1, 2, 3, 4, 5, 6].map(i => ({
    oid: `100000000000000000000000000000000000000${i}`,
    parents: [base],
    subject: `Parallel agent branch ${i}: implement isolated worker pipeline`,
    author: `Agent ${i}`,
    authoredAt: minsAgo(i * 15),
  }));
  const octopus = {
    oid: '9999999999999999999999999999999999999999',
    parents: branchCommits.map(c => c.oid),
    subject: 'Octopus integration across six active agent lanes',
    author: 'Release Lead',
    authoredAt: minsAgo(4),
  };
  return {
    workingCopyId: 'wc-wide',
    repositoryId: 'repo-wide',
    defaultBranch: 'main',
    refsFilter: 'all',
    includeRemotes: false,
    commits: [
      octopus,
      ...branchCommits,
      { oid: base, parents: [], subject: 'Initial repository baseline', author: 'Release Lead', authoredAt: minsAgo(400) },
    ],
    refs: [
      { name: 'HEAD', kind: 'head', oid: octopus.oid, current: true, upstream: null, ahead: 0, behind: 0, isDefault: false },
      { name: 'main', kind: 'local', oid: octopus.oid, current: true, upstream: 'origin/main', ahead: 1, behind: 0, isDefault: true, committerDate: minsAgo(4) },
      ...branchCommits.map((c, idx) => ({
        name: `agent/lane-${idx + 1}`,
        kind: 'local' as const,
        oid: c.oid,
        current: false,
        upstream: null,
        ahead: 0,
        behind: 0,
        aheadOfDefault: 1,
        behindDefault: 0,
        isDefault: false,
        committerDate: c.authoredAt,
      })),
    ],
    workingCopies: [
      {
        id: 'wc-wide',
        path: '/repo-wide',
        branch: 'main',
        head: octopus.oid,
        dirty: { files: 3, additions: 41, deletions: 7 },
        threads: [{ id: 'th-wide', title: 'integration-lead', agentId: 'claude', provider: 'claude', status: 'running' }],
      },
    ],
    nextCursor: null,
    hasMore: false,
    truncated: false,
  };
}

/** The thread's checkout is shared with many other threads ("setup" and 16 more). */
function sharedScenario(query: GitGraphQuery): GitGraphResponse {
  const base = agentsScenario(query);
  const others = Array.from({ length: 16 }, (_, i) => ({
    id: `th-shared-${i}`, title: ['fix relay reconnect', 'docs pass', 'release 0.14.31', 'mobile dock polish'][i % 4]! + (i >= 4 ? ` ${i}` : ''),
    agentId: i % 3 === 0 ? 'claude' : 'codex', provider: i % 3 === 0 ? 'claude' : 'codex', status: i === 2 ? 'running' : 'idle',
  }));
  const [own, ...rest] = base.workingCopies;
  return {
    ...base,
    workingCopies: [
      { ...own!, threads: [...own!.threads, { id: 'th-setup', title: 'setup', agentId: 'codex', provider: 'codex', status: 'idle' }, ...others] },
      ...rest,
      { id: 'wc-observed', path: '/home/ubuntu/dev/remoteCodex.worktrees/observed', branch: 'agent/observed', head: rest[0]!.head, dirty: null, threads: [] },
    ],
  };
}

export const gitGraphPreviewScenarios: GitGraphPreviewScenario[] = [
  { id: 'agents', title: 'Multi-agent branches & dirty worktrees', threadId: 'th-lead', load: agentsScenario },
  { id: 'shared', title: 'Own checkout shared with 17 other threads', threadId: 'th-lead', load: sharedScenario },
  { id: 'wide', title: 'Six simultaneous lanes & octopus merge (narrow +n)', threadId: 'th-wide', load: wideBranchesScenario },
];
