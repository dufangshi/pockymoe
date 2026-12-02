import { ApiError, deviceRequest } from './api';

export interface WorkingCopy {
  id: string;
  repositoryId: string;
  repositoryPath?: string | undefined;
  repositoryName?: string | undefined;
  path: string;
  branch: string | null;
  head: string | null;
  defaultBranch?: string | null | undefined;
  managed: boolean;
  source: 'configured' | 'created' | 'adopted' | 'observed' | 'workspace';
  lastObservedAt: string | null;
  exists?: boolean | undefined;
}
export interface WorkingObservation {
  workingCopyId: string;
  cwd: string;
  source: string;
  toolCallId: string | null;
  agentId: string | null;
  observedAt: string;
}
export interface ThreadWorkingContext {
  configuredCwd: string;
  workspacePath?: string | undefined;
  workspaceIsGitRepo?: boolean | undefined;
  workspaceRepositoryId?: string | null | undefined;
  primaryWorkingCopyId: string | null;
  workingCopies: WorkingCopy[];
  workspaceRepositories?: WorkingCopy[] | undefined;
  observations: WorkingObservation[];
}
export interface GitStatus {
  workingCopyId: string;
  branch: string | null;
  head: string | null;
  headSubject?: string | null | undefined;
  headMessage?: string | null | undefined;
  files: { path: string; indexStatus: string; worktreeStatus: string; originalPath?: string }[];
  upstream?: string | null;
  ahead?: number;
  behind?: number;
  conflicted?: string[];
  stashCount?: number;
  operation?: string | null;
  truncated: boolean;
}
/** `commit`: what the commit named by `base` changed against its first parent. */
export type GitDiffArea = 'worktree' | 'index' | 'branch' | 'commit' | 'turn';
export interface GitDiff {
  workingCopyId: string;
  area: GitDiffArea;
  patch: string;
  truncated: boolean;
}
export interface GitCommit {
  oid: string;
  subject: string;
  author: string;
  authoredAt: string;
}
export interface GitCommits { commits: GitCommit[]; hasMore: boolean }
export interface GitGraphCommit extends GitCommit {
  parents: string[];
}
export type GitGraphRefKind = 'head' | 'local' | 'remote' | 'tag';
export interface GitGraphRef {
  name: string;
  kind: GitGraphRefKind;
  oid: string;
  current: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  aheadOfDefault?: number | undefined;
  behindDefault?: number | undefined;
  isDefault: boolean;
  committerDate?: string | undefined;
}
export interface GitGraphDirtySummary {
  files: number;
  additions: number;
  deletions: number;
}
export interface GitGraphThread {
  id: string;
  title: string;
  agentId: string | null;
  provider: string;
  status: string;
}
export interface GitGraphWorkingCopy {
  id: string;
  path: string;
  branch: string | null;
  head: string | null;
  dirty: GitGraphDirtySummary | null;
  threads: GitGraphThread[];
}
export interface GitGraphQuery {
  workingCopyId?: string | undefined;
  refs?: 'all' | 'current' | undefined;
  remotes?: boolean | undefined;
  limit?: number | undefined;
  cursor?: string | null | undefined;
}
export interface GitGraphResponse {
  workingCopyId: string;
  repositoryId: string;
  repositoryRoot?: string | null | undefined;
  defaultBranch: string | null;
  refsFilter: 'all' | 'current';
  includeRemotes: boolean;
  commits: GitGraphCommit[];
  refs: GitGraphRef[];
  workingCopies: GitGraphWorkingCopy[];
  nextCursor: string | null;
  hasMore: boolean;
  truncated: boolean;
}

