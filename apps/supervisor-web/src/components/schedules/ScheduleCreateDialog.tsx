import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Search, X } from 'lucide-react';
import type { AutomationDefinition } from '@pockymoe/shared';
import { ErrorMark, Select, confirmAsync, displayThreadTitle, useVisibleClock } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { FormDialog } from '../FormDialog';
import { createAutomation, errorText, openThreads, previewAutomation, type OpenScheduleThread } from '../../lib/schedules/data';
import {
  browserTimeZone,
  describeScheduleSummary,
  emptyScheduleForm,
  formatInZone,
  formatNextRunRelative,
  formTriggerFromAutomation,
  scheduleDefinition,
  scheduleFormFromAutomation,
  suggestedScheduleName,
  timeZones,
  toggleWeekday,
  triggerFromForm,
  weekdayChips,
  type ScheduleDevice,
  type ScheduleForm,
  type ScheduleRow,
  type ScheduleRuleKind,
} from '../../lib/schedules/model';
import './schedules.css';

export { emptyScheduleForm, scheduleDefinition, type ScheduleForm };

type Preview = { at: 'idle' } | { at: 'loading' } | { at: 'ready'; runs: string[] } | { at: 'invalid'; message: string };

const RULE_KINDS: Array<{ id: ScheduleRuleKind; labelKey: 'schedules.kindDaily' | 'schedules.kindWeekly' | 'schedules.kindInterval' | 'schedules.kindAt' | 'schedules.kindCron' }> = [
  { id: 'daily', labelKey: 'schedules.kindDaily' },
  { id: 'weekly', labelKey: 'schedules.kindWeekly' },
  { id: 'interval', labelKey: 'schedules.kindInterval' },
  { id: 'at', labelKey: 'schedules.kindAt' },
  { id: 'cron', labelKey: 'schedules.kindCron' },
];

function threadOptionTitle(entry: OpenScheduleThread): string {
  return displayThreadTitle(entry.thread.title?.trim()) || translate('schedules.untitledThread');
}

function threadOptionLabel(entry: OpenScheduleThread): string {
  const title = threadOptionTitle(entry);
  return entry.workspaceLabel ? `${entry.workspaceLabel} · ${title}` : title;
}

/**
 * New schedule (issue #192): two-column window on desktop, one column on phones.
 * Supports friendly Daily/Weekly/Interval/Once/Cron triggers, live summary +
 * 5-run device preview, and prefilled duplication from an existing schedule.
 */
