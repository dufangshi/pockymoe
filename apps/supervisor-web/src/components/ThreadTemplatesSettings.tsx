import { useEffect, useState, type ReactNode } from 'react';
import { Pencil, Plus, RefreshCw, Trash2 } from 'lucide-react';
import type { ModelOptionDto } from '@pockymoe/shared';
import { agentDisplayName, confirmAsync, ErrorMark, formatReasoningEffortLabel, Select } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchAgentBackendAgents, request } from '../lib/api';
import { preferencesText as text } from '../lib/preferencesI18n';
import { useDeviceResource } from '../lib/useDeviceResource';
import { dshRunModeHint, dshRunModeName, type DshRunMode } from './DshHarnessPanel';
import { FormDialog } from './FormDialog';
import { ManagedObjectMenu } from './managed/ManagedObjectMenu';
import { SettingsSkeleton } from './SettingsSkeleton';
import { sortOwnedDevices, usePortalDevices } from './SettingsDeviceBar';

interface Template {
  name: string;
  description: string;
  provider: string;
  agentId: string;
  model: string;
  reasoningEffort: string | null;
  runMode: string | null;
}

const empty: Template = { name: '', description: '', provider: 'acp', agentId: '', model: 'default', reasoningEffort: null, runMode: null };
const path = 'api/management/thread-templates';
const primary = 'relay-button-primary inline-flex min-h-11 items-center justify-center gap-1 rounded-lg px-3 text-[13px] font-semibold sm:min-h-9';
const secondary = 'host-secondary-button inline-flex min-h-10 items-center justify-center gap-1 whitespace-nowrap rounded-lg border px-3 text-[13px] sm:min-h-9';
const icon = 'host-icon-button inline-flex size-10 items-center justify-center rounded-lg sm:size-9';
const control = 'mt-1 min-h-10 w-full min-w-0 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface-strong)] px-2 py-1.5 text-sm text-[var(--theme-fg)]';
const muted = 'text-xs leading-5 text-[var(--theme-fg-muted)]';

function sameTemplate(first: Template, second: Template) {
  return (Object.keys(empty) as (keyof Template)[]).every(key => first[key] === second[key]);
}

function useTemplates(deviceId: string | null, enabled = true) {
  return useDeviceResource(deviceId, path, async () => {
    const data = await request<{ templates: Template[]; modelNames?: Record<string, string> }>(path, { cache: 'no-store' }, { deviceId });
    return data.templates?.map(item => ({ item, modelName: data.modelNames?.[item.model] ?? item.model })) ?? [];
  }, { enabled, staleTimeMs: 0 });
}

function TemplateRow({ item, modelName, children }: { item: Template; modelName: string; children: ReactNode }) {
  const summary = [
    agentDisplayName(item.agentId),
    item.model === 'default' ? translate('workbench.providerDefault') : modelName,
    item.reasoningEffort && formatReasoningEffortLabel(item.reasoningEffort),
    item.runMode && dshRunModeName({ id: item.runMode, name: null, description: null, isDefault: false, broken: null }),
  ].filter(Boolean);
  return (
    <li className="flex flex-wrap items-center gap-3 rounded-xl border border-[var(--theme-border)] bg-[var(--theme-panel)] px-3 py-3">
      <div className="min-w-0 flex-1 basis-44 [overflow-wrap:anywhere]">
        <h4 className="text-sm font-semibold">{item.name}</h4>
        {item.description && <p className="mt-0.5 text-[13px]">{item.description}</p>}
        <p className={`${muted} mt-1 overflow-hidden text-ellipsis whitespace-nowrap`} title={summary.join(' · ')}>{summary.join(' · ')}</p>
      </div>
      <div className="ml-auto flex items-center gap-2">{children}</div>
    </li>
  );
}

