import { useMemo, useRef, useState, type CSSProperties } from 'react';
import { ChevronDown, ChevronRight, ExternalLink, Folder, FolderOpen, FolderTree, List, Minus, Plus, Undo2 } from 'lucide-react';
import { MiddleName } from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ManagedObjectMenu, useManagedObjectMenu, type ManagedAction } from '../managed/ManagedObjectMenu';
import { gitText as gt } from '../../lib/gitI18n';
import type { GroupedFileEntry } from './gitModel';
import type { FileChange, PatchFile } from './patch';

export const FILE_VIEW_STORAGE_KEY = 'pockymoe.git.fileView';

export type FileViewMode = 'flat' | 'tree';

export function readFileViewMode(): FileViewMode {
  try {
    return localStorage.getItem(FILE_VIEW_STORAGE_KEY) === 'tree' ? 'tree' : 'flat';
  } catch {
    return 'flat';
  }
}

export function saveFileViewMode(mode: FileViewMode) {
  try {
    localStorage.setItem(FILE_VIEW_STORAGE_KEY, mode);
  } catch {
    /* Optional preference. */
  }
}

export function FileViewToggle({
  mode,
  onChange,
}: {
  mode: FileViewMode;
  onChange: (next: FileViewMode) => void;
}) {
  useI18n();
  const isTree = mode === 'tree';
  const label = isTree ? gt('switchToFlatView') : gt('switchToTreeView');
  return (
    <button
      type="button"
      className="thread-git-view-toggle"
      aria-pressed={isTree}
      aria-label={label}
      title={label}
      onClick={() => onChange(isTree ? 'flat' : 'tree')}
    >
      {isTree ? <List size={14} aria-hidden="true" /> : <FolderTree size={14} aria-hidden="true" />}
    </button>
  );
}

export const CHANGE_LETTER: Record<FileChange, string> = {
  untracked: 'U',
  added: 'A',
  modified: 'M',
  deleted: 'D',
  renamed: 'R',
  copied: 'C',
  conflicted: '!',
  typeChanged: 'T',
  changed: '•',
};

const baseName = (path: string) => path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || path;
const dirName = (path: string) => path.includes('/') ? path.slice(0, path.lastIndexOf('/') + 1) : '';

function FileStat({ file }: { file: Pick<PatchFile, 'additions' | 'deletions'> }) {
  if (!file.additions && !file.deletions) return null;
  return (
    <span className="thread-git-stat" title={gt('statTitle', { added: formatNumber(file.additions), removed: formatNumber(file.deletions) })}>
      {file.additions > 0 && <ins>+{formatNumber(file.additions)}</ins>}
      {file.deletions > 0 && <del>−{formatNumber(file.deletions)}</del>}
    </span>
  );
}

export interface FlatFileEntry {
  key: string;
  path: string;
  area: 'index' | 'worktree' | 'readonly';
  change: FileChange;
  originalPath?: string | undefined;
  stat?: PatchFile | undefined;
}

export type FileTreeNode<T extends FlatFileEntry = FlatFileEntry> =
  | { kind: 'dir'; id: string; label: string; fileCount: number; children: FileTreeNode<T>[] }
  | { kind: 'file'; entry: T };

interface MutableDir<T extends FlatFileEntry> {
  name: string;
  path: string;
  dirs: Map<string, MutableDir<T>>;
  files: T[];
}

/**
 * Group file entries into a sorted directory tree, compacting single-child
 * directory chains (e.g. `src/components/git`) so readers never click through
 * redundant empty folder levels (docs/ui-principles.md §5).
 */