export function ScheduleCreateDialog({ devices, initialDeviceKey, initialThreadId, duplicateFrom, onClose, onCreated }: {
  devices: ScheduleDevice[];
  initialDeviceKey?: string | null | undefined;
  initialThreadId?: string | null | undefined;
  duplicateFrom?: ScheduleRow | null | undefined;
  onClose: () => void;
  onCreated: (device: ScheduleDevice, automationId: string, pin: boolean) => void;
}) {
  useI18n();
  const preferredDevice = duplicateFrom?.device.key ?? initialDeviceKey;
  const firstOnline = devices.find(device => device.online && device.key === preferredDevice)
    ?? devices.find(device => device.online)
    ?? null;
  const [deviceKey, setDeviceKey] = useState(firstOnline?.key ?? '');
  const device = devices.find(item => item.key === deviceKey) ?? null;
  const [threads, setThreads] = useState<{ at: 'loading' } | { at: 'ready'; threads: OpenScheduleThread[] } | { at: 'failed'; message: string }>({ at: 'loading' });
  const [threadId, setThreadId] = useState('');
  const [threadFilter, setThreadFilter] = useState('');
  const preferredThread = useRef<string | null>(duplicateFrom?.automation.thread?.id ?? initialThreadId ?? null);

  const [form, setForm] = useState<ScheduleForm>(() =>
    duplicateFrom ? scheduleFormFromAutomation(duplicateFrom.automation) : emptyScheduleForm(),
  );
  const initial = useRef(JSON.stringify(form));
  const [pin, setPin] = useState(true);
  const [preview, setPreview] = useState<Preview>({ at: 'idle' });
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const requestId = useRef<{ fingerprint: string; id: string } | null>(null);
  const nowMs = useVisibleClock(true, 60_000);
  const zones = useMemo(() => timeZones(form.timeZone), [form.timeZone]);
  const chips = weekdayChips();

  const set = <K extends keyof ScheduleForm>(key: K, value: ScheduleForm[K]) => {
    setForm(current => ({ ...current, [key]: value }));
    setSaveError(null);
  };

  function switchTrigger(kind: ScheduleRuleKind) {
    setSaveError(null);
    setForm(current => {
      if (current.trigger === kind) return current;
      if (kind === 'cron' && (current.trigger === 'daily' || current.trigger === 'weekly')) {
        const built = triggerFromForm(current);
        if (built?.kind === 'cron') return { ...current, trigger: 'cron', expression: built.expression };
      }
      if ((kind === 'daily' || kind === 'weekly') && current.trigger === 'cron') {
        const parsed = formTriggerFromAutomation({ kind: 'cron', expression: current.expression, timeZone: current.timeZone });
        if (parsed.trigger === 'daily' || parsed.trigger === 'weekly') {
          return {
            ...current,
            trigger: kind,
            time: parsed.time,
            weekdaysOnly: kind === 'daily' ? parsed.weekdaysOnly : current.weekdaysOnly,
            weekdays: kind === 'weekly' ? parsed.weekdays : current.weekdays,
          };
        }
      }
      if (kind === 'weekly' && current.trigger === 'daily' && current.weekdaysOnly && current.weekdays.length === 1 && current.weekdays[0] === 1) {
        return { ...current, trigger: 'weekly', weekdays: [1, 2, 3, 4, 5] };
      }
      return { ...current, trigger: kind };
    });
  }

  useEffect(() => {
    setThreadId('');
    setThreadFilter('');
    if (!device?.online) { setThreads({ at: 'ready', threads: [] }); return; }
    let active = true;
    setThreads({ at: 'loading' });
    openThreads(device).then(list => {
      if (!active) return;
      setThreads({ at: 'ready', threads: list });
      const preferred = preferredThread.current;
      preferredThread.current = null;
      const picked = (preferred && list.find(entry => entry.thread.id === preferred)?.thread.id)
        ?? list[0]?.thread.id
        ?? '';
      setThreadId(picked);
    }, caught => { if (active) setThreads({ at: 'failed', message: errorText(caught) }); });
    return () => { active = false; };
  }, [device?.key, device?.online]); // eslint-disable-line react-hooks/exhaustive-deps

  const trigger = useMemo(() => triggerFromForm(form), [form]);
  const definition = useMemo(() => scheduleDefinition(form), [form]);
  const previewDefinition: AutomationDefinition | null = useMemo(
    () => definition ?? (trigger ? { name: 'preview', trigger, action: { kind: 'prompt', text: 'preview' } } : null),
    [definition, trigger],
  );
  const fingerprint = definition && device && threadId ? JSON.stringify({ device: device.key, threadId, definition }) : null;
  const previewKey = previewDefinition && device && threadId ? JSON.stringify({ device: device.key, threadId, previewDefinition }) : null;

  useEffect(() => {
    if (!previewDefinition || !device || !threadId) { setPreview({ at: 'idle' }); return; }
    const controller = new AbortController();
    setPreview({ at: 'loading' });
    const timer = window.setTimeout(() => {
      previewAutomation(device, threadId, previewDefinition, controller.signal).then(
        result => setPreview({ at: 'ready', runs: result.nextRuns }),
        caught => { if (!controller.signal.aborted) setPreview({ at: 'invalid', message: errorText(caught) }); },
      );
    }, 300);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [previewKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const dirty = JSON.stringify(form) !== initial.current;
  async function close() {
    if (saving) return;
    if (dirty && !(await confirmAsync({
      title: translate('schedules.discardTitle'),
      description: translate('schedules.discardBody'),
      confirmLabel: translate('schedules.discardConfirm'),
      cancelLabel: translate('schedules.keepEditing'),
      tone: 'danger',
    }))) return;
    onClose();
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!definition || !device || !threadId || !fingerprint || saving) return;
    if (requestId.current?.fingerprint !== fingerprint) requestId.current = { fingerprint, id: crypto.randomUUID() };
    setSaving(true); setSaveError(null);
    try {
      const created = await createAutomation(device, threadId, definition, requestId.current.id);
      requestId.current = null;
      onCreated(device, created.id, pin);
    } catch (caught) {
      setSaveError(errorText(caught));
    } finally {
      setSaving(false);
    }
  }

  const allThreads = threads.at === 'ready' ? threads.threads : [];
  const showThreadFilter = allThreads.length > 8;
  const filteredThreads = useMemo(() => {
    const q = threadFilter.trim().toLocaleLowerCase();
    if (!q) return allThreads;
    return allThreads.filter(entry => threadOptionLabel(entry).toLocaleLowerCase().includes(q));
  }, [allThreads, threadFilter]);

  const threadOptions = filteredThreads.map(entry => ({
    value: entry.thread.id,
    label: threadOptionLabel(entry),
  }));
  const selectedThread = allThreads.find(entry => entry.thread.id === threadId) ?? null;
  const selectedThreadTitle = selectedThread ? threadOptionTitle(selectedThread) : null;
  const usesTimeZone = form.trigger === 'daily' || form.trigger === 'weekly' || form.trigger === 'cron';
  const zone = usesTimeZone ? form.timeZone : undefined;
  const summarySentence = describeScheduleSummary(form, trigger, selectedThreadTitle);
  const namePlaceholder = suggestedScheduleName(form, trigger);

  return (
    <FormDialog
      secondary
      title={translate('schedules.createTitle')}
      description={translate('schedules.createDescription')}
      onClose={() => void close()}
      busy={saving}
      className="schedule-create-dialog sm:!max-w-3xl"
    >
      <form className="schedule-form" onSubmit={submit} data-testid="schedule-create-form">
        <div className="schedule-form-scroll">
        <div className="schedule-form-grid">
          <div className="schedule-form-fields">
            {/* 1. What to do */}
            <section className="schedule-form-section">
              <h3 className="schedule-form-section-title">{translate('schedules.sectionWhat')}</h3>
              <fieldset>
                <legend className="sr-only">{translate('schedules.action')}</legend>
                <div className="product-segmented is-compact">
                  {(['prompt', 'notifyInbox'] as const).map(kind => (
                    <button
                      key={kind}
                      type="button"
                      className="product-segment"
                      aria-pressed={form.action === kind}
                      onClick={() => set('action', kind)}
                    >
                      {translate(kind === 'prompt' ? 'schedules.actionPrompt' : 'schedules.actionInbox')}
                    </button>
                  ))}
                </div>
                <span className="schedule-hint">{translate(form.action === 'prompt' ? 'schedules.actionPromptHint' : 'schedules.actionInboxHint')}</span>
              </fieldset>
              {form.action === 'notifyInbox' ? (
                <label>
                  {translate('schedules.inboxSubject')}
                  <input className="relay-input" value={form.subject} maxLength={120} required onChange={event => set('subject', event.target.value)} />
                </label>
              ) : null}
              <label>
                {translate(form.action === 'prompt' ? 'schedules.promptText' : 'schedules.inboxText')}
                <textarea className="relay-input" value={form.text} required={form.action === 'prompt'} onChange={event => set('text', event.target.value)} />
              </label>
            </section>

            {/* 2. Where */}
            <section className="schedule-form-section">
              <h3 className="schedule-form-section-title">{translate('schedules.sectionWhere')}</h3>
              {devices.length > 1 ? (
                <label>
                  {translate('schedules.device')}
                  <Select
                    aria-label={translate('schedules.device')}
                    value={deviceKey}
                    onValueChange={setDeviceKey}
                    options={devices.map(item => ({
                      value: item.key,
                      label: item.online ? item.name : translate('schedules.deviceOfflineOption', { value1: item.name }),
                      disabled: !item.online,
                    }))}
                  />
                </label>
              ) : null}
              <div className="schedule-field">
                <span className="schedule-field-label">{translate('schedules.thread')}</span>
                {showThreadFilter ? (
                  <div className="schedules-search schedule-thread-search">
                    <Search size={14} className="schedules-search-icon" aria-hidden="true" />
                    <input
                      type="search"
                      className="relay-input schedules-search-input"
                      value={threadFilter}
                      aria-label={translate('schedules.filterThreads')}
                      placeholder={translate('schedules.filterThreads')}
                      onChange={event => setThreadFilter(event.target.value)}
                    />
                    {threadFilter ? (
                      <button
                        type="button"
                        className="schedules-search-clear"
                        aria-label={translate('schedules.clearSearch')}
                        onClick={() => setThreadFilter('')}
                      >
                        <X size={14} aria-hidden="true" />
                      </button>
                    ) : null}
                  </div>
                ) : null}
                <span className="schedule-form-row">
                  <Select
                    aria-label={translate('schedules.thread')}
                    value={threadId}
                    onValueChange={setThreadId}
                    disabled={threads.at !== 'ready' || !threadOptions.length}
                    placeholder={
                      threads.at === 'loading'
                        ? translate('schedules.loadingThreads')
                        : allThreads.length === 0
                          ? translate('schedules.noThreads')
                          : threadOptions.length === 0
                            ? translate('schedules.noMatchingThreads')
                            : translate('schedules.chooseThread')
                    }
                    options={threadOptions}
                    className="min-w-0 flex-1"
                  />
                  {threads.at === 'failed' ? <ErrorMark message={threads.message || translate('schedules.threadsFailed')} /> : null}
                </span>
              </div>
            </section>

            {/* 3. When */}
            <section className="schedule-form-section">
              <h3 className="schedule-form-section-title">{translate('schedules.sectionWhen')}</h3>
              <fieldset>
                <legend className="sr-only">{translate('schedules.when')}</legend>
                <div className="product-segmented is-compact schedule-when-segmented">
                  {RULE_KINDS.map(item => (
                    <button
                      key={item.id}
                      type="button"
                      className="product-segment"
                      aria-pressed={form.trigger === item.id}
                      onClick={() => switchTrigger(item.id)}
                    >
                      {translate(item.labelKey)}
                    </button>
                  ))}
                </div>
              </fieldset>

              {form.trigger === 'daily' ? (
                <div className="schedule-time-tz-row">
                  <label className="schedule-time-field">
                    {translate('schedules.time')}
                    <input
                      className="relay-input schedule-time-input"
                      type="time"
                      value={form.time}
                      onChange={event => set('time', event.target.value)}
                    />
                  </label>
                  <label className="schedule-tz-field">
                    {translate('schedules.timeZone')}
                    <Select
                      aria-label={translate('schedules.timeZone')}
                      value={form.timeZone}
                      onValueChange={value => set('timeZone', value)}
                      options={zones.map(value => ({ value, label: value }))}
                    />
                  </label>
                  <label className="schedule-check schedule-weekdays-only">
                    <input
                      type="checkbox"
                      checked={form.weekdaysOnly}
                      onChange={event => set('weekdaysOnly', event.target.checked)}
                    />
                    <span>{translate('schedules.weekdaysOnly')}</span>
                  </label>
                </div>
              ) : null}

              {form.trigger === 'weekly' ? (
                <>
                  <fieldset>
                    <legend>{translate('schedules.weekdaysLabel')}</legend>
                    <div className="schedule-weekday-chips" role="group" aria-label={translate('schedules.weekdaysLabel')}>
                      {chips.map(chip => {
                        const active = form.weekdays.includes(chip.day);
                        return (
                          <button
                            key={chip.day}
                            type="button"
                            className="schedule-weekday-chip"
                            aria-pressed={active}
                            aria-label={chip.longLabel}
                            onClick={() => set('weekdays', toggleWeekday(form.weekdays, chip.day))}
                          >
                            {chip.shortLabel}
                          </button>
                        );
                      })}
                    </div>
                  </fieldset>
                  <div className="schedule-time-tz-row">
                    <label className="schedule-time-field">
                      {translate('schedules.time')}
                      <input
                        className="relay-input schedule-time-input"
                        type="time"
                        value={form.time}
                        onChange={event => set('time', event.target.value)}
                      />
                    </label>
                    <label className="schedule-tz-field">
                      {translate('schedules.timeZone')}
                      <Select
                        aria-label={translate('schedules.timeZone')}
                        value={form.timeZone}
                        onValueChange={value => set('timeZone', value)}
                        options={zones.map(value => ({ value, label: value }))}
                      />
                    </label>
                  </div>
                </>
              ) : null}

              {form.trigger === 'interval' ? (
                <div className="schedule-form-row">
                  <label>
                    {translate('schedules.every')}
                    <input
                      className="relay-input"
                      type="number"
                      min={1}
                      step={1}
                      inputMode="numeric"
                      value={form.every}
                      onChange={event => set('every', event.target.value)}
                    />
                  </label>
                  <label>
                    {translate('schedules.unit')}
                    <Select
                      aria-label={translate('schedules.unit')}
                      value={form.unit}
                      onValueChange={value => set('unit', value as ScheduleForm['unit'])}
                      options={(['minutes', 'hours', 'days'] as const).map(unit => ({
                        value: unit,
                        label: translate(unit === 'minutes' ? 'schedules.unitMinutes' : unit === 'hours' ? 'schedules.unitHours' : 'schedules.unitDays'),
                      }))}
                    />
                  </label>
                </div>
              ) : null}

              {form.trigger === 'at' ? (
                <div className="schedule-field">
                  <label>
                    {translate('schedules.atLabel')}
                    <input className="relay-input" type="datetime-local" value={form.at} onChange={event => set('at', event.target.value)} />
                  </label>
                  <span className="schedule-hint">{browserTimeZone()}</span>
                </div>
              ) : null}

              {form.trigger === 'cron' ? (
                <>
                  <div className="schedule-field">
                    <label>
                      {translate('schedules.cronExpression')}
                      <input
                        className="relay-input schedule-mono"
                        value={form.expression}
                        spellCheck={false}
                        autoCapitalize="off"
                        autoComplete="off"
                        onChange={event => set('expression', event.target.value)}
                      />
                    </label>
                    <span className="schedule-hint">{translate('schedules.cronHint')}</span>
                  </div>
                  <label className="schedule-tz-field">
                    {translate('schedules.timeZone')}
                    <Select
                      aria-label={translate('schedules.timeZone')}
                      value={form.timeZone}
                      onValueChange={value => set('timeZone', value)}
                      options={zones.map(value => ({ value, label: value }))}
                    />
                  </label>
                </>
              ) : null}
            </section>

            {/* 4. Name & 5. Pin */}
            <section className="schedule-form-section">
              <label>
                {translate('schedules.name')}
                <input
                  className="relay-input"
                  value={form.name}
                  maxLength={120}
                  placeholder={namePlaceholder}
                  onChange={event => set('name', event.target.value)}
                />
              </label>
              <label className="schedule-check">
                <input type="checkbox" checked={pin} onChange={event => setPin(event.target.checked)} />
                <span>{translate('schedules.pinAfterCreate')}</span>
              </label>
            </section>
          </div>

          {/* Right column on desktop; below form and above action buttons on phone. */}
          <aside className="schedule-form-summary" aria-live="polite" data-testid="schedule-next-runs">
            <span className="schedule-summary-heading">{translate('schedules.summaryTitle')}</span>
            {summarySentence ? (
              <>
                <p className="schedule-summary-sentence" data-testid="schedule-summary-sentence">{summarySentence}</p>
                <div className="schedule-summary-divider" />
                <span className="schedule-next-title">{translate('schedules.nextRuns')}</span>
                {/* A rule being typed: its validation stays a short line here (§11). */}
                {preview.at === 'ready' && preview.runs.length > 0 ? (
                  <ol className="schedule-preview-list">
                    {preview.runs.map(run => (
                      <li key={run}>
                        <span className="schedule-preview-rel">{formatNextRunRelative(run, nowMs, zone)}</span>
                        <span className="schedule-preview-abs">{formatInZone(run, zone)}</span>
                      </li>
                    ))}
                  </ol>
                ) : preview.at === 'loading' ? (
                  <div className="schedule-preview-skeleton">
                    <span className="schedule-hint">{translate('schedules.previewing')}</span>
                    <div className="product-skeleton h-4 w-4/5" />
                    <div className="product-skeleton h-4 w-3/4" />
                    <div className="product-skeleton h-4 w-4/5" />
                  </div>
                ) : preview.at === 'invalid' ? (
                  <p className="schedule-preview-error">{preview.message}</p>
                ) : (
                  <p className="schedule-hint">{translate('schedules.previewEmpty')}</p>
                )}
              </>
            ) : (
              <p className="schedule-hint">{translate('schedules.previewEmpty')}</p>
            )}
          </aside>
        </div>
        </div>

        <div className="form-dialog-actions">
          <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={saving} onClick={() => void close()}>
            {translate('schedules.cancelForm')}
          </button>
          {saveError ? <ErrorMark message={saveError} /> : null}
          <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!definition || !threadId || !device?.online || saving || preview.at === 'invalid'}>
            {saving ? translate('schedules.creating') : translate('schedules.create')}
          </button>
        </div>
      </form>
    </FormDialog>
  );
}
