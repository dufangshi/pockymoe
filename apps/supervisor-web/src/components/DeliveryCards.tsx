import { useEffect, useRef, useState } from 'react';
import {
  CalendarClock,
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
import { useI18n } from '@pockymoe/thread-ui/i18n';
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

export function DeliveryCards(props: Props) {
  const { items, adapter, threadId, open, add, latest, mode, changeMode, web } = props;
  const label = threadFileLabel(useI18n().locale);
  const [compare, setCompare] = useState<Delivery | null>(null);
  const [error, setError] = useState('');
  return (
    <section className="delivery-cards" data-testid="delivery-cards">
      {items.map((item) => {
        if (item.kind === 'dock')
          return (
            <div key={item.id} className="artifact-bar delivery-row">
              <button type="button" className="delivery-name" title={item.title} onClick={() => open(item)}>
                {item.presentation === 'git' ? <GitBranch /> : <CalendarClock />}
                <MiddleName name={item.title} />
              </button>
            </div>
          );
        const site = item.kind === 'site';
        const name = site ? `:${item.port}${item.path}` : item.path.split(/[\\/]/).pop() || item.path;
        return (
          <div key={item.id} className="artifact-bar delivery-row">
            <button
              type="button"
              className="delivery-name"
              title={site ? item.path : `${label('Open current file')}: ${item.path}`}
              disabled={site && !web}
              onClick={() => open(item)}
            >
              {site ? <Globe /> : <Eye />}
              <MiddleName name={name} />
            </button>
            <time dateTime={item.createdAt} title={new Date(item.createdAt).toLocaleString()}>
              {new Date(item.createdAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}
            </time>
            {!site && (
              <div className="delivery-actions">
                {visualFile(item.path) && (
                  <button
                    type="button"
                    title={label('Canvas')}
                    aria-label={label('Canvas')}
                    onClick={() => open(item, 'canvas')}
                  >
                    <Frame />
                  </button>
                )}
                <button
                  type="button"
                  title={label('Source')}
                  aria-label={label('Source')}
                  onClick={() => open(item, 'files')}
                >
                  <Code2 />
                </button>
                <button
                  type="button"
                  title={label('Add file to draft')}
                  aria-label={label('Add file to draft')}
                  onClick={() => add(item.path)}
                >
                  <MessageSquarePlus />
                </button>
                {adapter?.downloadNode && (
                  <button
                    type="button"
                    title={label('Download')}
                    aria-label={label('Download')}
                    onClick={() => {
                      setError('');
                      void Promise.resolve(
                        adapter.downloadNode!({
                          threadId,
                          path: relativeWorkspacePath(item.path, props.root) ?? item.path,
                          kind: 'file',
                        })
                      ).catch((cause) => setError(String(cause)));
                    }}
                  >
                    <Download />
                  </button>
                )}
                {item.snapshot && (
                  <button
                    type="button"
                    title={label('Compare versions')}
                    aria-label={label('Compare versions')}
                    onClick={() => setCompare(item)}
                  >
                    <FileClock />
                  </button>
                )}
              </div>
            )}
          </div>
        );
      })}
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
      {error && <ErrorMark message={error} />}
      {compare && <DeliveryComparison {...props} item={compare} close={() => setCompare(null)} />}
    </section>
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