export function buildFileTree<T extends FlatFileEntry>(entries: readonly T[]): FileTreeNode<T>[] {
  const root: MutableDir<T> = { name: '', path: '', dirs: new Map(), files: [] };
  for (const entry of entries) {
    const normalized = entry.path.replace(/\\/g, '/').replace(/^\/+/, '');
    const parts = normalized.split('/').filter(Boolean);
    if (parts.length <= 1) {
      root.files.push(entry);
      continue;
    }
    let current = root;
    for (let i = 0; i < parts.length - 1; i += 1) {
      const seg = parts[i]!;
      const nextPath = current.path ? `${current.path}/${seg}` : seg;
      let child = current.dirs.get(seg);
      if (!child) {
        child = { name: seg, path: nextPath, dirs: new Map(), files: [] };
        current.dirs.set(seg, child);
      }
      current = child;
    }
    current.files.push(entry);
  }

  const countFiles = (dir: MutableDir<T>): number => {
    let total = dir.files.length;
    for (const sub of dir.dirs.values()) total += countFiles(sub);
    return total;
  };

  const toNodes = (dir: MutableDir<T>): FileTreeNode<T>[] => {
    const dirNodes: FileTreeNode<T>[] = [...dir.dirs.values()]
      .sort((a, b) => a.name.localeCompare(b.name))
      .map(raw => {
        let node = raw;
        let label = raw.name;
        while (node.files.length === 0 && node.dirs.size === 1) {
          const only = node.dirs.values().next().value!;
          label = `${label}/${only.name}`;
          node = only;
        }
        return {
          kind: 'dir' as const,
          id: node.path,
          label,
          fileCount: countFiles(node),
          children: toNodes(node),
        };
      });

    const fileNodes: FileTreeNode<T>[] = [...dir.files]
      .sort((a, b) => baseName(a.path).localeCompare(baseName(b.path)))
      .map(entry => ({ kind: 'file' as const, entry }));

    return [...dirNodes, ...fileNodes];
  };

  return toNodes(root);
}

