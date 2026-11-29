import { useI18n } from '@pockymoe/thread-ui/i18n';
import './schedules.css';

export type ScheduleState = 'enabled' | 'paused' | 'pausedWithReason' | 'unavailable';

/**
 * A schedule's state, recognizable by shape alone (docs/ui-principles.md §6,
 * "Schedule state"): a clock while it is enabled, two bars while paused (amber
 * when something else paused it), a dashed circle while its device or thread
 * cannot be reached. Always with its words; never animated.
 */
export function ScheduleStateMark({ state, label }: { state: ScheduleState; label: string }) {
  useI18n();
  return (
    <span className={`schedule-state is-${state}`}>
      <svg aria-hidden="true" viewBox="0 0 12 12" className="schedule-state-mark">
        {state === 'enabled' ? <><circle cx="6" cy="6" r="4.75" fill="none" stroke="currentColor" strokeWidth="1.5" /><path d="M6 3.5V6l1.75 1.25" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></>
          : state === 'unavailable' ? <circle cx="6" cy="6" r="4.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeDasharray="2 1.6" />
            : <><rect x="2.5" y="2" width="2.5" height="8" rx="0.6" fill="currentColor" /><rect x="7" y="2" width="2.5" height="8" rx="0.6" fill="currentColor" /></>}
      </svg>
      <span>{label}</span>
    </span>
  );
}
