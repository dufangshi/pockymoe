import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown, FolderGit2, FolderOpen, Trash2 } from 'lucide-react';
import { MiddleName, useMenuKeyboard } from '@pockymoe/thread-ui';
import { formatNumber } from '@pockymoe/thread-ui/i18n';
import { gitText as gt } from '../../lib/gitI18n';
import { pathBaseName, type RepositoryGroup, type WorkingCopyEntry } from './gitModel';

const MENU_MARGIN = 8;

function useSelectorMenu(
  open: boolean,
  triggerRef: RefObject<HTMLButtonElement | null>,
  menuRef: RefObject<HTMLDivElement | null>,
  close: (restore?: boolean) => void,
) {
  const [pos, setPos] = useState<{ left: number; top: number; maxWidth: number } | null>(null);

  const place = useCallback(() => {
    const box = triggerRef.current?.getBoundingClientRect();
    if (!box) return null;
    const vw = window.visualViewport?.width ?? window.innerWidth;
    const vh = window.visualViewport?.height ?? window.innerHeight;
    const maxWidth = Math.max(240, Math.min(400, vw - MENU_MARGIN * 2));
    const size = menuRef.current?.getBoundingClientRect();
    const width = Math.min(maxWidth, size?.width ?? Math.min(340, maxWidth));
    const height = size?.height ?? 260;
    const left = Math.max(MENU_MARGIN, Math.min(box.left, vw - width - MENU_MARGIN));
    let top = box.bottom + 4;
    if (top + height > vh - MENU_MARGIN && box.top - 4 - height >= MENU_MARGIN) {
      top = box.top - 4 - height;
    }
    return { left, top: Math.max(MENU_MARGIN, top), maxWidth };
  }, [triggerRef, menuRef]);

  useMenuKeyboard(menuRef, open && pos !== null, close);

  useLayoutEffect(() => {
    if (!open) { setPos(null); return; }
    setPos(place());
  }, [open, place]);

  useEffect(() => {
    if (!open) return;
    let rafId = 0;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!menuRef.current?.contains(target) && !triggerRef.current?.contains(target)) close(false);
    };
    const onReposition = () => {
      setPos(place());
      if (rafId) window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(() => {
        rafId = 0;
        setPos(place());
      });
    };
    document.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('resize', onReposition);
    window.addEventListener('scroll', onReposition, true);
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('resize', onReposition);
      window.removeEventListener('scroll', onReposition, true);
    };
  }, [open, close, place, menuRef, triggerRef]);

  return pos;
}

export interface WorkingCopySelectorsProps {
  groups: readonly RepositoryGroup[];
  activeRepo: RepositoryGroup;
  activeEntry: WorkingCopyEntry;
  workspacePath?: string | undefined;
  workspaceIsGitRepo?: boolean | undefined;
  canForgetMissing?: boolean | undefined;
  forgettingId?: string | null | undefined;
  onSelectCopy: (workingCopyId: string) => void;
  onForgetMissing?: ((workingCopyId: string) => void) | undefined;
}

/**
 * Explicit Repository ("仓库") and Working directory ("工作目录") controls for
 * the Git panel header:
 * - Single workspace repo & single checkout: plain labeled names (no menu chrome).
 * - Multiple repos, or a non-repo workspace folder: Repository button opens a menu
 *   showing either the workspace's own repository (marked "工作区") or a one-line
 *   note that the workspace folder is not a Git repository, followed by
 *   repositories inside the workspace ("此工作区中的仓库") and external touched
 *   repositories ("此线程还在这些仓库里工作过").
 * - Multiple checkouts in the active repo: Working directory button opens a
 *   menu scoped strictly to that repository's checkouts (branch bold, relative
 *   middle-truncated path chip, badges, missing directories greyed last with
 *   optional Remove).
 */
