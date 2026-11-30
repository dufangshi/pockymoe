import { ApiError } from '../../lib/api';
import { gitText as gt } from '../../lib/gitI18n';
import { isMissingWorkingCopyError } from './gitModel';

export type GitErrorKind =
  | 'offline'
  | 'missing'
  | 'conflict'
  | 'stashPopConflict'
  | 'rejectedPush'
  | 'diverged'
  | 'overwrite'
  | 'worktreeInUse'
  | 'hook'
  | 'generate'
  | 'generic';

export interface FormattedGitError {
  kind: GitErrorKind;
  title: string;
  body: string;
  details?: string | undefined;
}

function rawErrorMessage(error: unknown): string {
  if (error instanceof ApiError) return error.message || `HTTP ${error.statusCode}`;
  if (error instanceof Error) return error.message || error.name;
  return String(error ?? '');
}

/** Remove repetitive JS / Supervisor wrapper prefixes before showing technical details. */
export function cleanGitStderr(raw: string): string {
  return raw
    .replace(/^(?:Error:\s*)+/i, '')
    .replace(/^Git operation failed:\s*/i, '')
    .trim();
}

/** True when a Git call failed because the remote device or network is offline. */
export function isDeviceOfflineError(error: unknown): boolean {
  if (error instanceof ApiError) {
    if ([502, 503, 504].includes(error.statusCode)) return true;
    return /device\s+is\s+offline|device\s+offline|relay.*offline|device\s+unreachable|not\s+connected/i.test(error.message);
  }
  if (error instanceof TypeError && /fetch|network|load failed/i.test(error.message)) {
    return true;
  }
  const msg = rawErrorMessage(error);
  return /device\s+is\s+offline|device\s+offline|failed to fetch|networkerror|err_network/i.test(msg);
}

export interface GitErrorContext {
  action?: 'commit' | 'commitAndPush' | 'generate' | 'push' | 'pull' | 'stashPop' | 'checkout' | 'abort' | 'read' | undefined;
  commitSucceededOid?: string | null | undefined;
  deviceLabel?: string | undefined;
}

/**
 * Translate raw Git / Supervisor errors into plain-language Chinese or English
 * explanations with raw stderr separated into `details` (never duplicated and
 * never exposing `Error:` or local remote paths as the headline).
 */
export function formatGitError(
  error: unknown,
  context: GitErrorContext = {},
): FormattedGitError {
  const raw = rawErrorMessage(error);
  const cleaned = cleanGitStderr(raw);
  const details = cleaned || undefined;

  if (isDeviceOfflineError(error)) {
    return {
      kind: 'offline',
      title: context.deviceLabel
        ? gt('offlineTitleNamed', { name: context.deviceLabel })
        : gt('offlineTitle'),
      body: gt('offlineBody'),
      ...(details ? { details } : {}),
    };
  }

  if (isMissingWorkingCopyError(error)) {
    return {
      kind: 'missing',
      title: gt('missingCopyTitle'),
      body: gt('missingCopyHint'),
      ...(details ? { details } : {}),
    };
  }

  if (/\b(?:fetch first|non-fast-forward|failed to push some refs|\[rejected\])\b/i.test(cleaned)) {
    const sha = context.commitSucceededOid?.slice(0, 7);
    return {
      kind: 'rejectedPush',
      title: sha
        ? gt('errPushRejectedAfterCommitTitle', { sha })
        : gt('errPushRejectedTitle'),
      body: gt('errPushRejectedBody'),
      ...(details ? { details } : {}),
    };
  }

  if (/not possible to fast-forward|diverging branches|cannot fast-forward/i.test(cleaned)) {
    return {
      kind: 'diverged',
      title: gt('errDivergedTitle'),
      body: gt('errDivergedBody'),
      ...(details ? { details } : {}),
    };
  }

  if (/already used by worktree at|already checked out at/i.test(cleaned)) {
    return {
      kind: 'worktreeInUse',
      title: gt('errWorktreeInUseTitle'),
      body: gt('errWorktreeInUseBody'),
      ...(details ? { details } : {}),
    };
  }

  if (/would be overwritten by (?:merge|checkout|switch)|please commit your changes or stash them/i.test(cleaned)) {
    return {
      kind: 'overwrite',
      title: gt('errOverwriteTitle'),
      body: gt('errOverwriteBody'),
      ...(details ? { details } : {}),
    };
  }

  if (
    context.action === 'stashPop'
    || /stash entry is kept in case you need it again/i.test(cleaned)
  ) {
    return {
      kind: 'stashPopConflict',
      title: gt('stashPopConflictTitle'),
      body: gt('stashPopConflictBody'),
      ...(details ? { details } : {}),
    };
  }

  if (/unmerged files|unresolved conflict|fix conflicts and then commit|need to resolve your current index first|CONFLICT \(/i.test(cleaned)) {
    return {
      kind: 'conflict',
      title: gt('errConflictsTitle'),
      body: gt('errConflictsBody'),
      ...(details ? { details } : {}),
    };
  }

  if (/pre-commit|commit-msg|prepare-commit-msg|pre-push|hook declined|hook failed|husky|lint-staged|lefthook/i.test(cleaned)) {
    return {
      kind: 'hook',
      title: gt('errHookTitle'),
      body: gt('errHookBody'),
      ...(details ? { details } : {}),
    };
  }

  if (context.action === 'generate' || /one-shot text generation|commit message generation/i.test(cleaned)) {
    return {
      kind: 'generate',
      title: gt('errGenerateTitle'),
      body: gt('errGenerateBody'),
      ...(details ? { details } : {}),
    };
  }

  return {
    kind: 'generic',
    title: gt('errGenericTitle'),
    body: gt('errGenericBody'),
    ...(details ? { details } : {}),
  };
}
