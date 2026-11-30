import type { GitGraphCommit, GitGraphWorkingCopy } from '../../lib/gitApi';

export const LANE_PALETTE_SIZE = 6;

export function laneColorVar(colourIndex: number): string {
  const normalized = ((colourIndex % LANE_PALETTE_SIZE) + LANE_PALETTE_SIZE) % LANE_PALETTE_SIZE;
  return `var(--git-lane-${normalized + 1})`;
}

export interface GraphEdge {
  fromLane: number;
  toLane: number;
  colourIndex: number;
  dashed?: boolean | undefined;
}

export interface GraphThroughLane {
  lane: number;
  colourIndex: number;
}

export interface GraphCommitRow {
  kind: 'commit';
  commit: GitGraphCommit;
  lane: number;
  colourIndex: number;
  edgesIn: GraphEdge[];
  edgesOut: GraphEdge[];
  throughLanes: GraphThroughLane[];
  incomingUncommitted?: boolean | undefined;
}

export interface GraphUncommittedRow {
  kind: 'uncommitted';
  workingCopy: GitGraphWorkingCopy;
  lane: number;
  colourIndex: number;
  edgesIn: GraphEdge[];
  edgesOut: GraphEdge[];
  throughLanes: GraphThroughLane[];
}

export type GraphDisplayRow = GraphCommitRow | GraphUncommittedRow;

interface ActiveSlot {
  expectedOid: string;
  colourIndex: number;
  started: boolean;
}

export interface GraphLayoutState {
  slots: Array<ActiveSlot | null>;
  nextColour: number;
  seenOids: Set<string>;
  rows: GraphCommitRow[];
  oidToLane: Map<string, { lane: number; colourIndex: number }>;
  maxLane: number;
}

export interface CreateGraphLayoutOptions {
  currentHeadOid?: string | null | undefined;
  initialCommits?: readonly GitGraphCommit[] | undefined;
}

function firstFreeSlot(slots: Array<ActiveSlot | null>): number {
  const idx = slots.findIndex(slot => slot === null);
  return idx >= 0 ? idx : slots.length;
}

function allocateColour(state: GraphLayoutState, lane: number): number {
  const activeColours = new Set<number>();
  for (const slot of state.slots) {
    if (slot) activeColours.add(slot.colourIndex);
  }
  if (lane === 0 && !activeColours.has(0)) {
    return 0;
  }
  for (let offset = 0; offset < LANE_PALETTE_SIZE; offset += 1) {
    const candidate = (state.nextColour + offset) % LANE_PALETTE_SIZE;
    if (!activeColours.has(candidate)) {
      state.nextColour = (candidate + 1) % LANE_PALETTE_SIZE;
      return candidate;
    }
  }
  const fallback = state.nextColour % LANE_PALETTE_SIZE;
  state.nextColour = (fallback + 1) % LANE_PALETTE_SIZE;
  return fallback;
}

function trimTrailingNulls(slots: Array<ActiveSlot | null>): void {
  while (slots.length > 0 && slots[slots.length - 1] === null) {
    slots.pop();
  }
}

