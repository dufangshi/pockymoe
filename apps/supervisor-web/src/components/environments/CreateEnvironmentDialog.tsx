import { useEffect, useId, useRef, useState } from 'react';
import { Check, FolderPlus, KeyRound, Plus, Trash2 } from 'lucide-react';
import { ErrorMark, PathChip, Select } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import {
  allowEnvironmentRoot,
  fetchSignInOptions,
  validateEnvironmentPath,
  type CreateEnvironmentInput,
  type EnvironmentConnectionDto,
  type ExtraMountSpec,
  type HarnessSignInOptionDto,
  type SignInPickSpec,
  type ValidateEnvironmentPathResponse,
} from '../../lib/environmentApi';
import { environmentText as et } from '../../lib/environmentI18n';
import { EnvironmentConfirmation } from './EnvironmentConfirmation';
import { EnvironmentWindow } from './EnvironmentWindow';
import { GIB, environmentError, gibValue, positive } from './model';
import { Tag } from './ui';

export interface WorkspaceChoice {
  id: string;
  label: string;
  absPath: string;
}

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

/** Three-field environment creation window shared by Settings and the thread dock.
 *  Every field is optional: clicking Create immediately works with defaults. */
export function CreateEnvironmentDialog({
  connections,
  workspaces = [],
  defaultWorkspaceId,
  defaultWorkspacePath,
  threadId,
  deviceId,
  submitLabel,
  busy = false,
  error: externalError,
  onClose,
  onConnectionUpdated,
  onSubmit,
}: {
  connections: EnvironmentConnectionDto[];
  workspaces?: WorkspaceChoice[];
  defaultWorkspaceId?: string | undefined;
  defaultWorkspacePath?: string | undefined;
  threadId?: string | undefined;
  deviceId?: string | null | undefined;
  submitLabel?: string | undefined;
  busy?: boolean | undefined;
  error?: string | null | undefined;
  onClose(): void;
  onConnectionUpdated?(connection: EnvironmentConnectionDto): void;
  onSubmit(input: CreateEnvironmentInput): Promise<void> | void;
}) {
  const { t } = useI18n();
  const formId = useId();
  const [connectionId, setConnectionId] = useState(connections[0]?.id ?? '');
  const [workspaceId, setWorkspaceId] = useState(
    defaultWorkspaceId ?? workspaces[0]?.id ?? '',
  );
  const [name, setName] = useState('');
  const [cpu, setCpu] = useState('');
  const [memory, setMemory] = useState('');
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
  const activeWorkspace =
    workspaces.find(w => w.id === workspaceId) ?? workspaces[0] ?? null;
  const shownWorkspacePath = defaultWorkspacePath ?? activeWorkspace?.absPath ?? '';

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

  const cpuValid = cpu.trim() === '' || positive(cpu);
  const memoryValid =
    memory.trim() === '' ||
    (positive(memory) && Number.isSafeInteger(Math.round(Number(memory) * GIB)));
  const limitsValid = cpuValid && memoryValid;

  const nonEmptyMounts = mounts.filter(item => item.source.trim().length > 0);
  const hasInvalidMount = nonEmptyMounts.some(
    item => item.checking || (item.validation !== null && item.validation.status !== 'exists'),
  );
  const isBusy = busy || submitting;
  const dirty =
    name.trim().length > 0 ||
    cpu.trim().length > 0 ||
    memory.trim().length > 0 ||
    nonEmptyMounts.length > 0 ||
    Object.values(signInDrafts).some(item => item.selected);

  const handleSubmit = async () => {
    if (isBusy || !activeConnection) return;
    if (!limitsValid) {
      setLocalError(t('environments.create.limitsInvalid'));
      return;
    }
    if (hasInvalidMount) {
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
    const hasLimits = cpu.trim() !== '' || memory.trim() !== '';
    const payload: CreateEnvironmentInput = {
      connectionId: activeConnection.id,
      ...(threadId ? { threadId } : {}),
      ...(!threadId && activeWorkspace ? { workspaceId: activeWorkspace.id } : {}),
      ...(name.trim() ? { name: name.trim() } : {}),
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
      ...(extraMounts.length > 0 ? { extraMounts } : {}),
      ...(signInPicks.length > 0 ? { signInPicks } : {}),
    };
    setSubmitting(true);
    setLocalError(null);
    try {
      await onSubmit(payload);
    } catch (cause) {
      setLocalError(environmentError(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const displayError = externalError || localError;
  const defaultCpu = activeConnection ? formatNumber(activeConnection.cpuLimit) : '2';
  const defaultMemory = activeConnection
    ? formatNumber(gibValue(activeConnection.memoryLimitBytes))
    : '2';

  return (
    <EnvironmentWindow
      title={t('environments.create.title')}
      subtitle={t('environments.create.subtitle')}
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
            disabled={isBusy || !activeConnection || !limitsValid || hasInvalidMount}
          >
            {isBusy
              ? t('environments.create.creating')
              : submitLabel ?? t('environments.create.submit')}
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
            <span>{et('connection')}</span>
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
            placeholder={t('environments.create.namePlaceholder')}
            onChange={event => {
              setName(event.target.value);
              setLocalError(null);
            }}
          />
        </label>

        <fieldset className="env-simple-section" disabled={isBusy}>
          <legend>{t('environments.create.limitsLabel')}</legend>
          <div className="env-simple-limits-grid">
            <label>
              <span>{t('environments.create.cpuLabel')}</span>
              <input
                className="relay-input"
                type="number"
                min="0.01"
                step="any"
                value={cpu}
                aria-invalid={!cpuValid || undefined}
                placeholder={t('environments.create.defaultPlaceholder', {
                  value1: defaultCpu,
                })}
                onChange={event => {
                  setCpu(event.target.value);
                  setLocalError(null);
                }}
              />
            </label>
            <label>
              <span>{t('environments.create.memoryLabel')}</span>
              <input
                className="relay-input"
                type="number"
                min="0.01"
                step="any"
                value={memory}
                aria-invalid={!memoryValid || undefined}
                placeholder={t('environments.create.defaultPlaceholder', {
                  value1: defaultMemory,
                })}
                onChange={event => {
                  setMemory(event.target.value);
                  setLocalError(null);
                }}
              />
            </label>
          </div>
          <div className="env-simple-disk-row">
            <span className="env-simple-disk-label">{t('environments.create.diskLabel')}</span>
            <span className="env-simple-disk-value">
              {t('environments.create.diskUnlimited')}
            </span>
          </div>
          <p className="env-note">{t('environments.create.diskNote')}</p>
        </fieldset>

        <fieldset className="env-simple-section" disabled={isBusy}>
          <legend>{t('environments.create.mountsLabel')}</legend>
          {!threadId && workspaces.length > 1 && (
            <label className="env-simple-field">
              <span>{t('environments.create.workspaceLabel')}</span>
              <Select
                aria-label={t('environments.create.workspaceLabel')}
                value={activeWorkspace?.id ?? ''}
                disabled={isBusy}
                onValueChange={setWorkspaceId}
                options={workspaces.map(w => ({ value: w.id, label: w.label }))}
              />
            </label>
          )}
          {shownWorkspacePath && (
            <div className="env-mount-default-row">
              <PathChip path={shownWorkspacePath} label={et('copyAbsolutePath')} />
              <Tag tone="neutral">{t('environments.create.workspaceMountNote')}</Tag>
            </div>
          )}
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
        </fieldset>

        <fieldset className="env-simple-section" disabled={isBusy}>
          <legend>
            <KeyRound size={13} aria-hidden="true" />
            {t('environments.create.signInLabel')}
          </legend>
          <p className="env-note">{t('environments.create.signInHint')}</p>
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
        </fieldset>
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