export function ThreadTemplatesSettings({ deviceId }: { deviceId: string | null }) {
  useI18n();
  const local = useTemplates(deviceId);
  const devices = usePortalDevices(Boolean(deviceId));
  const sources = sortOwnedDevices(devices.data ?? []).filter(device => device.id !== deviceId);
  const [source, setSource] = useState('');
  const active = sources.find(device => device.id === source && device.connected);
  const remote = useTemplates(active?.id ?? null, Boolean(active));
  const [editor, setEditor] = useState<Template | 'new' | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const { reload } = local;
  useEffect(() => {
    const refresh = () => { void reload(); };
    window.addEventListener('focus', refresh);
    return () => window.removeEventListener('focus', refresh);
  }, [reload]);

  async function change(previous?: Template, template?: Template) {
    const action = !template ? 'delete' : previous ? 'update' : 'create';
    setError('');
    setNotice('');
    setBusy(true);
    try {
      await request(path, { method: 'POST', body: JSON.stringify({ action, previous, template }) }, { deviceId });
      setEditor(null);
      setNotice(template ? text('shortcutSaved') : text('templateRemoved'));
      await local.reload();
    } catch (caught) {
      setError(String(caught));
    } finally {
      setBusy(false);
    }
  }

  async function remove(item: Template) {
    if (await confirmAsync({ title: `${text('templateDelete')} · ${item.name}`, description: text('templateDeleteHint'), confirmLabel: text('templateDelete') })) {
      await change(item);
    }
  }

  async function sync(item: Template, previous?: Template) {
    if (previous && !(await confirmAsync({ title: text('templateReplace'), description: `${item.name} · ${text('templateReplaceHint')}`, confirmLabel: translate('settings.connSync') }))) return;
    await change(previous, item);
  }

  function edit(item: Template | 'new') {
    setNotice('');
    setError('');
    setEditor(item);
  }

  return (
    <section aria-label={text('templates')} className="min-w-0 space-y-3 py-1">
      <div className="flex flex-wrap items-center gap-2">
        <button className={secondary} disabled={busy || !local.data} onClick={() => edit('new')}>
          <Plus size={16} />{text('templateAdd')}
        </button>
        <button className={icon} disabled={busy || local.refreshing} aria-label={text('templateRefresh')} title={text('templateRefresh')}
          onClick={() => { setNotice(''); setError(''); void local.reload(); if (deviceId) void devices.reload(); if (active) void remote.reload(); }}>
          <RefreshCw size={16} className={local.refreshing ? 'animate-spin' : ''} />
        </button>
        {notice && <span role="status" className={muted}>{notice}</span>}
        {Boolean(local.error) && <ErrorMark message={String(local.error)} onRetry={() => void local.reload()} />}
        {error && !editor && <ErrorMark message={error} />}
      </div>
      <p className={muted}>{text('templatesScope')}</p>
      {local.loading && <SettingsSkeleton />}
      {local.data?.length === 0 && <p className={muted}>{text('templateEmpty')}</p>}
      <ul className="space-y-2">{local.data?.map(({ item, modelName }) => (
        <TemplateRow key={item.name} item={item} modelName={modelName}>
          <ManagedObjectMenu name={item.name} className={icon} items={[
            { id: 'edit', label: text('templateEdit'), icon: <Pencil size={15} />, onSelect: () => edit(item) },
            { id: 'delete', label: text('templateDelete'), icon: <Trash2 size={15} />, onSelect: () => void remove(item), separator: true, tone: 'danger' },
          ]} />
        </TemplateRow>
      ))}</ul>
      {Boolean(devices.error) && <ErrorMark message={String(devices.error)} onRetry={() => void devices.reload()} />}
      {sources.length > 0 && (
        <section className="space-y-2 border-t border-[var(--theme-border)] pt-4" aria-label={text('templateSource')}>
          <h3 className="text-sm font-semibold">{text('templateSource')}</h3>
          <p className={muted}>{text('templateSyncHint')}</p>
          <Select aria-label={text('templateSource')} value={active?.id ?? ''} className={control} disabled={busy}
            onValueChange={value => { setSource(value); setError(''); setNotice(''); }}>
            <option value="">{translate('settings.notificationsChooseDevice')}</option>
            {sources.map(device => <option key={device.id} value={device.id} disabled={!device.connected}>{device.name}{device.connected ? '' : ` · ${text('templateOffline')}`}</option>)}
          </Select>
          {remote.loading && <SettingsSkeleton />}
          {Boolean(remote.error) && <ErrorMark message={String(remote.error)} onRetry={() => void remote.reload()} />}
          {remote.data?.length === 0 && <p className={muted}>{text('templateEmpty')}</p>}
          <ul className="space-y-2">{remote.data?.map(({ item, modelName }) => {
            const previous = local.data?.find(entry => entry.item.name === item.name)?.item;
            const same = previous && sameTemplate(previous, item);
            return (
              <TemplateRow key={item.name} item={item} modelName={modelName}>
                {same ? <span className={muted}>{text('templateSynced')}</span> : (
                  <button className={secondary} disabled={busy || !local.data || remote.refreshing || Boolean(remote.error)}
                    aria-label={translate('settings.connSyncNamed', { name: item.name })} onClick={() => void sync(item, previous)}>
                    {translate('settings.connSync')}
                  </button>
                )}
              </TemplateRow>
            );
          })}</ul>
        </section>
      )}
      {editor && <TemplateEditor deviceId={deviceId} original={editor === 'new' ? null : editor} busy={busy} error={error}
        onSave={item => void change(editor === 'new' ? undefined : editor, item)} onClose={() => { setEditor(null); setError(''); }} />}
    </section>
  );
}

