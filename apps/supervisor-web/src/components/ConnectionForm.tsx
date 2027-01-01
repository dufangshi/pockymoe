// Provider presets come from CC Switch via upstreamPresets.ts.
// Copyright (c) 2025 Jason Young. MIT; see THIRD_PARTY_NOTICES.md.
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Select, ErrorMark, MiddleName } from '@pockymoe/thread-ui';
import { FlaskConical } from 'lucide-react';
import { useEffect, useId, useMemo, useState } from 'react';
import { ApiError } from '../lib/api';
import {
  allConnectionProtocols,
  connectionErrorMessage,
  connectionsApi,
  isPlaneProtocol,
  errorCode,
  modelImageCapability,
  protocolLabel,
  updateModelImageOverride,
  type ConnectionDraft,
  type ConnectionProtocol,
  type ConnectionSummary,
  type DiscoveredModel,
} from '../lib/connections';
import { useConnectionTestText } from '../lib/connectionTest';
import { ConnectionModelField } from './ConnectionModelField';
import { ConnectionModels } from './ConnectionModels';
import { useModelText } from '../lib/upstreamI18n';
import { upstreamPresets } from './upstreamPresets';

const field =
  'host-input mt-1 min-h-10 w-full min-w-0 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-panel)] px-2.5 py-1.5 text-sm sm:min-h-9';
const label = 'block text-xs font-medium text-[var(--theme-fg-soft)]';
const presetProtocol: Record<string, ConnectionProtocol> = {
  codex: 'openai_responses',
  claude: 'anthropic',
  gemini: 'gemini',
};

type Preset = {
  name: string;
  protocol: ConnectionProtocol;
  baseUrl: string;
  model: string;
  authType: 'api_key' | 'bearer';
};
export const connectionPresets: Preset[] = [
  ...new Map(
    upstreamPresets
      .filter((p) => presetProtocol[p.harness] && p.baseUrl)
      .map((p) => {
        const protocol = presetProtocol[p.harness]!;
        return [
          `${protocol} ${p.baseUrl}`,
          {
            name: p.name,
            protocol,
            baseUrl: p.baseUrl,
            model: p.model,
            authType: p.authType === 'bearer' ? 'bearer' : 'api_key',
          } satisfies Preset,
        ] as const;
      }),
  ).values(),
];

type Form = {
  modelPolicies: NonNullable<ConnectionDraft['modelPolicies']>;
  name: string;
  protocol: ConnectionProtocol;
  baseUrl: string;
  apiKey: string;
  authType: 'api_key' | 'bearer';
  model: string;
  headers: string | null;
  modelInputs: Record<string, string[]>;
};

function fromSummary(
  c: ConnectionSummary | null | undefined,
  protocol: ConnectionProtocol,
): Form {
  return {
    name: c?.name ?? '',
    protocol: c?.protocol ?? protocol,
    baseUrl: c?.baseUrl ?? '',
    apiKey: '',
    authType: c?.authType ?? 'api_key',
    model: c?.model ?? '',
    headers: null,
    modelInputs: c?.modelInputs ? { ...c.modelInputs } : {},
    modelPolicies: c?.modelPolicies ?? {},
  };
}

function sameModelInputs(
  left: Record<string, string[]>,
  right: Record<string, string[]>,
) {
  const leftKeys = Object.keys(left).sort();
  const rightKeys = Object.keys(right).sort();
  if (leftKeys.length !== rightKeys.length) return false;
  return leftKeys.every(
    (key, idx) =>
      key === rightKeys[idx] &&
      JSON.stringify(left[key]) === JSON.stringify(right[key]),
  );
}

/** `Name: value` per line; null means the line is invalid. */
export function parseHeaders(text: string) {
  const headers: Record<string, string> = {};
  for (const line of text.split('\n')) {
    if (!line.trim()) continue;
    const index = line.indexOf(':');
    if (index < 1) return null;
    const name = line.slice(0, index).trim();
    if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(name)) return null;
    headers[name] = line.slice(index + 1).trim();
  }
  return headers;
}

