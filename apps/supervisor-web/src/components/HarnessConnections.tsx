import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Select, ErrorMark } from '@pockymoe/thread-ui';
import { LockKeyhole, Plus, Settings2, X } from 'lucide-react';
import { useMemo, useState } from 'react';
import {
  connectionErrorMessage,
  connectionsApi,
  harnessProtocols,
  modelImageCapability,
  servedProtocols,
  type ConnectionSummary,
  type DiscoveredModel,
} from '../lib/connections';
import type { ConnectionCatalogStore } from '../lib/useConnectionCatalog';
import { button, iconButton } from './ConnectionCatalog';
import { ConnectionModelField } from './ConnectionModelField';
import { useModelText } from '../lib/upstreamI18n';
import { FormDialog } from './FormDialog';
import { SettingsSkeleton } from './SettingsSkeleton';
import { UpstreamManagement } from './UpstreamManagement';

export const managedHarnesses = [
  'codex',
  'claude',
  'gemini',
  'grok',
  'deepseek',
];
/** Select value for a harness's own sign-in or native configuration. */
const NATIVE_CHOICE = ':native';

export type InventoryHarness = {
  id: string;
  name: string;
  base: { installed?: boolean; path?: string } | null;
};

// Base installation is authoritative: an installed ACP adapter alone is not an
// installed harness. Older inventories omit `installed` on success.
export function isInstalled(h: InventoryHarness) {
  return (
    !!h.base &&
    h.base.installed !== false &&
    (h.base.installed === true || !!h.base.path)
  );
}

export function HarnessConnections({
  apiRoot,
  store,
  harnesses,
  loading,
  error,
  onRetry,
}: {
  apiRoot: string;
  store: ConnectionCatalogStore;
  harnesses: InventoryHarness[];
  loading: boolean;
  error: string;
  onRetry: () => void;
}) {
  useI18n();
  const [showUninstalled, setShowUninstalled] = useState(false);
  const managed = harnesses.filter((h) => managedHarnesses.includes(h.id));
  const visible = managed.filter((h) => showUninstalled || isInstalled(h));
  return (
    <section
      className="min-w-0 border-t border-[var(--theme-border)] pt-4"
      aria-label={translate('settings.connHarnessesTitle')}
    >
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <span className="flex items-center gap-1">
          <h3 className="settings-section-title">
            {translate('settings.connHarnessesTitle')}
          </h3>
          {error && visible.length > 0 && (
            <ErrorMark message={error} onRetry={onRetry} />
          )}
        </span>
        {managed.some((h) => !isInstalled(h)) && (
          <label className="flex w-fit items-center gap-2 text-xs text-[var(--theme-fg-muted)]">
            <input
              type="checkbox"
              checked={showUninstalled}
              onChange={(e) => setShowUninstalled(e.target.checked)}
            />
            {translate('settings.upstreamsShowUninstalled')}
          </label>
        )}
      </div>
      <p className="mt-1 text-[11px] leading-4 text-[var(--theme-fg-muted)]">
        {translate('settings.connHarnessesHint')}
      </p>
      {loading ? (
        <SettingsSkeleton
          rows={2}
          label={translate('settings.loading')}
          className="mt-2.5"
        />
      ) : error && !visible.length ? (
        // Nothing could be read: an obvious Retry, with the reason on its mark.
        <div className="mt-2 flex items-center gap-1">
          <button type="button" className={button} onClick={onRetry}>
            {translate('settings.connRetry')}
          </button>
          <ErrorMark message={error} />
        </div>
      ) : !visible.length ? (
        <p className="mt-2 rounded-xl border border-dashed border-[var(--theme-border)] p-3 text-xs leading-5 text-[var(--theme-fg-muted)]">
          {translate('settings.connHarnessesNone')}
        </p>
      ) : (
        <ul className="mt-2.5 space-y-2">
          {visible.map((h) => (
            <HarnessRow
              key={h.id}
              apiRoot={apiRoot}
              store={store}
              harness={h}
            />
          ))}
        </ul>
      )}
    </section>
  );
}

