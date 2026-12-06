import { useEffect, useId, useRef, useState } from 'react';
import { Check, ChevronRight, FolderPlus, KeyRound, Plus, Trash2, TriangleAlert, UserCheck } from 'lucide-react';
import { ErrorMark, PathChip, Select } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import {
  allowEnvironmentRoot,
  fetchSignInOptions,
  validateEnvironmentPath,
  type CreateStandaloneSandboxInput,
  type EnvironmentConnectionDto,
  type ExtraMountSpec,
  type HarnessSignInOptionDto,
  type SignInPickSpec,
  type ValidateEnvironmentPathResponse,
} from '../../lib/environmentApi';
import { environmentText as et } from '../../lib/environmentI18n';
import type { SandboxPreset, SandboxPrivilegeProfile } from '../../lib/orgProtocol';
import { parseSandboxSetupCommand } from '../../lib/sandboxSetupCommand';
import { lookupAccount, sandboxFriendErrorText, type FriendAccount } from '../../lib/sandboxFriend';
import { EnvironmentConfirmation } from './EnvironmentConfirmation';
import { EnvironmentWindow } from './EnvironmentWindow';
import { GIB, environmentError, gibValue, positive } from './model';
import { Tag } from './ui';

/** The runtime's size presets (`SandboxSize::limits`); a connection's caps lower them. */
const PRESETS: Record<SandboxPreset, { cpu: number; memoryGib: number }> = {
  small: { cpu: 2, memoryGib: 4 },
  medium: { cpu: 4, memoryGib: 8 },
  large: { cpu: 8, memoryGib: 16 },
};
type SizeChoice = SandboxPreset | 'custom';

type ExtraMountDraft = {
  id: string;
  source: string;
  readOnly: boolean;
  checking: boolean;
  validation: ValidateEnvironmentPathResponse | null;
};

type SignInDraft = {
  selected: boolean;
  readOnly: boolean;
  /** The SSH row's chosen key. */
  keyPath?: string | undefined;
};

/** Discovery lists one `ssh` option per key in `~/.ssh`; the dialog shows them
 *  as one row, because an environment mounts at most one key. */
const SSH = 'ssh';
const usableSshKeys = (options: readonly HarnessSignInOptionDto[]) =>
  options.filter(option => option.id === SSH && option.supported && option.available && !!option.keyPath);
const fileName = (path: string) => path.slice(path.lastIndexOf('/') + 1);

/** The SSH pick for a draft, or none when it is off or its key is gone. */
export function sshSignInPick(
  options: readonly HarnessSignInOptionDto[],
  draft: SignInDraft | undefined,
): SignInPickSpec | null {
  if (!draft?.selected) return null;
  const usable = usableSshKeys(options);
  const chosen = usable.find(option => option.keyPath === draft.keyPath) ?? usable[0];
  return chosen?.keyPath ? { harness: SSH, readOnly: true, keyPath: chosen.keyPath } : null;
}

function SshSignInRow({
  options,
  draft,
  busy,
  onChange,
}: {
  options: readonly HarnessSignInOptionDto[];
  draft: SignInDraft;
  busy: boolean;
  onChange(draft: SignInDraft): void;
}) {
  const { t } = useI18n();
  const usable = usableSshKeys(options);
  const unusable = options.filter(option => !!option.keyPath && !option.available);
  const chosen = usable.find(option => option.keyPath === draft.keyPath) ?? usable[0];
  const selectable = !!chosen?.keyPath;
  return (
    <li className={`env-signin-item${!selectable ? ' is-disabled' : ''}`} data-harness={SSH}>
      <label className="env-signin-check">
        <input
          type="checkbox"
          checked={selectable && draft.selected}
          disabled={!selectable || busy}
          onChange={event =>
            onChange({ ...draft, selected: event.target.checked, keyPath: chosen?.keyPath ?? undefined })
          }
        />
        <span className="env-signin-main">
          <span className="env-signin-title-row">
            <strong>{t('environments.create.signInSshTitle')}</strong>
            {selectable && <Tag tone="neutral">{t('environments.create.signInReadOnlyTag')}</Tag>}
          </span>
          <span className="env-note">
            {t(
              selectable
                ? 'environments.create.signInSshNote'
                : unusable.length > 0
                  ? 'environments.create.signInSshUnusable'
                  : 'environments.create.signInSshMissing',
            )}
          </span>
        </span>
      </label>
      {unusable.length > 0 && (
        <ErrorMark
          kind="unavailable"
          message={unusable
            .map(option => t('environments.create.signInSshUnusableKey', { value1: fileName(option.keyPath ?? '') }))
            .join(' · ')}
          detail={unusable.map(option => option.detail).filter(Boolean).join('\n') || undefined}
        />
      )}
      {chosen?.keyPath && (
        <div className="env-signin-key">
          {usable.length > 1 && (
            <Select
              aria-label={t('environments.create.signInSshKeyLabel')}
              value={chosen.keyPath}
              disabled={busy}
              onValueChange={keyPath => onChange({ ...draft, keyPath })}
              options={usable.map(option => ({ value: option.keyPath ?? '', label: fileName(option.keyPath ?? '') }))}
            />
          )}
          <PathChip path={chosen.keyPath} label={et('copyAbsolutePath')} />
          {chosen.fingerprint && <code className="env-signin-fingerprint">{chosen.fingerprint}</code>}
        </div>
      )}
    </li>
  );
}