function stepCommit(state: GraphLayoutState, commit: GitGraphCommit): GraphCommitRow | null {
  if (state.seenOids.has(commit.oid)) {
    return null;
  }
  state.seenOids.add(commit.oid);

  const { slots } = state;
  const matching: number[] = [];
  for (let i = 0; i < slots.length; i += 1) {
    if (slots[i]?.expectedOid === commit.oid) {
      matching.push(i);
    }
  }

  let lane: number;
  let colourIndex: number;
  if (matching.length > 0) {
    lane = matching[0]!;
    colourIndex = slots[lane]!.colourIndex;
  } else {
    lane = firstFreeSlot(slots);
    colourIndex = allocateColour(state, lane);
  }

  const matchingSet = new Set(matching);
  const edgesIn: GraphEdge[] = [];
  for (const idx of matching) {
    const slot = slots[idx]!;
    if (slot.started) {
      edgesIn.push({ fromLane: idx, toLane: lane, colourIndex: slot.colourIndex });
    }
  }

  const throughLanes: GraphThroughLane[] = [];
  for (let i = 0; i < slots.length; i += 1) {
    const slot = slots[i];
    if (slot && slot.started && i !== lane && !matchingSet.has(i)) {
      throughLanes.push({ lane: i, colourIndex: slot.colourIndex });
    }
  }

  for (let k = 1; k < matching.length; k += 1) {
    slots[matching[k]!] = null;
  }

  const edgesOut: GraphEdge[] = [];
  if (commit.parents.length === 0) {
    if (lane < slots.length) {
      slots[lane] = null;
    }
  } else {
    const firstParent = commit.parents[0]!;
    while (slots.length <= lane) slots.push(null);
    slots[lane] = { expectedOid: firstParent, colourIndex, started: true };
    edgesOut.push({ fromLane: lane, toLane: lane, colourIndex });

    for (let p = 1; p < commit.parents.length; p += 1) {
      const parentOid = commit.parents[p]!;
      const existingIdx = slots.findIndex(slot => slot?.expectedOid === parentOid);
      if (existingIdx >= 0) {
        if (existingIdx !== lane) {
          const targetSlot = slots[existingIdx]!;
          if (!targetSlot.started) {
            targetSlot.started = true;
          }
          edgesOut.push({
            fromLane: lane,
            toLane: existingIdx,
            colourIndex: targetSlot.colourIndex,
          });
        }
      } else {
        const nextLane = firstFreeSlot(slots);
        const nextColour = allocateColour(state, nextLane);
        while (slots.length <= nextLane) slots.push(null);
        slots[nextLane] = { expectedOid: parentOid, colourIndex: nextColour, started: true };
        edgesOut.push({ fromLane: lane, toLane: nextLane, colourIndex: nextColour });
      }
    }
  }

  trimTrailingNulls(slots);

  let rowMax = lane;
  for (const edge of edgesIn) rowMax = Math.max(rowMax, edge.fromLane, edge.toLane);
  for (const edge of edgesOut) rowMax = Math.max(rowMax, edge.fromLane, edge.toLane);
  for (const through of throughLanes) rowMax = Math.max(rowMax, through.lane);
  if (slots.length > 0) rowMax = Math.max(rowMax, slots.length - 1);
  if (rowMax > state.maxLane) {
    state.maxLane = rowMax;
  }

  const row: GraphCommitRow = {
    kind: 'commit',
    commit,
    lane,
    colourIndex,
    edgesIn,
    edgesOut,
    throughLanes,
  };
  state.oidToLane.set(commit.oid, { lane, colourIndex });
  state.rows.push(row);
  return row;
}

/** Creates an incremental layout state. If `currentHeadOid` appears below row 0,
    lane 0 is pre-reserved so the current branch stays anchored to lane 0 without
    drawing a line above its tip. */
export function createGraphLayout(options: CreateGraphLayoutOptions = {}): GraphLayoutState {
  const initialCommits = options.initialCommits ?? [];
  const headOid = options.currentHeadOid ?? null;
  const slots: Array<ActiveSlot | null> = [];
  if (
    headOid
    && initialCommits.length > 0
    && initialCommits[0]!.oid !== headOid
    && initialCommits.some(commit => commit.oid === headOid)
  ) {
    slots.push({ expectedOid: headOid, colourIndex: 0, started: false });
  }
  const state: GraphLayoutState = {
    slots,
    nextColour: 1,
    seenOids: new Set(),
    rows: [],
    oidToLane: new Map(),
    maxLane: 0,
  };
  if (initialCommits.length > 0) {
    appendGraphCommitsInPlace(state, initialCommits);
  }
  return state;
}

function appendGraphCommitsInPlace(state: GraphLayoutState, commits: readonly GitGraphCommit[]): void {
  for (const commit of commits) {
    stepCommit(state, commit);
  }
}

/** Appends a page of commits without modifying or re-laning already-laid-out rows.
    Returns a fresh state handle sharing existing immutable row objects. */
export function appendGraphCommits(
  prev: GraphLayoutState,
  commits: readonly GitGraphCommit[],
): GraphLayoutState {
  const next: GraphLayoutState = {
    slots: prev.slots.map(slot => (slot ? { ...slot } : null)),
    nextColour: prev.nextColour,
    seenOids: new Set(prev.seenOids),
    rows: prev.rows.slice(),
    oidToLane: new Map(prev.oidToLane),
    maxLane: prev.maxLane,
  };
  appendGraphCommitsInPlace(next, commits);
  return next;
}

/** Inserts a hollow, dashed uncommitted-changes row immediately above each dirty
    working copy's head commit. On an empty repository, places dirty copies in lane 0. */
