import { useCallback, useEffect, useState } from 'react';
import type { AutomationAction, AutomationRunDto } from '@pockymoe/shared';
import { CopyButton, ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { AutomationRunHistory } from '../AutomationRunHistory';
import { automationRuns, errorText } from '../../lib/schedules/data';
import {
  describeCronParts,
  describeTrigger,
  formatDateInZone,
  formatInZone,
  formatNextRunRelative,
  triggerZone,
  type ScheduleRow,
} from '../../lib/schedules/model';

function ActionBlock({ action }: { action: AutomationAction }) {
  if (action.kind === 'prompt') {
    return (
      <div className="schedule-detail-quote">
        <div className="schedule-detail-quote-head">
          <span className="schedule-detail-kind">{translate('schedules.actionPrompt')}</span>
          {action.text ? <CopyButton value={action.text} label={translate('schedules.copyPrompt')} /> : null}
        </div>
        <p className="schedule-detail-quote-text">{action.text}</p>
      </div>
    );
  }
  if (action.kind === 'notifyInbox') {
    const copyValue = [action.subject, action.text].filter(Boolean).join('\n\n');
    return (
      <div className="schedule-detail-quote">
        <div className="schedule-detail-quote-head">
          <span className="schedule-detail-kind">{translate('schedules.actionInbox')}</span>
          {copyValue ? <CopyButton value={copyValue} label={translate('schedules.copyNotice')} /> : null}
        </div>
        {action.subject ? <p className="schedule-detail-quote-subject">{action.subject}</p> : null}
        {action.text ? <p className="schedule-detail-quote-text">{action.text}</p> : null}
      </div>
    );
  }
  if (action.kind === 'runScript') {
    const command = action.shell ?? action.argv?.join(' ') ?? '';
    return (
      <div className="schedule-detail-quote">
        <div className="schedule-detail-quote-head">
          <span className="schedule-detail-kind">{translate('automation.runScript')}</span>
          {command ? <CopyButton value={command} label={translate('schedules.copyAction')} /> : null}
        </div>
        {command ? <code className="schedule-detail-quote-code schedule-mono">{command}</code> : null}
        {action.cwd ? <p className="schedule-detail-quote-meta">{translate('schedules.scriptCwd', { value1: action.cwd })}</p> : null}
      </div>
    );
  }
  const summary = `${action.pluginId} · ${action.action}`;
  return (
    <div className="schedule-detail-quote">
      <div className="schedule-detail-quote-head">
        <span className="schedule-detail-kind">{translate('automation.pluginAction')}</span>
        <CopyButton value={summary} label={translate('schedules.copyAction')} />
      </div>
      <code className="schedule-detail-quote-code schedule-mono">{summary}</code>
    </div>
  );
}

/**
 * In-place expanded accordion body for a schedule row: action text with CopyButton,
 * full rule with zone, next three runs, last five runs (fetched on open), created
 * date and optional lifetime figures.
 */
export function ScheduleRowDetails({
  row,
  nowMs,
  id,
}: {
  row: ScheduleRow;
  nowMs: number;
  id: string;
}) {
  const { locale } = useI18n();
  const a = row.automation;
  const trigger = a.definition.trigger;
  const zone = triggerZone(trigger);
  const at = (iso: string) => formatInZone(iso, zone);
  const upcoming = a.state === 'enabled' ? a.upcomingRuns.slice(0, 3) : [];
  const canLoadRuns = !row.stale && row.device.online;

  const [runsState, setRunsState] = useState<
    | { status: 'loading' }
    | { status: 'ready'; runs: AutomationRunDto[] }
    | { status: 'failed'; message: string }
    | { status: 'offline' }
  >(() => (canLoadRuns ? { status: 'loading' } : { status: 'offline' }));
  const [attempt, setAttempt] = useState(0);

  const retry = useCallback(() => setAttempt(value => value + 1), []);

  useEffect(() => {
    if (!canLoadRuns) {
      setRunsState({ status: 'offline' });
      return;
    }
    const controller = new AbortController();
    setRunsState({ status: 'loading' });
    automationRuns(row.device, a.threadId, a.id, 5, controller.signal).then(
      data => {
        if (!controller.signal.aborted) setRunsState({ status: 'ready', runs: data.runs });
      },
      caught => {
        if (!controller.signal.aborted) setRunsState({ status: 'failed', message: errorText(caught) });
      },
    );
    return () => controller.abort();
  }, [canLoadRuns, row.device, a.threadId, a.id, attempt]);

  const cronParts = trigger.kind === 'cron' ? describeCronParts(trigger.expression) : null;

  return (
    <div id={id} className="schedule-details" role="region" aria-label={a.definition.name} data-testid="schedule-details">
      <div className="schedule-details-inner">
        {row.stale ? (
          <p className="schedule-detail-cached-note">{translate('schedules.detailCachedNote')}</p>
        ) : (
          <div className="schedule-detail-section">
            <h3 className="schedule-detail-label">{translate('schedules.detailWhat')}</h3>
            <ActionBlock action={a.definition.action} />
          </div>
        )}

        <div className="schedule-detail-grid">
          <div className="schedule-detail-section">
            <h3 className="schedule-detail-label">{translate('schedules.detailRule')}</h3>
            <div className="schedule-detail-rule">
              {trigger.kind === 'cron' && cronParts ? (
                <>
                  {!cronParts.isRawExpression ? <span>{cronParts.text}</span> : null}
                  <code className="schedule-detail-expr schedule-mono">{trigger.expression}</code>
                  <span className="schedule-detail-zone">{trigger.timeZone}</span>
                </>
              ) : (
                <span>{describeTrigger(trigger, at)}</span>
              )}
            </div>
          </div>

          <div className="schedule-detail-section">
            <h3 className="schedule-detail-label">{translate('schedules.detailNextRuns')}</h3>
            {upcoming.length > 0 ? (
              <ol className="schedule-detail-upcoming">
                {upcoming.map(iso => (
                  <li key={iso}>
                    <span className="schedule-detail-upcoming-rel">{formatNextRunRelative(iso, nowMs, zone)}</span>
                    <span className="schedule-detail-upcoming-abs">{at(iso)}</span>
                  </li>
                ))}
              </ol>
            ) : (
              <p className="schedule-detail-muted">{translate('schedules.noNext')}</p>
            )}
          </div>
        </div>

        <div className="schedule-detail-section">
          <h3 className="schedule-detail-label">{translate('schedules.detailRecentRuns')}</h3>
          {runsState.status === 'offline' ? (
            a.lastRun ? (
              <AutomationRunHistory automation={a} runs={[a.lastRun]} threadId={a.threadId} deviceId={row.device.id} defaultOpenFirst={false} />
            ) : (
              <p className="schedule-detail-muted">{translate('schedules.deviceOffline')}</p>
            )
          ) : runsState.status === 'loading' ? (
            <div className="schedule-detail-skeleton" role="status" aria-busy="true">
              <span className="sr-only">{translate('automation.loading')}</span>
              <div className="product-skeleton h-5 w-3/4" />
              <div className="product-skeleton h-5 w-2/3" />
              <div className="product-skeleton h-5 w-1/2" />
            </div>
          ) : runsState.status === 'failed' ? (
            <p className="schedule-detail-muted schedule-detail-error">
              <span>{translate('schedules.detailRunsFailed')}</span>
              <ErrorMark message={runsState.message} onRetry={retry} />
            </p>
          ) : (
            <AutomationRunHistory automation={a} runs={runsState.runs} threadId={a.threadId} deviceId={row.device.id} defaultOpenFirst={false} />
          )}
        </div>

        <div className="schedule-detail-meta">
          <span title={formatInZone(a.createdAt)}>{translate('schedules.detailCreated', { value1: formatDateInZone(a.createdAt, undefined, nowMs) })}</span>
          {a.statistics ? (
            <dl className="schedule-detail-stats">
              <div>
                <dt>{translate('schedules.detailRunsCount')}</dt>
                <dd>{a.statistics.runCount.toLocaleString(locale)}</dd>
              </div>
              <div>
                <dt>{translate('schedules.detailExecutedCount')}</dt>
                <dd>{a.statistics.executedActionCount.toLocaleString(locale)}</dd>
              </div>
            </dl>
          ) : null}
        </div>
      </div>
    </div>
  );
}
