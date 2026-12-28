import { useEffect, useState } from 'react';
import type { ComposerBranch } from '@pockymoe/thread-ui';
import { fetchThreadWorkingContext, type ThreadWorkingContext } from '../lib/gitApi';

const SETTLE_MS = 400;

/** The branch line's facts: the checkout the thread's agent works in, or null
    when it is not in a repository. */
export function composerBranchOf(context: ThreadWorkingContext): Omit<ComposerBranch, 'onOpen'> | null {
  const copy = context.workingCopies.find(entry => entry.id === context.primaryWorkingCopyId);
  const name = copy?.branch ?? copy?.head?.slice(0, 8);
  if (!copy || !name || copy.exists === false) return null;
  const main = copy.repositoryPath?.replace(/[\\/]+$/, '');
  const path = copy.path.replace(/[\\/]+$/, '');
  return { name, worktree: main && main !== path ? path.split(/[\\/]/).pop() ?? null : null };
}

/** Reads the branch when a thread opens and again when `refreshKey` changes (a
    turn ended, Git changed something), never while `paused` (a turn is running). */
export function useComposerBranch({ threadId, deviceId, enabled, paused, refreshKey, onOpen }: {
  threadId: string | undefined;
  deviceId: string | null;
  enabled: boolean;
  paused: boolean;
  refreshKey: string;
  onOpen: () => void;
}): ComposerBranch | null {
  const key = enabled && threadId ? `${deviceId ?? 'local'}:${threadId}` : null;
  const [read, setRead] = useState<{ key: string; branch: Omit<ComposerBranch, 'onOpen'> | null } | null>(null);
  const known = read?.key === key;
  const wait = paused && known;
  useEffect(() => {
    if (!key || !threadId || wait) return;
    const request = new AbortController();
    const timer = window.setTimeout(() => {
      void fetchThreadWorkingContext(threadId, deviceId, request.signal).then(
        context => { if (!request.signal.aborted) setRead({ key, branch: composerBranchOf(context) }); },
        // Quiet: the Git panel says what is wrong. A line already shown stays.
        () => undefined,
      );
    }, SETTLE_MS);
    return () => { window.clearTimeout(timer); request.abort(); };
  }, [key, threadId, deviceId, wait, refreshKey]);
  return known && read?.branch ? { ...read.branch, onOpen } : null;
}
