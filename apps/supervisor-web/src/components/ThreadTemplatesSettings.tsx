import { useEffect, useState, type ReactNode } from 'react';
import { Pencil, Plus, RefreshCw, Trash2 } from 'lucide-react';
import type { ModelOptionDto } from '@pockymoe/shared';
import { agentDisplayName, confirmAsync, ErrorMark, formatReasoningEffortLabel, Select } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchAgentBackendAgents, request } from '../lib/api';
import { preferencesText } from '../lib/preferencesI18n';
import { templateFieldName, templateProblemText, templatesText as text } from '../lib/templatesI18n';
import {
  legacyTemplate, localTemplate, templateChanges, templateUpToDate,
  type TemplateDifference, type TemplateList, type TemplateProblem, type TemplateReply, type ThreadTemplate,
} from '../lib/threadTemplates';
import { useDeviceResource } from '../lib/useDeviceResource';
import { dshRunModeHint, dshRunModeName, type DshRunMode } from './DshHarnessPanel';
import { FormDialog } from './FormDialog';
import { ManagedObjectMenu } from './managed/ManagedObjectMenu';
import { SettingsSkeleton } from './SettingsSkeleton';
import { sortOwnedDevices, usePortalDevices } from './SettingsDeviceBar';

const empty: ThreadTemplate = { name: '', description: '', prompt: '', provider: 'acp', agentId: '', model: 'default', reasoningEffort: null, runMode: null };
const path = 'api/management/thread-templates';
const primary = 'relay-button-primary inline-flex min-h-11 items-center justify-center gap-1 rounded-lg px-3 text-[13px] font-semibold sm:min-h-9';
const secondary = 'host-secondary-button inline-flex min-h-10 items-center justify-center gap-1 whitespace-nowrap rounded-lg border px-3 text-[13px] sm:min-h-9';
const icon = 'host-icon-button inline-flex size-10 items-center justify-center rounded-lg sm:size-9';
const control = 'mt-1 min-h-10 w-full min-w-0 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface-strong)] px-2 py-1.5 text-sm text-[var(--theme-fg)]';
const muted = 'text-xs leading-5 text-[var(--theme-fg-muted)]';

function useTemplates(deviceId: string | null, enabled = true) {
  return useDeviceResource(deviceId, path, async () => {
    const data = await request<TemplateList>(path, { cache: 'no-store' }, { deviceId });
    return { ...data, templates: data.templates ?? [] };
  }, { enabled, staleTimeMs: 0 });
}

function templateSummary(item: ThreadTemplate, modelNames: Record<string, string> = {}) {
  return [
    agentDisplayName(item.agentId),
    item.model === 'default' ? translate('workbench.providerDefault') : modelNames[item.model] ?? item.model,
    item.reasoningEffort && formatReasoningEffortLabel(item.reasoningEffort),
    item.runMode && dshRunModeName({ id: item.runMode, name: null, description: null, isDefault: false, broken: null }),
    item.prompt && text('templatePrompt'),
    item.source && text('templateFrom', { device: item.source.deviceName }),
  ].filter(Boolean).join(' · ');
}

function TemplateRow({ item, modelNames, children }: { item: ThreadTemplate; modelNames: Record<string, string> | undefined; children: ReactNode }) {
  const summary = templateSummary(item, modelNames);
  return (
    <li className="flex flex-wrap items-center gap-3 rounded-xl border border-[var(--theme-border)] bg-[var(--theme-panel)] px-3 py-3">
      <div className="min-w-0 flex-1 basis-44 [overflow-wrap:anywhere]">
        <h4 className="text-sm font-semibold">{item.name}</h4>
        {item.description && <p className="mt-0.5 text-[13px]">{item.description}</p>}
        <p className={`${muted} mt-1 overflow-hidden text-ellipsis whitespace-nowrap`} title={summary}>{summary}</p>
      </div>
      <div className="ml-auto flex items-center gap-2">{children}</div>
    </li>
  );
}

