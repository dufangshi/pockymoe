import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown, GitBranch, Search } from 'lucide-react';
import { ErrorMark, MiddleName, useMenuKeyboard } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchGitBranches, type GitBranches } from '../../lib/gitApi';
import { gitText as gt } from '../../lib/gitI18n';
import { branchRowBadge, detectDefaultBranch } from './gitModel';

const MARGIN = 8;

/**
 * Resolve the sensible default base ref for "Compare with base…":
 * - Prefer the repository's default branch (`main` / `master`) when on another branch.
 * - If already checked out on the default branch, prefer its upstream (e.g. `origin/main`).
 * - Fall back to the default branch, then `HEAD` only if no branch metadata is known.
 */
export function resolveDefaultCompareBase(input: {
  defaultBranch?: string | null | undefined;
  currentBranch?: string | null | undefined;
  upstream?: string | null | undefined;
  branches?: readonly GitBranches['branches'][number][] | undefined;
}): string {
  const detected = input.defaultBranch || (input.branches ? detectDefaultBranch(input.branches) : null);
  if (detected) {
    if (!input.currentBranch || input.currentBranch !== detected) {
      return detected;
    }
    if (input.upstream) {
      return input.upstream;
    }
    const remoteDefault = input.branches?.find(
      item => item.remote && (item.name === `origin/${detected}` || item.name.endsWith(`/${detected}`)),
    );
    if (remoteDefault) {
      return remoteDefault.name;
    }
    return detected;
  }
  if (input.upstream) return input.upstream;
  return 'HEAD';
}

export interface CompareBasePickerProps {
  threadId: string;
  workingCopyId: string;
  deviceId?: string | null | undefined;
  base: string;
  currentBranch?: string | null | undefined;
  defaultBranch?: string | null | undefined;
  upstream?: string | null | undefined;
  onSelectBase: (nextBase: string) => void;
  /** Called once if branch metadata reveals a better default base (e.g. `main` when `origin/HEAD` is unset). */
  onResolveDefaultBase?: ((resolvedBase: string) => void) | undefined;
  /** Optional branch fetcher override (primarily for tests). */
  loadBranches?: (() => Promise<GitBranches>) | undefined;
}

/**
 * Searchable base-branch/ref picker for "Compare with base…" (G1-19).
 * Reuses the existing `/git/branches` API and shared `useMenuKeyboard`, while
 * still allowing any commit SHA, tag, or revision expression to be entered.
 */
