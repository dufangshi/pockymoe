import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown, GitBranch, Plus, Search } from 'lucide-react';
import { ErrorMark, MiddleName } from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchGitBranches, type GitBranches } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { branchRowBadge, detectDefaultBranch } from './gitModel';

const MARGIN = 8;

export interface BranchPickerProps {
  threadId: string;
  workingCopyId: string;
  deviceId?: string | null | undefined;
  branch: string | null;
  canWrite: boolean;
  busy: boolean;
  /** Controlled open counter so "New branch…" in the action menu can open & focus the picker. */
  openRequest?: number;
  onCheckout: (branchName: string, remote: boolean) => Promise<void>;
  onCreateBranch: (name: string) => Promise<void>;
}

export function BranchPicker({
  threadId,
  workingCopyId,
  deviceId,
  branch,
  canWrite,
  busy,
  openRequest = 0,
  onCheckout,
  onCreateBranch,
}: BranchPickerProps) {
  useI18n();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState<{ left: number; top: number; width: number } | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [data, setData] = useState<GitBranches | null>(null);
  const [query, setQuery] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);

  const currentLabel = branch ?? gt('detachedHead');

  const place = () => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return null;
    const vw = window.visualViewport?.width ?? window.innerWidth;
    const vh = window.visualViewport?.height ?? window.innerHeight;
    const width = Math.min(310, Math.max(240, vw - MARGIN * 2));
    const estimatedHeight = popupRef.current?.getBoundingClientRect().height ?? 300;
    const left = Math.max(MARGIN, Math.min(box.left, vw - width - MARGIN));
    let top = box.bottom + 4;
    if (top + estimatedHeight > vh - MARGIN && box.top - 4 - estimatedHeight >= MARGIN) {
      top = box.top - 4 - estimatedHeight;
    }
    return { left, top: Math.max(MARGIN, top), width };
  };

  const openPicker = () => {
    if (!canWrite) return;
    setQuery('');
    setActiveIndex(0);
    setOpen(true);
    setPosition(place());
    setLoading(true);
    setError(null);
    void fetchGitBranches(threadId, workingCopyId, deviceId)
      .then(result => { setData(result); })
      .catch(caught => { setError(caught instanceof Error ? caught.message : String(caught)); })
      .finally(() => setLoading(false));
  };

  const closePicker = (restoreFocus = false) => {
    setOpen(false);
    setPosition(null);
    if (restoreFocus) triggerRef.current?.focus();
  };

  // External trigger ("New branch…" from the split action menu).
  const lastRequest = useRef(openRequest);
  useEffect(() => {
    if (openRequest > lastRequest.current) {
      lastRequest.current = openRequest;
      openPicker();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openRequest]);

  useEffect(() => {
    setData(null);
    setOpen(false);
  }, [workingCopyId, branch]);

  useLayoutEffect(() => {
    if (!open) return;
    setPosition(place());
    queueMicrotask(() => inputRef.current?.focus());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, data]);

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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const branches = data?.branches ?? [];
  const defaultBranch = useMemo(() => detectDefaultBranch(branches), [branches]);
  const trimmed = query.trim();

  const filtered = useMemo(() => {
    const needle = trimmed.toLocaleLowerCase();
    const sorted = [...branches].sort((a, b) => {
      const aCur = Number(!a.remote && a.name === (data?.current ?? branch));
      const bCur = Number(!b.remote && b.name === (data?.current ?? branch));
      if (aCur !== bCur) return bCur - aCur;
      if (a.remote !== b.remote) return Number(a.remote) - Number(b.remote);
      return a.name.localeCompare(b.name);
    });
    if (!needle) return sorted;
    return sorted.filter(item => item.name.toLocaleLowerCase().includes(needle));
  }, [branches, data?.current, branch, trimmed]);

  const exactExists = Boolean(
    trimmed && branches.some(item => !item.remote && item.name.toLocaleLowerCase() === trimmed.toLocaleLowerCase()),
  );
  const canCreateInline = Boolean(trimmed && !exactExists && !/\s/.test(trimmed));
  const totalOptions = filtered.length + (canCreateInline ? 1 : 0);

  useEffect(() => {
    setActiveIndex(0);
  }, [trimmed, open]);

  const activateOption = (index: number) => {
    if (index < filtered.length) {
      const chosen = filtered[index]!;
      closePicker(true);
      if (!chosen.remote && chosen.name === (data?.current ?? branch)) return;
      void onCheckout(chosen.name, chosen.remote);
      return;
    }
    if (canCreateInline) {
      const nextName = trimmed;
      closePicker(true);
      void onCreateBranch(nextName);
    }
  };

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
              type="search"
              value={query}
              aria-label={gt('searchBranches')}
              placeholder={gt('searchBranches')}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              onChange={event => setQuery(event.target.value)}
              onKeyDown={event => {
                if (event.key === 'Escape') {
                  event.preventDefault();
                  event.stopPropagation();
                  closePicker(true);
                } else if (event.key === 'ArrowDown' && totalOptions > 0) {
                  event.preventDefault();
                  setActiveIndex(current => (current + 1) % totalOptions);
                } else if (event.key === 'ArrowUp' && totalOptions > 0) {
                  event.preventDefault();
                  setActiveIndex(current => (current - 1 + totalOptions) % totalOptions);
                } else if (event.key === 'Enter' && totalOptions > 0) {
                  event.preventDefault();
                  activateOption(Math.min(activeIndex, totalOptions - 1));
                }
              }}
            />
          </div>

          <div className="thread-git-branch-list" role="listbox" aria-label={gt('branch')}>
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
                  const hasCounts = !item.remote && (item.ahead > 0 || item.behind > 0);
                  return (
                    <button
                      key={`${item.remote ? 'r:' : 'l:'}${item.name}`}
                      type="button"
                      role="option"
                      aria-selected={isCurrent}
                      className="thread-git-branch-option"
                      data-active={index === activeIndex || undefined}
                      onMouseEnter={() => setActiveIndex(index)}
                      onClick={() => activateOption(index)}
                    >
                      <span className="thread-git-branch-check" aria-hidden="true">
                        {isCurrent ? <Check size={13} /> : null}
                      </span>
                      <MiddleName name={item.name} className="thread-git-branch-option-name" />
                      {hasCounts ? (
                        <span className="thread-git-branch-counts">
                          {item.ahead > 0 ? `↑${formatNumber(item.ahead)}` : ''}
                          {item.ahead > 0 && item.behind > 0 ? ' ' : ''}
                          {item.behind > 0 ? `↓${formatNumber(item.behind)}` : ''}
                        </span>
                      ) : null}
                      {badge ? (
                        <span className="thread-git-branch-badge" data-badge={badge}>
                          {gt(badge === 'current' ? 'branchCurrent' : badge === 'remote' ? 'branchRemote' : 'branchDefault')}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
                {!filtered.length && !canCreateInline ? (
                  <p className="thread-git-popover-empty">{gt('noBranches')}</p>
                ) : null}
                {canCreateInline ? (
                  <button
                    type="button"
                    role="option"
                    aria-selected={false}
                    className="thread-git-branch-option is-create"
                    data-active={activeIndex === filtered.length || undefined}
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
        </div>,
        document.body,
      )}
    </>
  );
}
