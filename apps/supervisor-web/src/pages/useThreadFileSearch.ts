import { useMemo } from 'react';
import type { ComposerFileSearch } from '@pockymoe/thread-ui';
import { ApiError, searchThreadFiles } from '../lib/api';

/** The composer's `@` search for one thread, or nothing where this reader may
    not read its files. An older device, or a refusal the page did not foresee,
    answers null from then on, so the list never opens and nothing is asked again. */
export function useThreadFileSearch({ threadId, deviceId, enabled }: {
  threadId: string | undefined;
  deviceId: string | null;
  enabled: boolean;
}): ComposerFileSearch | undefined {
  return useMemo(() => {
    if (!threadId || !enabled) return undefined;
    let unsupported = false;
    return async (query, signal) => {
      if (unsupported) return null;
      try {
        const found: unknown = await searchThreadFiles(threadId, query, signal, deviceId);
        const files = (found as { files?: unknown } | null)?.files;
        if (Array.isArray(files)) return files.filter((file): file is { path: string } => typeof (file as { path?: unknown })?.path === 'string');
      } catch (error) {
        // A dropped connection or a busy device: the next letter asks again.
        if (!(error instanceof ApiError) || error.statusCode >= 500 || error.statusCode === 408 || error.statusCode === 429) throw error;
      }
      unsupported = true;
      return null;
    };
  }, [threadId, deviceId, enabled]);
}
