import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { relativeWorkspacePath, type ThreadGraphWorkspacePanelProps, type WorkbenchFileTab, type WorkbenchPanelsOptions } from '@pockymoe/thread-ui';
import { translate } from '@pockymoe/thread-ui/i18n';
import { ThreadFiles } from '../components/ThreadFiles';
import { threadIdFromPath } from '../lib/relayRoutes';
import type { OpenFileTab } from '../lib/openTabs';
import { fileTabHref, type useWorkbenchNavigation } from './useWorkbenchNavigation';

/** Tabs kept as they were (scroll, view) while another is read; ones with unsaved edits always are. */
const KEPT_FILES = 5;

interface Input {
  /** Off on a phone, which has no tab strip: the address keeps the file for a wider window. */
  enabled: boolean;
  /** The conversation's own address. */
  thread: string;
  navigation: Pick<ReturnType<typeof useWorkbenchNavigation>, 'openTabs' | 'updateOpenFiles'>;
  /** What the viewer needs of the open conversation; null while it loads. */
  view: Pick<ThreadGraphWorkspacePanelProps, 'detail' | 'status' | 'plugins' | 'workspaceAdapter' | 'features'> & { device: string; owner: boolean } | null;
}

/**
 * Files open as tabs of their own, beside their conversation's tab. The list is
 * kept with the open tabs in this browser; which one is read is in the address
 * (`?file=`), so a reload, Back and a link come back to it.
 */
