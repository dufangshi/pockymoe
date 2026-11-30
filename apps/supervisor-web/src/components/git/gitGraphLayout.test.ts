import { describe, expect, it } from 'vitest';
import type { GitGraphCommit, GitGraphWorkingCopy } from '../../lib/gitApi';
import {
  LANE_PALETTE_SIZE,
  appendGraphCommits,
  buildGraphDisplayRows,
  computeBranchReachableOids,
  countOverflowLanes,
  createGraphLayout,
  laneColorVar,
} from './gitGraphLayout';

function commit(oid: string, parents: string[] = [], subject = oid): GitGraphCommit {
  return { oid, parents, subject, author: 'Dev', authoredAt: '2026-11-29T19:00:00Z' };
}

function wc(overrides: Partial<GitGraphWorkingCopy> = {}): GitGraphWorkingCopy {
  return {
    id: 'wc-1',
    path: '/repo',
    branch: 'main',
    head: 'c3',
    dirty: null,
    threads: [],
    ...overrides,
  };
}

describe('gitGraphLayout', () => {
  it('lays out a linear history in lane 0 with continuous edges and frees the lane at root', () => {
    const commits = [commit('c3', ['c2']), commit('c2', ['c1']), commit('c1', [])];
    const layout = createGraphLayout({ currentHeadOid: 'c3', initialCommits: commits });

    expect(layout.rows.map(r => r.lane)).toEqual([0, 0, 0]);
    expect(layout.rows.map(r => r.colourIndex)).toEqual([0, 0, 0]);
    expect(layout.rows[0]!.edgesIn).toEqual([]);
    expect(layout.rows[0]!.edgesOut).toEqual([{ fromLane: 0, toLane: 0, colourIndex: 0 }]);
    expect(layout.rows[1]!.edgesIn).toEqual([{ fromLane: 0, toLane: 0, colourIndex: 0 }]);
    expect(layout.rows[1]!.edgesOut).toEqual([{ fromLane: 0, toLane: 0, colourIndex: 0 }]);
    expect(layout.rows[2]!.edgesIn).toEqual([{ fromLane: 0, toLane: 0, colourIndex: 0 }]);
    expect(layout.rows[2]!.edgesOut).toEqual([]);
    expect(layout.slots).toEqual([]);
  });

  it('keeps the current branch anchored to lane 0 even when another branch has newer commits', () => {
    const commits = [
      commit('other2', ['other1']),
      commit('head2', ['head1']),
      commit('other1', ['base']),
      commit('head1', ['base']),
      commit('base', []),
    ];
    const layout = createGraphLayout({ currentHeadOid: 'head2', initialCommits: commits });
    const byOid = new Map(layout.rows.map(r => [r.commit.oid, r]));

    expect(byOid.get('head2')!.lane).toBe(0);
    expect(byOid.get('head2')!.colourIndex).toBe(0);
    expect(byOid.get('head1')!.lane).toBe(0);
    // `other2` appeared above `head2`, so lane 0 was reserved without a ghost through-line.
    expect(byOid.get('other2')!.lane).toBe(1);
    expect(byOid.get('other2')!.throughLanes).toEqual([]);
    expect(byOid.get('other1')!.lane).toBe(1);
    expect(byOid.get('other1')!.colourIndex).toBe(byOid.get('other2')!.colourIndex);
    // Both lanes converge cleanly into `base` on lane 0.
    expect(byOid.get('base')!.lane).toBe(0);
    expect(byOid.get('base')!.edgesIn.map(e => e.fromLane)).toEqual([0, 1]);
  });

  it('lays out a fork and merge with stable colours and lane reuse after branch convergence', () => {
    const commits = [
      commit('m2', ['m1', 'f2']),
      commit('f2', ['f1']),
      commit('m1', ['base']),
      commit('f1', ['base']),
      commit('base', ['old']),
      commit('side2', ['old']),
      commit('old', []),
    ];
    const layout = createGraphLayout({ currentHeadOid: 'm2', initialCommits: commits });
    const byOid = new Map(layout.rows.map(r => [r.commit.oid, r]));

    expect(byOid.get('m2')!.lane).toBe(0);
    expect(byOid.get('m2')!.edgesOut).toEqual([
      { fromLane: 0, toLane: 0, colourIndex: 0 },
      { fromLane: 0, toLane: 1, colourIndex: 1 },
    ]);
    expect(byOid.get('f2')!.lane).toBe(1);
    expect(byOid.get('f1')!.lane).toBe(1);
    expect(byOid.get('f1')!.colourIndex).toBe(byOid.get('f2')!.colourIndex);
    // Lane 1 closes at `base` and is reused by `side2`.
    expect(byOid.get('base')!.lane).toBe(0);
    expect(byOid.get('side2')!.lane).toBe(1);
  });

  it('lays out an octopus merge with three parents across distinct lanes', () => {
    const commits = [
      commit('octo', ['p1', 'p2', 'p3']),
      commit('p1', ['base']),
      commit('p2', ['base']),
      commit('p3', ['base']),
      commit('base', []),
    ];
    const layout = createGraphLayout({ currentHeadOid: 'octo', initialCommits: commits });
    const byOid = new Map(layout.rows.map(r => [r.commit.oid, r]));

    expect(byOid.get('octo')!.lane).toBe(0);
    expect(byOid.get('octo')!.edgesOut.map(e => e.toLane)).toEqual([0, 1, 2]);
    expect(byOid.get('p1')!.lane).toBe(0);
    expect(byOid.get('p2')!.lane).toBe(1);
    expect(byOid.get('p3')!.lane).toBe(2);
    expect(byOid.get('base')!.lane).toBe(0);
    expect(byOid.get('base')!.edgesIn.map(e => e.fromLane)).toEqual([0, 1, 2]);
  });

  it('handles detached HEAD on lane 0 alongside another local branch', () => {
    const commits = [
      commit('detached', ['base']),
      commit('main1', ['base']),
      commit('base', []),
    ];
    const layout = createGraphLayout({ currentHeadOid: 'detached', initialCommits: commits });
    expect(layout.rows[0]!.lane).toBe(0);
    expect(layout.rows[1]!.lane).toBe(1);
    expect(layout.rows[2]!.lane).toBe(0);
  });

  it('places dirty uncommitted rows above their worktree heads without disturbing active lanes', () => {
    const commits = [
      commit('m2', ['m1']),
      commit('b1', ['m1']),
      commit('m1', []),
    ];
    const layout = createGraphLayout({ currentHeadOid: 'm2', initialCommits: commits });
    const display = buildGraphDisplayRows(layout.rows, [
      wc({ id: 'wc-main', branch: 'main', head: 'm2', dirty: { files: 3, additions: 20, deletions: 4 } }),
      wc({ id: 'wc-second', branch: 'agent/second', head: 'b1', dirty: { files: 2, additions: 10, deletions: 1 } }),
    ]);

    expect(display.map(r => (r.kind === 'uncommitted' ? `dirty:${r.workingCopy.id}` : r.commit.oid))).toEqual([
      'dirty:wc-main',
      'm2',
      'dirty:wc-second',
      'b1',
      'm1',
    ]);
    const mainDirty = display[0]!;
    expect(mainDirty.kind).toBe('uncommitted');
    expect(mainDirty.lane).toBe(0);
    expect(mainDirty.edgesOut[0]!.dashed).toBe(true);
    expect(display[1]!.kind === 'commit' && display[1]!.incomingUncommitted).toBe(true);

    const secondDirty = display[2]!;
    expect(secondDirty.kind).toBe('uncommitted');
    expect(secondDirty.lane).toBe(1);
    // Main's lane 0 passes straight through `dirty:wc-second`.
    expect(secondDirty.throughLanes).toEqual([{ lane: 0, colourIndex: 0 }]);
  });

  it('pages incrementally across a merge without re-laning previously shown rows', () => {
    const allCommits = [
      commit('m3', ['m2']),
      commit('m2', ['m1', 'f2']),
      commit('f2', ['f1']),
      commit('m1', ['base']),
      commit('f1', ['base']),
      commit('base', []),
    ];
    const singleShot = createGraphLayout({ currentHeadOid: 'm3', initialCommits: allCommits });

    const page1 = createGraphLayout({ currentHeadOid: 'm3', initialCommits: allCommits.slice(0, 2) });
    const page1Snapshot = page1.rows.map(r => ({
      oid: r.commit.oid,
      lane: r.lane,
      colourIndex: r.colourIndex,
      edgesIn: r.edgesIn,
      edgesOut: r.edgesOut,
      throughLanes: r.throughLanes,
    }));

    const page2 = appendGraphCommits(page1, allCommits.slice(2, 4));
    // Duplicate commit from overlapping page is ignored safely.
    const page3 = appendGraphCommits(page2, [allCommits[3]!, ...allCommits.slice(4)]);

    expect(page3.rows.slice(0, 2).map(r => ({
      oid: r.commit.oid,
      lane: r.lane,
      colourIndex: r.colourIndex,
      edgesIn: r.edgesIn,
      edgesOut: r.edgesOut,
      throughLanes: r.throughLanes,
    }))).toEqual(page1Snapshot);
    expect(page3.rows).toEqual(singleShot.rows);
  });

  it('handles an empty repository with zero commits (clean and dirty)', () => {
    const layout = createGraphLayout({ currentHeadOid: null, initialCommits: [] });
    expect(layout.rows).toEqual([]);
    expect(buildGraphDisplayRows(layout.rows, [wc({ head: null, dirty: null })])).toEqual([]);

    const dirtyOnly = buildGraphDisplayRows(layout.rows, [
      wc({ head: null, dirty: { files: 1, additions: 5, deletions: 0 } }),
    ]);
    expect(dirtyOnly).toHaveLength(1);
    expect(dirtyOnly[0]!.kind).toBe('uncommitted');
    expect(dirtyOnly[0]!.lane).toBe(0);
  });

  it('computes branch reachability, colour tokens, and narrow-dock lane overflow', () => {
    const commits = [
      commit('a2', ['a1']),
      commit('b1', ['base']),
      commit('a1', ['base']),
      commit('base', []),
    ];
    const reachable = computeBranchReachableOids(commits, 'a2');
    expect(Array.from(reachable).sort()).toEqual(['a1', 'a2', 'base']);
    expect(reachable.has('b1')).toBe(false);

    expect(laneColorVar(0)).toBe('var(--git-lane-1)');
    expect(laneColorVar(LANE_PALETTE_SIZE)).toBe('var(--git-lane-1)');
    expect(laneColorVar(5)).toBe('var(--git-lane-6)');

    // Seven simultaneous lanes -> 2 overflow lanes when capped to 5.
    const wideCommits = [
      commit('octo7', ['p0', 'p1', 'p2', 'p3', 'p4', 'p5', 'p6']),
      commit('p0', []),
      commit('p1', []),
      commit('p2', []),
      commit('p3', []),
      commit('p4', []),
      commit('p5', []),
      commit('p6', []),
    ];
    const wide = createGraphLayout({ currentHeadOid: 'octo7', initialCommits: wideCommits });
    expect(countOverflowLanes(wide.rows[0]!, 5)).toBe(2);
    expect(countOverflowLanes(wide.rows[0]!, 8)).toBe(0);
  });
});
