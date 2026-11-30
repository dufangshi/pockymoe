import { translate, useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { useEffect, useId, useRef, useState } from 'react';
import { ErrorMark } from '@pockymoe/thread-ui';
import type { HarnessResourceSettingsDto } from '@pockymoe/shared';
import {
  ApiError,
  fetchContextInspectionSettings,
  fetchHarnessResourceSettings,
  updateContextInspectionSettings,
  updateHarnessResourceSettings,
} from '../lib/api';
import { useSettingsDevice } from '../lib/settingsDevice';
import { useDeviceResource } from '../lib/useDeviceResource';
import { gibText, parseResourceField, RESOURCE_LIMITS, type ResourceField as Field } from './harnessResourceModel';
import { SettingsSkeleton } from './SettingsSkeleton';
import { StorageSettings } from './StorageSettings';
import './ResourceSettings.css';

type Draft = Record<Field, { on: boolean; text: string }>;

const FIELDS: Array<{
  field: Field;
  label: TranslationKey;
  hint: TranslationKey;
  range: TranslationKey;
  unit: () => string;
  fallback: string;
  step: string;
}> = [
  { field: 'idleReleaseMinutes', label: 'settings.idleRelease', hint: 'settings.idleReleaseHint', range: 'settings.resourcesMinutesRange', unit: () => translate('settings.idleReleaseUnit'), fallback: '10', step: '1' },
  { field: 'maxLoadedThreads', label: 'settings.maxLoadedThreads', hint: 'settings.maxLoadedThreadsHint', range: 'settings.resourcesThreadsRange', unit: () => '', fallback: '10', step: '1' },
  { field: 'maxHarnessMemoryBytes', label: 'settings.maxHarnessMemory', hint: 'settings.maxHarnessMemoryHint', range: 'settings.resourcesMemoryRange', unit: () => 'GiB', fallback: '4', step: '0.25' },
];

function toDraft(settings: HarnessResourceSettingsDto): Draft {
  const entry = (value: number | null, fallback: string, text: (value: number) => string) =>
    ({ on: value != null, text: value == null ? fallback : text(value) });
  return {
    idleReleaseMinutes: entry(settings.idleReleaseMinutes, '10', String),
    maxLoadedThreads: entry(settings.maxLoadedThreads, '10', String),
    maxHarnessMemoryBytes: entry(settings.maxHarnessMemoryBytes, '4', gibText),
  };
}

/** `deviceId` names the device (null: this Supervisor). Without it the panel follows
 *  the page's device or the one chosen in the settings window, never a remembered one. */
export function HarnessResourceSettings({ deviceId: explicitDeviceId }: { deviceId?: string | null } = {}) {
  useI18n();
  const { deviceId, missing } = useSettingsDevice(explicitDeviceId);
  if (missing) return null;
  return (
    <div className="pm-resources">
      <section className="pm-res-section" aria-labelledby="pm-res-memory">
        <h3 id="pm-res-memory" className="pm-res-heading">{translate('settings.resourcesMemory')}</h3>
        <DeviceResourceSettings key={deviceId ?? 'local'} deviceId={deviceId} />
      </section>
      <section className="pm-res-section" aria-labelledby="pm-res-disk">
        <h3 id="pm-res-disk" className="pm-res-heading">{translate('settings.resourcesDisk')}</h3>
        <StorageSettings key={deviceId ?? 'local'} deviceId={deviceId} />
      </section>
      <section className="pm-res-section" aria-labelledby="pm-res-diagnostics">
        <h3 id="pm-res-diagnostics" className="pm-res-heading">{translate('settings.contextInspectionHeading')}</h3>
        <ContextInspectionSetting key={deviceId ?? 'local'} deviceId={deviceId} />
      </section>
    </div>
  );
}

/** A preference of this device (docs/ui-principles.md §15): it saves as it changes,
    says so in place, and goes back to the saved value when saving fails. It stays
    enabled while saving, so keyboard focus is not dropped from the switch. */
export function ContextInspectionSetting({ deviceId }: { deviceId: string | null }) {
  const switchId = useId();
  const resource = useDeviceResource<{ enabled: boolean }>(
    deviceId,
    'context-inspection/settings',
    () => fetchContextInspectionSettings(deviceId),
  );
  const [optimistic, setOptimistic] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saveError, setSaveError] = useState<{ message: string; retry: () => void } | null>(null);
  const saving = useRef(false);

  const unsupported = resource.error instanceof ApiError && resource.error.statusCode === 404;
  const loadError = resource.error && !unsupported
    ? {
        message: resource.error instanceof Error ? resource.error.message : String(resource.error),
        retry: () => void resource.reload(),
      }
    : null;
  const enabled = optimistic ?? resource.data?.enabled ?? null;
  const error = saveError ?? loadError;

  const change = async (next: boolean) => {
    // One save at a time, so an earlier answer cannot overwrite a later choice.
    if (saving.current) return;
    saving.current = true;
    // The switch moves at once (§11); a save over a relay can take a while.
    setOptimistic(next);
    setBusy(true);
    setSaved(false);
    setSaveError(null);
    try {
      const updated = await updateContextInspectionSettings({ enabled: next }, deviceId);
      resource.set({ enabled: updated.enabled });
      setOptimistic(null);
      setSaved(true);
    } catch (cause) {
      setOptimistic(null);
      setSaveError({ message: cause instanceof Error ? cause.message : String(cause), retry: () => void change(next) });
    } finally {
      saving.current = false;
      setBusy(false);
    }
  };
  return (
    <div className="pm-res-card settings-card-rows">
      <div className="settings-row is-toggle" data-testid="context-inspection-setting" data-off={!enabled || undefined}>
        <div className="settings-row-copy">
          <label htmlFor={switchId} className="settings-row-label cursor-pointer">{translate('settings.contextInspection')}</label>
          <p id={`${switchId}-hint`} className="settings-row-desc">{translate('settings.contextInspectionHint')}</p>
        </div>
        <span className="settings-row-control">
          {saved && !error ? <span role="status" className="pm-res-saved">{translate('settings.resourcesSaved')}</span> : null}
          {unsupported ? <ErrorMark kind="unavailable" announce={false} message={translate('settings.contextInspectionUnavailable')} /> : null}
          {error ? <ErrorMark message={error.message} onRetry={error.retry} /> : null}
          <input id={switchId} type="checkbox" role="switch" aria-describedby={`${switchId}-hint`} checked={enabled ?? false} aria-busy={busy || undefined} disabled={enabled === null || unsupported}
            onChange={event => void change(event.target.checked)} />
        </span>
      </div>
    </div>
  );
}

