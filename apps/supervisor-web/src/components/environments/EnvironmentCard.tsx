import { useState } from 'react';
import { ChevronRight } from 'lucide-react';
import { ErrorMark, PathChip } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import {
  actOnStandaloneSandbox,
  deleteStandaloneSandbox,
  type EnvironmentConnectionDto,
  type EnvironmentSignInMountDto,
  type SandboxResourceDto,
  type StandaloneSandboxAction,
} from '../../lib/environmentApi';
import { environmentText as t } from '../../lib/environmentI18n';
import { environmentError, sandboxResourceActions } from './model';
import { EnvironmentConfirmation } from './EnvironmentConfirmation';
import { EnvironmentStateMark, Fact, Tag, limitsText } from './ui';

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

/** Start/stop, rebuild and delete for one standalone persistent sandbox. */
export function SandboxResourceLifecycle({
  sandbox,
  deviceId,
  onUpdate,
  disabledReason,
}: {
  sandbox: SandboxResourceDto;
  deviceId?: string | null | undefined;
  onUpdate(next: SandboxResourceDto): void;
  disabledReason?: string | undefined;
}) {
  const { t: tr } = useI18n();
  const [busy, setBusy] = useState<StandaloneSandboxAction | 'delete' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<'rebuild' | 'delete' | null>(null);
  if (sandbox.kind === 'org') return null;

  const act = async (action: StandaloneSandboxAction | 'delete') => {
    if (busy || disabledReason) return;
    setBusy(action);
    setError(null);
    try {
      const next = action === 'delete'
        ? await deleteStandaloneSandbox(sandbox.id, deviceId)
        : await actOnStandaloneSandbox(sandbox.id, action, deviceId);
      onUpdate(next);
      setConfirmation(null);
    } catch (cause) {
      setError(environmentError(cause));
    } finally {
      setBusy(null);
    }
  };

  const actions = sandboxResourceActions(sandbox.state);
  if (!actions.length) return null;
  return (
    <div className="env-lifecycle">
      {actions.map(action => (
        <button
          key={action}
          type="button"
          className={`env-button${action === 'delete' ? ' is-danger' : action === 'start' && sandbox.state === 'stopped' ? ' is-primary' : ''}`}
          disabled={!!busy || !!disabledReason}
          onClick={() => (action === 'rebuild' || action === 'delete' ? setConfirmation(action) : void act(action))}
        >
          {busy === action ? t('working') : action === 'delete' ? tr('sandboxes.delete') : t(action)}
        </button>
      ))}
      {disabledReason && <ErrorMark kind="unavailable" message={disabledReason} />}
      {error && !confirmation && <ErrorMark message={error} />}
      <EnvironmentConfirmation
        open={confirmation !== null}
        title={tr(
          confirmation === 'delete' ? 'environments.sandbox.deleteTitle' : 'environments.sandbox.rebuildTitle',
          { value1: sandbox.name },
        )}
        description={tr(confirmation === 'delete' ? 'environments.sandbox.deleteBody' : 'environments.sandbox.rebuildBody')}
        confirmLabel={tr(confirmation === 'delete' ? 'environments.sandbox.deleteConfirm' : 'environments.sandbox.rebuildConfirm')}
        busy={!!busy}
        busyLabel={t('working')}
        error={error}
        onCancel={() => { if (!busy) { setConfirmation(null); setError(null); } }}
        onConfirm={() => { if (confirmation) void act(confirmation); }}
      />
    </div>
  );
}

