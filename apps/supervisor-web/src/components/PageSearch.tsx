import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useLocation, useNavigate } from 'react-router-dom';
import { coveredByWindow, matchesModKey, recentConversations, useAppCommands, WorkbenchPaletteContext } from '@pockymoe/thread-ui';
import { translate } from '@pockymoe/thread-ui/i18n';
import { relayDeviceIdFromPath, threadIdFromPath } from '../lib/relayRoutes';
import type { ThreadDto } from '@pockymoe/shared';
import { fetchThreads, relayModeActive } from '../lib/api';
import { beginOpeningThread } from '../lib/openingThread';
import { useWorkbenchNavigation } from '../pages/useWorkbenchNavigation';
import { hasPreparedThread } from '../pages/threadCaches';
import { useAppShellNav } from './AppShellNavContext';
import { ConversationSearch } from './ConversationSearch';
import { useCreateWindows } from './create/CreateWindows';
import { searchHitHref } from './usePageSearch';

/**
 * Mod+K on the pages without a workbench around them (a local browser's
 * workspaces, schedules and import): the same search field, floating at the top.
 * A page with a workbench answers first and prevents the default.
 */
export function PageSearch() {
  const [open, setOpen] = useState(false);
  const { pathname } = useLocation();
  const shell = useAppShellNav();
  const covered = useRef(false);
  covered.current = Boolean(shell?.settingsOpen || shell?.deviceSettingsOpen);
  useEffect(() => { setOpen(false); }, [pathname]);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.defaultPrevented || !matchesModKey(event) || event.altKey || event.shiftKey || event.key.toLowerCase() !== 'k') return;
      if (event.target instanceof Element && event.target.closest('.xterm, .monaco-editor, .cm-editor')) return;
      if (covered.current || document.querySelector('.matter-workbench') || coveredByWindow(document.querySelector('main'))) return;
      event.preventDefault();
      setOpen(true);
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, []);
  return open ? <FloatingSearch onClose={() => setOpen(false)} /> : null;
}

function FloatingSearch({ onClose }: { onClose: () => void }) {
  const { pathname } = useLocation();
  const navigate = useNavigate();
  const shell = useAppShellNav();
  const { openNewThread } = useCreateWindows();
  const deviceId = relayDeviceIdFromPath(pathname);
  // The relay's account pages belong to no device: there only the account's threads and actions are searched.
  const searchable = !relayModeActive() || Boolean(deviceId);
  const [threads, setThreads] = useState<ThreadDto[]>([]);
  // The rows' states; without them (or refused) the rows keep what the account last knew.
  useEffect(() => {
    if (!searchable) return;
    let active = true;
    fetchThreads(true).then(list => { if (active) setThreads(list); }).catch(() => undefined);
    return () => { active = false; };
  }, [searchable]);
  const navigation = useWorkbenchNavigation(null, threads, deviceId, undefined, { sharesDeviceThreads: true });
  const commands = useAppCommands({ onNewThread: () => openNewThread({ deviceId }), onOpenSettings: shell?.openSettings });
  const go = (href: string) => {
    const threadId = threadIdFromPath(href), device = relayDeviceIdFromPath(href);
    if (threadId && !hasPreparedThread(threadId, device)) beginOpeningThread(href);
    navigate(href);
  };
  const palette = useMemo(() => ({
    recents: recentConversations(navigation.threads, ''),
    threads: navigation.threads,
    commands: [...commands.first, ...commands.last],
    onNavigate: go,
  // The actions are new on each render of this short-lived field.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }), [navigation.threads, commands]);
  return createPortal(<div className="thread-ui-shell page-search" data-theme-effective={shell?.effectiveTheme} data-theme-mode={shell?.themeMode}>
    <div className="matter-workbench">
      <WorkbenchPaletteContext.Provider value={palette}>
        <ConversationSearch threadId="" workspaceId="" deviceId={deviceId} deviceLabel={translate('search.localDevice')} allowGlobal={searchable} turns={[]}
          open mode="palette" onOpen={() => undefined} onClose={onClose} onSelect={() => undefined}
          onNavigate={(match, query) => go(searchHitHref(match, query, deviceId))} />
      </WorkbenchPaletteContext.Provider>
    </div>
  </div>, document.body);
}