function DeviceResourceSettings({ deviceId }: { deviceId: string | null }) {
  const scope = useId();
  const resource = useDeviceResource<HarnessResourceSettingsDto>(
    deviceId,
    'harness-resources/settings',
    () => fetchHarnessResourceSettings(deviceId),
  );
  const saved = resource.data ?? null;
  const [draft, setDraft] = useState<Draft | null>(() => (saved ? toDraft(saved) : null));
  const dirtyRef = useRef(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);

  // Refresh pristine forms only; unsaved edits survive background refreshes.
  useEffect(() => {
    if (!saved) return;
    if (!dirtyRef.current) setDraft(toDraft(saved));
  }, [saved]);

  const unsupported = resource.error instanceof ApiError && resource.error.statusCode === 404;
  const loadError = resource.error && !unsupported
    ? (resource.error instanceof Error ? resource.error.message : String(resource.error))
    : null;

  if (unsupported)
    return <p className="py-5 text-sm text-[var(--theme-fg-muted)]">{translate('settings.resourcesUnavailable')}</p>;
  if (!draft) {
    return loadError ? (
      // Nothing could be read: an obvious Retry, and the reason on its mark.
      <div className="flex items-center gap-1 py-5">
        <button type="button" className="host-secondary-button min-h-9 rounded-md border px-3 text-xs" onClick={() => void resource.reload()}>
          {translate('files.retry')}
        </button>
        <ErrorMark message={loadError} />
      </div>
    ) : <SettingsSkeleton rows={3} label={translate('settings.loading')} />;
  }

  const values = Object.fromEntries(FIELDS.map(({ field }) =>
    [field, parseResourceField(field, draft[field].on, draft[field].text, saved?.[field])])) as Record<Field, number | null | undefined>;
  const invalid = FIELDS.some(({ field }) => values[field] === undefined);
  // Save follows the page's other cards: available once something changed.
  const changed = !saved || FIELDS.some(({ field }) => (values[field] ?? null) !== (saved[field] ?? null));
  const change = (field: Field, patch: Partial<Draft[Field]>) => {
    dirtyRef.current = true;
    setDraft(current => current && { ...current, [field]: { ...current[field], ...patch } });
    setMessage(null);
    setSaveError(null);
  };
  const save = async () => {
    if (invalid || busy) return;
    setBusy(true);
    setMessage(null);
    setSaveError(null);
    try {
      const next = await updateHarnessResourceSettings(values as HarnessResourceSettingsDto, deviceId);
      dirtyRef.current = false;
      resource.set(next);
      setDraft(toDraft(next));
      setMessage(translate('settings.resourcesSaved'));
    } catch (cause) {
      setSaveError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };
  const error = saveError;

  return (
    <div className="pm-res-card">
      {FIELDS.map(({ field, label, hint, range, unit, fallback, step }) => {
        const entry = draft[field];
        const bad = values[field] === undefined;
        const id = `${scope}-${field}`;
        return (
          <div key={field} className="pm-res-row" data-off={!entry.on || undefined}>
            <label className="pm-res-label">
              <input type="checkbox" checked={entry.on} disabled={busy}
                onChange={event => change(field, { on: event.target.checked, ...(entry.text ? {} : { text: fallback }) })} />
              <span>{translate(label)}</span>
            </label>
            <span className="pm-res-value">
              <input id={id} type="number" inputMode="decimal" step={step} min={field === 'maxHarnessMemoryBytes' ? 0.25 : RESOURCE_LIMITS[field].min}
                aria-label={translate(label)} aria-invalid={bad || undefined} aria-describedby={`${id}-hint`}
                disabled={!entry.on || busy} value={entry.text}
                onChange={event => change(field, { text: event.target.value })}
                className="relay-input pm-res-input" />
              <span className="pm-res-unit">{unit()}</span>
            </span>
            <p id={`${id}-hint`} className={`pm-res-hint${bad ? ' is-error' : ''}`}>{translate(bad ? range : hint)}</p>
          </div>
        );
      })}
      <div className="pm-res-footer">
        {message && <span role="status" className="pm-res-saved">{message}</span>}
        <button type="button" className="relay-button-primary pm-res-primary" disabled={invalid || busy || !changed} onClick={() => void save()}>
          {busy ? translate('settings.saving') : translate('files.save')}
        </button>
        {error && <ErrorMark message={error} onRetry={invalid ? undefined : () => void save()} />}
      </div>
    </div>
  );
}
