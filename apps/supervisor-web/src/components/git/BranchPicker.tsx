import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown, GitBranch, GitBranchPlus, Lock, Plus, Search } from 'lucide-react';
import { ErrorMark, MiddleName, Select, useMenuKeyboard } from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchGitBranches, type GitBranchEntry, type GitBranches } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { FormDialog } from '../FormDialog';
import { branchRowBadge, detectDefaultBranch } from './gitModel';
import { filterSelectableBranches } from './gitActionsModel';
import './git-actions.css';

const MARGIN = 8;
const COMBOBOX_ITEM_SELECTOR = '[role="combobox"], [role="option"]:not([aria-disabled="true"]), [data-branch-new]:not([disabled])';

export interface BranchPickerProps {
  threadId: string;
  workingCopyId: string;
  deviceId?: string | null | undefined;
  branch: string | null;
  head?: string | null | undefined;
  dirtyCount?: number | undefined;
  canWrite: boolean;
  busy: boolean;
  /** Controlled open counter so "New branch…" / "Create a branch here" opens the New Branch dialog. */
  openRequest?: number;
  onCheckout: (branchName: string, remote: boolean, options?: { stashFirst?: boolean }) => Promise<void>;
  onCreateBranch: (name: string, base?: string) => Promise<void>;
  onOpenThread?: ((threadId: string) => void) | undefined;
  onSelectWorkingCopy?: ((workingCopyId: string) => void) | undefined;
}