function FileRow({
  entry,
  selected,
  canWrite,
  busy,
  hideDir = false,
  treeDepth,
  onSelect,
  onStage,
  onUnstage,
  onDiscard,
  onOpenFile,
  onKeyNavigate,
}: {
  entry: FlatFileEntry;
  selected: boolean;
  canWrite: boolean;
  busy: boolean;
  hideDir?: boolean;
  treeDepth?: number | undefined;
  onSelect: () => void;
  onStage?: (() => void) | undefined;
  onUnstage?: (() => void) | undefined;
  onDiscard?: (() => void) | undefined;
  onOpenFile?: (() => void) | undefined;
  onKeyNavigate: (event: React.KeyboardEvent<HTMLButtonElement>) => void;
}) {
  useI18n();
  const { ref, rowProps } = useManagedObjectMenu();
  const writableRow = canWrite && entry.area !== 'readonly';
  const canOpen = Boolean(onOpenFile && entry.change !== 'deleted');
  const dir = hideDir ? '' : dirName(entry.path);

  const menuItems: ManagedAction[] = [
    ...(canOpen ? [{ id: 'open', label: gt('openFile'), icon: <ExternalLink size={14} />, onSelect: () => onOpenFile?.() }] : []),
    ...(writableRow && entry.area === 'worktree' && onStage
      ? [{ id: 'stage', label: gt('stage'), icon: <Plus size={14} />, onSelect: onStage, disabled: busy }]
      : []),
    ...(writableRow && entry.area === 'index' && onUnstage
      ? [{ id: 'unstage', label: gt('unstage'), icon: <Minus size={14} />, onSelect: onUnstage, disabled: busy }]
      : []),
    ...(writableRow && entry.area === 'worktree' && onDiscard
      ? [{ id: 'discard', label: gt('discard'), icon: <Undo2 size={14} />, onSelect: onDiscard, disabled: busy, tone: 'danger' as const, separator: true }]
      : []),
  ];

  return (
    <li className="thread-git-file-item" data-selected={selected || undefined} {...(menuItems.length ? rowProps : {})}>
      <button
        type="button"
        className="thread-git-file"
        data-path={entry.path}
        data-file-key={entry.key}
        data-tree-depth={treeDepth !== undefined ? treeDepth : undefined}
        style={treeDepth !== undefined ? ({ '--tree-depth': treeDepth } as CSSProperties) : undefined}
        title={entry.originalPath ? `${entry.originalPath} → ${entry.path}` : entry.path}
        aria-label={translate('workbench.gitViewFile', { path: entry.path })}
        aria-pressed={selected}
        onClick={onSelect}
        onKeyDown={onKeyNavigate}
      >
        <span className="thread-git-letter" data-change={entry.change} aria-hidden="true">{CHANGE_LETTER[entry.change]}</span>
        <MiddleName name={baseName(entry.path)} className="thread-git-file-name" />
        {entry.originalPath ? (
          <span className="thread-git-file-rename" title={`${entry.originalPath} → ${entry.path}`}>
            <span className="thread-git-file-rename-arrow" aria-hidden="true">←</span>
            <MiddleName name={baseName(entry.originalPath)} className="thread-git-file-rename-name" />
          </span>
        ) : null}
        {dir ? <MiddleName name={dir} className="thread-git-file-dir" /> : null}
        {entry.stat?.binary
          ? <span className="thread-git-dim thread-git-file-kind">{gt('binary')}</span>
          : entry.stat && <FileStat file={entry.stat} />}
        <span className="thread-git-sr">{gt(entry.change)}</span>
      </button>

      {(writableRow || canOpen) ? (
        <div className="thread-git-row-icons">
          {canOpen ? (
            <button
              type="button"
              className="thread-git-row-icon"
              aria-label={`${gt('openFile')}: ${entry.path}`}
              title={gt('openFile')}
              onClick={onOpenFile}
            >
              <ExternalLink size={13} aria-hidden="true" />
            </button>
          ) : null}
          {writableRow && entry.area === 'worktree' && onDiscard ? (
            <button
              type="button"
              className="thread-git-row-icon is-danger"
              disabled={busy}
              aria-label={`${gt('discard')}: ${entry.path}`}
              title={gt('discard')}
              onClick={onDiscard}
            >
              <Undo2 size={13} aria-hidden="true" />
            </button>
          ) : null}
          {writableRow && entry.area === 'worktree' && onStage ? (
            <button
              type="button"
              className="thread-git-row-icon"
              disabled={busy}
              aria-label={`${gt('stage')}: ${entry.path}`}
              title={gt('stage')}
              onClick={onStage}
            >
              <Plus size={14} aria-hidden="true" />
            </button>
          ) : null}
          {writableRow && entry.area === 'index' && onUnstage ? (
            <button
              type="button"
              className="thread-git-row-icon"
              disabled={busy}
              aria-label={`${gt('unstage')}: ${entry.path}`}
              title={gt('unstage')}
              onClick={onUnstage}
            >
              <Minus size={14} aria-hidden="true" />
            </button>
          ) : null}
          {menuItems.length > 0 ? (
            <ManagedObjectMenu ref={ref} name={entry.path} items={menuItems} className="thread-git-row-menu" />
          ) : null}
        </div>
      ) : null}
    </li>
  );
}

