// Small pieces shared by the Sandboxes tab, the sandbox panel and its windows.
import { translate, useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import { CircleAlert, Info } from 'lucide-react';
import { useCallback, useRef, useState, type ReactNode } from 'react';
import { SecurityVerification } from '../RelaySecurity';
import { EnvironmentStateMark } from '../environments/ui';
import { securityRequest, type SecurityStatus } from '../../lib/relaySecurity';
import { errorCodeOf, type SandboxView } from '../../lib/sandboxApi';
import type { SandboxPreset } from '../../lib/orgProtocol';
import '../environments/environments.css';
import './sandboxes.css';

type Shape = 'creating' | 'stopped' | 'starting' | 'running' | 'stopping' | 'error' | 'destroyed' | 'unknown';
const STATES: Record<string, { shape: Shape; label: TranslationKey }> = {
  creating: { shape: 'creating', label: 'sandboxes.stateCreating' },
  stopped: { shape: 'stopped', label: 'sandboxes.stateStopped' },
  starting: { shape: 'starting', label: 'sandboxes.stateStarting' },
  running: { shape: 'running', label: 'sandboxes.stateRunning' },
  stopping: { shape: 'stopping', label: 'sandboxes.stateStopping' },
  error: { shape: 'error', label: 'sandboxes.stateError' },
  closed: { shape: 'destroyed', label: 'sandboxes.stateClosed' },
  deleted: { shape: 'destroyed', label: 'sandboxes.stateDeleted' },
};

/** Which lifecycle state a sandbox is in, for its mark and its buttons. */
export function sandboxState(view: Pick<SandboxView, 'providerState' | 'tokenPending' | 'deletedAt'> & Partial<Pick<SandboxView, 'revocation' | 'assigneeAccountKeyId'>>) {
  if (view.deletedAt && view.providerState !== 'closed') {
    // The relay keeps no state frame after the deletion: the revocation says who ended it.
    // The assignee's close keeps the volumes until the provisioner reports them deleted.
    const byAssignee = !!view.revocation && view.revocation.signerAccountKeyId === view.assigneeAccountKeyId;
    return byAssignee && view.providerState !== 'deleted' ? 'closed' : 'deleted';
  }
  // The provisioner has not taken the device token yet: nothing can run.
  if (view.tokenPending && !['closed', 'deleted', 'error'].includes(view.providerState)) return 'tokenPending';
  return STATES[view.providerState] ? view.providerState : 'unknown';
}

/**
 * The sandbox's lifecycle, in the isolated environments' own shapes and
 * always with its word (ui-principles §6 "隔离环境状态"): a sandbox is a
 * Dokploy container like them, never a thread. Closed and deleted share the
 * dashed circle of an ended environment; waiting for the provisioner is the
 * open ring of a transition.
 */
export function SandboxStateMark({ view }: { view: Parameters<typeof sandboxState>[0] }) {
  useI18n();
  const state = sandboxState(view);
  if (state === 'tokenPending') return <EnvironmentStateMark state="creating" label={translate('sandboxes.stateTokenPending')} />;
  const entry = STATES[state];
  return <EnvironmentStateMark state={entry?.shape ?? 'unknown'} label={translate(entry?.label ?? 'sandboxes.stateUnknown')} />;
}

const GIB = 2 ** 30;
/** "Small · 2 CPU · 4 GiB": the size a record names, a number never alone (ui-principles §13). */
export function sizeLabel(spec: { preset: SandboxPreset; cpuMillis: number; memoryBytes: number } | null | undefined) {
  if (!spec) return translate('sandboxes.sizeNone');
  return translate('sandboxes.sizeLabel', { size: translate(`sandboxes.preset.${spec.preset}`), cpu: spec.cpuMillis / 1000, memory: Math.round((spec.memoryBytes / GIB) * 10) / 10 });
}

/** A condition that decides what a whole area can do: one visible line with an icon (ui-principles §11). */
export function SandboxNotice({ tone = 'info', children, testId, action }: { tone?: 'info' | 'warn'; children: ReactNode; testId?: string; action?: ReactNode }) {
  const Icon = tone === 'warn' ? CircleAlert : Info;
  return <div className="sandbox-notice" data-tone={tone} role="note" data-testid={testId}>
    <Icon size={14} aria-hidden /><span>{children}</span>{action ? <span className="sandbox-notice-action">{action}</span> : null}
  </div>;
}

/**
 * Creating and reassigning a sandbox need a sign-in within ten minutes
 * (`403 reauthentication_required`): ask for it in place, then try once more.
 */
export function useReverification() {
  const [status, setStatus] = useState<SecurityStatus | null>(null);
  const pending = useRef<{ resolve: () => void; reject: (e: unknown) => void } | null>(null);
  const run = useCallback(async <T,>(action: () => Promise<T>): Promise<T> => {
    try { return await action(); }
    catch (error) {
      if (errorCodeOf(error) !== 'reauthentication_required') throw error;
      const next = await securityRequest<SecurityStatus>('');
      await new Promise<void>((resolve, reject) => { pending.current = { resolve, reject }; setStatus(next); });
      return action();
    }
  }, []);
  const window = status ? <SecurityVerification status={status}
    onCancel={() => { setStatus(null); pending.current?.reject(Object.assign(new Error('reauthentication_required'), { code: 'reauthentication_required' })); pending.current = null; }}
    onVerified={async () => { setStatus(null); pending.current?.resolve(); pending.current = null; }} /> : null;
  return { run, window };
}
