import { useState } from 'react';
import { ChevronRight } from 'lucide-react';
import type { AutomationDto, AutomationRunDto } from '@pockymoe/shared';
import { ErrorMark, PluginActionOutput } from '@pockymoe/thread-ui';
import { useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { deviceRequest, request } from '../lib/api';
import { automationErrorMessage } from '../lib/schedules/model';
import './automation-panel.css';

export const KNOWN_AUTOMATION_STATES = new Set([
  'enabled',
  'paused',
  'cancelled',
  'due',
  'queued',
  'running',
  'completed',
  'failed',
  'interrupted',
  'timedOut',
  'uncertain',
  'conditionSkipped',
  'loopSkipped',
  'skipped',
]);

/** Short local time for scanning; the full timestamp stays in the tooltip and run details. */
export function useAutomationDates() {
  const { t, locale } = useI18n();
  const full = (v: string | null) =>
    v ? new Date(v).toLocaleString(locale) : t('automation.none');
  const short = (v: string) => {
    const d = new Date(v);
    if (Number.isNaN(d.getTime())) return v;
    const now = new Date();
    const options: Intl.DateTimeFormatOptions =
      d.toDateString() === now.toDateString()
        ? { hour: '2-digit', minute: '2-digit' }
        : d.getFullYear() === now.getFullYear()
          ? { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }
          : { year: 'numeric', month: 'short', day: 'numeric' };
    return new Intl.DateTimeFormat(locale, options).format(d);
  };
  const duration = (from: string | null, to: string | null) => {
    if (!from || !to) return null;
    const seconds = Math.round((Date.parse(to) - Date.parse(from)) / 1000);
    if (!Number.isFinite(seconds) || seconds < 0) return null;
    const [value, unit] =
      seconds < 60
        ? [seconds, 'second']
        : seconds < 3600
          ? [Math.round(seconds / 60), 'minute']
          : [Math.round(seconds / 360) / 10, 'hour'];
    return new Intl.NumberFormat(locale, {
      style: 'unit',
      unit,
      unitDisplay: 'narrow',
    }).format(value);
  };
  return { full, short, duration };
}

export function AutomationTime({ value }: { value: string }) {
  const { full, short } = useAutomationDates();
  return (
    <time dateTime={value} title={full(value)}>
      {short(value)}
    </time>
  );
}

/**
 * Shared run-history list (`automation-runs`), reused by the per-thread
 * automation panel and the Schedules page's row details.
 */
export function AutomationRunHistory({
  automation: a,
  runs,
  threadId,
  deviceId,
  defaultOpenFirst = true,
}: {
  automation: AutomationDto;
  runs: AutomationRunDto[];
  threadId: string;
  /** When set (including `null` for local mode on the Schedules page), command output reads via `deviceRequest`. */
  deviceId?: string | null;
  defaultOpenFirst?: boolean;
}) {
  const { t, locale } = useI18n();
  const { full, duration } = useAutomationDates();
  const [output, setOutput] = useState('');
  // Why a run's Output could not be read: a mark after that button.
  const [outputError, setOutputError] = useState<{ runId: string; message: string } | null>(null);
  const state = (v: string) =>
    KNOWN_AUTOMATION_STATES.has(v) ? t(`automation.${v}` as TranslationKey) : v;
  const action = a.definition.action;
  const fetchCommand = (commandId: string) => {
    const path = `api/threads/${encodeURIComponent(threadId)}/commands/${encodeURIComponent(commandId)}`;
    return deviceId !== undefined
      ? deviceRequest<Record<string, unknown>>(deviceId, path)
      : request<Record<string, unknown>>(path);
  };
  return (
    <>
      {!runs.length && (
        <p className="automation-runs-empty">{t('automation.noRuns')}</p>
      )}
      {runs.length > 0 && (
        <ol className="automation-runs">
          {runs.map((r, index) => {
            const at = r.completedAt ?? r.startedAt ?? r.scheduledAt;
            const took = duration(r.startedAt, r.completedAt);
            return (
              <li key={r.id}>
                <details className="automation-run" open={defaultOpenFirst && index === 0}>
                  <summary>
                    <ChevronRight size={12} className="automation-run-chevron" />
                    <span className={`automation-state is-${r.state}`}>
                      <i />
                      {state(r.state)}
                    </span>
                    <span className="automation-run-when">
                      <AutomationTime value={at} />
                      {took && <span>· {took}</span>}
                      {r.missedCount > 0 && (
                        <span>
                          · {t('automation.mergedShort', { value1: r.missedCount })}
                        </span>
                      )}
                    </span>
                    {/* A run's error is the record of what happened, not a failure of
                        this window: it stays text. As marks, every failed run in
                        the history would be announced as an alert. */}
                    {r.error && (
                      <span className="automation-run-error-preview">
                        {automationErrorMessage(r.error) ?? r.error}
                      </span>
                    )}
                  </summary>
                  <div className="automation-run-body">
                    {r.error && (
                      <p className="plugin-report-error" role="status">
                        {automationErrorMessage(r.error) ?? r.error}
                      </p>
                    )}
                    {r.deliveryReceipt &&
                      Object.prototype.hasOwnProperty.call(
                        r.deliveryReceipt,
                        'output',
                      ) && (
                        <PluginActionOutput
                          pluginId={typeof r.deliveryReceipt.pluginId === 'string' ? r.deliveryReceipt.pluginId : action.kind === 'pluginAction' ? action.pluginId : ''}
                          action={typeof r.deliveryReceipt.action === 'string' ? r.deliveryReceipt.action : action.kind === 'pluginAction' ? action.action : ''}
                          output={r.deliveryReceipt.output}
                        />
                      )}
                    <div className="automation-run-tools">
                      {r.commandId && (
                        <span className="inline-flex items-center gap-1">
                          <button
                            type="button"
                            className="automation-link-button"
                            onClick={() => {
                              setOutputError(null);
                              void fetchCommand(r.commandId!)
                                .then((v) =>
                                  setOutput(
                                    [String(v.stdout ?? ''), String(v.stderr ?? '')]
                                      .filter(Boolean)
                                      .join('\n') || t('automation.none'),
                                  ),
                                )
                                .catch((e) => setOutputError({ runId: r.id, message: String(e.message ?? e) }));
                            }}
                          >
                            {t('automation.output')}
                          </button>
                          {outputError?.runId === r.id && <ErrorMark message={outputError.message} />}
                        </span>
                      )}
                      <details className="plugin-report-disclosure">
                        <summary>{t('automation.runDetails')}</summary>
                        <dl className="automation-run-facts">
                          <dt>{t('automation.scheduled')}</dt>
                          <dd>{full(r.scheduledAt)}</dd>
                          <dt>{t('automation.started')}</dt>
                          <dd>{full(r.startedAt)}</dd>
                          <dt>{t('automation.finished')}</dt>
                          <dd>{full(r.completedAt)}</dd>
                          <dt>{t('automation.merged')}</dt>
                          <dd>{r.missedCount.toLocaleString(locale)}</dd>
                          {r.turnId && (
                            <>
                              <dt>{t('automation.turn')}</dt>
                              <dd><code>{r.turnId}</code></dd>
                            </>
                          )}
                        </dl>
                      </details>
                    </div>
                  </div>
                </details>
              </li>
            );
          })}
        </ol>
      )}
      {output && <pre className="plugin-report-pre">{output}</pre>}
    </>
  );
}