function TreeBranch<T extends FlatFileEntry>({
  nodes,
  depth,
  scopePrefix,
  collapsedDirs,
  onToggleDir,
  renderFile,
  onMoveFocus,
}: {
  nodes: readonly FileTreeNode<T>[];
  depth: number;
  scopePrefix: string;
  collapsedDirs: ReadonlySet<string>;
  onToggleDir: (key: string) => void;
  renderFile: (entry: T, depth: number) => React.ReactNode;
  onMoveFocus: (current: HTMLButtonElement, delta: 1 | -1) => void;
}) {
  return (
    <>
      {nodes.map(node => {
        if (node.kind === 'file') {
          return renderFile(node.entry, depth);
        }
        const dirKey = `${scopePrefix}:${node.id}`;
        const isOpen = !collapsedDirs.has(dirKey);
        return (
          <li key={`dir:${dirKey}`} className="thread-git-tree-dir" data-tree-dir={node.id}>
            <button
              type="button"
              className="thread-git-tree-dir-btn"
              aria-expanded={isOpen}
              style={{ '--tree-depth': depth } as CSSProperties}
              title={node.id}
              onClick={() => onToggleDir(dirKey)}
              onKeyDown={event => {
                if (event.key === 'ArrowDown') { event.preventDefault(); onMoveFocus(event.currentTarget, 1); }
                else if (event.key === 'ArrowUp') { event.preventDefault(); onMoveFocus(event.currentTarget, -1); }
                else if (event.key === 'ArrowLeft' && isOpen) { event.preventDefault(); onToggleDir(dirKey); }
                else if (event.key === 'ArrowRight' && !isOpen) { event.preventDefault(); onToggleDir(dirKey); }
              }}
            >
              {isOpen ? <ChevronDown size={13} aria-hidden="true" className="thread-git-tree-dir-icon" /> : <ChevronRight size={13} aria-hidden="true" className="thread-git-tree-dir-icon" />}
              {isOpen ? <FolderOpen size={13} aria-hidden="true" className="thread-git-tree-dir-icon" /> : <Folder size={13} aria-hidden="true" className="thread-git-tree-dir-icon" />}
              <MiddleName name={node.label} className="thread-git-tree-dir-name" />
              <span className="thread-git-tree-dir-count">{formatNumber(node.fileCount)}</span>
            </button>
            {isOpen ? (
              <ul className="thread-git-file-list">
                <TreeBranch
                  nodes={node.children}
                  depth={depth + 1}
                  scopePrefix={scopePrefix}
                  collapsedDirs={collapsedDirs}
                  onToggleDir={onToggleDir}
                  renderFile={renderFile}
                  onMoveFocus={onMoveFocus}
                />
              </ul>
            ) : null}
          </li>
        );
      })}
    </>
  );
}

export interface GroupedFileListProps {
  staged: GroupedFileEntry[];
  unstaged: GroupedFileEntry[];
  selectedKey: string;
  canWrite: boolean;
  busy: boolean;
  viewMode?: FileViewMode | undefined;
  onSelect: (entry: GroupedFileEntry) => void;
  onStage: (paths: string[]) => void;
  onUnstage: (paths: string[]) => void;
  onDiscard: (paths: string[]) => void;
  onOpenFile?: ((path: string) => void) | undefined;
}

/**
 * VS Code-style single list with two collapsible groups: "Staged Changes (n)"
 * and "Changes (n)" (including untracked), each supporting flat or tree layout,
 * bulk icon buttons, and keyboard navigation (ArrowUp/ArrowDown move, Enter
 * opens, Space stages/unstages).
 */