function HarnessRow({
  apiRoot,
  store,
  harness,
}: {
  apiRoot: string;
  store: ConnectionCatalogStore;
  harness: InventoryHarness;
}) {
  // What applying did shows on this harness, not at the end of the list.
  const [notice, setNotice] = useState('');
  const onApplied = (message: string) => {
    setNotice(message);
    window.dispatchEvent(new Event('model-catalog-updated'));
  };
  const { catalog, reload } = store;
  const text = useModelText();
  const threadSources = catalog?.threadSources && ['codex', 'claude'].includes(harness.id)
    ? catalog.threadSources[harness.id] ?? {} : null;
  const installed = isInstalled(harness);
  const binding = catalog?.bindings[harness.id];
  const local = (catalog?.connections ?? []).filter((c) => c.local);
  const bound = binding?.connectionId
    ? local.find((c) => c.id === binding.connectionId)
    : undefined;
  const protocols =
    catalog?.harnessProtocols?.[harness.id] ??
    harnessProtocols[harness.id] ??
    [];
  const compatible = local.filter((c) =>
    servedProtocols(c).some((p) => protocols.includes(p)),
  );
  // The harness's own sign-in or native configuration: offered here only, and only
  // when the device reports it (older Supervisors report nothing).
  const native = catalog?.native?.[harness.id];
  const nativeOption = native?.available ? native : undefined;
  const nativeLabel = native
    ? translate(
        native.kind === 'oauth'
          ? 'settings.connNativeOAuth'
          : 'settings.connNativeConfig',
      )
    : '';
  const nativeActive = !!native?.active && !binding?.connectionId;
  // Follows what is applied until the user picks something else.
  const [picked, setPicked] = useState<string | null>(null);
  const choice =
    picked ?? bound?.id ?? (nativeActive && nativeOption ? NATIVE_CHOICE : '');
  const nativeChosen = choice === NATIVE_CHOICE && !!nativeOption;
  const chosen = nativeChosen
    ? undefined
    : compatible.find((c) => c.id === choice);
  const reapply = !!chosen && chosen.id === bound?.id;
  const [applyingNative, setApplyingNative] = useState(false);
  // Saving or syncing never changes a harness: it keeps the applied revision.
  const pending =
    !!bound &&
    !!binding?.revision &&
    (binding.revision !== bound.revision ||
      Object.entries(binding.sources ?? {}).some(
        ([id, revision]) =>
          local.find((source) => source.id === id)?.revision !== revision,
      ));
  const [applying, setApplying] = useState<ConnectionSummary | null>(null);
  const [nativeOpen, setNativeOpen] = useState(false);
  const current = bound
    ? [
        bound.name,
        ...local
          .filter(
            (source) => source.id !== bound.id && binding?.sources?.[source.id],
          )
          .map((source) => source.name),
        binding?.model,
      ]
        .filter(Boolean)
        .join(' · ')
    : nativeActive
      ? nativeLabel
      : translate(
          binding?.profileId
            ? 'settings.connHarnessLegacy'
            : 'settings.connHarnessNative',
        );
  return (
    <li
      className="rounded-xl border border-[var(--theme-border)] bg-[var(--theme-panel)] px-3 py-2.5"
      aria-label={harness.name}
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <div className="min-w-0 flex-1 basis-40">
          <div className="flex min-w-0 flex-wrap items-center gap-1.5">
            <h4 className="min-w-0 truncate text-[13px] font-semibold leading-5">
              {harness.name}
            </h4>
            {!installed && (
              <span className="inline-flex shrink-0 rounded-full bg-[var(--theme-hover)] px-1.5 text-[11px] leading-[18px] text-[var(--theme-fg-muted)]">
                {translate('settings.connNotInstalled')}
              </span>
            )}
            {pending && (
              <span
                className="inline-flex shrink-0 rounded-full bg-[var(--status-warning-bg,var(--theme-hover))] px-1.5 text-[11px] leading-[18px] text-[var(--status-warning-fg,var(--theme-fg))]"
                title={translate('settings.connPendingHint', {
                  harness: harness.name,
                })}
              >
                {translate('settings.connPending')}
              </span>
            )}
          </div>
          <p
            className="mt-0.5 truncate text-[11px] leading-4 text-[var(--theme-fg-muted)]"
            title={current}
            data-testid="harness-current"
          >
            {threadSources ? `${text('deviceDefault')} · ` : ''}{current}
          </p>
        </div>
        <div className="flex min-w-0 flex-1 basis-60 items-center gap-1.5 sm:ml-auto sm:max-w-md">
          <Select
            className="host-input min-h-10 min-w-0 flex-1 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-panel)] px-2 py-1.5 text-xs sm:min-h-9"
            aria-label={translate('settings.connHarnessChoose', {
              harness: harness.name,
            })}
            value={nativeChosen ? NATIVE_CHOICE : chosen ? choice : ''}
            disabled={!catalog || (!compatible.length && !nativeOption)}
            onValueChange={(selectedValue) => setPicked(selectedValue)}
          >
            <option value="">
              {translate(
                compatible.length || nativeOption
                  ? 'settings.connHarnessPick'
                  : 'settings.connHarnessNoneCompatible',
              )}
            </option>
            {nativeOption && (
              <option value={NATIVE_CHOICE}>{nativeLabel}</option>
            )}
            {compatible.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </Select>
          <button
            type="button"
            className={
              pending && reapply
                ? `${button} border-[var(--theme-accent-border)] text-[var(--theme-accent-strong)]`
                : button
            }
            // Choosing the native option already in use changes nothing.
            disabled={
              !installed ||
              (!chosen && !nativeChosen) ||
              (nativeChosen && nativeActive)
            }
            aria-label={
              nativeChosen
                ? translate('settings.connApplyNamed', {
                    name: nativeLabel,
                    harness: harness.name,
                  })
                : chosen
                  ? translate(
                      reapply
                        ? 'settings.connReapplyNamed'
                        : 'settings.connApplyNamed',
                      { name: chosen.name, harness: harness.name },
                    )
                  : undefined
            }
            title={
              installed ? undefined : translate('settings.upstreamsUninstalled')
            }
            onClick={() =>
              nativeChosen
                ? setApplyingNative(true)
                : chosen && setApplying(chosen)
            }
          >
            {translate(
              reapply ? 'settings.connReapplyShort' : 'settings.connApplyShort',
            )}
          </button>
          <button
            type="button"
            className={iconButton}
            aria-expanded={nativeOpen}
            aria-label={translate('settings.connAdvancedNative', {
              harness: harness.name,
            })}
            title={translate('settings.connAdvancedNative', {
              harness: harness.name,
            })}
            onClick={() => setNativeOpen(!nativeOpen)}
          >
            <Settings2 size={14} aria-hidden />
          </button>
        </div>
      </div>
      {threadSources && (
        <ThreadSources
          key={JSON.stringify([apiRoot, harness.id, threadSources])}
          apiRoot={apiRoot}
          harness={harness.id}
          available={local.filter((connection) => compatible.includes(connection) || threadSources[connection.id])}
          previous={threadSources}
          oauth={nativeOption?.kind === 'oauth' ? (nativeActive ? 'active' : 'restore') : null}
          onRestore={() => setApplyingNative(true)}
          onSaved={() => { onApplied(text('threadSourceSaved')); void reload(); }}
        />
      )}
      {notice && (
        <p
          role="status"
          className="mt-1.5 break-words text-xs text-[var(--theme-accent-strong)]"
        >
          {notice}
        </p>
      )}
      {nativeOpen && (
        <UpstreamManagement
          key={apiRoot + harness.id}
          apiRoot={apiRoot}
          harness={harness.id}
          appearance="advanced"
          harnessName={harness.name}
          installed={installed}
          onChanged={() => void reload()}
        />
      )}
      {applyingNative && nativeOption && (
        <NativeApplyDialog
          apiRoot={apiRoot}
          harness={harness}
          label={nativeLabel}
          {...(nativeOption.revision
            ? { revision: nativeOption.revision }
            : {})}
          onClose={() => setApplyingNative(false)}
          onApplied={() => {
            setApplyingNative(false);
            setPicked(null);
            onApplied(
              translate('settings.connNativeApplied', {
                name: nativeLabel,
                harness: harness.name,
              }),
            );
            void reload();
          }}
        />
      )}
      {applying && (
        <ApplyDialog
          apiRoot={apiRoot}
          connection={applying}
          modelTools={!!catalog?.modelPoliciesSupported}
          alternatives={compatible.filter(
            (source) =>
              source.id !== applying.id && !!source.modelPolicies?.[harness.id],
          )}
          included={reapply ? Object.keys(binding?.sources ?? {}) : []}
          initialModel={
            (reapply ? binding?.model : null) || applying.model || ''
          }
          harness={harness}
          onClose={() => setApplying(null)}
          onApplied={(model) => {
            const name = applying.name;
            setApplying(null);
            onApplied(
              translate('settings.connApplied', {
                name,
                harness: harness.name,
                model,
              }),
            );
            void reload();
          }}
        />
      )}
    </li>
  );
}

function ThreadSources({ apiRoot, harness, available, previous, oauth, onRestore, onSaved }: {
  apiRoot: string;
  harness: string;
  available: ConnectionSummary[];
  previous: Record<string, string>;
  oauth: 'active' | 'restore' | null;
  onRestore: () => void;
  onSaved: () => void;
}) {
  const text = useModelText();
  const [selected, setSelected] = useState(previous);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const replacing = Object.keys(previous).some((id) => selected[id] !== previous[id]);
  const changed = replacing || Object.keys(selected).length !== Object.keys(previous).length;
  const remaining = available.filter((connection) => !selected[connection.id]);
  const hasModels = (connection: ConnectionSummary) => Boolean(
    connection.modelPolicies?.[harness]?.modelIds.length || connection.catalog?.models.length || connection.model,
  );
  const choose = (id: string, revision?: string) => {
    const next = { ...selected };
    if (revision) next[id] = revision;
    else delete next[id];
    setSelected(next);
    setError('');
  };
  const save = async () => {
    setSaving(true);
    setError('');
    try {
      await connectionsApi(apiRoot).setThreadSources(harness, previous, selected);
      onSaved();
    } catch (cause) {
      setError(connectionErrorMessage(cause, text('threadSourceError')));
    } finally {
      setSaving(false);
    }
  };
  return (
    <fieldset className="mt-3 min-w-0 border-t border-[var(--theme-border)] pt-2" disabled={saving}>
      <legend className="pr-2 text-xs font-medium">{text('threadSources')}</legend>
      <p className="text-[11px] leading-4 text-[var(--theme-fg-muted)]">{text('threadSourceHint')}</p>
      {oauth === 'restore' && (
        <div className="mt-1 flex flex-wrap items-center gap-2 text-xs">
          <span>{text('threadSourceRestore')}</span>
          <button type="button" className={button} onClick={onRestore}>{translate('settings.connNativeOAuth')}</button>
        </div>
      )}
      <div className="mt-2 flex min-w-0 flex-wrap items-center gap-2 text-xs">
        {oauth === 'active' && (
          <span className="inline-flex min-h-10 items-center gap-1.5 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-hover)] px-2.5 font-medium text-[var(--theme-fg-soft)] sm:min-h-8">
            <LockKeyhole size={13} aria-hidden />{translate('settings.connNativeOAuth')}
          </span>
        )}
        {available.filter((connection) => selected[connection.id]).map((connection) => {
          const remove = text('threadSourceRemove', { name: connection.name });
          return (
            <div key={connection.id} className="inline-flex min-w-0 max-w-full items-center rounded-lg bg-[var(--theme-accent-soft)] pl-2.5 font-medium text-[var(--theme-accent-strong)] ring-1 ring-inset ring-[var(--theme-accent-border)]">
              <span className="min-w-0 py-1.5 [overflow-wrap:anywhere]">{connection.name}</span>
              {hasModels(connection) && selected[connection.id] !== connection.revision && (
                <button type="button" className="min-h-10 shrink-0 px-2 underline underline-offset-2 sm:min-h-8" onClick={() => choose(connection.id, connection.revision)}>{text('threadSourceUpdate')}</button>
              )}
              <button type="button" className="inline-grid size-10 shrink-0 place-items-center rounded-lg hover:bg-[var(--theme-hover)] active:bg-[var(--theme-hover)] sm:size-8" title={remove} aria-label={remove} onClick={() => choose(connection.id)}>
                <X size={14} aria-hidden />
              </button>
            </div>
          );
        })}
        {remaining.length > 0 && (Object.keys(selected).length < 17 ? (
          <Select
            aria-label={text('threadSourceAdd')}
            className="!border-dashed !text-xs"
            value=""
            placeholder={<span className="flex items-center gap-1"><Plus size={14} aria-hidden />{text('threadSourceAdd')}</span>}
            options={remaining.map((connection) => ({
              value: connection.id,
              label: connection.name,
              ...(!previous[connection.id] && !hasModels(connection) && { disabled: true, disabledReason: text('threadSourceMissing') }),
            }))}
            onValueChange={(id) => choose(id, previous[id] ?? remaining.find((connection) => connection.id === id)?.revision)}
          />
        ) : <span className="text-[var(--theme-fg-muted)]">{text('threadSourceLimit')}</span>)}
        {!available.length && !oauth && <span>{translate('settings.connHarnessNoneCompatible')}</span>}
        {available.length > 0 && <div className="ml-auto flex items-center gap-1">
          {error && <ErrorMark message={error} onRetry={() => void save()} />}
          <button type="button" className="relay-button-primary sm:!min-h-8 !px-2.5 !text-xs" disabled={!changed} onClick={() => void save()}>{text('threadSourceSave')}</button>
        </div>}
      </div>
      {replacing && <p className="text-[11px] leading-4 text-[var(--theme-fg-muted)]">{text('threadSourceRevoke')}</p>}
    </fieldset>
  );
}

function ApplyDialog({
  alternatives,
  included,
  apiRoot,
  connection,
  initialModel,
  modelTools,
  harness,
  onClose,
  onApplied,
}: {
  apiRoot: string;
  connection: ConnectionSummary;
  alternatives: ConnectionSummary[];
  included: string[];
  initialModel: string;
  modelTools: boolean;
  harness: { id: string; name: string };
  onClose: () => void;
  onApplied: (model: string) => void;
}) {
  const api = useMemo(() => connectionsApi(apiRoot), [apiRoot]);
  const text = useModelText();
  const policy = connection.modelPolicies?.[harness.id];
  const [model, setModel] = useState(policy?.defaultModel ?? initialModel);
  const [members, setMembers] = useState(included);
  const grouped = !!policy && ['codex', 'claude'].includes(harness.id);
  const chosen = grouped
    ? alternatives.filter((source) => members.includes(source.id))
    : [];
  const count =
    (policy?.modelIds.length ?? 0) +
    chosen.reduce(
      (sum, source) =>
        sum + (source.modelPolicies?.[harness.id]?.modelIds.length ?? 0),
      0,
    );
  const overLimit = count > 200 || chosen.length > 16;
  const [discoveredModels, setDiscoveredModels] = useState<
    DiscoveredModel[] | null
  >(null);
  const [imageOverride, setImageOverride] = useState<boolean | undefined>(
    undefined,
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const imageCap = modelImageCapability(
    model,
    connection.modelInputs,
    discoveredModels ?? connection.catalog?.models,
  );
  const acceptsImages =
    imageOverride !== undefined ? imageOverride : imageCap.accepts;
  const selectedId = model.trim();
  const isDsh = harness.id === 'deepseek';
  const inherited = isDsh ? connection.dshDefaults?.[selectedId] : undefined;
  const configured = policy?.overrides[selectedId];
  const imageInput = configured?.acceptsImages ?? inherited?.acceptsImages ??
    (imageCap.source === 'unknown' ? undefined : imageCap.accepts);
  const levels = configured?.efforts ?? inherited?.efforts;
  const legacyDsh = isDsh && !connection.dshDefaults && !policy &&
    Object.values(connection.modelPolicies ?? {}).some((rules) => {
      const edit = rules.overrides[selectedId];
      return edit?.efforts !== undefined || edit?.acceptsImages !== undefined;
    });
  return (
    <FormDialog
      secondary
      className="connection-apply"
      title={translate('settings.connApplyTitle', {
        name: connection.name,
        harness: harness.name,
      })}
      busy={busy}
      onClose={onClose}
    >
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (busy || !model.trim() || overLimit) return;
          setBusy(true);
          setError('');
          api
            .apply(
              connection.id,
              harness.id,
              model.trim(),
              imageOverride,
              policy || inherited
                ? {
                    revision: connection.revision,
                    sources: Object.fromEntries(
                      chosen.map((source) => [source.id, source.revision]),
                    ),
                  }
                : undefined,
            )
            .then(() => onApplied(model.trim()))
            .catch((err: unknown) =>
              setError(
                connectionErrorMessage(
                  err,
                  translate('settings.connApplyFailed'),
                ),
              ),
            )
            .finally(() => setBusy(false));
        }}
      >
        {policy ? (
          <>
            <label className="block text-xs">
              {text('defaultModel')}
              <Select
                className="host-input mt-1 min-h-10 w-full rounded-lg border border-[var(--theme-border)] px-2"
                value={model}
                onValueChange={setModel}
                disabled={busy}
              >
                {policy.modelIds.map((id) => (
                  <option key={id} value={id}>
                    {id}
                  </option>
                ))}
              </Select>
            </label>
            {grouped && (
              <fieldset className="rounded-xl border border-[var(--theme-border)] p-3 text-xs">
                <legend className="px-1 font-medium">
                  {text('includeOthers')}
                </legend>
                {alternatives.map((source) => (
                  <label
                    key={source.id}
                    className="flex min-h-11 items-center gap-2"
                  >
                    <input
                      type="checkbox"
                      disabled={busy}
                      checked={members.includes(source.id)}
                      onChange={(event) =>
                        setMembers(
                          event.target.checked
                            ? [...members, source.id]
                            : members.filter((id) => id !== source.id),
                        )
                      }
                    />
                    {source.name} ·{' '}
                    {source.modelPolicies?.[harness.id]?.modelIds.length}{' '}
                    {text('models')}
                  </label>
                ))}
                <p className="leading-5 text-[var(--theme-fg-muted)]">
                  {alternatives.length
                    ? text('shareHint')
                    : text('includeHint')}
                </p>
              </fieldset>
            )}
            <div className="space-y-1 rounded-xl bg-[var(--theme-hover)] p-3 text-xs leading-5">
              <strong>
                {text('preview')} ·{' '}
                {text('sources', { sources: chosen.length + 1, count: count })}
              </strong>
              {overLimit && <p role="alert">{text('limit')}</p>}
              {[connection, ...chosen].map((source) => (
                <div key={source.id}>
                  <span className="font-medium">{source.name}</span>
                  {source.modelPolicies?.[harness.id]?.modelIds.map((id) => {
                    const override =
                      source.modelPolicies?.[harness.id]?.overrides[id];
                    const window =
                      override?.contextWindow ??
                      source.catalog?.models.find((entry) => entry.id === id)
                        ?.contextWindow;
                    return (
                      <p
                        className="break-all text-[var(--theme-fg-muted)]"
                        key={id}
                      >
                        {id} {window ? `· ${window.toLocaleString()}` : ''}
                        {override?.efforts && (
                          <span>
                            {' '}
                            ·{' '}
                            {override.efforts.length
                              ? override.efforts
                                  .map((level) =>
                                    level ===
                                    (override.defaultEffort ??
                                      override.efforts?.[0])
                                      ? `${level} (${text('defaultLabel')})`
                                      : level,
                                  )
                                  .join(' / ')
                              : text('noReasoning')}
                          </span>
                        )}
                      </p>
                    );
                  })}
                </div>
              ))}
              {harness.id === 'codex' && <p>{text('codexHint')}</p>}
            </div>
          </>
        ) : (
          <ConnectionModelField
            value={model}
            onChange={(next) => {
              setModel(next);
              setImageOverride(undefined);
            }}
            canDiscover
            autoDiscover
            discoverKey={connection.id + connection.revision}
            discover={(signal) => api.models({ id: connection.id }, signal)}
            onModelsLoaded={setDiscoveredModels}
            disabled={busy}
          />
        )}
        {modelTools && selectedId && (legacyDsh ? (
          <p className="text-xs leading-5">{text('dshLegacy')}</p>
        ) : (imageInput !== undefined || (isDsh && levels)) && (
          <div className="rounded-lg bg-[var(--theme-hover)] px-3 py-2 text-xs leading-5">
            {imageInput !== undefined && (
              <p>{text('imageInput')} · {text(imageInput ? 'supported' : 'unsupported')}</p>
            )}
            {isDsh && levels && (
              <p>{text('levels')} · {levels.join(' / ') || text('noReasoning')}</p>
            )}
          </div>
        ))}
        {!modelTools && !policy && model.trim() && (
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface,var(--theme-panel))] px-2.5 py-1.5">
            <label className="flex min-h-10 min-w-0 cursor-pointer items-center gap-2 text-xs text-[var(--theme-fg)] sm:min-h-8">
              <input
                type="checkbox"
                checked={acceptsImages}
                disabled={busy}
                onChange={(e) =>
                  setImageOverride(
                    e.target.checked === imageCap.accepts
                      ? undefined
                      : e.target.checked,
                  )
                }
              />
              <span className="font-medium">
                {translate('settings.connModelAcceptsImages')}
              </span>
            </label>
            {(imageOverride !== undefined || imageCap.source !== 'unknown') && (
              <span className="text-[11px] text-[var(--theme-fg-muted)]">
                {translate(
                  imageOverride !== undefined || imageCap.source === 'custom'
                    ? 'settings.connModelImagesCustom'
                    : 'settings.connModelImagesFromCatalog',
                )}
              </span>
            )}
          </div>
        )}
        <p className="text-xs leading-5 text-[var(--theme-fg-muted)]">
          {translate('settings.connApplyHint')}
        </p>
        <div className="form-dialog-actions">
          <button
            type="button"
            className="host-secondary-button min-h-10 rounded-lg border px-3 text-[13px] sm:min-h-9"
            disabled={busy}
            onClick={onClose}
          >
            {translate('settings.connCancel')}
          </button>
          <button
            type="submit"
            className="relay-button-primary !min-h-10 sm:!min-h-9"
            disabled={busy || !model.trim() || overLimit}
          >
            {busy
              ? translate('settings.connApplying')
              : translate('settings.connApplyShort')}
          </button>
          {error && !busy && <ErrorMark message={error} />}
        </div>
      </form>
    </FormDialog>
  );
}