let nextMountId = 1;

/** Whose account the sandbox joins (docs/environments.md, "Joining an account"). */
export type SandboxJoin =
  | { mode: 'mine' }
  | { mode: 'friend'; account: FriendAccount }
  | { mode: 'none' };
type JoinMode = SandboxJoin['mode'];

type FriendLookup =
  | { state: 'idle' }
  | { state: 'checking' }
  | { state: 'found'; account: FriendAccount }
  | { state: 'error'; message: string };

/** Looks the typed username up on the relay, a moment after typing stops. */
function useFriendLookup(username: string, enabled: boolean): FriendLookup {
  const [lookup, setLookup] = useState<FriendLookup>({ state: 'idle' });
  useEffect(() => {
    const name = username.trim().replace(/^@/, '');
    if (!enabled || !name) {
      setLookup({ state: 'idle' });
      return;
    }
    setLookup({ state: 'checking' });
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void lookupAccount(name, controller.signal).then(
        account => { if (!controller.signal.aborted) setLookup({ state: 'found', account }); },
        cause => { if (!controller.signal.aborted) setLookup({ state: 'error', message: sandboxFriendErrorText(cause) }); },
      );
    }, 350);
    return () => { controller.abort(); window.clearTimeout(timer); };
  }, [username, enabled]);
  return lookup;
}

/** "New persistent sandbox" window (Settings → Persistent sandboxes). Every
 *  field is optional: Create works with a small standard sandbox. */