export function SandboxResourceFacts({
  sandbox,
  connection,
}: {
  sandbox: SandboxResourceDto;
  connection?: EnvironmentConnectionDto | undefined;
}) {
  const { t: tr } = useI18n();
  const extraMounts = sandbox.extraMounts ?? [];
  const signInMounts = sandbox.signInMounts ?? [];
  return (
    <dl className="env-facts is-compact">
      {connection && (
        <Fact label={t('connection')} note={<code>{sandbox.image}</code>}>
          {connection.name} <span className="env-dim">· Dokploy · {tr(sandbox.kind === 'org' ? 'environments.sandbox.badgeOrg' : 'environments.sandbox.badgeStandalone')}</span>
        </Fact>
      )}
      <Fact label={tr('environments.sandbox.volumesLabel')}>
        <span className="env-id">
          <code>{sandbox.volumes.state}</code>
          <span className="env-dim">/</span>
          <code>{sandbox.volumes.work}</code>
        </span>
      </Fact>
      {extraMounts.length > 0 && (
        <Fact label={tr('environments.card.extraMounts')}>
          <ul className="env-fact-list">
            {extraMounts.map(mount => (
              <li key={mount.source} className="env-fact-list-item">
                <PathChip path={mount.source} label={t('copyAbsolutePath')} />
                <Tag tone={mount.readOnly ? 'neutral' : 'warning'}>
                  {tr(mount.readOnly ? 'environments.create.mountReadOnly' : 'environments.create.mountReadWrite')}
                </Tag>
              </li>
            ))}
          </ul>
        </Fact>
      )}
      {signInMounts.length > 0 && (
        <Fact label={tr('environments.card.signInMounts')}>
          <ul className="env-fact-list">
            {signInMounts.map(mount => (
              <li key={`${mount.harness}:${mount.source}`} className="env-fact-list-item">
                <strong>{signInMountName(mount)}</strong>
                <PathChip path={mount.source} label={t('copyAbsolutePath')} />
                <Tag tone={mount.readOnly ? 'neutral' : 'warning'}>
                  {tr(mount.readOnly ? 'environments.create.signInReadOnlyTag' : 'environments.create.signInReadWriteTag')}
                </Tag>
              </li>
            ))}
          </ul>
        </Fact>
      )}
      <Fact label={t('resources')} note={tr('environments.sandbox.persistentNote')}>
        {limitsText(sandbox.limits)}
      </Fact>
    </dl>
  );
}

/** Settings row for a persistent Dokploy sandbox (standalone or org-provisioned). */
export function EnvironmentCard({
  sandbox,
  connection,
  deviceId,
  onUpdate,
  disabledReason,
}: {
  sandbox: SandboxResourceDto;
  connection?: EnvironmentConnectionDto | undefined;
  deviceId?: string | null | undefined;
  onUpdate(next: SandboxResourceDto): void;
  disabledReason?: string | undefined;
}) {
  const { t: tr } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const signIns = sandbox.signInMounts ?? [];
  return (
    <article className="env-item" aria-label={sandbox.name} data-state={sandbox.state} data-kind={sandbox.kind}>
      <div className="env-item-head">
        <button
          type="button"
          className="env-expand"
          aria-expanded={expanded}
          aria-label={`${sandbox.name} · ${t('environmentDetails')}`}
          onClick={() => setExpanded(value => !value)}
        >
          <ChevronRight aria-hidden="true" />
          <span className="env-row-main">
            <span className="env-row-title-line">
              <span className="env-row-title">{sandbox.name}</span>
              <Tag tone={sandbox.kind === 'org' ? 'accent' : 'neutral'}>
                {tr(sandbox.kind === 'org' ? 'environments.sandbox.badgeOrg' : 'environments.sandbox.badgeStandalone')}
              </Tag>
              <Tag tone={sandbox.profile === 'locked' ? 'neutral' : 'accent'}>
                {tr(sandbox.profile === 'locked' ? 'environments.sandbox.badgeLocked' : 'environments.sandbox.badgeStandard')}
              </Tag>
              {sandbox.allowTun && <Tag tone="warning">{tr('environments.sandbox.badgeTun')}</Tag>}
              <Tag tone={sandbox.relayConfigured ? 'success' : 'neutral'}>
                {tr(sandbox.relayConfigured ? 'environments.sandbox.badgeRelay' : 'environments.sandbox.badgeLocal')}
              </Tag>
              {signInBadgeMounts(signIns).map(mount => (
                <Tag key={`${mount.harness}:${mount.source}`} tone={mount.readOnly ? 'neutral' : 'warning'}>
                  {tr('environments.card.signInBadge', { value1: signInDisplayName(mount.harness) })}
                </Tag>
              ))}
            </span>
            <span className="env-row-meta">
              <span>{connection?.name ?? 'Dokploy'}</span>
              <span>{limitsText(sandbox.limits)}</span>
            </span>
          </span>
        </button>
        <EnvironmentStateMark state={sandbox.state} />
        {sandbox.lastError && <ErrorMark message={t('safeError')} detail={sandbox.lastError} announce={false} />}
        <SandboxResourceLifecycle
          sandbox={sandbox}
          deviceId={deviceId}
          onUpdate={onUpdate}
          disabledReason={disabledReason}
        />
      </div>
      {expanded && (
        <div className="env-item-details">
          <SandboxResourceFacts sandbox={sandbox} connection={connection} />
        </div>
      )}
    </article>
  );
}
