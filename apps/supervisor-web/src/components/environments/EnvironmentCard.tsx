import { useState } from 'react';
import { ChevronRight } from 'lucide-react';
import { CopyButton, ErrorMark, PathChip, getDirtyWorkspaceDocumentCount } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import { actOnEnvironment, notifyEnvironmentChanged, type EnvironmentAction, type EnvironmentConnectionDto, type EnvironmentDto, type EnvironmentSignInMountDto } from '../../lib/environmentApi';
import { environmentText as t } from '../../lib/environmentI18n';
import { environmentRequestText as rt } from '../../lib/environmentRequestI18n';
import { environmentActions, environmentError } from './model';
import { EnvironmentConfirmation } from './EnvironmentConfirmation';
import { EnvironmentStateMark, Fact, Tag, ThreadRef, limitsText, sameLimits } from './ui';

const SIGN_IN_LABELS: Record<string, string> = {
  codex: 'Codex',
  claude: 'Claude Code',
  github: 'GitHub CLI',
  gemini: 'Gemini CLI',
  grok: 'Grok',
  deepseek: 'DeepSeek',
  opencode: 'OpenCode',
  antigravity: 'Antigravity',
  ssh: 'SSH',
};

export function signInDisplayName(harness: string): string {
  return SIGN_IN_LABELS[harness.toLowerCase()] ?? harness;
}

/** The SSH sign-in mounts a key and, beside it, known_hosts; both rows say which. */
export function signInMountName(mount: EnvironmentSignInMountDto): string {
  return mount.harness === 'ssh' && mount.target.endsWith('/known_hosts') ? 'SSH known_hosts' : signInDisplayName(mount.harness);
}

/** One badge per mounted sign-in, even when it mounts several files. */
export function signInBadgeMounts(mounts: readonly EnvironmentSignInMountDto[]): EnvironmentSignInMountDto[] {
  const seen = new Set<string>();
  return mounts.filter(mount => !seen.has(mount.harness) && !!seen.add(mount.harness));
}

/** Start/stop, rebuild and destroy for one environment. Rebuild and destroy
    confirm first (Cancel focused); destroy is set apart in the danger color. */
export function EnvironmentLifecycle({ environment: env, deviceId, onUpdate, disabledReason }: {
  environment: EnvironmentDto; deviceId?: string | null | undefined; onUpdate(env: EnvironmentDto): void; disabledReason?: string | undefined;
}) {
  useI18n();
  const [busy, setBusy] = useState<EnvironmentAction | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<'rebuild' | 'destroy' | null>(null);
  const act = async (action: EnvironmentAction) => {
    if (busy || disabledReason) return;
    if ((action === 'rebuild' || action === 'destroy') && getDirtyWorkspaceDocumentCount()) { setError(t('saveFilesFirst')); return; }
    setBusy(action); setError(null);
    try { const next = await actOnEnvironment(env.id, action, deviceId); onUpdate(next); setConfirmation(null); if (next.generation !== env.generation || action === 'destroy') notifyEnvironmentChanged(env.threadId, deviceId); }
    catch (cause) { setError(environmentError(cause)); }
    finally { setBusy(null); }
  };
  const actions = environmentActions(env.state);
  if (!actions.length) return null;
  return <div className="env-lifecycle">
    {actions.map(action => <button key={action} type="button" className={`env-button${action === 'destroy' ? ' is-danger' : action === 'start' && (env.state === 'stopped' || env.state === 'interrupted') ? ' is-primary' : ''}`}
      disabled={!!busy || !!disabledReason} onClick={() => action === 'rebuild' || action === 'destroy' ? setConfirmation(action) : void act(action)}>
      {busy === action ? t('working') : t(action)}
    </button>)}
    {disabledReason && <ErrorMark kind="unavailable" message={disabledReason} />}
    {error && !confirmation && <ErrorMark message={error} />}
    <EnvironmentConfirmation open={confirmation !== null} title={t(confirmation === 'destroy' ? 'destroyTitle' : 'rebuildTitle')}
      description={t(confirmation === 'destroy' ? 'destroyBody' : 'rebuildBody')} confirmLabel={t(confirmation ?? 'destroy')}
      busy={!!busy} busyLabel={t('working')} error={error}
      onCancel={() => { if (!busy) { setConfirmation(null); setError(null); } }} onConfirm={() => { if (confirmation) void act(confirmation); }} />
  </div>;
}