export function CreateSandboxDialog({
  connections,
  deviceId,
  accountJoin,
  onClose,
  onConnectionUpdated,
  onSubmit,
}: {
  connections: EnvironmentConnectionDto[];
  deviceId?: string | null | undefined;
  /** In Relay mode, on a device of the account: the sandbox can join an
   *  account from here. `hostName` names the computer that runs it. */
  accountJoin?: { hostName: string } | null | undefined;
  onClose(): void;
  onConnectionUpdated?(connection: EnvironmentConnectionDto): void;
  onSubmit(input: CreateStandaloneSandboxInput, join: SandboxJoin): Promise<void> | void;
}) {
  const { t } = useI18n();
  const formId = useId();
  const [connectionId, setConnectionId] = useState(connections[0]?.id ?? '');
  const [name, setName] = useState('');
  const [size, setSize] = useState<SizeChoice>('small');
  const [cpu, setCpu] = useState('');
  const [memory, setMemory] = useState('');
  const [profile, setProfile] = useState<SandboxPrivilegeProfile>('standard');
  const [allowTun, setAllowTun] = useState(false);
  const [relayCommand, setRelayCommand] = useState('');
  const [pasteOpen, setPasteOpen] = useState(false);
  const [joinMode, setJoinMode] = useState<JoinMode>(accountJoin ? 'mine' : 'none');
  const [friendName, setFriendName] = useState('');
  const friend = useFriendLookup(friendName, joinMode === 'friend');
  const [startNow, setStartNow] = useState(true);
  const [mounts, setMounts] = useState<ExtraMountDraft[]>([]);
  const [signInOptions, setSignInOptions] = useState<HarnessSignInOptionDto[]>([]);
  const [signInLoading, setSignInLoading] = useState(true);
  const [signInDrafts, setSignInDrafts] = useState<Record<string, SignInDraft>>({});
  const [allowTarget, setAllowTarget] = useState<{ mountId: string; path: string } | null>(
    null,
  );
  const [allowing, setAllowing] = useState(false);
  const [allowError, setAllowError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const timers = useRef<Map<string, number>>(new Map());

  const activeConnection =
    connections.find(c => c.id === connectionId) ?? connections[0] ?? null;
  // Host directories and sign-ins exist only on this device: a sandbox on a
  // remote Dokploy server cannot mount them (the runtime refuses it too).
  const hostMounts = !activeConnection?.dokployServerId;
  // A pasted command counts only on the "none" path, where it is offered.
  const pasted = joinMode === 'none' && pasteOpen ? relayCommand.trim() : '';
  const relaySetup = pasted ? parseSandboxSetupCommand(pasted) : null;
  const relayInvalid = pasted.length > 0 && !relaySetup;
  const friendMissing = joinMode === 'friend' && friend.state !== 'found';

  // Mounting this computer's sign-ins or directories into a friend's sandbox
  // hands them to the friend's agents: switching to a friend clears them, and
  // a warning stays while any is added again.
  const chooseJoin = (mode: JoinMode) => {
    setJoinMode(mode);
    setLocalError(null);
    if (mode === 'friend') {
      setMounts([]);
      setSignInDrafts(current => Object.fromEntries(Object.entries(current).map(([id, draft]) => [id, { ...draft, selected: false }])));
    }
  };

  useEffect(() => {
    const controller = new AbortController();
    setSignInLoading(true);
    void fetchSignInOptions(deviceId, controller.signal)
      .then(options => {
        if (controller.signal.aborted) return;
        const list = options ?? [];
        setSignInOptions(list);
        setSignInDrafts(current => {
          const next = { ...current };
          if (!next[SSH]) {
            next[SSH] = { selected: false, readOnly: true, keyPath: usableSshKeys(list)[0]?.keyPath ?? undefined };
          }
          for (const option of list) {
            if (option.id === SSH) continue;
            if (!next[option.id]) {
              next[option.id] = {
                selected: false,
                readOnly: option.readOnlySufficient,
              };
            }
          }
          return next;
        });
      })
      .catch(() => {
        if (!controller.signal.aborted) setSignInOptions([]);
      })
      .finally(() => {
        if (!controller.signal.aborted) setSignInLoading(false);
      });
    return () => controller.abort();
  }, [deviceId]);

  useEffect(() => {
    const activeTimers = timers.current;
    return () => {
      for (const timer of activeTimers.values()) window.clearTimeout(timer);
      activeTimers.clear();
    };
  }, []);

  const scheduleValidate = (mountId: string, rawPath: string, connId: string) => {
    const previous = timers.current.get(mountId);
    if (previous) window.clearTimeout(previous);
    const trimmed = rawPath.trim();
    if (!trimmed) {
      setMounts(current =>
        current.map(item =>
          item.id === mountId ? { ...item, checking: false, validation: null } : item,
        ),
      );
      return;
    }
    setMounts(current =>
      current.map(item => (item.id === mountId ? { ...item, checking: true } : item)),
    );
    const handle = window.setTimeout(() => {
      timers.current.delete(mountId);
      void validateEnvironmentPath(trimmed, connId || undefined, deviceId)
        .then(result => {
          setMounts(current =>
            current.map(item =>
              item.id === mountId && item.source.trim() === trimmed
                ? { ...item, checking: false, validation: result }
                : item,
            ),
          );
        })
        .catch(() => {
          setMounts(current =>
            current.map(item =>
              item.id === mountId ? { ...item, checking: false } : item,
            ),
          );
        });
    }, 260);
    timers.current.set(mountId, handle);
  };

  const addMountRow = () => {
    const id = `mount-${nextMountId++}`;
    setMounts(current => [
      ...current,
      { id, source: '', readOnly: true, checking: false, validation: null },
    ]);
  };

  const updateMountPath = (id: string, value: string) => {
    setMounts(current =>
      current.map(item =>
        item.id === id ? { ...item, source: value, validation: null } : item,
      ),
    );
    setLocalError(null);
    scheduleValidate(id, value, activeConnection?.id ?? '');
  };

  const updateMountMode = (id: string, readOnly: boolean) => {
    setMounts(current =>
      current.map(item => (item.id === id ? { ...item, readOnly } : item)),
    );
  };

  const removeMount = (id: string) => {
    const timer = timers.current.get(id);
    if (timer) {
      window.clearTimeout(timer);
      timers.current.delete(id);
    }
    setMounts(current => current.filter(item => item.id !== id));
    setLocalError(null);
  };

  const confirmAllowRoot = async () => {
    if (!allowTarget || !activeConnection || allowing) return;
    setAllowing(true);
    setAllowError(null);
    try {
      const updated = await allowEnvironmentRoot(
        activeConnection.id,
        allowTarget.path,
        deviceId,
      );
      onConnectionUpdated?.(updated);
      const targetId = allowTarget.mountId;
      const targetPath = allowTarget.path;
      setAllowTarget(null);
      setMounts(current =>
        current.map(item =>
          item.id === targetId
            ? {
                ...item,
                checking: false,
                validation: {
                  status: 'exists',
                  canonicalPath: targetPath,
                  canAllowRoot: false,
                  detail: null,
                },
              }
            : item,
        ),
      );
    } catch (cause) {
      setAllowError(environmentError(cause, 'operationFailed'));
    } finally {
      setAllowing(false);
    }
  };

  const custom = size === 'custom';
  const cpuValid = !custom || cpu.trim() === '' || positive(cpu);
  const memoryValid =
    !custom ||
    memory.trim() === '' ||
    (positive(memory) && Number.isSafeInteger(Math.round(Number(memory) * GIB)));
  const limitsValid = cpuValid && memoryValid;

  const nonEmptyMounts = mounts.filter(item => item.source.trim().length > 0);
  const hasInvalidMount = nonEmptyMounts.some(
    item => item.checking || (item.validation !== null && item.validation.status !== 'exists'),
  );
  const isBusy = submitting;
  const dirty =
    name.trim().length > 0 ||
    size !== 'small' ||
    profile !== 'standard' ||
    allowTun ||
    relayCommand.trim().length > 0 ||
    friendName.trim().length > 0 ||
    nonEmptyMounts.length > 0 ||
    Object.values(signInDrafts).some(item => item.selected);

  const handleSubmit = async () => {
    if (isBusy || !activeConnection) return;
    if (!limitsValid) {
      setLocalError(t('environments.create.limitsInvalid'));
      return;
    }
    if (hasInvalidMount || relayInvalid || friendMissing) {
      return;
    }
    const extraMounts: ExtraMountSpec[] = nonEmptyMounts.map(item => ({
      source: item.validation?.canonicalPath ?? item.source.trim(),
      readOnly: item.readOnly,
    }));
    const signInPicks: SignInPickSpec[] = signInOptions
      .filter(option => option.id !== SSH && option.supported && option.available && signInDrafts[option.id]?.selected)
      .map(option => ({
        harness: option.id,
        readOnly: signInDrafts[option.id]?.readOnly ?? option.readOnlySufficient,
      }));
    const sshPick = sshSignInPick(signInOptions, signInDrafts[SSH]);
    if (sshPick) signInPicks.push(sshPick);
    const hasLimits = custom && (cpu.trim() !== '' || memory.trim() !== '');
    const payload: CreateStandaloneSandboxInput = {
      connectionId: activeConnection.id,
      ...(name.trim() ? { name: name.trim() } : {}),
      ...(custom ? {} : { size }),
      ...(hasLimits
        ? {
            limits: {
              ...(cpu.trim() ? { cpu: Number(cpu) } : {}),
              ...(memory.trim()
                ? { memoryBytes: Math.round(Number(memory) * GIB) }
                : {}),
            },
          }
        : {}),
      profile,
      allowTun: profile === 'standard' && allowTun,
      ...(hostMounts && extraMounts.length > 0 ? { extraMounts } : {}),
      ...(hostMounts && signInPicks.length > 0 ? { signInPicks } : {}),
      ...(relaySetup ?? {}),
      start: joinMode === 'friend' ? false : startNow,
    };
    const join: SandboxJoin = joinMode === 'friend' && friend.state === 'found'
      ? { mode: 'friend', account: friend.account }
      : joinMode === 'mine' ? { mode: 'mine' } : { mode: 'none' };
    setSubmitting(true);
    setLocalError(null);
    try {
      await onSubmit(payload, join);
    } catch (cause) {
      setLocalError(sandboxFriendErrorText(cause, environmentError(cause)));
    } finally {
      setSubmitting(false);
    }
  };

  const displayError = localError;
  // A preset never exceeds the connection's caps; custom fields start from small.
  const capped = (preset: SandboxPreset) => ({
    cpu: Math.min(PRESETS[preset].cpu, activeConnection?.cpuLimit ?? Infinity),
    memoryGib: Math.min(PRESETS[preset].memoryGib, activeConnection ? gibValue(activeConnection.memoryLimitBytes) : Infinity),
  });
  const defaultCpu = formatNumber(capped('small').cpu);
  const defaultMemory = formatNumber(capped('small').memoryGib);

  return (
    <EnvironmentWindow
      title={t('environments.sandbox.createTitle')}
      subtitle={t('environments.sandbox.createSubtitle')}
      dirty={dirty}
      busy={isBusy}
      onClose={onClose}
      footer={close => (
        <div className="env-form-actions">
          {displayError && <ErrorMark message={displayError} />}
          <button
            type="button"
            className="relay-button-secondary"
            onClick={close}
            disabled={isBusy}
          >
            {et('cancel')}
          </button>
          <button
            type="submit"
            form={formId}
            className="relay-button-primary"
            disabled={isBusy || !activeConnection || !limitsValid || hasInvalidMount || relayInvalid || friendMissing}
          >
            {isBusy
              ? t(joinMode === 'friend' ? 'environments.join.offering' : 'environments.create.creating')
              : t('environments.create.submit')}
          </button>
        </div>
      )}
    >
      <form
        id={formId}
        className="env-form env-simple-create"
        noValidate
        onSubmit={event => {
          event.preventDefault();
          void handleSubmit();
        }}
      >
        {connections.length > 1 && (
          <label className="env-simple-field">
            <span>{t('environments.sandbox.connectionLabel')}</span>
            <Select
              aria-label={et('connection')}
              value={activeConnection?.id ?? ''}
              disabled={isBusy}
              onValueChange={next => {
                setConnectionId(next);
                for (const item of mounts) {
                  if (item.source.trim()) scheduleValidate(item.id, item.source, next);
                }
              }}
              options={connections.map(c => ({ value: c.id, label: c.name }))}
            />
          </label>
        )}

        <label className="env-simple-field">
          <span>{t('environments.create.nameLabel')}</span>
          <input
            className="relay-input"
            type="text"
            maxLength={120}
            value={name}
            disabled={isBusy}
            placeholder={t('environments.sandbox.namePlaceholder')}
            onChange={event => {
              setName(event.target.value);
              setLocalError(null);
            }}
          />
        </label>

        <fieldset className="env-simple-section env-join" disabled={isBusy} data-testid="sandbox-join">
          <legend>{t('environments.join.label')}</legend>
          {accountJoin && (
            <div className="product-segmented is-compact env-join-modes" role="radiogroup" aria-label={t('environments.join.label')}>
              {(['mine', 'friend', 'none'] as const).map(mode => (
                <button
                  key={mode}
                  type="button"
                  role="radio"
                  className="product-segment"
                  aria-checked={joinMode === mode}
                  onClick={() => chooseJoin(mode)}
                >
                  {t(`environments.join.${mode}`)}
                </button>
              ))}
            </div>
          )}
          {joinMode === 'mine' && <p className="env-note">{t('environments.join.mineNote')}</p>}
          {joinMode === 'friend' && (
            <>
              <label className="env-simple-field">
                <span className="sr-only">{t('environments.join.friendLabel')}</span>
                <input
                  className="relay-input"
                  type="text"
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  maxLength={120}
                  value={friendName}
                  aria-label={t('environments.join.friendLabel')}
                  aria-invalid={friend.state === 'error' || undefined}
                  placeholder={t('environments.join.friendPlaceholder')}
                  onChange={event => { setFriendName(event.target.value); setLocalError(null); }}
                />
              </label>
              {friend.state === 'checking' ? (
                <p className="env-mount-status env-dim" role="status">{t('environments.join.friendChecking')}</p>
              ) : friend.state === 'found' ? (
                <p className="env-mount-status env-ok" role="status" data-testid="sandbox-friend-found">
                  <UserCheck size={13} aria-hidden="true" />
                  <span>{t('environments.join.friendFound', { value1: friend.account.username })}</span>
                </p>
              ) : friend.state === 'error' ? (
                <p className="env-mount-status is-invalid" role="status">{friend.message}</p>
              ) : null}
              <p className="env-note" data-testid="sandbox-friend-host">
                {t('environments.join.friendHost', {
                  value1: accountJoin?.hostName ?? '',
                  value2: friend.state === 'found' ? friend.account.username : t('environments.join.someone'),
                })}
              </p>
            </>
          )}
          {joinMode === 'none' && (
            <>
              <p className="env-note">{t('environments.join.noneNote')}</p>
              <button
                type="button"
                className="env-disclosure"
                aria-expanded={pasteOpen}
                onClick={() => { setPasteOpen(value => !value); setLocalError(null); }}
              >
                <ChevronRight size={13} aria-hidden="true" />
                {t('environments.join.pasteToggle')}
              </button>
              {pasteOpen && (
                <>
                  <p className="env-note">{t('environments.sandbox.relaySectionHint')}</p>
                  <label className="env-simple-field">
                    <span className="sr-only">{t('environments.sandbox.relayCommandLabel')}</span>
                    <textarea
                      className="relay-input env-relay-command"
                      rows={3}
                      spellCheck={false}
                      autoComplete="off"
                      value={relayCommand}
                      aria-invalid={relayInvalid || undefined}
                      placeholder={t('environments.sandbox.relayCommandPlaceholder')}
                      onChange={event => { setRelayCommand(event.target.value); setLocalError(null); }}
                    />
                  </label>
                  {relaySetup ? (
                    <p className="env-mount-status env-ok" role="status">
                      <Check size={13} aria-hidden="true" />
                      <span>{t(relaySetup.accountKey ? 'environments.sandbox.relayParsedBound' : 'environments.sandbox.relayParsed', { value1: new URL(relaySetup.relayServerUrl).host })}</span>
                    </p>
                  ) : relayInvalid ? (
                    <p className="env-mount-status is-invalid" role="status">{t('environments.sandbox.relayCommandInvalid')}</p>
                  ) : null}
                </>
              )}
            </>
          )}
        </fieldset>

        <fieldset className="env-simple-section" disabled={isBusy}>
          <legend>{t('environments.sandbox.sizeLabel')}</legend>
          <div className="env-mode-toggle env-size-toggle" role="group" aria-label={t('environments.sandbox.sizeLabel')}>
            {(['small', 'medium', 'large', 'custom'] as const).map(choice => (
              <button
                key={choice}
                type="button"
                className={`env-mode-btn${size === choice ? ' is-active' : ''}`}
                aria-pressed={size === choice}
                onClick={() => { setSize(choice); setLocalError(null); }}
              >
                {choice === 'custom' ? t('environments.sandbox.sizeCustom') : t(`sandboxes.preset.${choice}`)}
                {choice !== 'custom' && (
                  <small>{t('environments.sandbox.sizeLine', { cpu: formatNumber(capped(choice).cpu), memory: formatNumber(capped(choice).memoryGib) })}</small>
                )}
              </button>
            ))}
          </div>
          {custom && (
            <div className="env-simple-limits-grid">
              <label>
                <span>{t('environments.create.cpuLabel')}</span>
                <input
                  className="relay-input"
                  type="number"
                  min="0.1"
                  step="any"
                  value={cpu}
                  aria-invalid={!cpuValid || undefined}
                  placeholder={t('environments.create.defaultPlaceholder', { value1: defaultCpu })}
                  onChange={event => { setCpu(event.target.value); setLocalError(null); }}
                />
              </label>
              <label>
                <span>{t('environments.create.memoryLabel')}</span>
                <input
                  className="relay-input"
                  type="number"
                  min="0.0625"
                  step="any"
                  value={memory}
                  aria-invalid={!memoryValid || undefined}
                  placeholder={t('environments.create.defaultPlaceholder', { value1: defaultMemory })}
                  onChange={event => { setMemory(event.target.value); setLocalError(null); }}
                />
              </label>
            </div>
          )}
          <p className="env-note">{t('environments.sandbox.diskNote')}</p>
        </fieldset>

        <fieldset className="env-simple-section" disabled={isBusy}>
          <legend>{t('environments.sandbox.profileLabel')}</legend>
          <ul className="env-signin-list">
            {(['standard', 'locked'] as const).map(choice => (
              <li key={choice} className="env-signin-item">
                <label className="env-signin-check">
                  <input
                    type="radio"
                    name={`${formId}-profile`}
                    checked={profile === choice}
                    onChange={() => { setProfile(choice); if (choice === 'locked') setAllowTun(false); }}
                  />
                  <span className="env-signin-main">
                    <strong>{t(choice === 'standard' ? 'environments.sandbox.profileStandard' : 'environments.sandbox.profileLocked')}</strong>
                    <span className="env-note">{t(choice === 'standard' ? 'environments.sandbox.profileStandardHint' : 'environments.sandbox.profileLockedHint')}</span>
                  </span>
                </label>
              </li>
            ))}
          </ul>
          <label className={`env-signin-check env-tun-check${profile === 'locked' ? ' is-disabled' : ''}`}>
            <input
              type="checkbox"
              checked={profile === 'standard' && allowTun}
              disabled={profile === 'locked'}
              onChange={event => setAllowTun(event.target.checked)}
            />
            <span className="env-signin-main">
              <strong>{t('environments.sandbox.allowTunLabel')}</strong>
              <span className="env-note">{t('environments.sandbox.allowTunHint')}</span>
            </span>
          </label>
        </fieldset>

        {!hostMounts && <p className="env-note">{t('environments.sandbox.remoteMountsDisabled')}</p>}
        {hostMounts && <fieldset className="env-simple-section" disabled={isBusy}>
          <legend>{t('environments.create.mountsLabel')}</legend>
          <p className="env-note">{t('environments.sandbox.mountsHint')}</p>
          {joinMode === 'friend' && <FriendMountWarning />}
          {mounts.length > 0 && (
            <ul className="env-mount-list">
              {mounts.map(item => (
                <li key={item.id} className="env-mount-item" data-testid="extra-mount-row">
                  <div className="env-mount-controls">
                    <input
                      className="relay-input env-mount-input"
                      type="text"
                      spellCheck={false}
                      value={item.source}
                      aria-label={t('environments.create.mountsLabel')}
                      placeholder={t('environments.create.directoryPlaceholder')}
                      aria-invalid={
                        item.validation !== null && item.validation.status !== 'exists'
                          ? true
                          : undefined
                      }
                      onChange={event => updateMountPath(item.id, event.target.value)}
                    />
                    <div
                      className="env-mode-toggle"
                      role="group"
                      aria-label={t('environments.create.mountModeLabel', {
                        value1: item.source || t('environments.create.mountsLabel'),
                      })}
                    >
                      <button
                        type="button"
                        className={`env-mode-btn${item.readOnly ? ' is-active' : ''}`}
                        aria-pressed={item.readOnly}
                        onClick={() => updateMountMode(item.id, true)}
                      >
                        {t('environments.create.mountReadOnly')}
                      </button>
                      <button
                        type="button"
                        className={`env-mode-btn${!item.readOnly ? ' is-active' : ''}`}
                        aria-pressed={!item.readOnly}
                        onClick={() => updateMountMode(item.id, false)}
                      >
                        {t('environments.create.mountReadWrite')}
                      </button>
                    </div>
                    <button
                      type="button"
                      className="env-icon-button"
                      aria-label={t('environments.create.removeDirectory')}
                      title={t('environments.create.removeDirectory')}
                      onClick={() => removeMount(item.id)}
                    >
                      <Trash2 aria-hidden="true" />
                    </button>
                  </div>
                  <MountValidationFeedback
                    checking={item.checking}
                    validation={item.validation}
                    onAllowRoot={
                      item.validation?.status === 'outsideAllowedRoots' &&
                      item.validation.canAllowRoot &&
                      item.validation.canonicalPath &&
                      activeConnection
                        ? () => {
                            setAllowError(null);
                            setAllowTarget({
                              mountId: item.id,
                              path: item.validation!.canonicalPath!,
                            });
                          }
                        : undefined
                    }
                  />
                </li>
              ))}
            </ul>
          )}
          <button
            type="button"
            className="env-button env-add-dir-btn"
            disabled={isBusy}
            onClick={addMountRow}
          >
            <FolderPlus aria-hidden="true" />
            {t('environments.create.addDirectory')}
          </button>
        </fieldset>}

        {hostMounts && <fieldset className="env-simple-section" disabled={isBusy}>
          <legend>
            <KeyRound size={13} aria-hidden="true" />
            {t('environments.create.signInLabel')}
          </legend>
          <p className="env-note">{t('environments.create.signInHint')}</p>
          {joinMode === 'friend' && <FriendMountWarning />}
          {signInLoading ? (
            <p className="env-empty">{et('loading')}</p>
          ) : signInOptions.length === 0 ? (
            <p className="env-empty">{t('environments.create.signInEmpty')}</p>
          ) : (
            <ul className="env-signin-list" data-testid="sign-in-options">
              {signInOptions.filter(option => option.id !== SSH).map(option => {
                const draft = signInDrafts[option.id] ?? {
                  selected: false,
                  readOnly: option.readOnlySufficient,
                };
                const selectable = option.supported && option.available;
                const canToggleMode =
                  selectable &&
                  option.readOnlyOptionAvailable &&
                  !!option.sourcePath &&
                  !!option.readOnlySourcePath;
                const activePath =
                  draft.readOnly && option.readOnlySourcePath
                    ? option.readOnlySourcePath
                    : option.sourcePath;
                return (
                  <li
                    key={option.id}
                    className={`env-signin-item${!selectable ? ' is-disabled' : ''}`}
                    data-harness={option.id}
                  >
                    <label className="env-signin-check">
                      <input
                        type="checkbox"
                        checked={draft.selected}
                        disabled={!selectable || isBusy}
                        onChange={event => {
                          const checked = event.target.checked;
                          setSignInDrafts(current => ({
                            ...current,
                            [option.id]: { ...draft, selected: checked },
                          }));
                        }}
                      />
                      <span className="env-signin-main">
                        <span className="env-signin-title-row">
                          <strong>{option.name}</strong>
                          {selectable && (
                            <Tag tone={draft.readOnly ? 'neutral' : 'warning'}>
                              {t(
                                draft.readOnly
                                  ? 'environments.create.signInReadOnlyTag'
                                  : 'environments.create.signInReadWriteTag',
                              )}
                            </Tag>
                          )}
                          {!option.inDefaultImage && option.supported && (
                            <Tag tone="neutral">
                              {t('environments.create.signInNotInImage')}
                            </Tag>
                          )}
                        </span>
                        {!option.supported ? (
                          <span className="env-note">
                            {t(
                              option.noteKey === 'antigravityKeyring'
                                ? 'environments.create.signInAntigravityKeyring'
                                : 'environments.create.signInKeyring',
                            )}
                          </span>
                        ) : !option.available ? (
                          <span className="env-note">
                            {t('environments.create.signInNotSignedIn')}
                          </span>
                        ) : (
                          <>
                            {activePath && (
                              <code className="env-signin-path">{activePath}</code>
                            )}
                            <span className="env-note">
                              {t(
                                option.readOnlySufficient
                                  ? 'environments.create.signInDefaultRo'
                                  : 'environments.create.signInDefaultRw',
                              )}
                            </span>
                          </>
                        )}
                      </span>
                    </label>
                    {canToggleMode && draft.selected && (
                      <div
                        className="env-mode-toggle"
                        role="group"
                        aria-label={t('environments.create.mountModeLabel', {
                          value1: option.name,
                        })}
                      >
                        <button
                          type="button"
                          className={`env-mode-btn${draft.readOnly ? ' is-active' : ''}`}
                          aria-pressed={draft.readOnly}
                          onClick={() =>
                            setSignInDrafts(current => ({
                              ...current,
                              [option.id]: { ...draft, readOnly: true },
                            }))
                          }
                        >
                          {t('environments.create.mountReadOnly')}
                        </button>
                        <button
                          type="button"
                          className={`env-mode-btn${!draft.readOnly ? ' is-active' : ''}`}
                          aria-pressed={!draft.readOnly}
                          onClick={() =>
                            setSignInDrafts(current => ({
                              ...current,
                              [option.id]: { ...draft, readOnly: false },
                            }))
                          }
                        >
                          {t('environments.create.mountReadWrite')}
                        </button>
                      </div>
                    )}
                  </li>
                );
              })}
              {signInOptions.some(option => option.id === SSH) && (
                <SshSignInRow
                  options={signInOptions.filter(option => option.id === SSH)}
                  draft={signInDrafts[SSH] ?? { selected: false, readOnly: true }}
                  busy={isBusy}
                  onChange={draft => setSignInDrafts(current => ({ ...current, [SSH]: draft }))}
                />
              )}
            </ul>
          )}
        </fieldset>}

        {joinMode === 'friend' ? (
          <p className="env-note">{t('environments.join.startsOnAccept')}</p>
        ) : (
          <label className="env-signin-check">
            <input type="checkbox" checked={startNow} disabled={isBusy} onChange={event => setStartNow(event.target.checked)} />
            <span className="env-signin-main"><strong>{t('environments.sandbox.startImmediately')}</strong></span>
          </label>
        )}
      </form>
      <EnvironmentConfirmation
        open={allowTarget !== null}
        title={t('environments.create.allowRootTitle')}
        description={t('environments.create.allowRootBody', {
          value1: allowTarget?.path ?? '',
        })}
        confirmLabel={t('environments.create.allowRootConfirm')}
        tone="primary"
        busy={allowing}
        busyLabel={et('working')}
        error={allowError}
        onCancel={() => {
          if (!allowing) {
            setAllowTarget(null);
            setAllowError(null);
          }
        }}
        onConfirm={() => void confirmAllowRoot()}
      />
    </EnvironmentWindow>
  );
}

/** Host sign-ins and directories in a friend's sandbox are readable by their agents. */
function FriendMountWarning() {
  const { t } = useI18n();
  return (
    <p className="env-join-warning" role="note" data-testid="sandbox-friend-mounts">
      <TriangleAlert size={14} aria-hidden="true" />
      <span>{t('environments.join.friendMounts')}</span>
    </p>
  );
}

function MountValidationFeedback({
  checking,
  validation,
  onAllowRoot,
}: {
  checking: boolean;
  validation: ValidateEnvironmentPathResponse | null;
  onAllowRoot?: (() => void) | undefined;
}) {
  const { t } = useI18n();
  if (checking) {
    return (
      <p className="env-mount-status env-dim" role="status">
        {t('environments.create.pathChecking')}
      </p>
    );
  }
  if (!validation) return null;
  if (validation.status === 'exists') {
    return (
      <p className="env-mount-status env-ok" role="status">
        <Check size={13} aria-hidden="true" />
        <span>{t('environments.create.pathExists')}</span>
      </p>
    );
  }
  const message =
    validation.status === 'notFound'
      ? t('environments.create.pathNotFound')
      : validation.status === 'notDirectory'
        ? t('environments.create.pathNotDirectory')
        : validation.status === 'forbidden'
          ? t('environments.create.pathForbidden')
          : validation.status === 'outsideAllowedRoots'
            ? t('environments.create.pathOutsideRoots')
            : t('environments.create.pathInvalid');
  return (
    <div className="env-mount-status is-invalid" role="status">
      <span>{message}</span>
      {onAllowRoot && (
        <button
          type="button"
          className="env-button is-small"
          onClick={onAllowRoot}
        >
          <Plus aria-hidden="true" />
          {t('environments.create.allowRootAction')}
        </button>
      )}
    </div>
  );
}