interface Comparison { remote: ThreadTemplate; name: string; both: boolean; differences: TemplateDifference[] }

export function ThreadTemplatesSettings({ deviceId }: { deviceId: string | null }) {
  useI18n();
  const local = useTemplates(deviceId);
  const current = (local.data?.schemaVersion ?? 1) >= 2;
  const devices = usePortalDevices(Boolean(deviceId));
  const deviceName = devices.data?.find(device => device.id === deviceId)?.name ?? text('templateHere');
  const sources = sortOwnedDevices(devices.data ?? []).filter(device => device.id !== deviceId);
  const [source, setSource] = useState('');
  const active = sources.find(device => device.id === source && device.connected);
  const remote = useTemplates(active?.id ?? null, Boolean(active));
  const remoteId = remote.data?.deviceId ?? active?.id ?? '';
  const [editor, setEditor] = useState<ThreadTemplate | 'new' | null>(null);
  const [comparison, setComparison] = useState<Comparison | null>(null);
  const [problems, setProblems] = useState<Record<string, TemplateProblem[]>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const { reload } = local;
  useEffect(() => {
    const refresh = () => { void reload(); };
    window.addEventListener('focus', refresh);
    return () => window.removeEventListener('focus', refresh);
  }, [reload]);

  /** Posts one change; the reply also says whether this device can run the template. */
  async function post(change: Record<string, unknown>) {
    setError('');
    setNotice('');
    setBusy(true);
    try {
      const reply = await request<TemplateReply>(path, { method: 'POST', body: JSON.stringify(change) }, { deviceId });
      const id = reply?.template?.id;
      if (id) setProblems(known => ({ ...known, [id]: reply.problems ?? [] }));
      await local.reload();
      return reply ?? { template: null };
    } catch (caught) {
      setError(String(caught));
      return null;
    } finally {
      setBusy(false);
    }
  }

  async function save(original: ThreadTemplate | null, item: ThreadTemplate) {
    let change: Record<string, unknown>;
    if (!current) {
      const template = legacyTemplate(item);
      change = original ? { action: 'update', previous: original, template } : { action: 'create', template };
    } else if (original) {
      const changes = templateChanges(original, item);
      if (Object.keys(changes).length === 0) { setEditor(null); return; }
      change = { action: 'update', id: original.id, revision: original.revision, changes };
    } else {
      change = { action: 'create', template: item };
    }
    if (!(await post(change))) return;
    setEditor(null);
    setNotice(text('templateSaved'));
  }

  async function remove(item: ThreadTemplate) {
    if (!(await confirmAsync({ title: `${text('templateDelete')} · ${item.name}`, description: text('templateDeleteHint'), confirmLabel: text('templateDelete') }))) return;
    const change = current ? { action: 'delete', id: item.id, revision: item.revision } : { action: 'delete', previous: item };
    if (await post(change)) setNotice(text('templateRemoved'));
  }

  async function sync(item: ThreadTemplate, resolve?: 'source' | 'local') {
    if (!current) {
      const previous = local.data?.templates.find(entry => entry.name === item.name);
      if (previous && !(await confirmAsync({ title: text('templateReplace'), description: `${item.name} · ${text('templateReplaceHint')}`, confirmLabel: translate('settings.connSync') }))) return;
      const template = legacyTemplate(item);
      if (await post(previous ? { action: 'update', previous, template } : { action: 'create', template })) setNotice(text('templateSaved'));
      return;
    }
    const reply = await post({ action: 'sync', source: { deviceId: remoteId, deviceName: active?.name ?? '' }, template: item, resolve });
    if (!reply) return;
    const name = reply.template?.name ?? item.name;
    if (!resolve && reply.differences?.length) {
      setComparison({ remote: item, name, both: reply.status === 'conflict', differences: reply.differences });
      return;
    }
    setComparison(null);
    setNotice(reply.status === 'keptLocal' ? text('templateKept')
      : text(reply.status === 'created' && name !== item.name ? 'templateCopiedAs' : 'templateCopied', { name }));
  }

  function edit(item: ThreadTemplate | 'new') {
    setNotice('');
    setError('');
    setEditor(item);
  }

  return (
    <section aria-label={preferencesText('templates')} className="min-w-0 space-y-3 py-1">
      <div className="flex flex-wrap items-center gap-2">
        <button className={secondary} disabled={busy || !local.data} onClick={() => edit('new')}>
          <Plus size={16} />{text('templateAdd')}
        </button>
        <button className={icon} disabled={busy || local.refreshing} aria-busy={local.refreshing} aria-label={text('templateRefresh')} title={text('templateRefresh')}
          onClick={() => { setNotice(''); setError(''); void local.reload(); if (deviceId) void devices.reload(); if (active) void remote.reload(); }}>
          <RefreshCw size={16} />
        </button>
        {notice && <span role="status" className={muted}>{notice}</span>}
        {Boolean(local.error) && <ErrorMark message={String(local.error)} onRetry={() => void local.reload()} />}
        {error && !editor && !comparison && <ErrorMark message={error} />}
      </div>
      <p className={muted}>{text('templatesScope')}</p>
      {local.loading && <SettingsSkeleton />}
      {local.data?.templates.length === 0 && <p className={muted}>{text('templateEmpty')}</p>}
      <ul className="space-y-2">{local.data?.templates.map(item => (
        <TemplateRow key={item.id ?? item.name} item={item} modelNames={local.data?.modelNames}>
          {item.id && (problems[item.id] ?? []).map(problem => (
            <ErrorMark key={problem.field} kind="unavailable" message={templateProblemText(deviceName, item.name, problem)} />
          ))}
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
          {remote.data?.templates.length === 0 && <p className={muted}>{text('templateEmpty')}</p>}
          <ul className="space-y-2">{remote.data?.templates.map(item => {
            const copy = local.data && localTemplate(local.data, item, remoteId);
            return (
              <TemplateRow key={item.id ?? item.name} item={item} modelNames={remote.data?.modelNames}>
                {copy && templateUpToDate(copy, item) ? <span className={muted}>{text('templateSynced')}</span> : (
                  <button className={secondary} disabled={busy || !local.data || remote.refreshing || Boolean(remote.error) || (!current && Boolean(item.prompt))}
                    aria-label={translate('settings.connSyncNamed', { name: item.name })} onClick={() => void sync(item)}>
                    {translate('settings.connSync')}
                  </button>
                )}
                {local.data && !current && item.prompt && <ErrorMark kind="unavailable" message={text('templatePromptOutdated')} />}
              </TemplateRow>
            );
          })}</ul>
        </section>
      )}
      {editor && <TemplateEditor deviceId={deviceId} original={editor === 'new' ? null : editor} busy={busy} error={error}
        prompts={current} deviceName={deviceName}
        onSave={item => void save(editor === 'new' ? null : editor, item)} onClose={() => { setEditor(null); setError(''); }} />}
      {comparison && active && <TemplateComparison comparison={comparison} source={active.name} busy={busy} error={error}
        onChoose={resolve => void sync(comparison.remote, resolve)} onClose={() => { setComparison(null); setError(''); }} />}
    </section>
  );
}

/** Both versions of a template edited since the last sync, and which to keep. */
function TemplateComparison({ comparison, source, busy, error, onChoose, onClose }: {
  comparison: Comparison; source: string; busy: boolean; error: string;
  onChoose: (resolve: 'source' | 'local') => void; onClose: () => void;
}) {
  const shown = (field: string, value: string | null) => {
    if (!value) return text('templateNone');
    return field === 'model' && value === 'default' ? translate('workbench.providerDefault') : value;
  };
  return (
    <FormDialog secondary title={text(comparison.both ? 'templateCompareBoth' : 'templateCompareHere')}
      description={text('templateCompareHint', { name: comparison.name })} onClose={onClose} busy={busy}>
      <div className="space-y-4 text-[13px]">
        {comparison.differences.map(({ field, local, source: theirs }) => (
          <section key={field} aria-label={templateFieldName(field)}>
            <h4 className="text-xs font-semibold">{templateFieldName(field)}</h4>
            <dl className="mt-1 grid gap-2 sm:grid-cols-2">
              {([[text('templateHere'), local], [source, theirs]] as const).map(([label, value], index) => (
                <div key={index} className="min-w-0 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface-strong)] px-2 py-1.5">
                  <dt className={muted}>{label}</dt>
                  <dd className={`max-h-40 overflow-y-auto whitespace-pre-wrap [overflow-wrap:anywhere] ${value ? '' : muted}`}>{shown(field, value)}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
        <div className="flex flex-wrap items-center justify-end gap-2 pt-2">
          {error && <ErrorMark message={error} />}
          <button type="button" className={secondary} disabled={busy} onClick={onClose}>{translate('settings.cancel')}</button>
          <button type="button" className={secondary} disabled={busy} onClick={() => onChoose('local')}>{text('templateKeepHere')}</button>
          <button type="button" className={primary} disabled={busy} onClick={() => onChoose('source')}>{text('templateUseSource', { device: source })}</button>
        </div>
      </div>
    </FormDialog>
  );
}

function TemplateEditor({ deviceId, deviceName, original, prompts, busy, error, onSave, onClose }: {
  deviceId: string | null; deviceName: string; original: ThreadTemplate | null; prompts: boolean; busy: boolean; error: string;
  onSave: (item: ThreadTemplate) => void; onClose: () => void;
}) {
  const [draft, setDraft] = useState<ThreadTemplate>(() => ({ ...empty, ...original }));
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
  const problems: TemplateProblem[] = [];
  if (draft.model !== 'default' && !model) {
    problems.push({ field: 'model', value: draft.model, state: 'missing', available: models.map(entry => entry.displayName) });
  } else if (draft.reasoningEffort && efforts.length > 0 && !efforts.some(entry => entry.reasoningEffort === draft.reasoningEffort)) {
    problems.push({ field: 'reasoningEffort', value: draft.reasoningEffort, state: 'missing', available: efforts.map(entry => entry.reasoningEffort) });
  }
  if (draft.runMode && !mode) {
    problems.push({ field: 'runMode', value: draft.runMode, state: 'missing', available: modes.filter(entry => !entry.broken).map(dshRunModeName) });
  } else if (draft.runMode && mode?.broken) {
    problems.push({ field: 'runMode', value: draft.runMode, state: 'unavailable', detail: String(mode.broken), available: [] });
  }
  const problem = (field: string) => problems.filter(entry => entry.field === field).map(entry => (
    <div key={field} className={`flex items-center gap-1 ${muted}`}>
      {text(entry.state === 'unavailable' ? 'templateBroken' : 'templateMissing')}
      <ErrorMark kind="unavailable" message={templateProblemText(deviceName, draft.name, entry)} />
    </div>
  ));
  const locked = busy || agents.loading || options.refreshing || !options.data || Boolean(options.error);
  // A template this device cannot run stays editable: its name, text and the
  // rest can be corrected one at a time, and creating a thread still refuses it.
  const ready = Boolean(draft.name.trim() && draft.agentId) && !busy && (!locked || draft.agentId === original?.agentId);
  const fallback = translate('workbench.providerDefault');

  async function close() {
    if (busy) return;
    if (Object.keys(templateChanges(original ?? empty, draft)).length > 0 &&
      !(await confirmAsync({ title: translate('devices.discardChangesTitle'), description: translate('devices.discardChangesDescription'), confirmLabel: translate('devices.discardChanges') }))) return;
    onClose();
  }

  return (
    <FormDialog secondary title={original ? text('templateEdit') : text('templateAdd')} onClose={() => void close()} busy={busy}>
      <form className="space-y-3 text-xs" onSubmit={event => {
        event.preventDefault();
        if (ready) onSave({ ...draft, name: draft.name.trim(), description: draft.description.trim(), prompt: draft.prompt?.trim() ?? '' });
      }}>
        <label className="block">{text('templateName')}
          <input className={control} required maxLength={80} value={draft.name} disabled={busy} onChange={event => setDraft({ ...draft, name: event.target.value })} />
        </label>
        <label className="block">{text('templateDescription')}
          <input className={control} maxLength={240} value={draft.description} disabled={busy} onChange={event => setDraft({ ...draft, description: event.target.value })} />
        </label>
        <div>
          <label className="block">{text('templatePrompt')}
            <textarea className={`${control} min-h-28 resize-y leading-5`} rows={5} maxLength={16000} value={draft.prompt ?? ''} disabled={busy || !prompts}
              onChange={event => setDraft({ ...draft, prompt: event.target.value })} />
          </label>
          {prompts ? <span className={muted}>{text('templatePromptHint')}</span> : <ErrorMark kind="unavailable" message={text('templatePromptOutdated')} />}
        </div>
        <label className="block">Harness
          <Select aria-label="Harness" className={control} value={draft.agentId} disabled={busy || agents.loading}
            onValueChange={agentId => setDraft({ ...draft, provider: 'acp', agentId, model: 'default', reasoningEffort: null, runMode: null })}>
            <option value="">{text('templateAgent')}</option>
            {draft.agentId && !agents.data?.some(agent => agent.model === draft.agentId) && <option value={draft.agentId} disabled>{agentDisplayName(draft.agentId)}</option>}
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
              {!model && draft.model !== 'default' && <option value={draft.model} disabled>{draft.model}</option>}
              {models.filter(entry => entry.model !== 'default').map(entry => <option key={entry.id} value={entry.model}>{entry.displayName}</option>)}
            </Select>
          </label>
          {problem('model')}
          <label className="block">{translate('workbench.reasoningEffort')}
            <Select className={control} aria-label={translate('workbench.reasoningEffort')} value={draft.reasoningEffort ?? ''} disabled={locked || (!efforts.length && !draft.reasoningEffort)}
              onValueChange={value => setDraft({ ...draft, reasoningEffort: value || null })}>
              <option value="">{fallback}</option>
              {draft.reasoningEffort && !efforts.some(entry => entry.reasoningEffort === draft.reasoningEffort) && <option value={draft.reasoningEffort} disabled={efforts.length > 0}>{draft.reasoningEffort}</option>}
              {efforts.map(entry => <option key={entry.reasoningEffort} value={entry.reasoningEffort}>{formatReasoningEffortLabel(entry.reasoningEffort)}</option>)}
            </Select>
          </label>
          {problem('reasoningEffort')}
          {draft.agentId === 'deepseek' && <label className="block">{translate('settings.dshRunMode')}
            <Select className={control} aria-label={translate('settings.dshRunMode')} value={draft.runMode ?? ''} disabled={locked}
              onValueChange={value => setDraft({ ...draft, runMode: value || null })}>
              <option value="">{fallback}</option>
              {draft.runMode && !mode && <option value={draft.runMode} disabled>{draft.runMode}</option>}
              {modes.map(entry => <option key={entry.id} value={entry.id} disabled={Boolean(entry.broken)}>{dshRunModeName(entry)}</option>)}
            </Select>
            {mode && <span className={muted}>{dshRunModeHint(mode)}</span>}
          </label>}
          {problem('runMode')}
        </>}
        <div className="flex items-center justify-end gap-2 pt-2">
          {error && <ErrorMark message={error} />}
          <button type="button" className={secondary} disabled={busy} onClick={() => void close()}>{translate('settings.cancel')}</button>
          <button type="submit" className={primary} disabled={!ready}>{translate(busy ? 'settings.saving_56a228' : 'files.save')}</button>
        </div>
      </form>
    </FormDialog>
  );
}
