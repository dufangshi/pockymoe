import { useEffect, useRef, useState } from 'react';
import {
  CalendarClock,
  ChevronRight,
  Code2,
  Download,
  Eye,
  FileClock,
  Frame,
  GitBranch,
  Globe,
  MessageSquarePlus,
} from 'lucide-react';
import {
  confirmAsync,
  ErrorMark,
  getDirtyWorkspaceDocumentCount,
  GraphHtmlPreview,
  MiddleName,
  relativeWorkspacePath,
  Select,
  type ThreadWorkspaceAdapter,
  type WorkspaceDocumentSnapshot,
} from '@pockymoe/thread-ui';
import { FormDialog } from './FormDialog';
import { formatDate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ManagedObjectMenu, useManagedObjectMenu, type ManagedAction } from './managed/ManagedObjectMenu';
import { deviceRequest } from '../lib/api';
import { deliveryUrl, visualFile, type Delivery, type DeliveryMode } from '../lib/deliveries';
import { threadFileLabel } from '../lib/threadFilesI18n';
import type { FileView } from './ThreadInspector';

interface Props {
  items: Delivery[];
  adapter: ThreadWorkspaceAdapter | null | undefined;
  threadId: string;
  root: string;
  device: string;
  open(item: Delivery, view?: FileView): void;
  add(path: string): void;
  mode: DeliveryMode;
  changeMode(next: DeliveryMode): void;
  latest: boolean;
  web: boolean;
}

/** More files than this fold behind one row; the newest ones stay in view. */
const FILES_SHOWN = 4;

/** What was delivered: publishing it again updates its row instead of adding one. */
const subject = (item: Delivery) =>
  JSON.stringify(
    item.kind === 'file'
      ? [item.kind, item.path]
      : item.kind === 'site'
        ? [item.kind, item.mappingId, item.path]
        : [item.kind, item.presentation, item.title]
  );

/** One group per subject, newest first; `items` arrive newest first. */
export function groupDeliveries(items: readonly Delivery[]): Delivery[][] {
  const groups = new Map<string, Delivery[]>();
  for (const item of items) {
    const key = subject(item);
    const group = groups.get(key);
    if (group) group.push(item);
    else groups.set(key, [item]);
  }
  return [...groups.values()];
}