/** Where an environment's files come from and what limits it has. */
export function EnvironmentFacts({ environment: env, connection, showThread = false }: { environment: EnvironmentDto; connection?: EnvironmentConnectionDto | undefined; showThread?: boolean }) {
  const { t: tr } = useI18n();
  const observed = env.observedLimits;
  const extraMounts = env.extraMounts ?? [];
  const signInMounts = env.signInMounts ?? [];
  return <dl className="env-facts is-compact">
    {connection && <Fact label={t('connection')} note={<code>{connection.image}</code>}>{connection.name} <span className="env-dim">· Dokploy · {t('generationN', { n: formatNumber(env.generation) })}</span></Fact>}
    {showThread && env.threadId && <Fact label={t('thread')}><span className="env-id"><code>{env.threadId}</code><CopyButton value={env.threadId} label={rt('copyThread')} /></span></Fact>}
    <Fact label={t('workspace')}><PathChip path={env.workspacePath} label={t('copyAbsolutePath')} /></Fact>
    {env.worktreePath && env.worktreePath !== env.workspacePath && <Fact label={t('worktree')}><PathChip path={env.worktreePath} label={t('copyAbsolutePath')} /></Fact>}
    {extraMounts.length > 0 && <Fact label={tr('environments.card.extraMounts')}>
      <ul className="env-fact-list">
        {extraMounts.map(mount => <li key={mount.source} className="env-fact-list-item">
          <PathChip path={mount.source} label={t('copyAbsolutePath')} />
          <Tag tone={mount.readOnly ? 'neutral' : 'warning'}>{tr(mount.readOnly ? 'environments.create.mountReadOnly' : 'environments.create.mountReadWrite')}</Tag>
        </li>)}
      </ul>
    </Fact>}
    {signInMounts.length > 0 && <Fact label={tr('environments.card.signInMounts')}>
      <ul className="env-fact-list">
        {signInMounts.map(mount => <li key={`${mount.harness}:${mount.source}`} className="env-fact-list-item">
          <strong>{signInMountName(mount)}</strong>
          <PathChip path={mount.source} label={t('copyAbsolutePath')} />
          <Tag tone={mount.readOnly ? 'neutral' : 'warning'}>{tr(mount.readOnly ? 'environments.create.signInReadOnlyTag' : 'environments.create.signInReadWriteTag')}</Tag>
        </li>)}
      </ul>
    </Fact>}
    <Fact label={t('resources')} note={t('diskQuota')}>{limitsText(env.limits)}</Fact>
    <Fact label={t('observedLimits')}>{!observed ? <span className="env-dim">{t('notObserved')}</span>
      : sameLimits(observed, env.limits) ? <span className="env-ok">{t('observedVerified')}</span> : limitsText(observed)}</Fact>
  </dl>;
}

/** Settings row: state, name and lifecycle on one line; paths and limits fold. */
export function EnvironmentCard({ environment: env, connection, deviceId, onUpdate, disabledReason, threadTitle }: {
  environment: EnvironmentDto; connection?: EnvironmentConnectionDto | undefined; deviceId?: string | null | undefined; onUpdate(env: EnvironmentDto): void; disabledReason?: string | undefined;
  /** The thread it runs, by title. */
  threadTitle?: string | undefined;
}) {
  const { t: tr } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const signIns = env.signInMounts ?? [];
  return <article className="env-item" aria-label={env.name} data-state={env.state}>
    <div className="env-item-head">
      <button type="button" className="env-expand" aria-expanded={expanded} aria-label={`${env.name} · ${t('environmentDetails')}`} onClick={() => setExpanded(value => !value)}>
        <ChevronRight aria-hidden="true" />
        <span className="env-row-main">
          <span className="env-row-title-line">
            <span className="env-row-title">{env.name}</span>
            {env.createdBy === 'agent' && <Tag tone="accent">{tr('environments.card.createdByAgent')}</Tag>}
            {signInBadgeMounts(signIns).map(mount => <Tag key={`${mount.harness}:${mount.source}`} tone={mount.readOnly ? 'neutral' : 'warning'}>
              {tr('environments.card.signInBadge', { value1: signInDisplayName(mount.harness) })}
            </Tag>)}
          </span>
          <span className="env-row-meta">
            <span>{connection?.name ?? 'Dokploy'}</span>
            <span>{limitsText(env.limits)}</span>
            {env.threadId ? <ThreadRef threadId={env.threadId} title={threadTitle} /> : <span>{tr('environments.card.unassigned')}</span>}
          </span>
        </span>
      </button>
      <EnvironmentStateMark state={env.state} />
      {env.lastError && <ErrorMark message={t('safeError')} detail={env.lastError} announce={false} />}
      <EnvironmentLifecycle environment={env} deviceId={deviceId} onUpdate={onUpdate} disabledReason={disabledReason} />
    </div>
    {expanded && <div className="env-item-details"><EnvironmentFacts environment={env} connection={connection} showThread /></div>}
  </article>;
}
