import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ErrorMark } from '@pockymoe/thread-ui';
import { FormEvent, useEffect, useRef, useState } from 'react';
import { FolderOpen, FolderPlus, GitBranch, Loader2 } from 'lucide-react';

export type WorkspaceFormMode = 'folder' | 'path' | 'git';

export type WorkspaceFormInput =
  | { mode: 'folder' | 'path'; absPath: string; label?: string }
  | { mode: 'git'; gitUrl: string; label?: string };

const folderNamePattern = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

function isGitInput(value: string) {
  const trimmed = value.trim();
  return (
    /^https?:\/\/.+/i.test(trimmed) ||
    /^ssh:\/\/.+/i.test(trimmed) ||
    /^git@[^:]+:.+/.test(trimmed)
  );
}

function isAbsolutePath(value: string) {
  const trimmed = value.trim();
  return (
    trimmed.startsWith('/') ||
    /^[A-Za-z]:[\\/]/.test(trimmed) ||
    /^\\\\[^\\]+\\[^\\]+/.test(trimmed)
  );
}

function inferInitialMode(value: string): WorkspaceFormMode {
  if (isGitInput(value)) {
    return 'git';
  }
  return isAbsolutePath(value) ? 'path' : 'folder';
}

function inferWorkspaceLabel(value: string) {
  const trimmed = value.trim();
  const normalized = trimmed.replace(/[\\/]+$/, '');
  if (!normalized) {
    return '';
  }

  const withoutQuery = normalized.split(/[?#]/)[0] ?? normalized;
  const rawName = withoutQuery.split(/[\\/:]/).filter(Boolean).at(-1) ?? '';
  return rawName.endsWith('.git') ? rawName.slice(0, -4) : rawName;
}

const modeOptions = [
  { value: 'folder' as const, get label() { return translate("files.newFolder"); }, Icon: FolderPlus },
  { value: 'path' as const, get label() { return translate("files.existingPath"); }, Icon: FolderOpen },
  { value: 'git' as const, get label() { return translate("files.gitRepository"); }, Icon: GitBranch },
];

const modeFields: Record<
  WorkspaceFormMode,
  { label: string; placeholder: string; hint: string; submitLabel: string; busyLabel: string }
> = {
  folder: {
    get label() { return translate("files.folderName"); },
    placeholder: 'my-project',
    get hint() { return translate("files.createsANewDirectoryUnderTheConfigured"); },
    get submitLabel() { return translate("files.createFolder"); },
    get busyLabel() { return translate("files.creating"); },
  },
  path: {
    get label() { return translate("files.absolutePath"); },
    placeholder: '/Users/name/project',
    get hint() { return translate("files.registersADirectoryThatIsAlreadyAvailable"); },
    get submitLabel() { return translate("files.addWorkspace"); },
    get busyLabel() { return translate("files.adding"); },
  },
  git: {
    get label() { return translate("files.repositoryURL"); },
    placeholder: 'https://github.com/owner/repo.git',
    get hint() { return translate("files.clonesTheRepositoryIntoTheConfiguredDevelopment"); },
    get submitLabel() { return translate("files.cloneRepository"); },
    get busyLabel() { return translate("files.cloning"); },
  },
};

interface WorkspaceFormProps {
  initialPath?: string;
  initialLabel?: string;
  initialMode?: WorkspaceFormMode;
  newFolderRoot?: string | null;
  submitLabel?: string;
  error?: string | null;
  busy?: boolean;
  onCancel?: () => void;
  onInputChange?: () => void;
  onSubmit: (input: WorkspaceFormInput) => Promise<void> | void;
}

export function WorkspaceForm({
  initialPath = '',
  initialLabel = '',
  initialMode,
  newFolderRoot,
  submitLabel,
  error,
  busy = false,
  onCancel,
  onInputChange,
  onSubmit,
}: WorkspaceFormProps) {
  useI18n();
  const resolvedInitialMode = initialMode ?? inferInitialMode(initialPath);
  const initialAutoLabel = inferWorkspaceLabel(initialPath);
  const [mode, setMode] = useState<WorkspaceFormMode>(resolvedInitialMode);
  const [targets, setTargets] = useState<Record<WorkspaceFormMode, string>>({
    folder: resolvedInitialMode === 'folder' ? initialPath : '',
    path: resolvedInitialMode === 'path' ? initialPath : '',
    git: resolvedInitialMode === 'git' ? initialPath : '',
  });
  const [label, setLabel] = useState(initialLabel || initialAutoLabel);
  const [localError, setLocalError] = useState<string | null>(null);
  const previousAutoLabelRef = useRef(initialAutoLabel);
  const targetInputRef = useRef<HTMLInputElement | null>(null);
  const activeTarget = targets[mode];
  const field = modeFields[mode];

  useEffect(() => {
    const nextAutoLabel = inferWorkspaceLabel(activeTarget);
    // Read before it moves on: the updater may run after this effect returns.
    const previousAutoLabel = previousAutoLabelRef.current;
    previousAutoLabelRef.current = nextAutoLabel;
    setLabel((current) => (!current.trim() || current === previousAutoLabel ? nextAutoLabel : current));
  }, [activeTarget]);

  useEffect(() => {
    if (!error) {
      return;
    }

    const focusFrame = window.requestAnimationFrame(() => targetInputRef.current?.focus());
    return () => window.cancelAnimationFrame(focusFrame);
  }, [error]);

  function clearErrors() {
    setLocalError(null);
    onInputChange?.();
  }

  function changeMode(nextMode: WorkspaceFormMode) {
    setMode(nextMode);
    clearErrors();
  }

  function validateTarget(rawTarget: string) {
    if (!rawTarget) {
      return translate("files.isRequired", { value1: field.label });
    }
    if (mode === 'folder' && !folderNamePattern.test(rawTarget)) {
      return translate("files.use1128LettersNumbersPeriodsUnderscores");
    }
    if (mode === 'path' && !isAbsolutePath(rawTarget)) {
      return translate("files.enterAnAbsolutePathSuchAsUsers");
    }
    if (mode === 'git' && !isGitInput(rawTarget)) {
      return translate("files.enterAnHTTPSOrSSHGitRepository");
    }
    return null;
  }

  // A value typed and left is checked then, not on every key (§12); a fix clears it at once.
  function checkTarget() {
    const rawTarget = activeTarget.trim();
    if (rawTarget) setLocalError(validateTarget(rawTarget));
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();

    const rawTarget = activeTarget.trim();
    const validationError = validateTarget(rawTarget);
    if (validationError) {
      setLocalError(validationError);
      targetInputRef.current?.focus();
      return;
    }

    setLocalError(null);
    const normalizedLabel = label.trim();
    const optionalLabel = normalizedLabel ? { label: normalizedLabel } : {};
    const payload: WorkspaceFormInput =
      mode === 'git'
        ? { mode, gitUrl: rawTarget, ...optionalLabel }
        : { mode, absPath: rawTarget, ...optionalLabel };
    await onSubmit(payload);
  }

  const hintText =
    mode === 'folder' && newFolderRoot
      ? translate('workbench.createsFolderUnder', { value1: newFolderRoot })
      : field.hint;
  const controlClass = 'host-form-control mt-1.5 h-10 w-full rounded-lg border px-3 text-sm outline-none transition disabled:cursor-not-allowed disabled:opacity-60';

  // The body of the one workspace window (components/create/CreateWindows.tsx):
  // it scrolls between the title and the actions, which stay at the bottom (§4).
  return (
    <form onSubmit={handleSubmit} className="workspace-form space-y-3 text-sm" noValidate>
      <div>
        <span id="workspace-source-label" className="host-form-label text-xs font-medium">{translate("files.workspaceSource")}</span>
        <div
          role="radiogroup"
          aria-label={translate("files.workspaceSource")}
          className="product-segmented workspace-source mt-1.5 !grid w-full grid-cols-3"
        >
          {modeOptions.map(({ value, label: optionLabel, Icon }) => (
            <label key={value} className="product-segment relative flex min-w-0 items-center justify-center gap-1.5 px-1.5 text-center leading-4">
              <input
                type="radio"
                className="sr-only"
                name="workspace-source"
                value={value}
                checked={mode === value}
                disabled={busy}
                onChange={() => changeMode(value)}
              />
              <Icon aria-hidden="true" className="hidden h-4 w-4 shrink-0 sm:block" />
              <span className="min-w-0">{optionLabel}</span>
            </label>
          ))}
        </div>
      </div>

      <div>
        <label htmlFor="workspace-target" className="host-form-label text-xs font-medium">
          {field.label}
        </label>
        <input
          ref={targetInputRef}
          id="workspace-target"
          name={mode === 'git' ? 'gitUrl' : mode === 'folder' ? 'folderName' : 'absPath'}
          value={activeTarget}
          onChange={(event) => {
            setTargets((current) => ({ ...current, [mode]: event.target.value }));
            clearErrors();
          }}
          onBlur={checkTarget}
          placeholder={field.placeholder}
          autoFocus
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          disabled={busy}
          aria-invalid={localError ? true : undefined}
          aria-describedby={localError ? 'workspace-target-error' : `workspace-target-hint${error ? ' workspace-target-error' : ''}`}
          aria-errormessage={localError ? 'workspace-target-error' : undefined}
          className={`${controlClass} font-mono`}
        />
        {/* A validation hint of the field stays a short line; a failed save is a mark after the button. */}
        {localError ? (
          <p id="workspace-target-error" role="alert" className="mt-1.5 text-xs leading-5 text-[var(--status-danger-fg)]">
            {localError}
          </p>
        ) : (
          <p id="workspace-target-hint" className="host-muted mt-1.5 break-words text-xs leading-5">
            {hintText}
          </p>
        )}
      </div>

      <div>
        <label htmlFor="workspace-label" className="host-form-label text-xs font-medium">
          {translate("files.displayLabel")} <span className="host-muted font-normal">{translate("files.optional")}</span>
        </label>
        <input
          id="workspace-label"
          name="label"
          value={label}
          onChange={(event) => {
            setLabel(event.target.value);
            clearErrors();
          }}
          placeholder={translate("files.usesTheFolderOrRepositoryName")}
          disabled={busy}
          className={controlClass}
        />
      </div>

      {/* Cloning can take minutes: say so while it runs. */}
      {busy && mode === 'git' ? (
        <p role="status" className="workspace-form-progress host-muted flex items-center gap-2 text-xs leading-5">
          <Loader2 size={14} aria-hidden="true" className="request-spin shrink-0" />
          {translate("files.cloningStatus")}
        </p>
      ) : null}

      <div className="form-dialog-actions">
        {onCancel ? (
          <button
            type="button"
            onClick={onCancel}
            disabled={busy}
            data-dialog-cancel
            className="host-secondary-button min-h-11 rounded-md border px-4 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-60"
          >
            {translate("files.cancel")}</button>
        ) : null}
        <button
          type="submit"
          disabled={busy || !activeTarget.trim()}
          className="ui-action-primary min-h-11 rounded-md px-4 text-sm font-semibold transition disabled:cursor-not-allowed"
        >
          {busy ? field.busyLabel : submitLabel ?? field.submitLabel}
        </button>
        {!localError && error ? (
          <span className="contents" id="workspace-target-error"><ErrorMark message={error} /></span>
        ) : null}
      </div>
    </form>
  );
}