export function buildGraphDisplayRows(
  commitRows: readonly GraphCommitRow[],
  workingCopies: readonly GitGraphWorkingCopy[],
): GraphDisplayRow[] {
  const dirtyCopies = workingCopies.filter(wc => wc.dirty !== null && wc.dirty.files > 0);
  if (dirtyCopies.length === 0) {
    return commitRows.slice();
  }

  if (commitRows.length === 0) {
    return dirtyCopies.map(wc => ({
      kind: 'uncommitted',
      workingCopy: wc,
      lane: 0,
      colourIndex: 0,
      edgesIn: [],
      edgesOut: [],
      throughLanes: [],
    }));
  }

  const dirtyByHead = new Map<string, GitGraphWorkingCopy[]>();
  for (const wc of dirtyCopies) {
    if (!wc.head) continue;
    const list = dirtyByHead.get(wc.head) ?? [];
    list.push(wc);
    dirtyByHead.set(wc.head, list);
  }

  const display: GraphDisplayRow[] = [];
  for (const row of commitRows) {
    const attached = dirtyByHead.get(row.commit.oid);
    if (!attached || attached.length === 0) {
      display.push(row);
      continue;
    }

    // Any lane entering `row` from above (other than `row.lane`) passes straight
    // through the uncommitted row sitting directly above `row`.
    const hasIncomingOnOwnLane = row.edgesIn.some(edge => edge.fromLane === row.lane);
    const baseThrough = new Map<number, number>();
    for (const through of row.throughLanes) {
      baseThrough.set(through.lane, through.colourIndex);
    }
    for (const edge of row.edgesIn) {
      if (edge.fromLane !== row.lane) {
        baseThrough.set(edge.fromLane, edge.colourIndex);
      } else if (hasIncomingOnOwnLane) {
        baseThrough.set(row.lane, edge.colourIndex);
      }
    }

    let connectsDirectly = false;
    for (const wc of attached) {
      const throughLanes: GraphThroughLane[] = Array.from(baseThrough.entries())
        .sort((a, b) => a[0] - b[0])
        .map(([lane, colourIndex]) => ({ lane, colourIndex }));

      if (!hasIncomingOnOwnLane && !connectsDirectly) {
        connectsDirectly = true;
        display.push({
          kind: 'uncommitted',
          workingCopy: wc,
          lane: row.lane,
          colourIndex: row.colourIndex,
          edgesIn: [],
          edgesOut: [{ fromLane: row.lane, toLane: row.lane, colourIndex: row.colourIndex, dashed: true }],
          throughLanes,
        });
      } else {
        // Ancestor checkout or second dirty copy at the same commit: curve dashed into `row.lane`.
        let sideLane = row.lane + 1;
        while (baseThrough.has(sideLane)) sideLane += 1;
        display.push({
          kind: 'uncommitted',
          workingCopy: wc,
          lane: sideLane,
          colourIndex: row.colourIndex,
          edgesIn: [],
          edgesOut: [{ fromLane: sideLane, toLane: row.lane, colourIndex: row.colourIndex, dashed: true }],
          throughLanes,
        });
      }
    }

    display.push(connectsDirectly ? { ...row, incomingUncommitted: true } : row);
  }
  return display;
}

/** Returns the set of loaded commit OIDs reachable from `tipOid` via parent links. */
export function computeBranchReachableOids(
  commits: readonly GitGraphCommit[],
  tipOid: string | null | undefined,
): Set<string> {
  const reachable = new Set<string>();
  if (!tipOid) return reachable;
  const byOid = new Map<string, GitGraphCommit>();
  for (const commit of commits) {
    byOid.set(commit.oid, commit);
  }
  const stack: string[] = [tipOid];
  while (stack.length > 0) {
    const oid = stack.pop()!;
    if (reachable.has(oid)) continue;
    reachable.add(oid);
    const commit = byOid.get(oid);
    if (!commit) continue;
    for (const parent of commit.parents) {
      if (!reachable.has(parent)) {
        stack.push(parent);
      }
    }
  }
  return reachable;
}

/** Counts how many distinct lanes in `row` exceed `maxVisibleLanes` (for narrow dock `+n`). */
export function countOverflowLanes(row: GraphDisplayRow, maxVisibleLanes: number): number {
  const hidden = new Set<number>();
  if (row.lane >= maxVisibleLanes) hidden.add(row.lane);
  for (const through of row.throughLanes) {
    if (through.lane >= maxVisibleLanes) hidden.add(through.lane);
  }
  for (const edge of row.edgesIn) {
    if (edge.fromLane >= maxVisibleLanes) hidden.add(edge.fromLane);
    if (edge.toLane >= maxVisibleLanes) hidden.add(edge.toLane);
  }
  for (const edge of row.edgesOut) {
    if (edge.fromLane >= maxVisibleLanes) hidden.add(edge.fromLane);
    if (edge.toLane >= maxVisibleLanes) hidden.add(edge.toLane);
  }
  return hidden.size;
}
