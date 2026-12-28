import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Check, ChevronDown, Download, EyeOff, FileClock, FileText, FolderOpen, FolderPlus, Lock, MessageSquarePlus, Pencil, Pin, PinOff, RefreshCw } from 'lucide-react';
import { confirmAsync, confirmWorkspaceDocumentLeave, ErrorMark, MiddleName, PathChip, relativeWorkspacePath, ThreadGraphWorkspacePanel, type ThreadGraphWorkspacePanelProps, type ThreadWorkspaceAdapter } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { ApiError, deviceRequest } from '../lib/api';
import { threadFileLabel } from '../lib/threadFilesI18n';
import './thread-files.css';

type Root = { path: string; source: 'workspace' | 'pin' | 'worktree' | 'observed' | 'candidate'; editable?: boolean };
type Index = { roots: Root[]; artifacts: string[] };
type Props = ThreadGraphWorkspacePanelProps & { device: string; owner: boolean; quote?: ((text:string) => void) | undefined; file?: string | null; publication?: number | undefined };
const nameOf = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
const absolute = (path: string) => /^(?:\/|[a-z]:[\\/])/i.test(path);

function folderAdapter(base: ThreadWorkspaceAdapter, device: string, thread: string, url: string, root: string, editable: boolean): ThreadWorkspaceAdapter {
  const request = <Result,>(action: string, path: string, init?: RequestInit) =>
    deviceRequest<Result>(device, `${url}/${action}?${new URLSearchParams({ root, path })}`, { cache: 'no-store', ...init }, thread);
  const resolve = (path: string) => absolute(path) ? path : `${root.replace(/[\\/]+$/, '')}/${path}`;
  return {
    resourceScopeKey: JSON.stringify([base.resourceScopeKey, root]),
    listTree: input => request('tree', input.path ?? ''),
    readFile: input => base.readFile({ ...input, path: resolve(input.path) }),
    getRawFileUrl: input => base.getRawFileUrl!({ ...input, path: resolve(input.path) }),
    readRawFile: input => base.readRawFile!({ ...input, path: resolve(input.path) }),
    downloadNode: input => base.downloadNode!({ ...input, path: resolve(input.path) }),
    ...(base.statLinkedFile ? { statLinkedFile: base.statLinkedFile } : {}),
    ...(editable ? {
      readDocument: input => request('document', input.path, input.signal ? { signal: input.signal } : {}),
      getSaveOperation: input => request('operation', input.operationId),
      saveDocument: async ({ threadId: _thread, workspaceId: _workspace, ...input }) => {
        try { return await request<Awaited<ReturnType<NonNullable<ThreadWorkspaceAdapter['saveDocument']>>>>('save', '', { method: 'POST', body: JSON.stringify(input) }); }
        catch (error) {
          if (!(error instanceof ApiError) || error.statusCode >= 500) throw error;
          return { status: 'failedBeforeWrite', operationId: input.operationId, draftRevision: input.draftRevision, path: input.path, code: error.payload.code, message: error.payload.message };
        }
      },
    } satisfies Partial<ThreadWorkspaceAdapter> : {}),
  };
}