export function useFileTabs({ enabled, thread, navigation, view }: Input) {
  const location = useLocation();
  const navigate = useNavigate();
  const path = enabled && threadIdFromPath(location.pathname) === threadIdFromPath(thread) ? new URLSearchParams(location.search).get('file') : null;
  const current = path ? fileTabHref({ thread, path }) : null;
  const { openTabs, updateOpenFiles } = navigation;

  // An address that names a file whose tab is gone (Back after closing it, a link) opens its
  // tab again; not the one just closed or renamed, whose address is still on its way out.
  const closed = useRef<string | null>(null);
  const known = !current || openTabs.some(tab => tab.files?.some(file => file.key === current));
  const listed = openTabs.map(tab => tab.key).join('\n');
  useEffect(() => { closed.current = null; }, [current]);
  useEffect(() => {
    if (!path || known || closed.current === current) return;
    updateOpenFiles(files => files.some(file => file.thread === thread && file.path === path) ? files : [...files, { thread, path }]);
  }, [current, known, listed]);

  const [dirty, setDirty] = useState<ReadonlySet<string>>(new Set());
  const [visited, setVisited] = useState<{ thread: string; paths: string[] }>({ thread, paths: [] });
  const kept = visited.thread === thread ? visited.paths : [];
  const mounted = path && !kept.includes(path) ? [...kept, path] : kept;
  useEffect(() => {
    if (!path) return;
    setVisited(before => {
      const rest = before.thread === thread ? before.paths.filter(entry => entry !== path) : [];
      const last = rest.slice(-(KEPT_FILES - 1));
      return { thread, paths: [...rest.filter(entry => last.includes(entry) || dirty.has(entry)), path] };
    });
  }, [thread, path]);
  const [closing, setClosing] = useState<string | null>(null);

  const openInTab = useCallback((target: string) => {
    const root = view?.detail.workspace.absPath;
    const next = { thread, path: (root ? relativeWorkspacePath(target, root) : null) ?? target };
    // Beside the file it was opened from, as an editor does; else after the others.
    updateOpenFiles(files => {
      if (files.some(file => file.thread === thread && file.path === next.path)) return files;
      const at = files.findIndex(file => file.thread === thread && file.path === path);
      return at < 0 ? [...files, next] : [...files.slice(0, at + 1), next, ...files.slice(at + 1)];
    });
    navigate(fileTabHref(next));
  }, [thread, path, view?.detail.workspace.absPath, updateOpenFiles, navigate]);

  const forget = (entry: string) => {
    setVisited(before => ({ ...before, paths: before.paths.filter(other => other !== entry) }));
    setDirty(before => { if (!before.has(entry)) return before; const next = new Set(before); next.delete(entry); return next; });
    setClosing(null);
  };
  const remove = (key: string) => {
    const tab = openTabs.find(entry => entry.files?.some(file => file.key === key));
    const files = tab?.files ?? [];
    const at = files.findIndex(file => file.key === key);
    const file = files[at];
    if (!tab || !file) return;
    if (key === current) {
      closed.current = key;
      navigate(files[at + 1]?.key ?? files[at - 1]?.key ?? thread, { replace: true });
    }
    updateOpenFiles(list => list.filter(entry => fileTabHref(entry) !== key), tab.key);
    if (key === fileTabHref({ thread, path: file.path })) forget(file.path);
  };
  const removeRef = useRef(remove);
  removeRef.current = remove;
  const onCloseFile = (file: WorkbenchFileTab) => {
    if (file.key === fileTabHref({ thread, path: file.path }) && dirty.has(file.path)) {
      // The question is asked over the file it is about.
      setClosing(file.path);
      if (file.key !== current) navigate(file.key);
    } else remove(file.key);
  };

  /** Follows a file or folder renamed or deleted from the tree. */
  const onFileMoved = (from: string, to: string | null) => {
    const movedTo = (entry: string) => entry === from ? to : entry.startsWith(`${from}/`) ? to && to + entry.slice(from.length) : undefined;
    for (const file of openTabs.flatMap(tab => tab.files ?? [])) {
      if (file.key === fileTabHref({ thread, path: file.path }) && movedTo(file.path) === null) remove(file.key);
    }
    if (to === null) return;
    const next = path && movedTo(path);
    if (next) { closed.current = current; navigate(fileTabHref({ thread, path: next }), { replace: true }); }
    updateOpenFiles(files => files.some(file => file.thread === thread && movedTo(file.path)) ? files.map((file): OpenFileTab => {
      const target = file.thread === thread ? movedTo(file.path) : undefined;
      return target ? { ...file, path: target } : file;
    }) : files);
  };

  const pages = useMemo(() => new Map<string, { path: string; requestId: number }>(), [thread]);
  const request = (entry: string) => {
    let value = pages.get(entry);
    if (!value) { value = { path: entry, requestId: 1 }; pages.set(entry, value); }
    return value;
  };
  const fileView: WorkbenchPanelsOptions['fileView'] = mounted.length ? {
    shown: current,
    content: view ? mounted.map(entry => (
      <div key={entry} className="workbench-file-page" data-testid="file-tab-page" data-path={entry} hidden={entry !== path}>
        <ThreadFiles device={view.device} owner={view.owner} detail={view.detail} status={view.status} plugins={view.plugins}
          workspaceAdapter={view.workspaceAdapter ?? null} {...(view.features ? { features: view.features } : {})} focusPathRequest={request(entry)}
          fileTab={{
            onOpenFile: openInTab,
            onDirtyChange: value => setDirty(before => {
              if (before.has(entry) === value) return before;
              const next = new Set(before);
              if (value) next.add(entry); else next.delete(entry);
              return next;
            }),
            closing: closing === entry,
            onClose: () => removeRef.current(fileTabHref({ thread, path: entry })),
            onKeep: () => setClosing(null),
          }} />
      </div>
    )) : <p className="workbench-reference-status" role="status">{translate('files.loadingFilePreview')}</p>,
  } : undefined;

  return {
    currentFile: current,
    openTabs: dirty.size ? openTabs.map(tab => tab.files ? { ...tab, files: tab.files.map(file =>
      file.key === fileTabHref({ thread, path: file.path }) && dirty.has(file.path) ? { ...file, dirty: true } : file) } : tab) : openTabs,
    fileView,
    openInTab,
    onCloseFile,
    onFileMoved,
    /** Shows the conversation again, for something that points into it. */
    showConversation: () => { if (current) navigate(thread); },
  };
}