/**
 * The single add/edit form for an upstream connection. Saving stores the connection on
 * this device only; it never applies the connection to a harness or plugin.
 */
export function ConnectionForm({
  modelTools = false,
  initialHarness = '',
  openModels = false,
  apiRoot,
  initial,
  protocols = allConnectionProtocols,
  onSaved,
  onCancel,
  onDirtyChange,
}: {
  apiRoot: string;
  initial?: ConnectionSummary | null;
  protocols?: ConnectionProtocol[];
  onSaved: (connection: ConnectionSummary) => void;
  onCancel: () => void;
  onDirtyChange?: (dirty: boolean) => void;
  modelTools?: boolean;
  initialHarness?: string;
  openModels?: boolean;
}) {
  useI18n();
  const text = useModelText();
  const [modelsPage, setModelsPage] = useState(openModels);
  const id = useId();
  const api = useMemo(() => connectionsApi(apiRoot), [apiRoot]);
  const allowed = protocols.length ? protocols : allConnectionProtocols;
  const [base, setBase] = useState(initial ?? null);
  const pristine = useMemo(
    () => fromSummary(base, allowed[0]!),
    [base, allowed.join()],
  );
  const [form, setForm] = useState<Form>(pristine);
  const [discoveredModels, setDiscoveredModels] = useState<
    DiscoveredModel[] | null
  >(null);
  const [modelFilter, setModelFilter] = useState('');
  const [preset, setPreset] = useState('');
  const testText = useConnectionTestText();
  const testHint = useId();
  const [busy, setBusy] = useState<'save' | 'test' | 'reload' | null>(null);
  const [error, setError] = useState('');
  const [conflict, setConflict] = useState(false);
  const [test, setTest] = useState<{ ok: boolean; text: string } | null>(null);
  const saved = !!base?.id;
  // The saved key is reused only for the same URL and wire format.
  const endpointChanged =
    !saved ||
    form.baseUrl.trim() !== (base?.baseUrl ?? '') ||
    form.protocol !== base?.protocol;
  const needsKey = endpointChanged || !base?.hasApiKey;
  const headers =
    form.headers === null ? undefined : parseHeaders(form.headers);
  const urlValid = /^https?:\/\/\S+$/i.test(form.baseUrl.trim());
  const dirty =
    form.name !== pristine.name ||
    form.protocol !== pristine.protocol ||
    form.baseUrl !== pristine.baseUrl ||
    form.apiKey !== pristine.apiKey ||
    form.authType !== pristine.authType ||
    form.model !== pristine.model ||
    form.headers !== pristine.headers ||
    !sameModelInputs(form.modelInputs, pristine.modelInputs) ||
    JSON.stringify(form.modelPolicies) !==
      JSON.stringify(pristine.modelPolicies);
  const [detected, setDetected] = useState<ConnectionProtocol[] | null>(null);
  const [truncated, setTruncated] = useState<boolean | null>(null);
  const unchanged =
    !endpointChanged &&
    !form.apiKey &&
    form.headers === null &&
    form.authType === pristine.authType;
  const catalogModels =
    discoveredModels ?? (unchanged ? base?.catalog?.models : null) ?? [];
  const knownModels = useMemo(() => {
    const map = new Map<string, { id: string; name?: string }>();
    for (const m of catalogModels) {
      map.set(m.id, { id: m.id, ...(m.name ? { name: m.name } : {}) });
    }
    const typed = form.model.trim();
    if (typed && !map.has(typed)) map.set(typed, { id: typed });
    for (const id of Object.keys(form.modelInputs)) {
      if (id.trim() && !map.has(id)) map.set(id, { id });
    }
    return [...map.values()];
  }, [catalogModels, form.model, form.modelInputs]);
  const selectedImage = modelImageCapability(
    form.model,
    form.modelInputs,
    catalogModels,
  );
  const filteredKnownModels = useMemo(() => {
    const q = modelFilter.trim().toLowerCase();
    if (!q) return knownModels;
    return knownModels.filter(
      (m) =>
        m.id.toLowerCase().includes(q) ||
        (m.name && m.name.toLowerCase().includes(q)),
    );
  }, [knownModels, modelFilter]);
  const protocolOutside = !allowed.includes(form.protocol);
  // A Plane credential has no model, headers or auth choice (docs/plane.md).
  const plane = isPlaneProtocol(form.protocol);
  const valid =
    !!form.name.trim() &&
    urlValid &&
    (!needsKey || !!form.apiKey) &&
    headers !== null &&
    (plane ||
      Object.values(form.modelPolicies).every(
        (policy) => policy.modelIds.length > 0,
      )) &&
    !protocolOutside;

  useEffect(() => onDirtyChange?.(dirty), [dirty]);

  function update(patch: Partial<Form>) {
    setForm((current) => ({ ...current, ...patch }));
    setTest(null);
    if (!conflict) setError('');
  }

  function draft(): ConnectionDraft {
    const includeModelInputs =
      !plane &&
      (Object.keys(form.modelInputs).length > 0 ||
        Object.keys(base?.modelInputs ?? {}).length > 0);
    return {
      ...(base?.id ? { id: base.id, revision: base.revision } : {}),
      name: form.name.trim(),
      protocol: form.protocol,
      baseUrl: form.baseUrl.trim(),
      ...(form.apiKey ? { apiKey: form.apiKey } : {}),
      ...(form.protocol === 'anthropic' ? { authType: form.authType } : {}),
      model: plane ? '' : form.model.trim(),
      ...(modelTools &&
      !plane &&
      (Object.keys(form.modelPolicies).length ||
        Object.keys(pristine.modelPolicies).length)
        ? { modelPolicies: form.modelPolicies }
        : {}),
      ...(plane ? {} : headers ? { headers } : {}),
      ...(includeModelInputs ? { modelInputs: form.modelInputs } : {}),
    };
  }

  async function save() {
    if (!valid || busy) return;
    setBusy('save');
    setError('');
    try {
      onSaved(await api.save(draft()));
    } catch (e) {
      const code = errorCode(e);
      setConflict(
        code === 'edit_conflict' ||
          (e instanceof ApiError && e.statusCode === 409 && !code),
      );
      setError(connectionErrorMessage(e, translate('settings.connSaveFailed')));
    } finally {
      setBusy(null);
    }
  }

  async function reloadLatest() {
    if (!base?.id) return;
    setBusy('reload');
    try {
      const latest = (await api.list()).connections.find(
        (c) => c.id === base.id && c.local,
      );
      if (!latest) throw Error(translate('settings.connGone'));
      setBase(latest);
      setForm(fromSummary(latest, allowed[0]!));
      setConflict(false);
      setError('');
    } catch (e) {
      setError(connectionErrorMessage(e, translate('settings.connLoadFailed')));
    } finally {
      setBusy(null);
    }
  }

  async function runTest() {
    setBusy('test');
    setTest(null);
    try {
      const result =
        saved && !dirty
          ? await api.test({ id: base!.id, model: form.model.trim() })
          : await api.test(draft());
      setTest({
        ok: result.ok !== false,
        text:
          result.ok === false
            ? translate('settings.connTestFailed')
            : (testText.passed(form.name.trim(), result) ??
              (typeof result.latencyMs === 'number'
              ? translate('settings.connTestOkLatency', {
                  ms: result.latencyMs,
                })
              : translate('settings.connTestOk'))),
      });
    } catch (e) {
      setTest({
        ok: false,
        text:
          e instanceof ApiError && [404, 405].includes(e.statusCode) && dirty
            ? translate('settings.connTestSaveFirst')
            : testText.failed(e, translate('settings.connTestFailed')),
      });
    } finally {
      setBusy(null);
    }
  }

  const discoverKey = JSON.stringify([
    form.protocol,
    form.baseUrl.trim(),
    form.apiKey,
    form.authType,
    form.headers,
  ]);
  const canDiscover = urlValid && (!needsKey || !!form.apiKey);
  useEffect(() => {
    setDiscoveredModels(null);
    setDetected(null);
    setTruncated(null);
  }, [discoverKey]);
  const manage = modelTools && !plane && modelsPage;
  // A conflict's mark sits by its "Load the latest version" button instead.
  const saveFailure = !!error && !(conflict && saved) && busy !== 'save';
  return (
    <form
      className="space-y-3"
      noValidate
      onSubmit={(e) => {
        // The form can be rendered from inside another form through a portal.
        e.preventDefault();
        e.stopPropagation();
        void save();
      }}
    >
      {modelTools && !plane && (
        <div className="connection-tabs flex gap-1 rounded-xl border border-[var(--theme-border)] p-1 text-xs">
          {[false, true].map((page) => (
            <button
              type="button"
              key={String(page)}
              aria-pressed={page === manage}
              onClick={(event) => {
                setModelsPage(page);
                const body = event.currentTarget.closest(
                  '.host-secondary-window-body',
                );
                if (body) body.scrollTop = 0;
              }}
              className={`min-h-10 flex-1 rounded-lg font-medium ${page === manage ? 'bg-[var(--theme-hover)] text-[var(--theme-accent-strong)]' : 'text-[var(--theme-fg-muted)]'}`}
            >
              {page ? text('modelsTab') : text('connectionTab')}
            </button>
          ))}
        </div>
      )}
      <div hidden={manage} className="space-y-3">
        {!saved && !plane && (
          <label className={label}>
            {translate('settings.connPreset')}
            <Select
              className={field}
              value={preset}
              onValueChange={(selectedValue) => {
                setPreset(selectedValue);
                const p = connectionPresets[Number(selectedValue)];
                if (selectedValue === '' || !p) return;
                update({
                  name: p.name,
                  protocol: p.protocol,
                  baseUrl: p.baseUrl,
                  model: p.model,
                  authType: p.authType,
                });
              }}
            >
              <option value="">{translate('settings.connPresetCustom')}</option>
              {connectionPresets.map((p, i) =>
                allowed.includes(p.protocol) ? (
                  <option key={i} value={i}>
                    {p.name} · {protocolLabel(p.protocol)}
                  </option>
                ) : null,
              )}
            </Select>
          </label>
        )}
        <div className="grid gap-3 sm:grid-cols-2">
          <label className={label}>
            {translate('settings.connName')}
            <input
              className={field}
              required
              value={form.name}
              autoComplete="off"
              onChange={(e) => update({ name: e.target.value })}
            />
          </label>
          {/* The note explains the API format: it sits under that field, not under the
              name beside it on a wide form (UI §12). */}
          <div>
            <label className={label}>
              {translate('settings.connProtocol')}
              <Select
                className={field}
                value={form.protocol}
                aria-describedby={`${id}-protocol`}
                onValueChange={(selectedValue) =>
                  update({ protocol: selectedValue as ConnectionProtocol })
                }
              >
                {allConnectionProtocols
                  .filter((p) => allowed.includes(p) || p === form.protocol)
                  .map((p) => (
                    <option key={p} value={p} disabled={!allowed.includes(p)}>
                      {protocolLabel(p)}
                    </option>
                  ))}
              </Select>
            </label>
            <p
              id={`${id}-protocol`}
              className={`mt-1 text-xs ${protocolOutside ? 'text-[var(--status-danger-fg)]' : 'text-[var(--theme-fg-muted)]'}`}
            >
              {translate(
                protocolOutside
                  ? 'settings.connProtocolNotHere'
                  : plane
                    ? 'settings.connPlaneHint'
                    : 'settings.connProtocolHint',
              )}
            </p>
          </div>
        </div>
        <label className={label}>
          {translate('settings.connBaseUrl')}
          <input
            className={field}
            type="url"
            inputMode="url"
            required
            placeholder={
              form.protocol === 'plane_api'
                ? 'https://plane.example.com'
                : form.protocol === 'plane_feed'
                  ? 'https://bridge.example.com'
                  : 'https://api.example.com/v1'
            }
            value={form.baseUrl}
            autoComplete="off"
            spellCheck={false}
            onChange={(e) => update({ baseUrl: e.target.value })}
          />
        </label>
        <div
          className={
            form.protocol === 'anthropic' ? 'grid gap-3 sm:grid-cols-2' : ''
          }
        >
          <div>
            <div className="flex flex-wrap items-center justify-between gap-1.5">
              <label htmlFor={`${id}-api-key`} className={label}>
                {translate(
                  form.protocol === 'plane_api'
                    ? 'settings.connPlaneApiKey'
                    : form.protocol === 'plane_feed'
                      ? 'settings.connPlaneFeedToken'
                      : 'settings.connApiKey',
                )}
              </label>
              {saved && base?.hasApiKey && !endpointChanged && (
                <span className="settings-secret-badge">
                  {translate('files.saved_c0ae8f')}
                </span>
              )}
            </div>
            <input
              id={`${id}-api-key`}
              className={field}
              type="password"
              autoComplete="new-password"
              required={needsKey}
              placeholder={needsKey ? '' : translate('settings.connApiKeyKeep')}
              value={form.apiKey}
              aria-describedby={`${id}-key`}
              onChange={(e) => update({ apiKey: e.target.value })}
            />
            {saved && base?.hasApiKey && endpointChanged && (
              <p
                id={`${id}-key`}
                className="mt-1 text-xs text-[var(--theme-fg-muted)]"
              >
                {translate('settings.connApiKeyEndpointChanged')}
              </p>
            )}
          </div>
          {form.protocol === 'anthropic' && (
            <label className={label}>
              {translate('settings.connAuth')}
              <Select
                className={field}
                value={form.authType}
                onValueChange={(selectedValue) =>
                  update({ authType: selectedValue as Form['authType'] })
                }
              >
                <option value="api_key">
                  {translate('settings.connAuthKey')}
                </option>
                <option value="bearer">
                  {translate('settings.connAuthBearer')}
                </option>
              </Select>
            </label>
          )}
        </div>
      </div>
      {manage && (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="min-w-0 flex-1 truncate text-sm font-medium">
              {form.name}
            </div>
            <button
              type="button"
              className="host-secondary-button min-h-10 rounded-lg border px-3 text-xs"
              disabled={!canDiscover || !!busy}
              onClick={async () => {
                setBusy('reload');
                setError('');
                try {
                  const result = await api.models(
                    saved && !dirty && base
                      ? { id: base.id }
                      : {
                          ...draft(),
                          name:
                            form.name.trim() ||
                            new URL(form.baseUrl.trim()).hostname,
                        },
                  );
                  setDiscoveredModels(result.models);
                  setDetected(result.protocols ?? []);
                  setTruncated(!!result.truncated);
                } catch (reason) {
                  setError(
                    connectionErrorMessage(
                      reason,
                      translate('settings.connLoadFailed'),
                    ),
                  );
                } finally {
                  setBusy(null);
                }
              }}
            >
              {busy === 'reload' ? text('loading') : text('fetchModels')}
            </button>
          </div>
          {!canDiscover && (
            <p className="text-xs text-[var(--theme-fg-muted)]">
              {text('enterCredentials')}
            </p>
          )}
          {(truncated ?? (unchanged && base?.catalog?.truncated)) && (
            <p className="text-xs text-[var(--theme-fg-muted)]">
              {text('partialList')}
            </p>
          )}
          <ConnectionModels
            initialHarness={initialHarness}
            policies={form.modelPolicies}
            defaultId={form.model}
            protocols={[
              form.protocol,
              ...(detected ??
                (unchanged ? base?.catalog?.protocols : []) ??
                []),
            ]}
            discovered={catalogModels}
            onChange={(modelPolicies) => update({ modelPolicies })}
          />
        </>
      )}
      <div hidden={manage} className="space-y-3">
        {!plane && (
          <>
            <ConnectionModelField
              value={form.model}
              onChange={(model) => update({ model })}
              canDiscover={canDiscover}
              discoverKey={discoverKey}
              discover={(signal) => api.models(draft(), signal)}
              onModelsLoaded={setDiscoveredModels}
            />
            {form.model.trim() && (
              <div className="space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface,var(--theme-panel))] px-2.5 py-1.5">
                  <label className="flex min-h-10 min-w-0 cursor-pointer items-center gap-2 text-xs text-[var(--theme-fg)] sm:min-h-8">
                    <input
                      type="checkbox"
                      checked={selectedImage.accepts}
                      onChange={(e) =>
                        update({
                          modelInputs: updateModelImageOverride(
                            form.modelInputs,
                            form.model,
                            e.target.checked,
                            selectedImage.defaultAccepts,
                          ),
                        })
                      }
                    />
                    <span className="font-medium">
                      {translate('settings.connModelAcceptsImages')}
                    </span>
                  </label>
                  {selectedImage.source !== 'unknown' && (
                    <span className="text-[11px] text-[var(--theme-fg-muted)]">
                      {translate(
                        selectedImage.source === 'custom'
                          ? 'settings.connModelImagesCustom'
                          : 'settings.connModelImagesFromCatalog',
                      )}
                    </span>
                  )}
                </div>
                <p className="text-[11px] leading-4 text-[var(--theme-fg-muted)]">
                  {translate('settings.connModelImagesHint')}
                </p>
              </div>
            )}
            {!modelTools && knownModels.length > 1 && (
              <details className="text-xs">
                <summary className="settings-summary cursor-pointer py-1 text-xs text-[var(--theme-fg-muted)]">
                  {translate('settings.connModelCapabilitiesCount', {
                    count: knownModels.length,
                  })}
                </summary>
                <div className="mt-1.5 space-y-1.5 rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface,var(--theme-panel))] p-2">
                  {knownModels.length > 6 && (
                    <input
                      type="search"
                      className="host-input min-h-8 w-full rounded-md border border-[var(--theme-border)] bg-[var(--theme-panel)] px-2 py-1 text-xs"
                      placeholder={translate(
                        'settings.connModelFilterPlaceholder',
                      )}
                      aria-label={translate(
                        'settings.connModelFilterPlaceholder',
                      )}
                      value={modelFilter}
                      onChange={(e) => setModelFilter(e.target.value)}
                    />
                  )}
                  <ul className="space-y-1 pr-0.5">
                    {filteredKnownModels.map((entry) => {
                      const cap = modelImageCapability(
                        entry.id,
                        form.modelInputs,
                        catalogModels,
                      );
                      const title =
                        entry.name && entry.name !== entry.id
                          ? `${entry.name} · ${entry.id}`
                          : entry.id;
                      return (
                        <li
                          key={entry.id}
                          className="flex min-w-0 items-center justify-between gap-2 rounded-md px-1.5 py-1"
                        >
                          <label className="flex min-h-10 min-w-0 flex-1 cursor-pointer items-center gap-2 text-xs text-[var(--theme-fg)] sm:min-h-8">
                            <input
                              type="checkbox"
                              checked={cap.accepts}
                              aria-label={`${entry.id} — ${translate('settings.connModelAcceptsImages')}`}
                              onChange={(e) =>
                                update({
                                  modelInputs: updateModelImageOverride(
                                    form.modelInputs,
                                    entry.id,
                                    e.target.checked,
                                    cap.defaultAccepts,
                                  ),
                                })
                              }
                            />
                            <span className="min-w-0 flex-1" title={title}>
                              <MiddleName name={title} />
                            </span>
                          </label>
                          {cap.source !== 'unknown' && (
                            <span className="shrink-0 text-[11px] text-[var(--theme-fg-muted)]">
                              {translate(
                                cap.source === 'custom'
                                  ? 'settings.connModelImagesCustom'
                                  : 'settings.connModelImagesFromCatalog',
                              )}
                            </span>
                          )}
                        </li>
                      );
                    })}
                  </ul>
                </div>
              </details>
            )}
          </>
        )}
        {!plane && (
          <details
            className="text-xs"
            open={form.headers !== null || undefined}
          >
            <summary className="settings-summary cursor-pointer py-1 text-xs text-[var(--theme-fg-muted)]">
              {translate('settings.connAdvanced')}
            </summary>
            <label className={`mt-2 ${label}`}>
              {translate('settings.connHeaders')}
              <textarea
                className={`${field} font-mono text-xs`}
                rows={3}
                spellCheck={false}
                value={form.headers ?? ''}
                placeholder={
                  base?.headers && Object.keys(base.headers).length
                    ? translate('settings.connHeadersStored', {
                        names: Object.keys(base.headers).join(', '),
                      })
                    : 'X-Example: value'
                }
                onChange={(e) => update({ headers: e.target.value })}
              />
            </label>
            {headers === null && (
              <p
                role="alert"
                className="mt-1 text-xs text-[var(--status-danger-fg)]"
              >
                {translate('settings.connHeadersInvalid')}
              </p>
            )}
          </details>
        )}
      </div>
      <div hidden={manage} className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          className="host-secondary-button inline-flex min-h-10 items-center gap-1.5 sm:min-h-9 rounded-lg border px-3 text-xs disabled:opacity-40"
          disabled={!!busy || !canDiscover || headers === null}
          aria-describedby={!test && !plane ? testHint : undefined}
          onClick={() => void runTest()}
        >
          <FlaskConical size={14} />
          {busy === 'test'
            ? translate('settings.connTesting')
            : translate('settings.connTest')}
        </button>
        {test &&
          (test.ok ? (
            <span
              role="status"
              className="min-w-0 break-words text-xs text-[var(--theme-accent-strong)]"
            >
              {test.text}
            </span>
          ) : (
            <ErrorMark message={test.text} onRetry={() => void runTest()} />
          ))}
        {!test && !plane && (
          <span
            id={testHint}
            className="min-w-0 flex-1 basis-40 text-[11px] leading-4 text-[var(--theme-fg-muted)]"
          >
            {testText.cost}
          </span>
        )}
      </div>
      {error && conflict && saved && (
        // Saving again would fail again: the way out stays a visible button.
        <div className="flex items-center gap-1">
          <button
            type="button"
            className="host-secondary-button min-h-9 rounded-lg border px-3 text-xs"
            disabled={!!busy}
            onClick={() => void reloadLatest()}
          >
            {translate('settings.connReloadLatest')}
          </button>
          <ErrorMark message={error} />
        </div>
      )}
      <div
        className="form-dialog-actions"
        data-testid="connection-form-actions"
      >
        <button
          type="button"
          className="host-secondary-button min-h-10 whitespace-nowrap rounded-lg border px-4 text-[13px] sm:min-h-9"
          disabled={busy === 'save'}
          onClick={onCancel}
        >
          {translate('settings.connCancel')}
        </button>
        <button
          type="submit"
          className="relay-button-primary !min-h-10 whitespace-nowrap !px-4 sm:!min-h-9"
          aria-label={translate('settings.connSave')}
          disabled={!valid || !!busy || (saved && !dirty)}
        >
          {busy === 'save'
            ? translate('settings.connSaving')
            : translate('settings.connSaveShort')}
        </button>
        {saveFailure && <ErrorMark message={error} />}
      </div>
    </form>
  );
}
