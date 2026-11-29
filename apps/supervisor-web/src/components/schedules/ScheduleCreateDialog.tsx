import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import type { AutomationDefinition, ThreadDto } from '@pockymoe/shared';
import { ErrorMark, Select, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { FormDialog } from '../FormDialog';
import { createAutomation, errorText, openThreads, previewAutomation } from '../../lib/schedules/data';
import { browserTimeZone, describeTrigger, formatInZone, timeZones, type ScheduleDevice } from '../../lib/schedules/model';
import './schedules.css';

export interface ScheduleForm {
  name: string;
  action: 'prompt' | 'notifyInbox';
  text: string;
  subject: string;
  trigger: 'interval' | 'at' | 'cron';
  every: string;
  unit: 'minutes' | 'hours' | 'days';
  /** `datetime-local` value, read in the browser's zone. */
  at: string;
  expression: string;
  timeZone: string;
}

export const emptyScheduleForm = (): ScheduleForm => ({
  name: '', action: 'prompt', text: '', subject: '', trigger: 'cron', every: '30', unit: 'minutes', at: '', expression: '0 9 * * MON-FRI', timeZone: browserTimeZone(),
});

const UNIT_SECONDS = { minutes: 60, hours: 3600, days: 86400 } as const;

/** The typed definition the existing create API validates, or null while incomplete. */
export function scheduleDefinition(form: ScheduleForm): AutomationDefinition | null {
  let trigger: AutomationDefinition['trigger'];
  if (form.trigger === 'interval') {
    const every = Number(form.every);
    if (!Number.isInteger(every) || every < 1) return null;
    trigger = { kind: 'interval', everySeconds: every * UNIT_SECONDS[form.unit] };
  } else if (form.trigger === 'at') {
    const at = new Date(form.at);
    if (!form.at || Number.isNaN(at.valueOf())) return null;
    trigger = { kind: 'at', at: at.toISOString() };
  } else {
    if (!form.expression.trim() || !form.timeZone.trim()) return null;
    trigger = { kind: 'cron', expression: form.expression.trim(), timeZone: form.timeZone.trim() };
  }
  const text = form.text.trim();
  const action: AutomationDefinition['action'] = form.action === 'prompt'
    ? { kind: 'prompt', text }
    : { kind: 'notifyInbox', subject: form.subject.trim(), text, messageKind: 'status' };
  if (form.action === 'prompt' ? !text : !form.subject.trim()) return null;
  const name = (form.name.trim() || describeTrigger(trigger)).slice(0, 120);
  return { name, trigger, action };
}

type Preview = { at: 'idle' } | { at: 'loading' } | { at: 'ready'; runs: string[] } | { at: 'invalid'; message: string };

/**
 * New schedule (issue #192): device → open thread → action → trigger, with the
 * next runs from the device's own preview before saving. Creation goes to the
 * existing create API; its request ID stays the same across retries of the
 * same definition, so a lost response never registers it twice.
 */
export function ScheduleCreateDialog({ devices, initialDeviceKey, onClose, onCreated }: {
  devices: ScheduleDevice[];
  initialDeviceKey?: string | null;
  onClose: () => void;
  onCreated: (device: ScheduleDevice, automationId: string, pin: boolean) => void;
}) {
  useI18n();
  const firstOnline = devices.find(device => device.online && device.key === initialDeviceKey) ?? devices.find(device => device.online) ?? null;
  const [deviceKey, setDeviceKey] = useState(firstOnline?.key ?? '');
  const device = devices.find(item => item.key === deviceKey) ?? null;
  const [threads, setThreads] = useState<{ at: 'loading' } | { at: 'ready'; threads: ThreadDto[] } | { at: 'failed'; message: string }>({ at: 'loading' });
  const [threadId, setThreadId] = useState('');
  const [form, setForm] = useState<ScheduleForm>(emptyScheduleForm);
  const initial = useRef(JSON.stringify(emptyScheduleForm()));
  const [pin, setPin] = useState(true);
  const [preview, setPreview] = useState<Preview>({ at: 'idle' });
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const requestId = useRef<{ fingerprint: string; id: string } | null>(null);
  const zones = useMemo(() => timeZones(form.timeZone), [form.timeZone]);
  const set = <K extends keyof ScheduleForm>(key: K, value: ScheduleForm[K]) => { setForm(current => ({ ...current, [key]: value })); setSaveError(null); };

  useEffect(() => {
    setThreadId('');
    if (!device?.online) { setThreads({ at: 'ready', threads: [] }); return; }
    let active = true;
    setThreads({ at: 'loading' });
    openThreads(device).then(list => {
      if (!active) return;
      setThreads({ at: 'ready', threads: list });
      setThreadId(list[0]?.id ?? '');
    }, caught => { if (active) setThreads({ at: 'failed', message: errorText(caught) }); });
    return () => { active = false; };
  }, [device?.key, device?.online]); // eslint-disable-line react-hooks/exhaustive-deps

  const definition = useMemo(() => scheduleDefinition(form), [form]);
  const fingerprint = definition && device && threadId ? JSON.stringify({ device: device.key, threadId, definition }) : null;
  useEffect(() => {
    if (!definition || !device || !threadId) { setPreview({ at: 'idle' }); return; }
    const controller = new AbortController();
    setPreview({ at: 'loading' });
    const timer = window.setTimeout(() => {
      previewAutomation(device, threadId, definition, controller.signal).then(
        result => setPreview({ at: 'ready', runs: result.nextRuns }),
        caught => { if (!controller.signal.aborted) setPreview({ at: 'invalid', message: errorText(caught) }); },
      );
    }, 350);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [fingerprint]); // eslint-disable-line react-hooks/exhaustive-deps

  const dirty = JSON.stringify(form) !== initial.current;
  async function close() {
    if (saving) return;
    if (dirty && !(await confirmAsync({ title: translate('schedules.discardTitle'), description: translate('schedules.discardBody'), confirmLabel: translate('schedules.discardConfirm'), cancelLabel: translate('schedules.keepEditing'), tone: 'danger' }))) return;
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

  const zone = form.trigger === 'cron' ? form.timeZone : undefined;
  const threadOptions = threads.at === 'ready' ? threads.threads.map(thread => ({ value: thread.id, label: thread.title?.trim() || translate('schedules.untitledThread') })) : [];
  return (
    <FormDialog secondary title={translate('schedules.createTitle')} description={translate('schedules.createDescription')} onClose={() => void close()} busy={saving} className="sm:!max-w-lg">
      <form className="schedule-form" onSubmit={submit} data-testid="schedule-create-form">
        <label>{translate('schedules.device')}
          <Select aria-label={translate('schedules.device')} value={deviceKey} onValueChange={setDeviceKey}
            options={devices.map(item => ({ value: item.key, label: item.online ? item.name : translate('schedules.deviceOfflineOption', { value1: item.name }), disabled: !item.online }))} />
        </label>
        <label>{translate('schedules.thread')}
          <span className="schedule-form-row">
            <Select aria-label={translate('schedules.thread')} value={threadId} onValueChange={setThreadId} disabled={threads.at !== 'ready' || !threadOptions.length}
              placeholder={threads.at === 'loading' ? translate('schedules.loadingThreads') : threadOptions.length ? translate('schedules.chooseThread') : translate('schedules.noThreads')}
              options={threadOptions} className="min-w-0 flex-1" />
            {threads.at === 'failed' ? <ErrorMark message={threads.message || translate('schedules.threadsFailed')} /> : null}
          </span>
        </label>
        <fieldset>
          <legend>{translate('schedules.action')}</legend>
          <div className="product-segmented">
            {(['prompt', 'notifyInbox'] as const).map(kind => <button key={kind} type="button" className="product-segment" aria-pressed={form.action === kind} onClick={() => set('action', kind)}>{translate(kind === 'prompt' ? 'schedules.actionPrompt' : 'schedules.actionInbox')}</button>)}
          </div>
          <span className="schedule-hint">{translate(form.action === 'prompt' ? 'schedules.actionPromptHint' : 'schedules.actionInboxHint')}</span>
        </fieldset>
        {form.action === 'notifyInbox' && <label>{translate('schedules.inboxSubject')}
          <input className="relay-input" value={form.subject} maxLength={120} required onChange={event => set('subject', event.target.value)} />
        </label>}
        <label>{translate(form.action === 'prompt' ? 'schedules.promptText' : 'schedules.inboxText')}
          <textarea className="relay-input" value={form.text} required={form.action === 'prompt'} onChange={event => set('text', event.target.value)} />
        </label>
        <fieldset>
          <legend>{translate('schedules.when')}</legend>
          <div className="product-segmented">
            {(['interval', 'at', 'cron'] as const).map(kind => <button key={kind} type="button" className="product-segment" aria-pressed={form.trigger === kind} onClick={() => set('trigger', kind)}>{translate(kind === 'interval' ? 'schedules.kindInterval' : kind === 'at' ? 'schedules.kindAt' : 'schedules.kindCron')}</button>)}
          </div>
        </fieldset>
        {form.trigger === 'interval' && <div className="schedule-form-row">
          <label>{translate('schedules.every')}
            <input className="relay-input" type="number" min={1} step={1} inputMode="numeric" value={form.every} onChange={event => set('every', event.target.value)} />
          </label>
          <label>{translate('schedules.unit')}
            <Select aria-label={translate('schedules.unit')} value={form.unit} onValueChange={value => set('unit', value as ScheduleForm['unit'])}
              options={(['minutes', 'hours', 'days'] as const).map(unit => ({ value: unit, label: translate(unit === 'minutes' ? 'schedules.unitMinutes' : unit === 'hours' ? 'schedules.unitHours' : 'schedules.unitDays') }))} />
          </label>
        </div>}
        {form.trigger === 'at' && <label>{translate('schedules.atLabel')}
          <input className="relay-input" type="datetime-local" value={form.at} onChange={event => set('at', event.target.value)} />
          <span className="schedule-hint">{browserTimeZone()}</span>
        </label>}
        {form.trigger === 'cron' && <>
          <label>{translate('schedules.cronExpression')}
            <input className="relay-input schedule-mono" value={form.expression} spellCheck={false} autoCapitalize="off" autoComplete="off" onChange={event => set('expression', event.target.value)} />
            <span className="schedule-hint">{translate('schedules.cronHint')}</span>
          </label>
          <label>{translate('schedules.timeZone')}
            <Select aria-label={translate('schedules.timeZone')} value={form.timeZone} onValueChange={value => set('timeZone', value)} options={zones.map(value => ({ value, label: value }))} />
          </label>
        </>}
        <label>{translate('schedules.name')}
          <input className="relay-input" value={form.name} maxLength={120} placeholder={definition?.name ?? ''} onChange={event => set('name', event.target.value)} />
        </label>
        <div className="schedule-next-runs" aria-live="polite" data-testid="schedule-next-runs">
          {/* A rule being typed: its validation stays a short line here (§11). */}
          <span className="schedule-next-title">{translate('schedules.nextRuns')}</span>
          {preview.at === 'ready' && preview.runs.length ? <ol>{preview.runs.map(run => <li key={run}>{formatInZone(run, zone)}</li>)}</ol>
            : <p className="schedule-hint">{preview.at === 'loading' ? translate('schedules.previewing') : preview.at === 'invalid' ? preview.message : translate('schedules.previewEmpty')}</p>}
        </div>
        <label className="schedule-check"><input type="checkbox" checked={pin} onChange={event => setPin(event.target.checked)} />{translate('schedules.pinAfterCreate')}</label>
        <div className="form-dialog-actions">
          <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={saving} onClick={() => void close()}>{translate('schedules.cancelForm')}</button>
          {saveError ? <ErrorMark message={saveError} /> : null}
          <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!definition || !threadId || !device?.online || saving || preview.at === 'invalid'}>
            {saving ? translate('schedules.creating') : translate('schedules.create')}
          </button>
        </div>
      </form>
    </FormDialog>
  );
}