/** The time alone for today, with its day otherwise: a long turn crosses midnight. */
function deliveryTime(value: string) {
  const today = new Date(value).toDateString() === new Date().toDateString();
  return formatDate(value, {
    ...(today ? {} : { month: 'numeric', day: 'numeric' }),
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function DeliveryCards(props: Props) {
  const { items, latest, mode, changeMode } = props;
  const label = threadFileLabel(useI18n().locale);
  const [compare, setCompare] = useState<Delivery | null>(null);
  const [all, setAll] = useState(false);
  const groups = groupDeliveries(items);
  const folds = groups.length > FILES_SHOWN;
  const shown = folds && !all ? groups.slice(0, FILES_SHOWN - 1) : groups;
  return (
    <section className="delivery-cards" data-testid="delivery-cards">
      {shown.map((group) => (
        <DeliveryRow key={subject(group[0]!)} {...props} versions={group} compare={setCompare} />
      ))}
      {folds && (
        <button type="button" className="delivery-more" aria-expanded={all} onClick={() => setAll(!all)}>
          <ChevronRight aria-hidden="true" />
          {all
            ? label('Show fewer')
            : label('{count} more').replace('{count}', String(groups.length - shown.length))}
        </button>
      )}
      {latest && (
        <label className="delivery-mode">
          {label('Auto-open on this browser')}
          <Select
            value={mode}
            aria-label={label('Auto-open on this browser')}
            onValueChange={(next) => changeMode(next as DeliveryMode)}
          >
            <option value="smart">{label('Smart')}</option>
            <option value="explicit">{label('Explicit requests only')}</option>
            <option value="cards">{label('Cards only')}</option>
          </Select>
        </label>
      )}
      {compare && <DeliveryComparison {...props} item={compare} close={() => setCompare(null)} />}
    </section>
  );
}

/**
 * One delivered thing on one line. Its actions work on the current file whichever
 * version was published, so they appear once; an earlier version is only a time,
 * and a way to compare when a copy of it was kept.
 */
function DeliveryRow({
  versions,
  adapter,
  threadId,
  root,
  open,
  add,
  web,
  compare,
}: Props & { versions: Delivery[]; compare(item: Delivery): void }) {
  const label = threadFileLabel(useI18n().locale);
  const [expanded, setExpanded] = useState(false);
  const [error, setError] = useState('');
  const menu = useManagedObjectMenu();
  const item = versions[0]!;
  const earlier = versions.slice(1);
  const site = item.kind === 'site';
  const name =
    item.kind === 'dock'
      ? item.title
      : site
        ? `:${item.port}${item.path}`
        : item.path.split(/[\\/]/).pop() || item.path;
  const actions: ManagedAction[] = [];
  if (item.kind === 'file') {
    if (visualFile(item.path))
      actions.push({ id: 'canvas', label: label('Canvas'), icon: <Frame />, onSelect: () => open(item, 'canvas') });
    actions.push(
      { id: 'source', label: label('Source'), icon: <Code2 />, onSelect: () => open(item, 'files') },
      { id: 'draft', label: label('Add file to draft'), icon: <MessageSquarePlus />, onSelect: () => add(item.path) }
    );
    if (adapter?.downloadNode)
      actions.push({
        id: 'download',
        label: label('Download'),
        icon: <Download />,
        onSelect: () => {
          setError('');
          void Promise.resolve(
            adapter.downloadNode!({
              threadId,
              path: relativeWorkspacePath(item.path, root) ?? item.path,
              kind: 'file',
            })
          ).catch((cause) => setError(String(cause)));
        },
      });
    if (item.snapshot)
      actions.push({
        id: 'compare',
        label: label('Compare versions'),
        icon: <FileClock />,
        onSelect: () => compare(item),
      });
  }
  return (
    <div className="delivery-item">
      <div className="artifact-bar delivery-row" {...(actions.length ? menu.rowProps : {})}>
        <button
          type="button"
          className="delivery-name"
          title={item.kind === 'dock' ? name : site ? item.path : `${label('Open current file')}: ${item.path}`}
          disabled={site && !web}
          onClick={() => open(item)}
        >
          {item.kind === 'dock' ? (
            item.presentation === 'git' ? (
              <GitBranch />
            ) : (
              <CalendarClock />
            )
          ) : site ? (
            <Globe />
          ) : (
            <Eye />
          )}
          <span className="delivery-title">
            <MiddleName name={name} />
            <time dateTime={item.createdAt} title={new Date(item.createdAt).toLocaleString()}>
              {deliveryTime(item.createdAt)}
            </time>
          </span>
        </button>
        {error && <ErrorMark message={error} />}
        {earlier.length > 0 && (
          <button
            type="button"
            className="delivery-history"
            aria-expanded={expanded}
            title={label('Earlier versions')}
            onClick={() => setExpanded(!expanded)}
          >
            {label('{count} updates').replace('{count}', String(versions.length))}
            <ChevronRight aria-hidden="true" />
          </button>
        )}
        {actions.length > 0 && (
          <>
            <div className="delivery-actions">
              {actions.map((action) => (
                <button
                  key={action.id}
                  type="button"
                  title={action.label}
                  aria-label={action.label}
                  onClick={() => action.onSelect()}
                >
                  {action.icon}
                </button>
              ))}
            </div>
            <ManagedObjectMenu ref={menu.ref} name={name} items={actions} className="delivery-menu" />
          </>
        )}
      </div>
      {expanded && earlier.length > 0 && (
        <div className="delivery-earlier" role="group" aria-label={label('Earlier versions')}>
          <span>{label('Earlier')}</span>
          {earlier.map((old) =>
            old.kind === 'file' && old.snapshot ? (
              <button
                key={old.id}
                type="button"
                title={`${label('Compare versions')}: ${new Date(old.createdAt).toLocaleString()}`}
                onClick={() => compare(old)}
              >
                <FileClock aria-hidden="true" />
                {deliveryTime(old.createdAt)}
              </button>
            ) : (
              <time key={old.id} dateTime={old.createdAt} title={new Date(old.createdAt).toLocaleString()}>
                {deliveryTime(old.createdAt)}
              </time>
            )
          )}
        </div>
      )}
    </div>
  );
}

function DeliveryComparison({
  item,
  threadId,
  device,
  adapter,
  root,
  close,
  open,
}: Props & { item: Delivery; close(): void }) {
  const label = threadFileLabel(useI18n().locale);
  const panel = useRef<HTMLDivElement>(null);
  const [text, setText] = useState<string>();
  const [disk, setDisk] = useState<WorkspaceDocumentSnapshot>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const path = relativeWorkspacePath(item.path, root);
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    void deviceRequest<{ content: string }>(
      device,
      `${deliveryUrl(threadId)}/snapshot?path=${encodeURIComponent(item.id)}`,
      { signal, cache: 'no-store' },
      threadId
    )
      .then((result) => {
        if (!signal.aborted) setText(result.content);
      })
      .catch((cause) => {
        if (!signal.aborted) setError(String(cause));
      });
    if (path && adapter?.readDocument)
      void adapter
        .readDocument({ threadId, path, signal })
        .then((result) => {
          if (!signal.aborted) setDisk(result);
        })
        .catch((cause) => {
          if (!signal.aborted) setError(String(cause));
        });
    return () => controller.abort();
  }, [item.id, device, threadId, adapter, path]);
  async function restore() {
    if (!path || !adapter?.saveDocument || !disk?.contentHash || text === undefined || busy) return;
    setBusy(true);
    try {
      if (
        !(await confirmAsync({
          title: label('Replace the current file?'),
          description: path,
          confirmLabel: label('Restore this version'),
        })) ||
        !panel.current
      )
        return;
      if (getDirtyWorkspaceDocumentCount()) throw new Error(label('Save or discard your edits first.'));
      const receipt = await adapter.saveDocument({
        threadId,
        path,
        content: text,
        expectedHash: disk.contentHash,
        fileIdentity: disk.fileIdentity,
        workspaceRevision: disk.workspaceRevision,
        operationCreatedAt: Date.now(),
        operationId: crypto.randomUUID(),
        draftRevision: 1,
      });
      if (receipt.status !== 'saved')
        throw new Error(label('The file changed or could not be saved. Reopen to compare.'));
      if (panel.current) {
        close();
        open(item);
      }
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }
  return (
    <FormDialog
      secondary
      title={label('Compare versions')}
      onClose={close}
      className="sm:!max-w-[95vw] sm:!w-[1100px]"
      busy={busy}
    >
      <div ref={panel} className="delivery-compare">
        <strong title={item.path}>
          <MiddleName name={path ?? item.path} />
        </strong>
        {error && <ErrorMark message={error} />}
        <div className="delivery-pair">
          {[text, disk?.content].map((content, index) => (
            <section key={index}>
              <strong>{index ? label('Current file') : label('Published version')}</strong>
              {content == null ? (
                <span>—</span>
              ) : /\.html?$/i.test(item.path) ? (
                <GraphHtmlPreview content={content} path={null} name={item.path} truncated={false} />
              ) : (
                <pre>{content}</pre>
              )}
            </section>
          ))}
        </div>
        <button
          type="button"
          className="host-secondary-button min-h-10"
          disabled={
            busy ||
            !adapter?.saveDocument ||
            !disk?.contentHash ||
            !!disk.readOnlyReason ||
            text === undefined ||
            text === disk.content
          }
          onClick={() => void restore()}
        >
          {label('Restore this version')}
        </button>
      </div>
    </FormDialog>
  );
}