function TemplateEditor({ deviceId, original, busy, error, onSave, onClose }: {
  deviceId: string | null; original: Template | null; busy: boolean; error: string;
  onSave: (item: Template) => void; onClose: () => void;
}) {
  const [draft, setDraft] = useState(original ?? empty);
  const agents = useDeviceResource(deviceId, 'templates/agents', () => fetchAgentBackendAgents('acp', undefined, deviceId), { staleTimeMs: 0 });
  const options = useDeviceResource(deviceId, `${path}/${draft.agentId}`, () =>
    request<{ models: ModelOptionDto[]; modes: DshRunMode[] }>(`${path}/options?agentId=${encodeURIComponent(draft.agentId)}`, { cache: 'no-store' }, { deviceId }),
  { enabled: Boolean(draft.agentId), staleTimeMs: 0 });
  const models = options.data?.models ?? [];
  const modes = options.data?.modes ?? [];
  const model = models.find(entry => entry.model === draft.model || entry.id === draft.model);
  const effortModel = draft.model === 'default' ? models.find(entry => entry.isDefault) ?? model : model;
  const efforts = effortModel?.supportedReasoningEfforts.filter(entry => entry.reasoningEffort) ?? [];
  const mode = modes.find(entry => entry.id === draft.runMode);
  const missing = (draft.model !== 'default' && !model) || (draft.runMode && (!mode || mode.broken))
    || (draft.reasoningEffort && efforts.length > 0 && !efforts.some(entry => entry.reasoningEffort === draft.reasoningEffort));
  const locked = busy || agents.loading || options.refreshing || !options.data || Boolean(options.error);
  const fallback = translate('workbench.providerDefault');

  async function close() {
    if (busy) return;
    const initial = original ?? empty;
    if (!sameTemplate(initial, draft) &&
      !(await confirmAsync({ title: translate('devices.discardChangesTitle'), description: translate('devices.discardChangesDescription'), confirmLabel: translate('devices.discardChanges') }))) return;
    onClose();
  }

  return (
    <FormDialog secondary title={original ? text('templateEdit') : text('templateAdd')} onClose={() => void close()} busy={busy}>
      <form className="space-y-3 text-xs" onSubmit={event => {
        event.preventDefault();
        if (!locked && !missing && draft.name.trim()) onSave({ ...draft, name: draft.name.trim(), description: draft.description.trim() });
      }}>
        <label className="block">{text('templateName')}
          <input className={control} required maxLength={80} value={draft.name} disabled={busy} onChange={event => setDraft({ ...draft, name: event.target.value })} />
        </label>
        <label className="block">{text('templateDescription')}
          <input className={control} maxLength={240} value={draft.description} disabled={busy} onChange={event => setDraft({ ...draft, description: event.target.value })} />
        </label>
        <label className="block">Harness
          <Select aria-label="Harness" className={control} value={draft.agentId} disabled={busy || agents.loading}
            onValueChange={agentId => setDraft({ ...empty, agentId, name: draft.name, description: draft.description })}>
            <option value="">{text('templateAgent')}</option>
            {agents.data?.map(agent => <option key={agent.model} value={agent.model} disabled={['adapter_missing', 'base_missing'].includes(agent.acpAgent?.availability ?? '')}>
              {agentDisplayName(agent.model, agent.displayName)}
            </option>)}
          </Select>
        </label>
        {Boolean(agents.error) && <ErrorMark message={String(agents.error)} onRetry={() => void agents.reload()} />}
        {Boolean(options.error) && <ErrorMark message={String(options.error)} onRetry={() => void options.reload()} />}
        {options.refreshing && <SettingsSkeleton rows={2} />}
        {options.data && !options.refreshing && <>
          <label className="block">{translate('workbench.model')}
            <Select className={control} aria-label={translate('workbench.model')} value={model?.model ?? draft.model} disabled={locked}
              onValueChange={value => setDraft({ ...draft, model: value, reasoningEffort: null })}>
              <option value="default">{fallback}</option>
              {models.filter(entry => entry.model !== 'default').map(entry => <option key={entry.id} value={entry.model}>{entry.displayName}</option>)}
            </Select>
          </label>
          <label className="block">{translate('workbench.reasoningEffort')}
            <Select className={control} aria-label={translate('workbench.reasoningEffort')} value={draft.reasoningEffort ?? ''} disabled={locked || (!efforts.length && !draft.reasoningEffort)}
              onValueChange={value => setDraft({ ...draft, reasoningEffort: value || null })}>
              <option value="">{fallback}</option>
              {!efforts.length && draft.reasoningEffort && <option value={draft.reasoningEffort}>{draft.reasoningEffort}</option>}
              {efforts.map(entry => <option key={entry.reasoningEffort} value={entry.reasoningEffort}>{formatReasoningEffortLabel(entry.reasoningEffort)}</option>)}
            </Select>
          </label>
          {draft.agentId === 'deepseek' && <label className="block">{translate('settings.dshRunMode')}
            <Select className={control} aria-label={translate('settings.dshRunMode')} value={draft.runMode ?? ''} disabled={locked}
              onValueChange={value => setDraft({ ...draft, runMode: value || null })}>
              <option value="">{fallback}</option>
              {modes.map(entry => <option key={entry.id} value={entry.id} disabled={Boolean(entry.broken)}>{dshRunModeName(entry)}</option>)}
            </Select>
            {mode && <span className={muted}>{dshRunModeHint(mode)}</span>}
          </label>}
          {Boolean(missing) && <ErrorMark kind="unavailable" message={text('templateMissing')} />}
        </>}
        <div className="flex items-center justify-end gap-2 pt-2">
          {error && <ErrorMark message={error} />}
          <button type="button" className={secondary} disabled={busy} onClick={() => void close()}>{translate('settings.cancel')}</button>
          <button type="submit" className={primary} disabled={locked || Boolean(missing) || !draft.name.trim()}>{translate(busy ? 'settings.saving_56a228' : 'files.save')}</button>
        </div>
      </form>
    </FormDialog>
  );
}
