import { lacksPortSharing, loadPortMappings, openDevicePortPreview, privatePreviewUrl, type PortMapping as Mapping, type PortMappingList, type PortPauseReason, type PortRebindProposal, type PreviewAccess } from '../lib/portPreview';
import { confirmAsync, CopyButton, ErrorMark, Select } from '@pockymoe/thread-ui';
import { getLocale, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useEffect, useRef, useState } from 'react';
import { ArrowUpCircle, ChevronDown, ExternalLink, Globe, KeyRound, LockKeyhole, Pin, Plus, RefreshCw, Square } from 'lucide-react';
import { preferencesText as text } from '../lib/preferencesI18n';
import { DeviceStateMark } from './DeviceStateMark';
import { ApiError, request } from '../lib/api';
import { fetchCachedRuntimeConfig } from '../lib/hostCapabilities';
import { onPortsChanged, publishPortMappingCount, usablePortCount } from '../lib/portMappingCount';
import { useAppShellNav } from './AppShellNavContext';
import { FormDialog } from './FormDialog';
import './port-mappings.css';

interface LocalLink { port: number; path: string }

export function parseLocalPreviewLink(href: string): LocalLink | null {
  try {
    const url = new URL(/^(?:localhost|127\.0\.0\.1|\[::1\]):\d/i.test(href) ? `http://${href}` : href);
    if (url.protocol !== 'http:' || !['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)
      || url.username || url.password) return null;
    // URL normalizes an explicit :80 to the default port.
    const port = Number(url.port || 80);
    if (port < 1 || port > 65535) return null;
    return { port, path: url.pathname + url.search + url.hash };
  } catch { return null; }
}

const modes = { private: 'portPrivate', password: 'portPassword', public: 'portPublic' } as const;
const healthText = { online: 'portOnline', unreachable: 'portUnreachable', starting: 'portStarting', checking: 'portChecking', paused: 'portPaused', unknown: 'portUnknown' } as const;
const pauseText = {
  serviceStopped: 'portServiceStopped', serviceChanged: 'portServiceChanged', identityUnknown: 'portIdentityUnknown',
  notConfirmed: 'portNotConfirmed', deviceChanged: 'portDeviceChanged',
} as const satisfies Record<PortPauseReason, string>;
/** With these something may listen that only a person can vouch for. */
const rebindable: PortPauseReason[] = ['serviceChanged', 'notConfirmed', 'deviceChanged'];
const sourceText = { cli: 'portFromCli', web: 'portFromWeb', panel: 'portFromPanel' } as const;
const fill = (message: string, values: Record<string, string>) => message.replace(/\{(\w+)\}/g, (found, key: string) => values[key] ?? found);
const shortTime = (at: number) => new Date(at).toLocaleString(getLocale(), {
  ...(new Date(at).getFullYear() === new Date().getFullYear() ? {} : { year: 'numeric' as const }),
  month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit',
});
const untilText = (expiresAt: number | null | undefined) => expiresAt ? fill(text('portUntil'), { time: shortTime(expiresAt) }) : text('portUntilRevoked');
const primary = 'relay-button-primary inline-flex min-h-10 items-center justify-center gap-1 rounded-lg px-3 text-[13px] font-semibold';
const inputClass = 'min-h-10 min-w-0 w-full rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface-strong)] px-2.5 text-sm text-[var(--theme-fg)]';

const HOUR = 3600;
const durations = { forever: null, hour: HOUR, day: 24 * HOUR, week: 7 * 24 * HOUR, month: 30 * 24 * HOUR } as const;
const durationText = { forever: 'portForever', hour: 'portHour', day: 'portDay', week: 'portWeek', month: 'portMonth' } as const;
/** What the device accepts: ten years. */
const LONGEST_HOURS = 3650 * 24;

interface Access { mode: PreviewAccess; password?: string; expiresInSeconds?: number | null }

function AccessEditor({ sharing, persistent, busy, save }: {
  sharing: NonNullable<Mapping['sharing']>; persistent: boolean; busy: boolean; save: (access: Access) => void;
}) {
  const [mode, setMode] = useState(sharing.mode);
  const [password, setPassword] = useState('');
  const guest = sharing.url;
  const shared = sharing.mode !== 'private';
  // The end a link already has stays unless another one is chosen.
  const end = shared && sharing.expiresAt ? sharing.expiresAt : undefined;
  const [lasts, setLasts] = useState<keyof typeof durations | 'keep' | 'custom'>(end ? 'keep' : 'forever');
  const [amount, setAmount] = useState('12');
  const [unit, setUnit] = useState<'hours' | 'days'>('hours');
  const keptPassword = sharing.durable === true && sharing.mode === 'password' && mode === 'password';
  const hours = Number(amount) * (unit === 'days' ? 24 : 1);
  const customInvalid = lasts === 'custom' && !(Number.isInteger(Number(amount)) && hours >= 1 && hours <= LONGEST_HOURS);
  const seconds = () => lasts === 'custom' ? hours * HOUR
    : lasts === 'keep' ? Math.max(60, Math.round((end! - Date.now()) / 1000)) : durations[lasts];
  const passwordMissing = mode === 'password' && (password ? password.trim().length < 8 : !keptPassword);
  return <form className="port-editor" onSubmit={event => {
    event.preventDefault();
    save({
      mode,
      ...(mode === 'password' && password ? { password } : {}),
      ...(sharing.durable && mode !== 'private' ? { expiresInSeconds: seconds() } : {}),
    });
    setPassword('');
  }}>
    {guest && <div className="flex items-center gap-2">
      <div className="min-w-0 flex-1">
        <a className="block truncate font-mono text-xs underline underline-offset-2" href={guest} target="_blank" rel="noreferrer">{guest}</a>
        <span className="host-muted text-xs">{fill(text('portGuestUntil'), { until: untilText(sharing.expiresAt) })}</span>
      </div>
      <CopyButton value={guest} label={text('portGuestCopy')} />
    </div>}
    <div className="product-segmented is-compact !grid grid-cols-3" role="group" aria-label={text('portAccess')}>
      {(['private', 'password', 'public'] as const).map(option => <button type="button" key={option} className="product-segment !px-1" disabled={busy} aria-pressed={option === mode} onClick={() => { setMode(option); setPassword(''); }}>{text(modes[option])}</button>)}
    </div>
    {mode === 'password' && <input aria-label={text('portSecret')} placeholder={text(keptPassword ? 'portSecretKept' : 'portSecret')} className={inputClass} type="password" autoComplete="new-password" required={!keptPassword} minLength={8} maxLength={256} value={password} disabled={busy} onChange={event => setPassword(event.target.value)} />}
    {mode !== 'private' && sharing.durable && <div className="port-duration">
      <Select className="port-select" aria-label={text('portDuration')} value={lasts} disabled={busy} onValueChange={value => setLasts(value as typeof lasts)}
        options={[
          ...(end ? [{ value: 'keep', label: untilText(end) }] : []),
          ...(Object.keys(durations) as (keyof typeof durations)[]).map(value => ({ value, label: text(durationText[value]) })),
          { value: 'custom', label: text('portCustom') },
        ]} />
      {lasts === 'custom' && <>
        <input className={inputClass} type="number" inputMode="numeric" aria-label={text('portAmount')} min="1" max={unit === 'days' ? LONGEST_HOURS / 24 : LONGEST_HOURS} step="1" required value={amount} disabled={busy} onChange={event => setAmount(event.target.value)} />
        <Select className="port-select" aria-label={text('portUnit')} value={unit} disabled={busy} onValueChange={value => setUnit(value as typeof unit)}
          options={[{ value: 'hours', label: text('portHours') }, { value: 'days', label: text('portDays') }]} />
      </>}
    </div>}
    <p className="settings-note host-muted text-xs leading-5">
      {text(mode === 'private' ? 'portRestriction' : mode === 'password' ? 'portProtected' : 'portWarn')}
      {mode !== 'private' && ` ${sharing.durable
        ? text(lasts !== 'forever' ? 'portDatedNote' : persistent ? 'portForeverNote' : 'portForeverKeeps')
        : `${text('portLifetime')} ${text(sharing.durable === false ? 'portRelayLimit' : 'portDeviceLimit')}`}`}
    </p>
    {(mode !== 'private' || shared) && <div className="flex justify-end">
      <button className={primary} disabled={busy || passwordMissing || (mode !== 'private' && customInvalid)}>{text(busy ? 'portWorking' : mode === 'private' ? 'portRevoke' : !shared ? 'portGenerate' : sharing.durable && mode === sharing.mode ? 'portSave' : 'portReplace')}</button>
    </div>}
  </form>;
}

const local = (mapping: Mapping) => `127.0.0.1:${mapping.port}`;

/** The version decides only while the list is empty; unread, nothing is claimed. */
async function readOutdated(deviceId: string, mappings: Mapping[]): Promise<boolean> {
  if (mappings.length) return lacksPortSharing(mappings, undefined);
  return fetchCachedRuntimeConfig(deviceId).then(config => lacksPortSharing(mappings, config?.appVersion), () => false);
}

/**
 * What an older Supervisor cannot do, with the way to update it. Exception to
 * docs/ui-principles.md §11 (a reason sits behind a mark): the missing access
 * button and health check have no control left to put a mark on, so without this
 * line the panel would look complete.
 */
function UpdateNotice({ deviceId, message }: { deviceId: string; message: string }) {
  const shellNav = useAppShellNav();
  return <div className="port-update" role="status" data-testid="ports-update-notice">
    <ArrowUpCircle size={16} aria-hidden="true" />
    <span>{message}</span>
    <button type="button" onClick={event => {
      event.currentTarget.focus();
      shellNav?.openDeviceSettings?.(deviceId, 'device');
    }}>{text('portsUpdate')}</button>
  </div>;
}

/**
 * Embedded: the port manager, in the thread's dock and in the device's settings.
 * Otherwise it draws nothing until a local address in the conversation is
 * pressed, then asks whether to map and open it.
 */
export function PortMappingsControl({ deviceId, embedded = false }: { deviceId: string; embedded?: boolean }) {
  useI18n();
  const [link, setLink] = useState<LocalLink | null>(null);
  const [mappings, setMappings] = useState<Mapping[]>([]);
  const [available, setAvailable] = useState<boolean | null>(null);
  const [outdated, setOutdated] = useState<'sharing' | 'api' | null>(null);
  const [port, setPort] = useState('');
  const [label, setLabel] = useState('');
  const [working, setWorking] = useState('');
  const busy = Boolean(working);
  const [expanded, setExpanded] = useState('');
  const [base, setBase] = useState<string>();
  const revision = useRef(0);
  const [error, setError] = useState<{ at: string; message: string; kind: 'error' | 'unavailable' } | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [stale, setStale] = useState(false);
  const lifetime = useRef<AbortController | null>(null);
  const api = `relay/devices/${encodeURIComponent(deviceId)}/api/port-mappings`;
  useEffect(() => {
    const controller = new AbortController();
    lifetime.current = controller;
    return () => controller.abort();
  }, []);
  useEffect(() => {
    if (embedded) return;
    const intercept = (event: MouseEvent) => {
      if (event.defaultPrevented || event.button !== 0 || !(event.target instanceof Element)) return;
      const anchor = event.target.closest<HTMLAnchorElement>('a[href]');
      if (!anchor?.closest('.thread-timeline-surface')) return;
      const target = parseLocalPreviewLink(anchor.getAttribute('href') ?? '');
      if (!target) return;
      event.preventDefault();
      event.stopPropagation();
      setError(null);
      setLink(target);
    };
    document.addEventListener('click', intercept, true);
    return () => document.removeEventListener('click', intercept, true);
  }, [embedded]);
  useEffect(() => {
    if (!embedded && !link) return;
    const controller = new AbortController();
    setAvailable(null);
    setMappings([]);
    setOutdated(null);
    setStale(false);
    setExpanded('');
    setError(null);
    void loadPortMappings(deviceId, controller.signal).then(([list, config]) => {
      if (controller.signal.aborted) return;
      setMappings(list.mappings); setAvailable(config.available); setBase(config.baseUrl);
      if (embedded) void readOutdated(deviceId, list.mappings).then(value => { if (!controller.signal.aborted) setOutdated(value ? 'sharing' : null); });
    }).catch(cause => {
      if (controller.signal.aborted) return;
      if (cause instanceof ApiError && cause.statusCode === 404) {
        setOutdated('api');
        setError({ at: 'load', kind: 'unavailable', message: translate("devices.updateThisDeviceSSupervisorToEnable_827e58") });
      } else setError({ at: 'load', kind: 'error', message: cause instanceof Error ? cause.message : translate("devices.couldNotLoadPortMappings") });
    });
    return () => controller.abort();
  }, [deviceId, embedded, link, attempt]);
  useEffect(() => { if (available !== null) publishPortMappingCount(deviceId, stale ? null : usablePortCount({ mappings })); }, [deviceId, mappings, available, stale]);

  useEffect(() => {
    if (!embedded || busy || available !== true) return;
    const controller = new AbortController();
    const generation = revision.current;
    let pending = false;
    let again = false;
    const refresh = () => {
      if (document.hidden || pending) { again = true; return; }
      pending = true;
      again = false;
      void request<PortMappingList>(api, { signal: controller.signal }).then(list => {
        if (controller.signal.aborted || generation !== revision.current) return;
        setMappings(list.mappings);
        setStale(false);
        return readOutdated(deviceId, list.mappings).then(value => { if (!controller.signal.aborted) setOutdated(value ? 'sharing' : null); });
      }).catch(() => { if (!controller.signal.aborted) setStale(true); }).finally(() => {
        pending = false;
        if (again && !document.hidden && !controller.signal.aborted) refresh();
      });
    };
    // An action just ended: read what it did to the other mappings too.
    if (generation) refresh();
    const timer = window.setInterval(refresh, 10_000);
    document.addEventListener('visibilitychange', refresh);
    const stop = onPortsChanged(deviceId, refresh);
    return () => { controller.abort(); stop(); clearInterval(timer); document.removeEventListener('visibilitychange', refresh); };
  }, [embedded, deviceId, api, busy, available]);

  async function action(at: string, run: (signal: AbortSignal) => Promise<void>) {
    const signal = lifetime.current!.signal;
    revision.current++;
    setWorking(at); setError(null);
    try { await run(signal); }
    catch (cause) { if (!signal.aborted) setError({ at, kind: 'error', message: cause instanceof Error ? cause.message : translate("devices.portMappingFailed") }); }
    finally { if (!signal.aborted) setWorking(''); }
  }
  async function enable(value: number, signal: AbortSignal): Promise<Mapping> {
    const mapping = await request<Mapping>(api, {
      method: 'POST', signal, body: JSON.stringify({ port: value, label }),
    });
    if (!signal.aborted) setMappings(items => items.some(item => item.id === mapping.id) ? items.map(item => item.id === mapping.id ? mapping : item) : [...items, mapping]);
    return mapping;
  }
  async function launch(mapping: Mapping, path: string, signal: AbortSignal) {
    return openDevicePortPreview(deviceId, mapping.id, path, signal);
  }
  function open(mapping?: Mapping, target = link) {
    const at = mapping ? `open:${mapping.id}` : 'link';
    // Reserve the tab in the click handler so asynchronous API calls do not
    // trigger the browser's popup blocker. Never expose the main window opener.
    const tab = window.open('about:blank', '_blank');
    if (!tab) { setError({ at, kind: 'error', message: translate("devices.allowPopupsForThisSiteThenTry") }); return; }
    tab.opener = null;
    void action(at, async signal => {
      try {
        const selected = mapping ?? await enable(target!.port, signal);
        const result = await launch(selected, target?.path ?? '/', signal);
        if (signal.aborted) { tab.close(); return; }
        tab.location.replace(result.url);
        setLink(null);
      } catch (cause) { tab.close(); throw cause; }
    });
  }
  const buttonClass = 'host-secondary-button min-h-10 rounded-md border px-3 text-sm disabled:opacity-50';
  function update(mapping: Mapping, operation: 'check' | 'share' | 'grant' | 'promote', body?: object) {
    void action(`${operation}:${mapping.id}`, async signal => {
      const result = await request<Mapping | { stopped: true }>(`${api}/${mapping.id}/${operation}`, {
        method: 'POST', signal, ...(body ? { body: JSON.stringify(body) } : {}),
      });
      if (signal.aborted) return;
      setMappings(items => items.flatMap(item => item.id !== mapping.id ? [item] : 'stopped' in result ? [] : [result]));
    });
  }
  /** The device says what listens now and what would open again; only then is it asked to bind. */
  function rebind(mapping: Mapping) {
    void action(`rebind:${mapping.id}`, async signal => {
      const post = (body: object) => request<Mapping | PortRebindProposal>(`${api}/${mapping.id}/rebind`, { method: 'POST', signal, body: JSON.stringify(body) });
      let result = await post({});
      if ('confirmationRequired' in result) {
        const { service, restores: { sharing } } = result;
        const names = service.unit ? [service.unit] : service.processes.map(({ pid, name }) => `${name || text('portRebindUnnamed')} (PID ${pid})`);
        const about = fill(text('portRebindService'), { address: `127.0.0.1:${service.port}`, service: names.join(', ') || text('portRebindUnnamed') });
        const opens = sharing.mode === 'private' ? text('portRebindPrivate')
          : fill(text('portRebindGuest'), { mode: text(modes[sharing.mode]), until: untilText(sharing.expiresAt) });
        if (!await confirmAsync({ title: text('portRebindTitle'), description: `${about} ${opens}`, confirmLabel: text('portRebind'), tone: sharing.mode === 'private' ? 'primary' : 'danger', signal })) return;
        result = await post({ confirm: result.confirm });
      }
      if (signal.aborted || 'confirmationRequired' in result) return;
      const bound = result;
      setMappings(items => items.map(item => item.id === mapping.id ? bound : item));
    });
  }
  const readiness = available === null && !error ? <p className="host-muted text-sm" role="status">{translate("devices.loadingPortMappings")}</p> : null;
  const mark = (at: string) => error?.at === at
    ? <ErrorMark kind={error.kind} message={error.message} onRetry={at === 'load' && error.kind === 'error' ? () => setAttempt(value => value + 1) : undefined} />
    : null;
  // Why Enable cannot be used: previews are off on this Relay, or the list did not load.
  const blocked = available === false
    ? <ErrorMark kind="unavailable" message={translate("devices.portPreviewsAreNotConfiguredOnThis")} />
    : mark('load');
  if (embedded) return <div className="port-manager">
    {outdated && <UpdateNotice deviceId={deviceId} message={text(outdated === 'api' ? 'portsUnsupported' : 'portsOutdated')} />}
    {readiness}
    <form className="port-create" onSubmit={event => {
      event.preventDefault();
      void action('enable', async signal => { await enable(Number(port), signal); setPort(''); setLabel(''); });
    }}>
      <input className={inputClass} type="number" inputMode="numeric" aria-label={translate('devices.hTTPPort')} placeholder={translate('devices.hTTPPort')} min="1" max="65535" required value={port} onChange={event => setPort(event.target.value)} disabled={busy} />
      <input className={inputClass} aria-label={translate('devices.portLabel')} placeholder={text('portOptional')} maxLength={40} value={label} onChange={event => setLabel(event.target.value)} disabled={busy} />
      <span className="flex items-center gap-1">
        <button className={primary} disabled={busy || available !== true}><Plus size={15} />{translate('devices.enable')}</button>
        {outdated !== 'api' && blocked}{mark('enable')}
      </span>
    </form>
    {mappings.length === 0 && available === true && <p className="host-muted py-6 text-center text-sm">{translate('devices.noEnabledPorts')}</p>}
    <ul>
      {mappings.map(mapping => {
        const { id, sharing, paused } = mapping;
        const health = stale && mapping.health ? 'unknown' : mapping.forwarding ?? mapping.health;
        const keepable = mapping.persistent === false && sharing?.canShare;
        const details = [
          mapping.label && { text: local(mapping), mono: true },
          mapping.source && { text: text(sourceText[mapping.source]) },
          mapping.persistent !== undefined && { text: text(mapping.persistent ? 'portLong' : 'portTemporary') },
          sharing && sharing.mode !== 'private' && sharing.expiresAt !== undefined && { text: fill(text('portGuestUntil'), { until: untilText(sharing.expiresAt) }) },
        ].filter(detail => !!detail);
        const mode = sharing?.mode ?? 'private';
        const AccessIcon = mode === 'password' ? KeyRound : mode === 'public' ? Globe : LockKeyhole;
        const address = available && privatePreviewUrl(base, id);
        const checking = working === `check:${id}`;
        const checked = mapping.checkedAt && new Date(mapping.checkedAt).toLocaleTimeString(getLocale());
        return <li className="port-entry" key={id}>
          <div className="port-row">
            <div className="port-title">
              <span className="truncate font-semibold" title={mapping.label}>{mapping.label || local(mapping)}</span>
              {details.length > 0 && <span className="port-details host-muted text-xs">{details.map(detail => <span key={detail.text} className={'mono' in detail ? 'font-mono' : undefined}>{detail.text}</span>)}</span>}
            </div>
            <div className="port-status">
              {health && <button className="port-tool" disabled={busy} type="button" aria-label={text('portCheck')} aria-description={text(healthText[checking ? 'checking' : health])} title={`${text('portCheck')}${checked ? ` · ${text('portChecked')} ${checked}` : ''}`} onClick={() => update(mapping, 'check')}>
                <DeviceStateMark state={checking || health === 'checking' || health === 'starting' || health === 'unknown' ? 'offline' : health === 'online' ? 'online' : 'unstable'} label={text(healthText[checking ? 'checking' : health])} />
                <RefreshCw size={12} />
              </button>}
              {!stale && paused && <ErrorMark kind="unavailable" label={text('portPaused')} message={text(pauseText[paused.reason] ?? 'portIdentityUnknown')} />}
              {mark(`check:${id}`)}
            </div>
            {sharing?.canShare && <button className="port-tool port-access" data-mode={mode} disabled={busy} aria-expanded={expanded === id} title={text('portAccess')} onClick={() => { setExpanded(expanded === id ? '' : id); setError(null); }}>
              <AccessIcon size={14} />{text(modes[mode])}<ChevronDown size={13} />
            </button>}
            <div className="port-actions">
              <button className="port-tool" aria-label={translate('devices.open')} title={translate('devices.open')} type="button" disabled={busy || !available} onClick={() => open(mapping, null)}><ExternalLink size={16} /></button>
              {mark(`open:${id}`)}
              {keepable && <button className="port-tool" type="button" aria-label={text('portKeep')} title={text('portKeep')} disabled={busy} onClick={() => update(mapping, 'promote')}><Pin size={15} /></button>}
              {mark(`promote:${id}`)}
              {address && <CopyButton value={address} label={text('portCopy')} />}
              <button className="port-tool port-stop" type="button" aria-label={translate('devices.stop')} title={translate('devices.stop')} disabled={busy} onClick={() => void action(`stop:${id}`, async signal => {
                if (!await confirmAsync({ title: `${text('portStop')} · ${local(mapping)}`, description: `${text('portStopHint')}${mapping.persistent ? ` ${text('portStopLong')}` : ''}`, confirmLabel: translate('devices.stop'), signal })) return;
                await request(`${api}/${id}`, { method: 'DELETE', signal });
                setMappings(items => items.filter(item => item.id !== id));
              })}><Square size={14} /></button>
              {mark(`stop:${id}`)}
            </div>
          </div>
          {!stale && paused && rebindable.includes(paused.reason) && <div className="port-rebind">
            <button className="host-secondary-button" type="button" disabled={busy} onClick={() => rebind(mapping)}>{text('portRebind')}</button>
            {mark(`rebind:${id}`)}
          </div>}
          {expanded === id && sharing?.canShare && <AccessEditor key={sharing.url ?? id} sharing={sharing} persistent={Boolean(mapping.persistent)} busy={busy} save={access => update(mapping, sharing.durable ? 'grant' : 'share', access)} />}
          {mark(`share:${id}`)}{mark(`grant:${id}`)}
        </li>;
      })}
    </ul>
    <p className="settings-note host-muted text-xs leading-5">{outdated ? translate('devices.stoppingAMappingClosesItsConnectionsThe') : text('portsLifecycle')}</p>
  </div>;
  return <>
    {link && <FormDialog title={translate("devices.openDeviceWebService")} description={translate("devices.enableAPrivateMappingFor1270", { value1: link.port })} busy={busy} onClose={() => setLink(null)}>
      <div className="space-y-4 min-w-0">
        <p className="host-muted text-sm break-all">{link.path}</p>
        {readiness}
        <div className="flex items-center justify-end gap-2">
          <button className={buttonClass} disabled={busy} onClick={() => setLink(null)}>{translate("devices.cancel")}</button>
          <button className={buttonClass} disabled={busy || available !== true} onClick={() => open()}>{busy ? translate("devices.opening") : translate("devices.enableAndOpen")}</button>
          {blocked}{mark('link')}
        </div>
      </div>
    </FormDialog>}
  </>;
}