const threadPath = (id: string) => `api/threads/${encodeURIComponent(id)}`;
export function fetchThreadWorkingContext(id: string, deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<ThreadWorkingContext>(deviceId, `${threadPath(id)}/working-context`, { cache: 'no-store', ...(signal ? { signal } : {}) }, id);
}
export function fetchThreadGitStatus(id: string, workingCopyId: string, deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<GitStatus>(deviceId, `${threadPath(id)}/git/status?${new URLSearchParams({ workingCopyId })}`, { cache: 'no-store', ...(signal ? { signal } : {}) }, id);
}
export function fetchThreadGitDiff(id: string, workingCopyId: string, input: { area: GitDiffArea; path?: string; originalPath?: string; base?: string; turnId?: string; ignoreWhitespace?: boolean }, deviceId?: string | null, signal?: AbortSignal) {
  const params = new URLSearchParams({ workingCopyId, area: input.area });
  if (input.path) params.set('path', input.path);
  if (input.originalPath) params.set('originalPath', input.originalPath);
  if (input.base) params.set('base', input.base);
  if (input.turnId) params.set('turnId', input.turnId);
  if (input.ignoreWhitespace) params.set('ignoreWhitespace', '1');
  return deviceRequest<GitDiff>(deviceId, `${threadPath(id)}/git/diff?${params}`, { cache: 'no-store', ...(signal ? { signal } : {}) }, id);
}
export function fetchThreadGitCommits(id: string, workingCopyId: string, offset: number, deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<GitCommits>(deviceId, `${threadPath(id)}/git/commits?${new URLSearchParams({ workingCopyId, limit: '30', offset: String(offset) })}`, { cache: 'no-store', ...(signal ? { signal } : {}) }, id);
}
export function fetchThreadGitGraph(id: string, query: GitGraphQuery = {}, deviceId?: string | null, signal?: AbortSignal) {
  const params = new URLSearchParams();
  if (query.workingCopyId) params.set('workingCopyId', query.workingCopyId);
  if (query.refs) params.set('refs', query.refs);
  if (query.remotes !== undefined) params.set('remotes', query.remotes ? '1' : '0');
  if (query.limit !== undefined) params.set('limit', String(query.limit));
  if (query.cursor) params.set('cursor', query.cursor);
  const qs = params.toString();
  return deviceRequest<GitGraphResponse>(deviceId, `${threadPath(id)}/git/graph${qs ? `?${qs}` : ''}`, { cache: 'no-store', ...(signal ? { signal } : {}) }, id);
}
/** Older devices return 404, 501, or 400 "unknown Git action" for `/git/graph`; callers fall back to the flat list. */
export function isGitGraphUnsupported(error: unknown) {
  return error instanceof ApiError && (
    error.statusCode === 404
    || error.statusCode === 501
    || (error.statusCode === 400 && /unknown git action/i.test(error.message))
  );
}

export interface TurnCheckpoint {
  turnId: string; turnIndex: number; status: string; startedAt: string; completedAt?: string;
  workingCopies: { workingCopyId: string; available: boolean; reason?: string; files: number; additions: number; deletions: number }[];
}
export interface GitBranchWorktree {
  path: string;
  directoryName: string;
  workingCopyId?: string | null | undefined;
  threadId?: string | null | undefined;
  threadTitle?: string | null | undefined;
}
export interface GitBranchEntry {
  name: string;
  upstream?: string | null | undefined;
  ahead: number;
  behind: number;
  lastCommitAt?: string | undefined;
  remote: boolean;
  checkedOutIn?: GitBranchWorktree | null | undefined;
}
export interface GitBranches { current: string | null; detached: boolean; branches: GitBranchEntry[] }
export interface GitStash { oid: string; name: string; subject: string; createdAt: string }
export interface GitStashes { workingCopyId: string; stashes: GitStash[]; truncated: boolean }
export function fetchCheckpoints(id: string, deviceId?: string | null, signal?: AbortSignal) {
  return deviceRequest<{ turns: TurnCheckpoint[] }>(deviceId, `${threadPath(id)}/checkpoints`, { cache: 'no-store', ...(signal ? { signal } : {}) }, id);
}
export function fetchGitBranches(id: string, workingCopyId: string, deviceId?: string | null) {
  return deviceRequest<GitBranches>(deviceId, `${threadPath(id)}/git/branches?${new URLSearchParams({ workingCopyId })}`, { cache: 'no-store' }, id);
}
export function fetchGitStashes(id: string, workingCopyId: string, deviceId?: string | null) {
  return deviceRequest<GitStashes>(deviceId, `${threadPath(id)}/git/stashes?${new URLSearchParams({ workingCopyId })}`, { cache: 'no-store' }, id);
}
export function forgetMissingWorkingCopy(id: string, workingCopyId: string, deviceId?: string | null) {
  return deviceRequest<{ removed: boolean; workingCopyId: string }>(
    deviceId,
    `${threadPath(id)}/git/forgetWorkingCopy`,
    { method: 'POST', body: JSON.stringify({ workingCopyId }) },
    id,
  );
}
export async function gitWrite<T = { status: GitStatus }>(id: string, action: string, input: Record<string, unknown>, deviceId?: string | null) {
  const send = () => deviceRequest<T>(deviceId, `${threadPath(id)}/${action}`, { method: 'POST', body: JSON.stringify(input) }, id);
  try { return await send(); }
  catch (error) {
    // A definitive refusal before any write is safe to retry once while the
    // thread finishes a capability load or its turn settlement.
    if (!(error instanceof ApiError) || error.statusCode !== 409 || error.payload.code !== 'checkpoint_busy' || !['checkpoints/restore', 'checkpoints/undo'].includes(action)) throw error;
    await new Promise(resolve => setTimeout(resolve, 750));
    return send();
  }
}
