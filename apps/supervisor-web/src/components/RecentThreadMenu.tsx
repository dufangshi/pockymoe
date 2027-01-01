import { useHostScope } from '../lib/hostCapabilities';
import { narrationQuery } from '../lib/transcriptPreferences';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronRight, Copy, ExternalLink, Folder, FolderInput, FolderOutput, FolderPlus, MoreHorizontal, Pencil, Share2, Star, Trash2, TriangleAlert, X } from 'lucide-react';
import type { ThreadDetailDto, ThreadGlanceDto } from '@pockymoe/shared';
import { copyText, StatusMark, ThreadGlanceDetails, navigationStatusLabel, useMenuKeyboard, type TabFolderActions, type ThreadMenuContext, type ThreadRowActions, type WorkbenchThread } from '@pockymoe/thread-ui';
import { fetchRelayAccess, isInvisibleThreadError, relayModeActive, request } from '../lib/api';
import { RenameDialog } from './RenameDialog';
import { ConfirmDialog } from './ConfirmDialog';
import { ThreadShareDialog } from './ThreadShareDialog';
import { threadsHref } from '../lib/relayRoutes';
import { loadThreadGlance } from '../lib/threadGlance';

/** What the desktop shows in a row's hover card (`ThreadGlanceCards`), where nothing
    hovers. Its room is held from the start: the items below stay under the finger. */
function MenuGlance({ thread }: { thread: WorkbenchThread }) {
  const [glance, setGlance] = useState<ThreadGlanceDto | null>(null);
  useEffect(() => {
    let current = true;
    void loadThreadGlance(thread.key, thread.status).then(value => { if (current) setGlance(value); }, () => undefined);
    return () => { current = false; };
  }, [thread.key, thread.status]);
  return <div className="recent-thread-menu-glance" role="presentation">
    <div className="thread-glance-line"><StatusMark status={thread.status} label="" /><span>{[navigationStatusLabel(thread.status), thread.subtitle].filter(Boolean).join(' · ')}</span></div>
    {glance ? <ThreadGlanceDetails glance={glance} /> : null}
  </div>;
}

/** An open conversation's folder: into one, into another, or out. The folders open
    in place, under the item; with none yet, the item makes the first. */
function FolderItems({ folders, onDone }: { folders: TabFolderActions; onDone: () => void }) {
  const [open, setOpen] = useState(false);
  const run = (action: () => void) => () => { onDone(); action(); };
  const create = <button role="menuitem" onClick={run(folders.create)}><FolderPlus data-icon="new-folder" size={15} />{translate("workbench.newTabFolder")}</button>;
  return <>
    {folders.list.length === 0 ? create : <>
      <button role="menuitem" aria-expanded={open} onClick={() => setOpen(!open)}><FolderInput data-icon="move-to-folder" size={15} />
        {translate(folders.current ? "workbench.moveTabToFolder" : "workbench.addTabToFolder")}<ChevronRight className="recent-thread-menu-expand" aria-hidden="true" size={13} /></button>
      {open && <div role="group" className="recent-thread-menu-folders" aria-label={translate("workbench.addTabToFolder")}>
        {folders.list.map(folder => <button key={folder.key} role="menuitemradio" aria-checked={folder.key === folders.current} disabled={folder.key === folders.current} title={folder.name}
          onClick={run(() => folders.moveTo(folder.key))}>{folder.key === folders.current ? <Check size={15} /> : <Folder data-icon="folder" size={15} />}<span>{folder.name}</span></button>)}
        {create}
      </div>}
    </>}
    {folders.moveOut && <button role="menuitem" onClick={run(folders.moveOut)}><FolderOutput data-icon="remove-from-folder" size={15} />{translate("workbench.removeTabFromFolder")}</button>}
  </>;
}

/** A thread's menu. With `context` it opens where the thread was right-clicked
    (a tab or a row), has no ⋯ button of its own, and reports when it is done.
    `row` adds its row's own items: an open conversation in a phone's drawer is
    taken off that list here (the row has no ✕). */
