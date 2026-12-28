import { useEffect, useState, type ReactNode } from 'react';
import type { SearchMode } from '@pockymoe/thread-ui';
import type { GlobalConversationSearchMatch } from '../lib/api';
import { threadHref } from '../lib/relayRoutes';
import { ConversationSearch } from './ConversationSearch';

/** Where a hit in another thread opens: at its message, when it is one. */
export function searchHitHref(match: Pick<GlobalConversationSearchMatch, 'threadId' | 'turnId' | 'itemId'>, query: string, deviceId: string | null) {
  const params = new URLSearchParams();
  if (match.turnId && match.itemId) {
    params.set('searchTurn', match.turnId); params.set('searchItem', match.itemId);
    if (query) params.set('searchQuery', query);
  }
  return `${threadHref(match.threadId, deviceId)}${params.size ? `?${params}` : ''}`;
}

/** The search field of a page without an open thread, as workbench options:
    always the palette, since there is no thread to find in. */
export function usePageSearch({ deviceId, deviceLabel, workspaceId = '', allowGlobal, onNavigate, enabled = true }: {
  deviceId: string | null;
  deviceLabel: string;
  workspaceId?: string | undefined;
  allowGlobal: boolean;
  onNavigate: (href: string) => void;
  /** False while the page is kept mounted out of sight: the field closes. */
  enabled?: boolean;
}): { onSearch: (mode?: SearchMode) => void; searchOpen: boolean; search: ReactNode } {
  const [searchOpen, setSearchOpen] = useState(false);
  useEffect(() => { if (!enabled) setSearchOpen(false); }, [enabled]);
  return {
    onSearch: () => setSearchOpen(true),
    searchOpen,
    search: <ConversationSearch threadId="" workspaceId={workspaceId} deviceId={deviceId} deviceLabel={deviceLabel} allowGlobal={allowGlobal} turns={[]}
      open={searchOpen} mode="palette" onOpen={() => setSearchOpen(true)} onClose={() => setSearchOpen(false)}
      onSelect={() => undefined} onNavigate={(match, query) => onNavigate(searchHitHref(match, query, deviceId))} />,
  };
}