export function ThreadFiles({ device, owner, quote, file, publication, ...props }: Props) {
  const { locale } = useI18n();
  const label = threadFileLabel(locale);
  const { detail, workspaceAdapter: base, focusPathRequest } = props;
  const fileTab = Boolean(props.fileTab);
  const thread = detail.thread.id;
  const url = `api/threads/${encodeURIComponent(thread)}/file-locations`;
  const [index, setIndex] = useState<Index | null>(null);
  const [panel, setPanel] = useState<'folders' | 'artifacts' | 'add' | null>(null);
  const [folder, setFolder] = useState('');
  const [input, setInput] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [focus, setFocus] = useState(focusPathRequest);
  const header = useRef<HTMLDivElement>(null);
  const [selection,setSelection] = useState('');
  const canQuoteSelection = Boolean(quote && file && !props.renderPreview);
  useEffect(() => {
    setSelection('');
    if (!canQuoteSelection) return;
    const update = () => {
      const range = window.getSelection();
      const surface = header.current?.closest('.workbench-tool-target');
      const preview = range?.anchorNode?.parentElement?.closest('.thread-graph-code-preview,.thread-graph-markdown-preview');
      setSelection(preview && surface?.contains(preview) && preview.contains(range?.focusNode ?? null) ? range!.toString().slice(0,8000) : '');
    };
    document.addEventListener('selectionchange', update);
    return () => document.removeEventListener('selectionchange', update);
  }, [file, canQuoteSelection]);
  const sequence = useRef(0);
  const refresh = useCallback(async () => {
    const latest = ++sequence.current;
    setBusy(true);
    setError('');
    try {
      const next = await deviceRequest<Index>(device, `${url}/index`, { cache: 'no-store' }, thread);
      if (latest === sequence.current && next?.roots?.length) setIndex(next);
    } catch (caught) {
      if (latest === sequence.current && !(caught instanceof ApiError && [404,501].includes(caught.statusCode))) setError(String(caught));
    } finally { if (latest === sequence.current) setBusy(false); }
  }, [device, thread, url]);
  useEffect(() => {
    if (!owner) return;
    void refresh();
    return () => { sequence.current++; };
  }, [owner, refresh, detail.thread.status, publication]);
  const roots = index?.roots;
  const active = roots?.find(entry => entry.path === folder) ?? roots?.[0];
  const external = active && active.source !== 'workspace' ? active.path : '';
  const editable = Boolean(active?.editable);
  const adapter = useMemo(() => external && base ? folderAdapter(base, device, thread, url, external, editable) : base,
    [external, base, device, thread, url, editable]);
  const choose = useCallback((path: string, request: Props['focusPathRequest'] = null) => {
    // A file's own tab shows one file and leaves every draft where it is.
    if (!fileTab && path !== active?.path && !confirmWorkspaceDocumentLeave()) return;
    setPanel(null);
    setFolder(path);
    setFocus(request);
  }, [active?.path, fileTab]);
  const open = useCallback((request: NonNullable<Props['focusPathRequest']>) => {
    const root = absolute(request.path) && roots?.filter(entry => relativeWorkspacePath(request.path, entry.path) !== null)
      .sort((left, right) => right.path.length - left.path.length)[0];
    choose(root ? root.path : detail.workspace.absPath, request);
  }, [roots, choose, detail.workspace.absPath]);
  const handled = useRef<number | null>(null);
  useEffect(() => {
    if (!focusPathRequest || !roots || handled.current === focusPathRequest.requestId) return;
    handled.current = focusPathRequest.requestId;
    open(focusPathRequest);
  }, [focusPathRequest, roots, open]);
  const change = async (action: string, path: string) => {
    if (!confirmWorkspaceDocumentLeave()) return;
    if (action === 'edit' && !await confirmAsync({ title: label('Allow editing in this folder?'), description: path, confirmLabel: label('Allow editing') })) return;
    setBusy(true);
    try {
      const result = await deviceRequest<{ path: string }>(device, `${url}/${action}`, { method: 'POST', body: JSON.stringify({ path }) }, thread);
      await refresh();
      setInput('');
      choose(action === 'hide' || action === 'remove' ? '' : result.path);
    } catch (caught) { setError(String(caught)); setBusy(false); }
  };
  const inFolder = (path: string) => external && !absolute(path) ? `${external}/${path}` : path;
  if (!owner || !base || !index || !active) return <>{error && <div className="thread-files"><ErrorMark message={error} /></div>}<ThreadGraphWorkspacePanel key="" {...props} /></>;
  const toggle = (target: typeof panel) => setPanel(panel === target ? null : target);
  const titles = { workspace: label('Workspace'), pin: label('Pinned'), worktree: 'Worktree', observed: label('Thread folder'), candidate: label('Suggested') };
  const add = label('Add folder');
  const recent = label('Recent outputs');
  const readOnly = label('Read only');
  return <>
    <div ref={header} className="thread-files" hidden={Boolean(props.renderPreview) || fileTab} onKeyDown={event => { if (event.key === 'Escape' && panel) { event.stopPropagation(); setPanel(null); } }}>
      <div className="tf-row">
        <button type="button" className="tf-name" title={active.path} aria-expanded={panel === 'folders'} onClick={() => toggle('folders')}>
          <FolderOpen /><MiddleName name={nameOf(active.path)} />{external && !editable && <Lock aria-label={readOnly} />}<ChevronDown />
        </button>
        {index.artifacts.length > 0 && <button type="button" title={recent} aria-expanded={panel === 'artifacts'} onClick={() => toggle('artifacts')}><FileClock />{recent} · {index.artifacts.length}</button>}
        {file && quote && <button type="button" title={label(selection ? 'Add selection to draft' : 'Add file to draft')} aria-label={label(selection ? 'Add selection to draft' : 'Add file to draft')}
          onMouseDown={event => event.preventDefault()} onClick={() => quote(selection ? `${file}\n${selection.split('\n').map(line => `> ${line}`).join('\n')}` : file)}><MessageSquarePlus /></button>}
        <button type="button" title={add} aria-label={add} aria-expanded={panel === 'add'} onClick={() => toggle('add')}><FolderPlus /></button>
        <button type="button" title={label('Refresh folders and outputs')} disabled={busy} onClick={() => void refresh()}><RefreshCw /></button>
        {error && <ErrorMark message={error} />}
      </div>
      {panel === 'add' && <form className="tf-row" onSubmit={event => { event.preventDefault(); void change('pin', input.trim()); }}>
        <input type="text" autoFocus aria-label={label('Absolute path')} placeholder={label('Absolute folder path')} value={input} onChange={event => setInput(event.target.value)} />
        <button type="submit" title={add} disabled={busy || !input.trim()}><Check /></button>
      </form>}
      {panel === 'folders' && <div className="tf-list">
        {index.roots.map(entry => <div className="tf-row" key={entry.path}>
          <button type="button" className="tf-name" aria-pressed={active.path === entry.path} title={entry.path} onClick={() => choose(entry.path)}>
            <FolderOpen /><MiddleName name={entry.path} /><small>{titles[entry.source]}</small>
          </button>
          {entry.source !== 'workspace' && <>
            <button type="button" disabled={busy} title={entry.editable ? label('Make read only') : label('Allow editing')} onClick={() => void change(entry.editable ? 'pin' : 'edit', entry.path)}>{entry.editable ? <Lock /> : <Pencil />}</button>
            {entry.source !== 'worktree' && <button type="button" disabled={busy} title={entry.source === 'pin' ? label('Unpin') : label('Pin')} onClick={() => void change(entry.source === 'pin' ? 'remove' : 'pin', entry.path)}>{entry.source === 'pin' ? <PinOff /> : <Pin />}</button>}
            <button type="button" disabled={busy} title={label('Hide folder')} onClick={() => void change('hide', entry.path)}><EyeOff /></button>
          </>}
        </div>)}
        <PathChip path={active.path} className="workspace-path-chip" />
      </div>}
      {panel === 'artifacts' && <div className="tf-list">
        {index.artifacts.map(path => <div className="tf-row" key={path}>
          <button type="button" title={path} className="tf-name" onClick={() => open({ path, requestId: Date.now() })}><FileText /><MiddleName name={nameOf(path)} /><small>{nameOf(path.slice(0, -nameOf(path).length))}</small></button>
          <button type="button" title={label('Download')} onClick={() => void base.downloadNode?.({ threadId: thread, path, kind: 'file' })}><Download /></button>
        </div>)}
      </div>}
    </div>
    <ThreadGraphWorkspacePanel {...props} key={external} workspaceAdapter={adapter ?? null} focusPathRequest={focus ?? null}
      renderPreview={props.renderPreview && ((content, path, html) => props.renderPreview!(content, path && inFolder(path), html))}
      {...(props.onOpenInTab ? { onOpenInTab: path => props.onOpenInTab!(inFolder(path)) } : {})}
      {...(props.onFileMoved ? { onFileMoved: (from, to) => props.onFileMoved!(inFolder(from), to && inFolder(to)) } : {})}
      {...(props.fileTab ? { fileTab: { ...props.fileTab, onOpenFile: path => props.fileTab!.onOpenFile(inFolder(path)) } } : {})}
      detail={external ? { ...detail, workspace: { ...detail.workspace, id: JSON.stringify([device, detail.workspace.id, external]), label: nameOf(external), absPath: external } } : detail}
      onActiveFileChange={path => props.onActiveFileChange?.(path && external ? `${external}/${path}` : path)} />
  </>;
}