export function CompareBasePicker({
  threadId,
  workingCopyId,
  deviceId,
  base,
  currentBranch,
  defaultBranch: propDefaultBranch,
  upstream,
  onSelectBase,
  onResolveDefaultBase,
  loadBranches,
}: CompareBasePickerProps) {
  useI18n();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState<{ left: number; top: number; width: number } | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [data, setData] = useState<GitBranches | null>(null);
  const [query, setQuery] = useState('');

  const place = useCallback(() => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return null;
    const vw = window.visualViewport?.width ?? window.innerWidth;
    const vh = window.visualViewport?.height ?? window.innerHeight;
    const width = Math.min(340, Math.max(260, box.width, vw - MARGIN * 2 > 340 ? 310 : vw - MARGIN * 2));
    const estimatedHeight = popupRef.current?.getBoundingClientRect().height ?? 300;
    const left = Math.max(MARGIN, Math.min(box.left, vw - width - MARGIN));
    let top = box.bottom + 4;
    if (top + estimatedHeight > vh - MARGIN && box.top - 4 - estimatedHeight >= MARGIN) {
      top = box.top - 4 - estimatedHeight;
    }
    return { left, top: Math.max(MARGIN, top), width };
  }, []);

  const fetchList = useCallback(() => {
    setLoading(true);
    setError(null);
    const req = loadBranches ? loadBranches() : fetchGitBranches(threadId, workingCopyId, deviceId);
    void req
      .then(result => setData(result))
      .catch(caught => setError(caught instanceof Error ? caught.message : String(caught)))
      .finally(() => setLoading(false));
  }, [loadBranches, threadId, workingCopyId, deviceId]);

  const closePicker = useCallback((restoreFocus = false) => {
    setOpen(false);
    setPosition(null);
    if (restoreFocus) triggerRef.current?.focus();
  }, []);

  const openPicker = useCallback(() => {
    setQuery('');
    setOpen(true);
    setPosition(place());
    fetchList();
  }, [place, fetchList]);

  useEffect(() => {
    setData(null);
    setOpen(false);
  }, [workingCopyId]);

  // When working-copy metadata does not advertise `defaultBranch` (e.g. a repo
  // without `refs/remotes/origin/HEAD`), resolve it from `/git/branches` on mount
  // so Compare defaults to `main`/`master` instead of the current branch's upstream.
  useEffect(() => {
    if (propDefaultBranch || !onResolveDefaultBase) return;
    let cancelled = false;
    const req = loadBranches ? loadBranches() : fetchGitBranches(threadId, workingCopyId, deviceId);
    void req
      .then(result => {
        if (cancelled) return;
        setData(result);
        const resolved = resolveDefaultCompareBase({
          defaultBranch: propDefaultBranch,
          currentBranch: currentBranch ?? result.current,
          upstream,
          branches: result.branches,
        });
        if (resolved && resolved !== base) {
          onResolveDefaultBase(resolved);
        }
      })
      .catch(() => { /* Keep provisional base if branch listing is unavailable. */ });
    return () => { cancelled = true; };
    // Run once per working copy when defaultBranch is unknown.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workingCopyId, propDefaultBranch, threadId, deviceId]);

  // Shared menu keyboard navigation (ArrowUp/ArrowDown/Home/End/Escape) on the option list.
  useMenuKeyboard(menuRef, open && position !== null, () => closePicker(true));

  useLayoutEffect(() => {
    if (!open) return;
    setPosition(place());
  }, [open, data, place]);

  useEffect(() => {
    if (!open || !position) return;
    searchRef.current?.focus({ preventScroll: true });
    // Focus search once on open without stealing focus when branch data refreshes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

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
    window.visualViewport?.addEventListener('resize', onReposition);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('resize', onReposition);
      window.removeEventListener('scroll', onReposition, true);
      window.visualViewport?.removeEventListener('resize', onReposition);
    };
  }, [open, closePicker, place]);

  // Filter out bare remote symbolic refs (e.g. `origin` without `/branch`).
  const branches = useMemo(
    () => (data?.branches ?? []).filter(item => !(item.remote && !item.name.includes('/'))),
    [data?.branches],
  );
  const detectedDefault = propDefaultBranch || detectDefaultBranch(branches);
  const activeBranch = data?.current ?? currentBranch ?? null;
  const trimmed = query.trim();

  const filtered = useMemo(() => {
    const needle = trimmed.toLocaleLowerCase();
    const sorted = [...branches].sort((a, b) => {
      const aDef = Number(!a.remote && detectedDefault !== null && a.name === detectedDefault);
      const bDef = Number(!b.remote && detectedDefault !== null && b.name === detectedDefault);
      if (aDef !== bDef) return bDef - aDef;
      const aCur = Number(!a.remote && activeBranch !== null && a.name === activeBranch);
      const bCur = Number(!b.remote && activeBranch !== null && b.name === activeBranch);
      if (aCur !== bCur) return aCur - bCur;
      if (a.remote !== b.remote) return Number(a.remote) - Number(b.remote);
      return a.name.localeCompare(b.name);
    });
    if (!needle) return sorted;
    return sorted.filter(item => item.name.toLocaleLowerCase().includes(needle));
  }, [branches, detectedDefault, activeBranch, trimmed]);

  const exactMatch = Boolean(
    trimmed && branches.some(item => item.name.toLocaleLowerCase() === trimmed.toLocaleLowerCase()),
  );
  const canUseCustomRef = Boolean(trimmed && !exactMatch && !/\s/.test(trimmed));

  const choose = useCallback((nextBase: string) => {
    closePicker(true);
    if (nextBase && nextBase !== base) {
      onSelectBase(nextBase);
    }
  }, [base, closePicker, onSelectBase]);

  return (
    <div className="thread-git-compare-bar" data-testid="git-compare-bar">
      <div className="thread-git-compare-row">
        <span className="thread-git-compare-label">{gt('base')}</span>
        <button
          ref={triggerRef}
          type="button"
          className="thread-git-compare-trigger"
          aria-label={`${translate('workbench.gitBase')}: ${base}`}
          aria-haspopup="menu"
          aria-expanded={open}
          title={gt('comparePickBase')}
          onClick={() => (open ? closePicker(true) : openPicker())}
          onKeyDown={event => {
            if (!open && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
              event.preventDefault();
              openPicker();
            }
          }}
        >
          <GitBranch size={13} aria-hidden="true" className="thread-git-compare-trigger-icon" />
          <MiddleName name={base} className="thread-git-compare-trigger-name" />
          {detectedDefault && base === detectedDefault ? (
            <span className="thread-git-branch-badge" data-badge="default">{gt('branchDefault')}</span>
          ) : null}
          <ChevronDown size={13} aria-hidden="true" className="thread-git-compare-trigger-caret" />
        </button>
      </div>
      <p className="thread-git-compare-note">{gt('compareScopeNote')}</p>

      {open && position && createPortal(
        <div
          ref={popupRef}
          className="thread-git-popover thread-git-compare-popover"
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={{ left: position.left, top: position.top, width: position.width }}
        >
          <div className="thread-git-popover-search">
            <Search size={13} aria-hidden="true" />
            <input
              ref={searchRef}
              type="text"
              value={query}
              aria-label={gt('compareSearchPlaceholder')}
              placeholder={gt('compareSearchPlaceholder')}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              onChange={event => setQuery(event.target.value)}
              onKeyDown={event => {
                if (event.key === 'Escape') {
                  event.preventDefault();
                  event.stopPropagation();
                  closePicker(true);
                } else if (event.key === 'ArrowDown') {
                  event.preventDefault();
                  menuRef.current?.querySelector<HTMLElement>('[role="menuitemradio"], [role="menuitem"]')?.focus();
                } else if (event.key === 'Enter') {
                  event.preventDefault();
                  if (filtered.length > 0 && (!trimmed || exactMatch || filtered.length === 1)) {
                    choose(filtered[0]!.name);
                  } else if (canUseCustomRef) {
                    choose(trimmed);
                  } else if (filtered.length > 0) {
                    choose(filtered[0]!.name);
                  }
                }
              }}
            />
          </div>

          <div
            ref={menuRef}
            className="thread-git-compare-menu"
            role="menu"
            aria-label={gt('comparePickBase')}
            data-floating-scroll
          >
            {loading && !data ? (
              <p className="thread-git-popover-empty" role="status">{gt('loadingBranches')}</p>
            ) : error ? (
              <div className="thread-git-popover-error">
                <span>{translate('workbench.gitLoadFailed')}</span>
                <ErrorMark message={error} onRetry={fetchList} />
              </div>
            ) : (
              <>
                {filtered.map(item => {
                  const selected = item.name === base;
                  const badge = branchRowBadge(item, activeBranch, detectedDefault);
                  return (
                    <button
                      key={`${item.remote ? 'r:' : 'l:'}${item.name}`}
                      type="button"
                      role="menuitemradio"
                      aria-checked={selected}
                      aria-label={badge ? `${item.name} (${gt(badge === 'current' ? 'branchCurrent' : badge === 'remote' ? 'branchRemote' : 'branchDefault')})` : item.name}
                      className="thread-git-compare-option"
                      onClick={() => choose(item.name)}
                    >
                      <span className="thread-git-branch-check" aria-hidden="true">
                        {selected ? <Check size={13} /> : null}
                      </span>
                      <MiddleName name={item.name} className="thread-git-branch-option-name" />
                      {badge ? (
                        <span className="thread-git-branch-badge" data-badge={badge}>
                          {gt(badge === 'current' ? 'branchCurrent' : badge === 'remote' ? 'branchRemote' : 'branchDefault')}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
                {!filtered.length && !canUseCustomRef ? (
                  <p className="thread-git-popover-empty">{gt('noBranches')}</p>
                ) : null}
              </>
            )}
            {canUseCustomRef ? (
              <button
                type="button"
                role="menuitem"
                className="thread-git-compare-option is-custom"
                onClick={() => choose(trimmed)}
              >
                <GitBranch size={13} aria-hidden="true" className="thread-git-branch-check" />
                <span className="thread-git-branch-option-name">{gt('compareUseRef', { ref: trimmed })}</span>
              </button>
            ) : null}
          </div>
        </div>,
        document.body,
      )}
    </div>
  );
}