export function BranchPicker({
  threadId,
  workingCopyId,
  deviceId,
  branch,
  head,
  dirtyCount = 0,
  canWrite,
  busy,
  openRequest = 0,
  onCheckout,
  onCreateBranch,
  onOpenThread,
  onSelectWorkingCopy,
}: BranchPickerProps) {
  useI18n();
  const listboxId = useId();
  const optionPrefix = useId();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const newBranchInputRef = useRef<HTMLInputElement>(null);

  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState<{ left: number; top: number; width: number } | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [data, setData] = useState<GitBranches | null>(null);
  const [query, setQuery] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);

  // Dirty-tree branch switch confirmation modal (G1-16).
  const [dirtySwitchTarget, setDirtySwitchTarget] = useState<{ name: string; remote: boolean } | null>(null);

  // Dedicated "New branch…" dialog with base-branch selector (G1-27, G1-11).
  const [newBranchOpen, setNewBranchOpen] = useState(false);
  const [newBranchName, setNewBranchName] = useState('');
  const [newBranchBase, setNewBranchBase] = useState('');

  const currentLabel = branch ?? gt('detachedHead');

  const loadBranches = useCallback(() => {
    setLoading(true);
    setError(null);
    void fetchGitBranches(threadId, workingCopyId, deviceId)
      .then(result => { setData(result); })
      .catch(caught => { setError(caught instanceof Error ? caught.message : String(caught)); })
      .finally(() => setLoading(false));
  }, [threadId, workingCopyId, deviceId]);

  const place = useCallback(() => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return null;
    const vw = window.visualViewport?.width ?? window.innerWidth;
    const vh = window.visualViewport?.height ?? window.innerHeight;
    const width = Math.min(340, Math.max(260, vw - MARGIN * 2));
    const estimatedHeight = popupRef.current?.getBoundingClientRect().height ?? 320;
    const left = Math.max(MARGIN, Math.min(box.left, vw - width - MARGIN));
    let top = box.bottom + 4;
    if (top + estimatedHeight > vh - MARGIN && box.top - 4 - estimatedHeight >= MARGIN) {
      top = box.top - 4 - estimatedHeight;
    }
    return { left, top: Math.max(MARGIN, top), width };
  }, []);

  const openPicker = useCallback(() => {
    if (!canWrite) return;
    setQuery('');
    setActiveIndex(0);
    setOpen(true);
    setPosition(place());
    loadBranches();
  }, [canWrite, loadBranches, place]);

  const closePicker = useCallback((restoreFocus = false) => {
    setOpen(false);
    setPosition(null);
    if (restoreFocus) triggerRef.current?.focus();
  }, []);

  const openNewBranchDialog = useCallback((initialName = '') => {
    setOpen(false);
    setPosition(null);
    setNewBranchName(initialName);
    setNewBranchBase('');
    setNewBranchOpen(true);
    if (!data) loadBranches();
  }, [data, loadBranches]);

  // External trigger ("New branch…" from the split action menu or "Create a branch here" on detached HEAD).
  const lastRequest = useRef(openRequest);
  useEffect(() => {
    if (openRequest > lastRequest.current) {
      lastRequest.current = openRequest;
      openNewBranchDialog('');
    }
  }, [openRequest, openNewBranchDialog]);

  useEffect(() => {
    setData(null);
    setOpen(false);
    setDirtySwitchTarget(null);
    setNewBranchOpen(false);
  }, [workingCopyId, branch]);

  useMenuKeyboard(popupRef, open && position !== null, closePicker, COMBOBOX_ITEM_SELECTOR);

  useLayoutEffect(() => {
    if (!open) return;
    setPosition(place());
  }, [open, data, place]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!popupRef.current?.contains(target) && !triggerRef.current?.contains(target)) {
        closePicker(false);
      }
    };
    const onReposition = () => setPosition(place());
    document.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('resize', onReposition);
    window.addEventListener('scroll', onReposition, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('resize', onReposition);
      window.removeEventListener('scroll', onReposition, true);
    };
  }, [open, closePicker, place]);

  useEffect(() => {
    if (!newBranchOpen) return;
    queueMicrotask(() => newBranchInputRef.current?.focus());
  }, [newBranchOpen]);

  const branches = useMemo(() => filterSelectableBranches(data?.branches ?? []), [data?.branches]);
  const currentBranch = data?.current ?? branch;
  const defaultBranch = useMemo(() => detectDefaultBranch(branches), [branches]);
  const trimmed = query.trim();

  const filtered = useMemo(() => {
    const needle = trimmed.toLocaleLowerCase();
    const sorted = [...branches].sort((a, b) => {
      const aCur = Number(!a.remote && a.name === currentBranch);
      const bCur = Number(!b.remote && b.name === currentBranch);
      if (aCur !== bCur) return bCur - aCur;
      // Keep switchable local branches ahead of branches checked out in another worktree.
      const aLocked = Number(!a.remote && Boolean(a.checkedOutIn));
      const bLocked = Number(!b.remote && Boolean(b.checkedOutIn));
      if (a.remote !== b.remote) return Number(a.remote) - Number(b.remote);
      if (aLocked !== bLocked) return aLocked - bLocked;
      return a.name.localeCompare(b.name);
    });
    if (!needle) return sorted;
    return sorted.filter(item => item.name.toLocaleLowerCase().includes(needle));
  }, [branches, currentBranch, trimmed]);

  const exactExists = Boolean(
    trimmed && branches.some(item => !item.remote && item.name.toLocaleLowerCase() === trimmed.toLocaleLowerCase()),
  );
  const canCreateInline = Boolean(trimmed && !exactExists && !/\s/.test(trimmed) && !trimmed.startsWith('-'));

  // Selectable option indices for combobox aria-activedescendant & Enter activation.
  const firstSelectableIndex = useMemo(() => {
    const idx = filtered.findIndex(item => !item.checkedOutIn);
    if (idx >= 0) return idx;
    return canCreateInline ? filtered.length : -1;
  }, [filtered, canCreateInline]);

  useEffect(() => {
    setActiveIndex(firstSelectableIndex >= 0 ? firstSelectableIndex : 0);
  }, [trimmed, open, firstSelectableIndex]);

  const requestCheckout = (item: GitBranchEntry) => {
    if (item.checkedOutIn) return;
    closePicker(true);
    if (!item.remote && item.name === (data?.current ?? branch)) return;
    if (dirtyCount > 0) {
      setDirtySwitchTarget({ name: item.name, remote: item.remote });
      return;
    }
    void onCheckout(item.name, item.remote);
  };

  const activateOption = (index: number) => {
    if (index >= 0 && index < filtered.length) {
      const chosen = filtered[index]!;
      if (chosen.checkedOutIn) return;
      requestCheckout(chosen);
      return;
    }
    if (canCreateInline && index === filtered.length) {
      const nextName = trimmed;
      closePicker(true);
      void onCreateBranch(nextName);
    }
  };

  const optionId = (index: number) => `${optionPrefix}-opt-${index}`;
  const activeOptionId = (
    (activeIndex >= 0 && activeIndex < filtered.length && !filtered[activeIndex]?.checkedOutIn)
    || (canCreateInline && activeIndex === filtered.length)
  )
    ? optionId(activeIndex)
    : undefined;

  const trimmedNewName = newBranchName.trim();
  const newNameInvalid = Boolean(trimmedNewName && (/\s/.test(trimmedNewName) || trimmedNewName.startsWith('-')));
  const newNameExists = Boolean(
    trimmedNewName && branches.some(b => !b.remote && b.name.toLocaleLowerCase() === trimmedNewName.toLocaleLowerCase()),
  );
  const canSubmitNewBranch = Boolean(trimmedNewName && !newNameInvalid && !newNameExists && !busy);

  const baseBranchOptions = useMemo(() => {
    const seen = new Set<string>();
    const list: { value: string; label: string }[] = [];
    const currentRef = currentBranch ?? (head ? head.slice(0, 7) : 'HEAD');
    list.push({ value: '', label: gt('newBranchBaseCurrent', { ref: currentRef }) });
    if (defaultBranch && defaultBranch !== currentBranch) {
      seen.add(defaultBranch);
      list.push({ value: defaultBranch, label: `${defaultBranch} (${gt('branchDefault')})` });
    }
    for (const item of branches) {
      if (seen.has(item.name)) continue;
      if (!item.remote && item.name === currentBranch) continue;
      seen.add(item.name);
      list.push({
        value: item.name,
        label: item.remote ? `${item.name} (${gt('branchRemote')})` : item.name,
      });
    }
    return list;
  }, [branches, currentBranch, defaultBranch, head]);

  if (!canWrite) {
    return (
      <span className="thread-git-branch" title={currentLabel}>
        <GitBranch aria-hidden="true" />
        <span>{currentLabel}</span>
      </span>
    );
  }

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className="thread-git-branch-button"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`${gt('branch')}: ${currentLabel}`}
        title={gt('switchBranch')}
        disabled={busy}
        onClick={() => (open ? closePicker(true) : openPicker())}
      >
        <GitBranch aria-hidden="true" className="thread-git-branch-icon" />
        <span className="thread-git-branch-label">{currentLabel}</span>
        <ChevronDown aria-hidden="true" className="thread-git-branch-caret" />
      </button>

      {open && position && createPortal(
        <div
          ref={popupRef}
          className="thread-git-popover thread-git-branch-popover"
          role="dialog"
          aria-label={gt('switchBranch')}
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={{ left: position.left, top: position.top, width: position.width }}
        >
          <div className="thread-git-popover-search">
            <Search size={13} aria-hidden="true" />
            <input
              ref={inputRef}
              type="text"
              role="combobox"
              aria-expanded={open}
              aria-controls={listboxId}
              aria-autocomplete="list"
              aria-activedescendant={activeOptionId}
              aria-label={gt('searchBranches')}
              placeholder={gt('searchBranches')}
              value={query}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              onChange={event => setQuery(event.target.value)}
              onKeyDown={event => {
                // Keep Home/End editing cursor inside the filter input instead of jumping the menu.
                if (event.key === 'Home' || event.key === 'End') {
                  event.stopPropagation();
                  return;
                }
                if (event.key === 'Enter' && activeOptionId) {
                  event.preventDefault();
                  event.stopPropagation();
                  activateOption(activeIndex);
                }
              }}
            />
          </div>

          <div id={listboxId} className="thread-git-branch-list" role="listbox" aria-label={gt('branch')}>
            {loading && !data ? (
              <p className="thread-git-popover-empty" role="status">{gt('loadingBranches')}</p>
            ) : error ? (
              <div className="thread-git-popover-error">
                <span>{translate('workbench.gitLoadFailed')}</span>
                <ErrorMark message={error} onRetry={openPicker} />
              </div>
            ) : (
              <>
                {filtered.map((item, index) => {
                  const badge = branchRowBadge(item, data?.current ?? branch, defaultBranch);
                  const isCurrent = badge === 'current';
                  const locked = item.checkedOutIn ?? null;
                  const lockedWhere = locked ? (locked.threadTitle || locked.directoryName) : null;
                  const hasCounts = !item.remote && (item.ahead > 0 || item.behind > 0);
                  return (
                    <div key={`${item.remote ? 'r:' : 'l:'}${item.name}`} className="git-branch-option-wrap">
                      <button
                        id={optionId(index)}
                        type="button"
                        role="option"
                        aria-selected={isCurrent}
                        aria-disabled={locked ? true : undefined}
                        className="thread-git-branch-option"
                        data-active={index === activeIndex && !locked ? 'true' : undefined}
                        title={lockedWhere ? gt('branchOtherWorktreeHint', { where: lockedWhere }) : item.name}
                        onFocus={() => { if (!locked) setActiveIndex(index); }}
                        onMouseEnter={() => { if (!locked) setActiveIndex(index); }}
                        onClick={() => { if (!locked) activateOption(index); }}
                      >
                        <span className="thread-git-branch-check" aria-hidden="true">
                          {isCurrent ? <Check size={13} /> : locked ? <Lock size={12} /> : null}
                        </span>
                        <span className="sr-only">{item.name}</span>
                        <span className="thread-git-branch-option-name" aria-hidden="true">
                          <MiddleName name={item.name} />
                        </span>
                        {hasCounts ? (
                          <span className="thread-git-branch-counts">
                            {item.ahead > 0 ? `↑${formatNumber(item.ahead)}` : ''}
                            {item.ahead > 0 && item.behind > 0 ? ' ' : ''}
                            {item.behind > 0 ? `↓${formatNumber(item.behind)}` : ''}
                          </span>
                        ) : null}
                        {lockedWhere ? (
                          <span className="git-branch-worktree-badge" title={locked?.path}>
                            {gt('branchCheckedOutOther', { where: lockedWhere })}
                          </span>
                        ) : badge ? (
                          <span className="thread-git-branch-badge" data-badge={badge}>
                            {gt(badge === 'current' ? 'branchCurrent' : badge === 'remote' ? 'branchRemote' : 'branchDefault')}
                          </span>
                        ) : null}
                      </button>
                      {locked && locked.threadId && onOpenThread ? (
                        <button
                          type="button"
                          className="git-branch-open-btn"
                          onClick={event => {
                            event.stopPropagation();
                            closePicker(false);
                            onOpenThread(locked.threadId!);
                          }}
                        >
                          {gt('branchOpenOtherThread')}
                        </button>
                      ) : locked && locked.workingCopyId && onSelectWorkingCopy ? (
                        <button
                          type="button"
                          className="git-branch-open-btn"
                          onClick={event => {
                            event.stopPropagation();
                            closePicker(false);
                            onSelectWorkingCopy(locked.workingCopyId!);
                          }}
                        >
                          {gt('branchOpenOtherCopy')}
                        </button>
                      ) : null}
                    </div>
                  );
                })}
                {!filtered.length && !canCreateInline ? (
                  <p className="thread-git-popover-empty">{gt('noBranches')}</p>
                ) : null}
                {canCreateInline ? (
                  <button
                    id={optionId(filtered.length)}
                    type="button"
                    role="option"
                    aria-selected={false}
                    className="thread-git-branch-option is-create"
                    data-active={activeIndex === filtered.length ? 'true' : undefined}
                    onFocus={() => setActiveIndex(filtered.length)}
                    onMouseEnter={() => setActiveIndex(filtered.length)}
                    onClick={() => activateOption(filtered.length)}
                  >
                    <Plus size={13} aria-hidden="true" className="thread-git-branch-check" />
                    <span className="thread-git-branch-option-name">{gt('createBranchNamed', { name: trimmed })}</span>
                  </button>
                ) : null}
              </>
            )}
          </div>

          {/* Visible "New branch…" entry with base-branch choice (G1-27). */}
          <div className="git-branch-footer">
            <button
              type="button"
              className="git-branch-new-btn"
              data-branch-new=""
              disabled={busy}
              onClick={() => openNewBranchDialog(canCreateInline ? trimmed : '')}
            >
              <GitBranchPlus size={13} aria-hidden="true" />
              <span>{gt('newBranchEllipsis')}</span>
            </button>
          </div>
        </div>,
        document.body,
      )}

      {/* Dirty-tree branch switch warning dialog (G1-16). */}
      {dirtySwitchTarget ? (
        <FormDialog
          secondary
          className="git-action-dialog"
          title={gt('dirtySwitchTitle')}
          description={gt('dirtySwitchDesc', { n: formatNumber(dirtyCount), branch: dirtySwitchTarget.name })}
          busy={busy}
          onClose={() => setDirtySwitchTarget(null)}
        >
          <div className="form-dialog-actions">
            <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel onClick={() => setDirtySwitchTarget(null)}>
              {gt('cancel')}
            </button>
            <button
              type="button"
              className="relay-button-secondary min-h-10 px-4 text-sm"
              disabled={busy}
              onClick={() => {
                const target = dirtySwitchTarget;
                setDirtySwitchTarget(null);
                void onCheckout(target.name, target.remote, { stashFirst: false });
              }}
            >
              {gt('dirtySwitchBring')}
            </button>
            <button
              type="button"
              className="relay-button-primary min-h-10 px-4 text-sm"
              disabled={busy}
              onClick={() => {
                const target = dirtySwitchTarget;
                setDirtySwitchTarget(null);
                void onCheckout(target.name, target.remote, { stashFirst: true });
              }}
            >
              {gt('dirtySwitchStash')}
            </button>
          </div>
        </FormDialog>
      ) : null}

      {/* New branch dialog with base-branch selector (G1-27, G1-11). */}
      {newBranchOpen ? (
        <FormDialog
          secondary
          className="git-action-dialog"
          title={gt('newBranchTitle')}
          busy={busy}
          onClose={() => setNewBranchOpen(false)}
        >
          <form
            className="git-new-branch-form"
            onSubmit={event => {
              event.preventDefault();
              if (!canSubmitNewBranch) return;
              const name = trimmedNewName;
              const base = newBranchBase || undefined;
              setNewBranchOpen(false);
              void onCreateBranch(name, base);
            }}
          >
            <label className="git-form-field">
              <span>{gt('branchName')}</span>
              <input
                ref={newBranchInputRef}
                className="git-form-input"
                type="text"
                value={newBranchName}
                placeholder={gt('newBranchNamePlaceholder')}
                spellCheck={false}
                autoCapitalize="off"
                autoCorrect="off"
                onChange={event => setNewBranchName(event.target.value)}
              />
              {newNameInvalid ? <p className="git-form-error" role="alert">{gt('newBranchNameInvalid')}</p> : null}
              {!newNameInvalid && newNameExists ? <p className="git-form-error" role="alert">{gt('newBranchNameExists')}</p> : null}
            </label>

            <label className="git-form-field">
              <span>{gt('newBranchBase')}</span>
              <Select
                aria-label={gt('newBranchBase')}
                value={newBranchBase}
                onValueChange={setNewBranchBase}
                options={baseBranchOptions}
              />
            </label>

            <div className="form-dialog-actions">
              <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={() => setNewBranchOpen(false)}>
                {gt('cancel')}
              </button>
              <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!canSubmitNewBranch}>
                {gt('newBranchSubmit')}
              </button>
            </div>
          </form>
        </FormDialog>
      ) : null}
    </>
  );
}