export function WorkingCopySelectors({
  groups,
  activeRepo,
  activeEntry,
  workspacePath,
  workspaceIsGitRepo,
  canForgetMissing = false,
  forgettingId = null,
  onSelectCopy,
  onForgetMissing,
}: WorkingCopySelectorsProps) {
  const repoTriggerRef = useRef<HTMLButtonElement>(null);
  const repoMenuRef = useRef<HTMLDivElement>(null);
  const dirTriggerRef = useRef<HTMLButtonElement>(null);
  const dirMenuRef = useRef<HTMLDivElement>(null);

  const [repoOpen, setRepoOpen] = useState(false);
  const [dirOpen, setDirOpen] = useState(false);

  const closeRepo = useCallback((restore = false) => {
    setRepoOpen(false);
    if (restore) repoTriggerRef.current?.focus();
  }, []);
  const closeDir = useCallback((restore = false) => {
    setDirOpen(false);
    if (restore) dirTriggerRef.current?.focus();
  }, []);

  const repoPos = useSelectorMenu(repoOpen, repoTriggerRef, repoMenuRef, closeRepo);
  const dirPos = useSelectorMenu(dirOpen, dirTriggerRef, dirMenuRef, closeDir);

  const workspaceRepo = groups.find(g => g.isWorkspace) ?? null;
  const effectiveWorkspaceIsGitRepo = workspaceIsGitRepo ?? Boolean(workspaceRepo);
  const inWorkspaceRepos = groups.filter(g => !g.isWorkspace && g.inWorkspace);
  const otherRepos = groups.filter(g => !g.isWorkspace && !g.inWorkspace);
  const showRepoMenu = groups.length > 1 || (groups.length === 1 && !effectiveWorkspaceIsGitRepo);
  const visibleCopies = canForgetMissing ? activeRepo.copies : activeRepo.existingCopies;
  const multiDir = visibleCopies.length > 1;

  const activeDirName = pathBaseName(activeEntry.copy.path);
  const sameName = activeRepo.name === activeDirName;
  const workspaceName = workspacePath ? pathBaseName(workspacePath) : '';

  const pickRepository = (group: RepositoryGroup) => {
    const target = group.existingCopies[0] ?? group.copies[0];
    closeRepo(true);
    if (target) onSelectCopy(target.copy.id);
  };

  // Avoid repeating identical repository & working-directory labels side by side:
  // - Single repo & single dir: collapse into one compact static control.
  // - One menu + one static with identical names: render only the interactive menu.
  // - Both menus (or distinct names): always show distinct icons and compact visible labels.
  const singleStaticContext = !showRepoMenu && !multiDir;
  const showRepoControl = showRepoMenu || singleStaticContext || !sameName;
  const showDirControl = multiDir || (!singleStaticContext && !sameName);
  const selectorCount = (showRepoControl ? 1 : 0) + (showDirControl ? 1 : 0);

  const renderRepoRow = (repo: RepositoryGroup, badgeWorkspace = false) => {
    const selected = repo.repositoryId === activeRepo.repositoryId;
    return (
      <div key={repo.repositoryId} className="managed-menu-row" role="none">
        <button
          type="button"
          role="menuitemradio"
          className="thread-git-context-item"
          data-missing={!repo.hasExisting || undefined}
          aria-checked={selected}
          onClick={() => pickRepository(repo)}
        >
          <span className="thread-git-context-item-body">
            <span className="thread-git-context-item-head">
              <strong className="thread-git-context-item-title">{repo.name}</strong>
              {badgeWorkspace ? (
                <span className="thread-git-context-badge is-primary">{gt('workspaceRepoBadge')}</span>
              ) : null}
              {!repo.hasExisting ? (
                <span className="thread-git-context-badge is-missing">{gt('dirMissing')}</span>
              ) : null}
            </span>
            <span className="thread-git-rel-path" title={repo.path}>
              <MiddleName name={repo.path} />
            </span>
          </span>
          {selected ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
        </button>
      </div>
    );
  };

  return (
    <div
      className="thread-git-selectors"
      data-testid="git-context-selectors"
      data-count={selectorCount}
      data-single-context={singleStaticContext || undefined}
    >
      {/* Repository ("仓库"), or combined compact single-repo/single-dir label */}
      {showRepoControl ? (
        showRepoMenu ? (
          <button
            ref={repoTriggerRef}
            type="button"
            className="thread-git-context-trigger"
            data-testid="git-repo-trigger"
            aria-label={`${gt('repoLabel')}: ${activeRepo.name} — ${gt('switchRepository')}`}
            aria-haspopup="menu"
            aria-expanded={repoOpen}
            title={activeRepo.path}
            onClick={() => { setDirOpen(false); setRepoOpen(value => !value); }}
            onKeyDown={event => {
              if (!repoOpen && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
                event.preventDefault();
                setDirOpen(false);
                setRepoOpen(true);
              }
            }}
          >
            <FolderGit2 size={13} aria-hidden="true" className="thread-git-context-icon" />
            <span className="thread-git-field-label" aria-hidden="true">
              <span className="is-full">{gt('repoLabel')}</span>
              <span className="is-short">{gt('repoShortLabel')}</span>
            </span>
            <span className="thread-git-field-value">{activeRepo.name}</span>
            <ChevronDown size={13} aria-hidden="true" className="thread-git-context-caret" />
          </button>
        ) : singleStaticContext ? (
          <span
            className="thread-git-context-static is-combined"
            data-testid="git-repo-static"
            data-missing={!activeEntry.exists || undefined}
            aria-label={sameName
              ? `${gt('repoLabel')}: ${activeRepo.name}`
              : `${gt('repoLabel')}: ${activeRepo.name}, ${gt('workingDirLabel')}: ${activeDirName}`}
            title={activeEntry.copy.path}
          >
            <FolderGit2 size={13} aria-hidden="true" className="thread-git-context-icon" />
            <span className="thread-git-field-value">{activeRepo.name}</span>
            {!sameName ? (
              <>
                <span className="thread-git-context-sep" aria-hidden="true">/</span>
                <span
                  className="thread-git-field-value is-dir"
                  data-testid="git-working-dir-static"
                  data-missing={!activeEntry.exists || undefined}
                >
                  {activeDirName}
                </span>
              </>
            ) : null}
          </span>
        ) : (
          <span className="thread-git-context-static" data-testid="git-repo-static" title={activeRepo.path}>
            <FolderGit2 size={13} aria-hidden="true" className="thread-git-context-icon" />
            <span className="thread-git-field-label" aria-hidden="true">
              <span className="is-full">{gt('repoLabel')}</span>
              <span className="is-short">{gt('repoShortLabel')}</span>
            </span>
            <span className="thread-git-field-value">{activeRepo.name}</span>
          </span>
        )
      ) : null}

      {/* Working directory ("工作目录") */}
      {showDirControl ? (
        multiDir ? (
          <button
            ref={dirTriggerRef}
            type="button"
            className="thread-git-context-trigger"
            data-testid="git-working-dir-trigger"
            data-missing={!activeEntry.exists || undefined}
            aria-label={`${gt('workingDirLabel')}: ${activeDirName} — ${gt('switchWorkingDir')}`}
            aria-haspopup="menu"
            aria-expanded={dirOpen}
            title={activeEntry.copy.path}
            onClick={() => { setRepoOpen(false); setDirOpen(value => !value); }}
            onKeyDown={event => {
              if (!dirOpen && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
                event.preventDefault();
                setRepoOpen(false);
                setDirOpen(true);
              }
            }}
          >
            <FolderOpen size={13} aria-hidden="true" className="thread-git-context-icon" />
            <span className="thread-git-field-label" aria-hidden="true">
              <span className="is-full">{gt('workingDirLabel')}</span>
              <span className="is-short">{gt('workingDirShortLabel')}</span>
            </span>
            <span className="thread-git-field-value">{activeDirName}</span>
            <ChevronDown size={13} aria-hidden="true" className="thread-git-context-caret" />
          </button>
        ) : (
          <span
            className="thread-git-context-static"
            data-testid="git-working-dir-static"
            data-missing={!activeEntry.exists || undefined}
            title={activeEntry.copy.path}
          >
            <FolderOpen size={13} aria-hidden="true" className="thread-git-context-icon" />
            <span className="thread-git-field-label" aria-hidden="true">
              <span className="is-full">{gt('workingDirLabel')}</span>
              <span className="is-short">{gt('workingDirShortLabel')}</span>
            </span>
            <span className="thread-git-field-value">{activeDirName}</span>
          </span>
        )
      ) : null}

      {/* Repository menu portal */}
      {repoOpen && repoPos && createPortal(
        <div
          ref={repoMenuRef}
          className="managed-menu thread-git-context-menu"
          role="menu"
          aria-label={gt('switchRepository')}
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={{ left: repoPos.left, top: repoPos.top, maxWidth: repoPos.maxWidth }}
        >
          {workspaceRepo ? (
            renderRepoRow(workspaceRepo, true)
          ) : workspaceName ? (
            <div
              className="thread-git-context-menu-note"
              role="presentation"
              data-testid="git-workspace-not-repo-note"
              title={workspacePath}
            >
              {gt('workspaceNotGitRepo', { name: workspaceName })}
            </div>
          ) : null}

          {inWorkspaceRepos.length > 0 ? (
            <>
              <div className="thread-git-context-menu-heading" role="presentation">
                {gt('workspaceReposHeading')}
              </div>
              {inWorkspaceRepos.map(repo => renderRepoRow(repo, false))}
            </>
          ) : null}

          {otherRepos.length > 0 ? (
            <>
              <div className="thread-git-context-menu-heading" role="presentation">
                {gt('otherReposHeading')}
              </div>
              {otherRepos.map(repo => renderRepoRow(repo, false))}
            </>
          ) : null}
        </div>,
        document.body,
      )}

      {/* Working directory menu portal */}
      {dirOpen && dirPos && createPortal(
        <div
          ref={dirMenuRef}
          className="managed-menu thread-git-context-menu"
          role="menu"
          aria-label={gt('switchWorkingDir')}
          data-theme-effective={document.documentElement.dataset.themeEffective}
          style={{ left: dirPos.left, top: dirPos.top, maxWidth: dirPos.maxWidth }}
        >
          {activeRepo.existingCopies.map(entry => {
            const selected = entry.copy.id === activeEntry.copy.id;
            return (
              <div key={entry.copy.id} className="managed-menu-row" role="none">
                <button
                  type="button"
                  role="menuitemradio"
                  className="thread-git-context-item"
                  aria-checked={selected}
                  onClick={() => {
                    closeDir(true);
                    onSelectCopy(entry.copy.id);
                  }}
                >
                  <span className="thread-git-context-item-body">
                    <span className="thread-git-context-item-head">
                      <strong className="thread-git-context-item-title" data-detached={entry.detached || undefined}>
                        {entry.branchLabel}
                      </strong>
                      {entry.isPrimary ? (
                        <span className="thread-git-context-badge is-primary">{gt('thisThreadBadge')}</span>
                      ) : null}
                      {entry.isDefaultBranch ? (
                        <span className="thread-git-context-badge">{gt('defaultBranchBadge')}</span>
                      ) : null}
                      {entry.uncommittedFiles !== null && entry.uncommittedFiles > 0 ? (
                        <span className="thread-git-context-badge is-dirty">
                          {entry.uncommittedFiles === 1
                            ? gt('uncommittedCountOne')
                            : gt('uncommittedCount', { n: formatNumber(entry.uncommittedFiles) })}
                        </span>
                      ) : null}
                    </span>
                    <span className="thread-git-rel-path" title={entry.copy.path}>
                      <MiddleName name={entry.relativePath} />
                    </span>
                  </span>
                  {selected ? <Check className="managed-menu-check" aria-hidden="true" /> : null}
                </button>
              </div>
            );
          })}

          {canForgetMissing && activeRepo.missingCopies.length > 0 ? (
            activeRepo.missingCopies.map((entry, idx) => (
              <div
                key={entry.copy.id}
                className="managed-menu-row thread-git-missing-row"
                role="none"
                data-separated={idx === 0 && activeRepo.existingCopies.length > 0 ? 'true' : undefined}
              >
                {idx === 0 && activeRepo.existingCopies.length > 0 ? <span role="separator" className="sr-only" /> : null}
                <div className="thread-git-missing-entry" data-missing="true">
                  <span className="thread-git-context-item-body">
                    <span className="thread-git-context-item-head">
                      <strong className="thread-git-context-item-title">{pathBaseName(entry.copy.path)}</strong>
                      <span className="thread-git-context-badge is-missing">{gt('dirMissing')}</span>
                    </span>
                    <span className="thread-git-rel-path" title={entry.copy.path}>
                      <MiddleName name={entry.relativePath} />
                    </span>
                  </span>
                  {onForgetMissing ? (
                    <button
                      type="button"
                      role="menuitem"
                      className="thread-git-missing-remove"
                      disabled={forgettingId === entry.copy.id}
                      aria-label={gt('removeMissingLabel', { path: entry.relativePath })}
                      onClick={() => {
                        onForgetMissing(entry.copy.id);
                      }}
                    >
                      <Trash2 size={12} aria-hidden="true" />
                      <span>{gt('removeMissing')}</span>
                    </button>
                  ) : null}
                </div>
              </div>
            ))
          ) : null}
        </div>,
        document.body,
      )}
    </div>
  );
}