/**
 * Confirms switching a harness back to its own sign-in or native configuration.
 * No model or connection fields: the harness keeps its own.
 */
function NativeApplyDialog({
  apiRoot,
  harness,
  label,
  revision,
  onClose,
  onApplied,
}: {
  apiRoot: string;
  harness: { id: string; name: string };
  label: string;
  revision?: string;
  onClose: () => void;
  onApplied: () => void;
}) {
  const api = useMemo(() => connectionsApi(apiRoot), [apiRoot]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  return (
    <FormDialog
      secondary
      title={translate('settings.connApplyTitle', {
        name: label,
        harness: harness.name,
      })}
      busy={busy}
      onClose={onClose}
    >
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (busy) return;
          setBusy(true);
          setError('');
          api
            .activateNative(harness.id, revision)
            .then(onApplied)
            .catch((err: unknown) =>
              setError(
                connectionErrorMessage(
                  err,
                  translate('settings.connApplyFailed'),
                ),
              ),
            )
            .finally(() => setBusy(false));
        }}
      >
        <p className="text-xs leading-5 text-[var(--theme-fg-muted)]">
          {translate('settings.connApplyHint')}
        </p>
        <div className="form-dialog-actions">
          <button
            type="button"
            className="host-secondary-button min-h-10 rounded-lg border px-3 text-[13px] sm:min-h-9"
            disabled={busy}
            onClick={onClose}
          >
            {translate('settings.connCancel')}
          </button>
          <button
            type="submit"
            className="relay-button-primary !min-h-10 sm:!min-h-9"
            disabled={busy}
          >
            {busy
              ? translate('settings.connApplying')
              : translate('settings.connApplyShort')}
          </button>
          {error && !busy && <ErrorMark message={error} />}
        </div>
      </form>
    </FormDialog>
  );
}
