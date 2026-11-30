import { useRef, useState } from 'react';
import { ChevronDown, ChevronRight, ExternalLink, Minus, Plus, Undo2 } from 'lucide-react';
import { MiddleName } from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ManagedObjectMenu, useManagedObjectMenu, type ManagedAction } from '../managed/ManagedObjectMenu';
import { gitText as gt } from '../../lib/gitI18n';
import type { GroupedFileEntry } from './gitModel';
import type { FileChange, PatchFile } from './patch';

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

function FileRow({
  entry,
  selected,
  canWrite,
  busy,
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
        title={entry.originalPath ? `${entry.originalPath} → ${entry.path}` : entry.path}
        aria-label={translate('workbench.gitViewFile', { path: entry.path })}
        aria-pressed={selected}
        onClick={onSelect}
        onKeyDown={onKeyNavigate}
      >
        <span className="thread-git-letter" data-change={entry.change} aria-hidden="true">{CHANGE_LETTER[entry.change]}</span>
        <MiddleName name={baseName(entry.path)} className="thread-git-file-name" />
        <span className="thread-git-file-dir">
          <bdi>{entry.originalPath ? `← ${baseName(entry.originalPath)} ` : ''}{dirName(entry.path)}</bdi>
        </span>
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

export interface GroupedFileListProps {
  staged: GroupedFileEntry[];
  unstaged: GroupedFileEntry[];
  selectedKey: string;
  canWrite: boolean;
  busy: boolean;
  onSelect: (entry: GroupedFileEntry) => void;
  onStage: (paths: string[]) => void;
  onUnstage: (paths: string[]) => void;
  onDiscard: (paths: string[]) => void;
  onOpenFile?: ((path: string) => void) | undefined;
}

/**
 * VS Code-style single list with two collapsible groups: "Staged Changes (n)"
 * and "Changes (n)" (including untracked), each with bulk icon buttons and
 * keyboard navigation (ArrowUp/ArrowDown move, Enter opens, Space stages/unstages).
 */
export function GroupedFileList({
  staged,
  unstaged,
  selectedKey,
  canWrite,
  busy,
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

  const handleKeyNavigate = (entry: GroupedFileEntry) => (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const buttons = Array.from(rootRef.current?.querySelectorAll<HTMLButtonElement>('.thread-git-file') ?? []);
      const idx = buttons.indexOf(event.currentTarget);
      if (idx < 0 || !buttons.length) return;
      const next = buttons[(idx + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length];
      next?.focus();
    } else if (event.key === ' ') {
      if (!canWrite || busy) return;
      event.preventDefault();
      if (entry.area === 'index') onUnstage([entry.path]);
      else onStage([entry.path]);
    }
  };

  return (
    <div ref={rootRef} className="thread-git-groups">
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
              {staged.map(entry => (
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
              {unstaged.map(entry => (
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

/** Flat read-only file list used in Turn, Compare, and History commit scopes. */
export function ReadOnlyFileList({
  files,
  selectedPath,
  onSelect,
  onOpenFile,
}: {
  files: FlatFileEntry[];
  selectedPath: string;
  onSelect: (path: string) => void;
  onOpenFile?: ((path: string) => void) | undefined;
}) {
  const rootRef = useRef<HTMLUListElement>(null);
  const handleKeyNavigate = () => (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    event.preventDefault();
    const buttons = Array.from(rootRef.current?.querySelectorAll<HTMLButtonElement>('.thread-git-file') ?? []);
    const idx = buttons.indexOf(event.currentTarget);
    if (idx < 0 || !buttons.length) return;
    const next = buttons[(idx + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length];
    next?.focus();
  };

  return (
    <ul ref={rootRef} className="thread-git-file-list">
      {files.map(entry => (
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