export function GroupedFileList({
  staged,
  unstaged,
  selectedKey,
  canWrite,
  busy,
  viewMode = 'flat',
  onSelect,
  onStage,
  onUnstage,
  onDiscard,
  onOpenFile,
}: GroupedFileListProps) {
  useI18n();
  const rootRef = useRef<HTMLDivElement>(null);
  const [stagedOpen, setStagedOpen] = useState(true);
  const [unstagedOpen, setUnstagedOpen] = useState(true);
  const [collapsedDirs, setCollapsedDirs] = useState<Set<string>>(() => new Set());

  const stagedTree = useMemo(() => (viewMode === 'tree' ? buildFileTree(staged) : null), [viewMode, staged]);
  const unstagedTree = useMemo(() => (viewMode === 'tree' ? buildFileTree(unstaged) : null), [viewMode, unstaged]);

  const toggleDir = (key: string) => {
    setCollapsedDirs(current => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const moveFocus = (current: HTMLButtonElement, delta: 1 | -1) => {
    const buttons = Array.from(
      rootRef.current?.querySelectorAll<HTMLButtonElement>('.thread-git-file, .thread-git-tree-dir-btn') ?? [],
    );
    const idx = buttons.indexOf(current);
    if (idx < 0 || !buttons.length) return;
    const next = buttons[(idx + delta + buttons.length) % buttons.length];
    next?.focus();
  };

  const handleKeyNavigate = (entry: GroupedFileEntry) => (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      moveFocus(event.currentTarget, event.key === 'ArrowDown' ? 1 : -1);
    } else if (event.key === ' ') {
      if (!canWrite || busy) return;
      event.preventDefault();
      if (entry.area === 'index') onUnstage([entry.path]);
      else onStage([entry.path]);
    }
  };

  return (
    <div ref={rootRef} className="thread-git-groups" data-view-mode={viewMode}>
      {staged.length > 0 ? (
        <section className="thread-git-group" data-group="staged">
          <div className="thread-git-group-head">
            <button
              type="button"
              className="thread-git-group-toggle"
              aria-expanded={stagedOpen}
              onClick={() => setStagedOpen(value => !value)}
            >
              {stagedOpen ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
              <span>{gt('stagedGroup')}</span>
              <span className="thread-git-group-count">{formatNumber(staged.length)}</span>
            </button>
            {canWrite ? (
              <div className="thread-git-group-actions">
                <button
                  type="button"
                  className="thread-git-row-icon"
                  disabled={busy}
                  aria-label={gt('unstageAll')}
                  title={gt('unstageAll')}
                  onClick={() => onUnstage(staged.map(item => item.path))}
                >
                  <Minus size={14} aria-hidden="true" />
                </button>
              </div>
            ) : null}
          </div>
          {stagedOpen ? (
            <ul className="thread-git-file-list">
              {stagedTree ? (
                <TreeBranch
                  nodes={stagedTree}
                  depth={0}
                  scopePrefix="staged"
                  collapsedDirs={collapsedDirs}
                  onToggleDir={toggleDir}
                  onMoveFocus={moveFocus}
                  renderFile={(entry, depth) => (
                    <FileRow
                      key={entry.key}
                      entry={entry}
                      selected={selectedKey === entry.key}
                      canWrite={canWrite}
                      busy={busy}
                      hideDir
                      treeDepth={depth}
                      onSelect={() => onSelect(entry)}
                      onUnstage={() => onUnstage([entry.path])}
                      onOpenFile={onOpenFile ? () => onOpenFile(entry.path) : undefined}
                      onKeyNavigate={handleKeyNavigate(entry)}
                    />
                  )}
                />
              ) : staged.map(entry => (
                <FileRow
                  key={entry.key}
                  entry={entry}
                  selected={selectedKey === entry.key}
                  canWrite={canWrite}
                  busy={busy}
                  onSelect={() => onSelect(entry)}
                  onUnstage={() => onUnstage([entry.path])}
                  onOpenFile={onOpenFile ? () => onOpenFile(entry.path) : undefined}
                  onKeyNavigate={handleKeyNavigate(entry)}
                />
              ))}
            </ul>
          ) : null}
        </section>
      ) : null}

      {unstaged.length > 0 ? (
        <section className="thread-git-group" data-group="changes">
          <div className="thread-git-group-head">
            <button
              type="button"
              className="thread-git-group-toggle"
              aria-expanded={unstagedOpen}
              onClick={() => setUnstagedOpen(value => !value)}
            >
              {unstagedOpen ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
              <span>{gt('changesGroup')}</span>
              <span className="thread-git-group-count">{formatNumber(unstaged.length)}</span>
            </button>
            {canWrite ? (
              <div className="thread-git-group-actions">
                <button
                  type="button"
                  className="thread-git-row-icon is-danger"
                  disabled={busy}
                  aria-label={gt('discardAll')}
                  title={gt('discardAll')}
                  onClick={() => onDiscard(unstaged.map(item => item.path))}
                >
                  <Undo2 size={13} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="thread-git-row-icon"
                  disabled={busy}
                  aria-label={gt('stageAll')}
                  title={gt('stageAll')}
                  onClick={() => onStage(unstaged.map(item => item.path))}
                >
                  <Plus size={14} aria-hidden="true" />
                </button>
              </div>
            ) : null}
          </div>
          {unstagedOpen ? (
            <ul className="thread-git-file-list">
              {unstagedTree ? (
                <TreeBranch
                  nodes={unstagedTree}
                  depth={0}
                  scopePrefix="changes"
                  collapsedDirs={collapsedDirs}
                  onToggleDir={toggleDir}
                  onMoveFocus={moveFocus}
                  renderFile={(entry, depth) => (
                    <FileRow
                      key={entry.key}
                      entry={entry}
                      selected={selectedKey === entry.key}
                      canWrite={canWrite}
                      busy={busy}
                      hideDir
                      treeDepth={depth}
                      onSelect={() => onSelect(entry)}
                      onStage={() => onStage([entry.path])}
                      onDiscard={() => onDiscard([entry.path])}
                      onOpenFile={onOpenFile ? () => onOpenFile(entry.path) : undefined}
                      onKeyNavigate={handleKeyNavigate(entry)}
                    />
                  )}
                />
              ) : unstaged.map(entry => (
                <FileRow
                  key={entry.key}
                  entry={entry}
                  selected={selectedKey === entry.key}
                  canWrite={canWrite}
                  busy={busy}
                  onSelect={() => onSelect(entry)}
                  onStage={() => onStage([entry.path])}
                  onDiscard={() => onDiscard([entry.path])}
                  onOpenFile={onOpenFile ? () => onOpenFile(entry.path) : undefined}
                  onKeyNavigate={handleKeyNavigate(entry)}
                />
              ))}
            </ul>
          ) : null}
        </section>
      ) : null}
    </div>
  );
}

/** Read-only file list used in Turn, Compare, and History commit scopes (supports flat or tree layout). */
export function ReadOnlyFileList({
  files,
  selectedPath,
  viewMode = 'flat',
  onSelect,
  onOpenFile,
}: {
  files: FlatFileEntry[];
  selectedPath: string;
  viewMode?: FileViewMode | undefined;
  onSelect: (path: string) => void;
  onOpenFile?: ((path: string) => void) | undefined;
}) {
  const rootRef = useRef<HTMLUListElement>(null);
  const [collapsedDirs, setCollapsedDirs] = useState<Set<string>>(() => new Set());
  const tree = useMemo(() => (viewMode === 'tree' ? buildFileTree(files) : null), [viewMode, files]);

  const toggleDir = (key: string) => {
    setCollapsedDirs(current => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const moveFocus = (current: HTMLButtonElement, delta: 1 | -1) => {
    const buttons = Array.from(
      rootRef.current?.querySelectorAll<HTMLButtonElement>('.thread-git-file, .thread-git-tree-dir-btn') ?? [],
    );
    const idx = buttons.indexOf(current);
    if (idx < 0 || !buttons.length) return;
    const next = buttons[(idx + delta + buttons.length) % buttons.length];
    next?.focus();
  };

  const handleKeyNavigate = () => (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    event.preventDefault();
    moveFocus(event.currentTarget, event.key === 'ArrowDown' ? 1 : -1);
  };

  return (
    <ul ref={rootRef} className="thread-git-file-list" data-view-mode={viewMode}>
      {tree ? (
        <TreeBranch
          nodes={tree}
          depth={0}
          scopePrefix="readonly"
          collapsedDirs={collapsedDirs}
          onToggleDir={toggleDir}
          onMoveFocus={moveFocus}
          renderFile={(entry, depth) => (
            <FileRow
              key={entry.key}
              entry={entry}
              selected={selectedPath === entry.path}
              canWrite={false}
              busy={false}
              hideDir
              treeDepth={depth}
              onSelect={() => onSelect(entry.path)}
              onOpenFile={onOpenFile ? () => onOpenFile(entry.path) : undefined}
              onKeyNavigate={handleKeyNavigate()}
            />
          )}
        />
      ) : files.map(entry => (
        <FileRow
          key={entry.key}
          entry={entry}
          selected={selectedPath === entry.path}
          canWrite={false}
          busy={false}
          onSelect={() => onSelect(entry.path)}
          onOpenFile={onOpenFile ? () => onOpenFile(entry.path) : undefined}
          onKeyNavigate={handleKeyNavigate()}
        />
      ))}
    </ul>
  );
}