export function RecentThreadMenu({ thread, onFavorite, onRenamed, onRemoved, onNavigate, currentKey, hrefAfterRemoving, context, row }: {
  thread: WorkbenchThread;
  context?: ThreadMenuContext | undefined;
  row?: ThreadRowActions | undefined;
  onFavorite: (key: string) => Promise<void>;
  onRenamed: (key: string, title: string) => Promise<void>;
  onRemoved: (key: string) => Promise<void>;
  currentKey: string;
  /** Where to go when deleting this thread takes away the open page (null: stay);
      without it, deleting the open thread goes to its workspace's list. */
  hrefAfterRemoving?: ((key: string) => string | null) | undefined;
  onNavigate: (href: string, options?: { replace?: boolean }) => void;
}) {
  useI18n();
  const hostScope = useHostScope();
  const place = (left: number, top: number) => ({ left: Math.min(Math.max(8, left), innerWidth - 268), top: Math.max(8, Math.min(top, innerHeight - 340)) });
  const [position, setPosition] = useState<{ top: number; left: number } | null>(() => context ? place(context.x, context.y) : null);
  const [detail, setDetail] = useState<ThreadDetailDto | null>(null);
  const [owner, setOwner] = useState(false);
  const [notice, setNotice] = useState('');
  const [renaming, setRenaming] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [sharing, setSharing] = useState(false);
  const [title, setTitle] = useState(thread.title);
  const [busy, setBusy] = useState(false);
  // Copy feedback shows on the item that copied, as in every other menu.
  const [copied, setCopied] = useState<{ key: string; state: 'copied' | 'failed' } | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const split = thread.key.indexOf(':');
  const device = thread.key.slice(0, split);
  const id = thread.key.slice(split + 1);
  const base = `${device === 'local' ? '' : `relay/devices/${encodeURIComponent(device)}/`}api/threads/${encodeURIComponent(id)}`;
  useEffect(() => {
    if (!position) return;
    let active = true;
    setNotice(''); setDetail(null); setOwner(false); setCopied(null);
    void Promise.all([
      request<ThreadDetailDto>(`${base}?view=summary&limit=1&compact=1${narrationQuery()}`),
      device === 'local' ? Promise.resolve({ kind: 'owner' }) : fetchRelayAccess({ deviceId: device, threadId: id }),
    ]).then(([value, access]) => { if (active) { setDetail(value); setOwner(access.kind === 'owner'); } })
      .catch(error => { if (active && hostScope && isInvisibleThreadError(error)) { void onRemoved(thread.key); setPosition(null); return; } if (active) setNotice(translate("workbench.deviceUnavailableYouCanStillManageThis")); });
    const close = (event: Event) => {
      if (event.type === 'keydown' && (event as KeyboardEvent).key !== 'Escape') return;
      if (event.type === 'pointerdown' && (menu.current?.contains(event.target as Node) || trigger.current?.contains(event.target as Node))) return;
      setPosition(null);
      if (event.type === 'keydown') (trigger.current ?? context?.returnFocus)?.focus();
    };
    // The menu belongs to its row: scrolling the list away closes it.
    const anchor = trigger.current ?? context?.returnFocus;
    let anchorBox = anchor?.getBoundingClientRect();
    const scroll = (event: Event) => {
      if (event.target instanceof Node && menu.current?.contains(event.target)) return;
      const box = anchor?.getBoundingClientRect();
      if (!box || !anchorBox) { setPosition(null); return; }
      if (box.x === anchorBox.x && box.y === anchorBox.y) return;
      // Follow a visible button as its list scrolls or settles after font loading.
      // A context menu closes when its row moves; it has no button anchor.
      if (context || box.bottom < 0 || box.top > innerHeight) setPosition(null);
      else setPosition(place(box.right - 260, box.bottom + 6));
      anchorBox = box;
    };
    document.addEventListener('pointerdown', close);
    document.addEventListener('keydown', close);
    window.addEventListener('resize', close);
    window.addEventListener('scroll', scroll, true);
    menu.current?.querySelector('button')?.focus({ preventScroll: true });
    return () => { active = false; document.removeEventListener('pointerdown', close); document.removeEventListener('keydown', close); window.removeEventListener('resize', close); window.removeEventListener('scroll', scroll, true); };
  }, [Boolean(position), base, device, id]);
  // The whole menu stays on screen: one that would run past the bottom (its items
  // arrive with the thread's details) moves up, without moving its anchor.
  const [lift, setLift] = useState(0);
  useLayoutEffect(() => {
    const node = menu.current;
    if (!node || !position) { setLift(0); return; }
    setLift(Math.max(0, Math.min(position.top + node.offsetHeight - (innerHeight - 8), position.top - 8)));
  });
  useMenuKeyboard(menu, Boolean(position), (restore) => { setPosition(null); if (restore) (trigger.current ?? context?.returnFocus)?.focus(); }, 'button:not([disabled])');
  // Opened from a right-click, it is done once its menu and any window it opened close.
  const dismiss = useRef(context?.onClose);
  dismiss.current = context?.onClose;
  useEffect(() => {
    if (context && !position && !renaming && !deleting && !sharing) dismiss.current?.();
  }, [Boolean(context), position, renaming, deleting, sharing]);
  // The thread page's rule: only the owner shares, and only a device opened
  // through the relay account (a direct Supervisor has no relay to share through).
  const canShare = owner && !hostScope && device !== 'local' && relayModeActive();
  const shareTarget = detail && canShare ? {
    deviceId: device,
    threadId: id,
    threadTitle: detail.thread.title,
    workspaceId: detail.workspace?.id ?? detail.thread.workspaceId ?? null,
    workspaceLabel: detail.workspace?.label ?? null,
  } : null;
  const copyItem = (key: string, label: string, text: string | null | undefined) => {
    const state = copied?.key === key ? copied.state : null;
    return (
      <button role="menuitem" data-copy-state={state ?? undefined} disabled={!text} onClick={async () => {
        if (!text) return;
        const ok = await copyText(text);
        setCopied({ key, state: ok ? 'copied' : 'failed' });
        if (ok) window.setTimeout(() => { setCopied(null); setPosition(null); }, 700);
      }}>
        {state === 'copied' ? <Check size={15} /> : state === 'failed' ? <TriangleAlert size={15} /> : <Copy data-icon="copy" size={15} />}
        {state ? translate(state === 'copied' ? 'common.copied' : 'common.copyFailed') : label}
      </button>
    );
  };
  return <>
    {!context && <button ref={trigger} className="recent-thread-actions" aria-label={translate("workbench.actionsFor", { value1: thread.title })} aria-expanded={!!position} aria-haspopup="menu" onClick={() => {
      if (position) { setPosition(null); return; }
      const box = trigger.current!.getBoundingClientRect();
      setPosition(place(box.right - 260, box.bottom + 6));
    }}><MoreHorizontal data-icon="more" size={16} /></button>}
    {/* A menu (ui-principles §3): menu items, arrow keys, Esc returns focus. */}
    {position && createPortal(<div ref={menu} role="menu" aria-label={translate("workbench.threadActions", { value1: thread.title })} className="recent-thread-menu" style={{ left: position.left, top: position.top - lift }}>
      <p className="recent-thread-menu-title" role="presentation">{thread.title}</p>
      {!context && window.matchMedia?.('(max-width: 639px), (hover: none)').matches ? <MenuGlance thread={thread} /> : null}
      <button role="menuitem" disabled={busy} onClick={async () => { setBusy(true); try { await onFavorite(thread.key); setPosition(null); } finally { setBusy(false); } }}><Star data-icon="shortcut" size={15} fill={thread.favorite ? 'currentColor' : 'none'} />{thread.favorite ? translate("workbench.unstarThread") : translate("workbench.starThread")}</button>
      <button role="menuitem" onClick={() => { setPosition(null); onNavigate(thread.href); }}><ExternalLink data-icon="open" size={15} />{translate("workbench.openThread")}</button>
      {/* Labelled, so an agent it is pasted to knows what it is (the Pockymoe
          skill says how to read that thread); another device's thread carries
          its device, as the CLI addresses it. */}
      {copyItem('pockymoe', translate("workbench.copyPockymoeSessionID"), `pockymoe_session_id: ${device === 'local' ? id : `${device}/${id}`}`)}
      {copyItem('harness', translate("workbench.copyHarnessSessionID"), detail?.thread.providerSessionId)}
      {detail?.thread.providerSessionId && (detail.thread.agentId === 'codex' || detail.thread.provider === 'codex') && copyItem('codex', translate("workbench.copyCodexDeeplink"), `codex://threads/${encodeURIComponent(detail.thread.providerSessionId)}`)}
      {shareTarget && <button role="menuitem" onClick={() => { setNotice(''); setPosition(null); setSharing(true); }}><Share2 data-icon="share" size={15} />{translate("sharing.shareThread")}</button>}
      {owner && <button role="menuitem" onClick={() => { setTitle(detail?.thread.title ?? thread.title); setNotice(''); setPosition(null); setRenaming(true); }}><Pencil data-icon="rename" size={15} />{translate("workbench.renameThread")}</button>}
      {/* An open conversation, on a tab or in a phone's list: which folder holds it. */}
      {(context?.tab?.folders ?? row?.folders) && <>
        <div role="separator" className="recent-thread-menu-separator" />
        <FolderItems folders={(context?.tab?.folders ?? row?.folders)!} onDone={() => setPosition(null)} />
      </>}
      {/* From an editor tab: close it or its neighbours, kept apart from Delete. */}
      {context?.tab && <>
        <div role="separator" className="recent-thread-menu-separator" />
        <button role="menuitem" onClick={() => { setPosition(null); context.tab!.close(); }}><X data-icon="close" size={15} />{translate("workbench.closeThisTab")}</button>
        {context.tab.closeOthers && <button role="menuitem" onClick={() => { setPosition(null); context.tab!.closeOthers!(); }}><span className="recent-thread-menu-spacer" aria-hidden="true" />{translate("workbench.closeOtherTabs")}</button>}
        {context.tab.closeRight && <button role="menuitem" onClick={() => { setPosition(null); context.tab!.closeRight!(); }}><span className="recent-thread-menu-spacer" aria-hidden="true" />{translate("workbench.closeTabsToTheRight")}</button>}
      </>}
      {/* From an open conversation's row: take it off the open list, as ✕ on a tab does. */}
      {row?.close && <>
        <div role="separator" className="recent-thread-menu-separator" />
        <button role="menuitem" onClick={() => { setPosition(null); row.close!(); }}><X data-icon="close" size={15} />{translate("workbench.removeFromOpenThreads")}</button>
      </>}
      {owner && <>
        {(context?.tab || row?.close) && <div role="separator" className="recent-thread-menu-separator" />}
        <button role="menuitem" className="recent-thread-delete" onClick={() => { setNotice(''); setPosition(null); setDeleting(true); }}><Trash2 data-icon="delete" size={15} />{translate("workbench.deleteThread")}</button>
      </>}
      {notice && <p role="status">{notice}</p>}
    </div>, document.body)}
    <RenameDialog open={renaming} title={translate("workbench.renameThread")} label={translate("workbench.threadTitle")} value={title} busy={busy} error={notice} onChange={setTitle} onCancel={() => setRenaming(false)} onSubmit={async () => {
      setBusy(true); setNotice('');
      try { await request(base, { method: 'PATCH', body: JSON.stringify({ title: title.trim() }) }); await onRenamed(thread.key, title.trim()); setRenaming(false); }
      catch (error) { setNotice(error instanceof Error ? error.message : translate("workbench.couldNotRenameThread")); }
      finally { setBusy(false); }
    }} />
    <ThreadShareDialog target={shareTarget} open={sharing} onClose={() => { setSharing(false); (trigger.current ?? context?.returnFocus)?.focus(); }} />
    <ConfirmDialog open={deleting} title={translate("workbench.deleteThread_c8f2c4")} description={translate("workbench.deleteAndItsPockymoeHistoryThis", { value1: thread.title })} busy={busy} error={notice} onCancel={() => setDeleting(false)} onConfirm={async () => {
      setBusy(true); setNotice('');
      try {
        await request(base, { method: 'DELETE' });
        const leave = hrefAfterRemoving ? hrefAfterRemoving(thread.key)
          : thread.key === currentKey ? threadsHref(detail?.thread.workspaceId, device === 'local' ? null : device) : null;
        if (leave) onNavigate(leave, { replace: true });
        await onRemoved(thread.key);
        setDeleting(false);
      } catch (error) { setNotice(error instanceof Error ? error.message : translate("workbench.couldNotDeleteThread")); }
      finally { setBusy(false); }
    }} />
  </>;
}
