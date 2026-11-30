import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import {
  buildFileTree,
  FILE_VIEW_STORAGE_KEY,
  FileViewToggle,
  GroupedFileList,
  ReadOnlyFileList,
  readFileViewMode,
  saveFileViewMode,
  type FlatFileEntry,
} from './GitFileList';
import type { GroupedFileEntry } from './gitModel';

beforeEach(() => {
  localStorage.clear();
  setLocale('en');
});

describe('GitFileList (G1-24 paths & G1-26 tree/flat view)', () => {
  it('renders directory paths with MiddleName and keeps rename origin separate without rtl', () => {
    const staged: GroupedFileEntry[] = [
      {
        key: 'index:crates/core/src/router.ts',
        path: 'crates/core/src/router.ts',
        area: 'index',
        change: 'renamed',
        originalPath: 'crates/core/src/old_router.ts',
      },
    ];
    const { container } = render(
      <GroupedFileList
        staged={staged}
        unstaged={[]}
        selectedKey=""
        canWrite={false}
        busy={false}
        onSelect={vi.fn()}
        onStage={vi.fn()}
        onUnstage={vi.fn()}
        onDiscard={vi.fn()}
      />,
    );

    const renameEl = container.querySelector('.thread-git-file-rename');
    expect(renameEl).toBeTruthy();
    expect(renameEl?.querySelector('.thread-git-file-rename-arrow')?.textContent).toBe('←');
    expect(renameEl?.textContent).toContain('old_router.ts');
    // Directory uses MiddleName instead of a raw <bdi> rtl hack
    const dirEl = container.querySelector('.thread-git-file-dir');
    expect(dirEl).toBeTruthy();
    expect(dirEl?.querySelector('bdi')).toBeNull();
    expect(dirEl?.textContent).toBe('crates/core/src/');
  });

  it('builds a compacted directory tree without redundant single-child folder levels', () => {
    const entries: FlatFileEntry[] = [
      { key: '1', path: 'apps/supervisor-web/src/a.ts', area: 'readonly', change: 'modified' },
      { key: '2', path: 'apps/supervisor-web/src/b.ts', area: 'readonly', change: 'added' },
      { key: '3', path: 'README.md', area: 'readonly', change: 'modified' },
    ];
    const tree = buildFileTree(entries);
    expect(tree).toHaveLength(2);
    expect(tree[0]).toMatchObject({
      kind: 'dir',
      id: 'apps/supervisor-web/src',
      label: 'apps/supervisor-web/src',
      fileCount: 2,
    });
    expect(tree[1]).toMatchObject({ kind: 'file', entry: { path: 'README.md' } });
  });

  it('toggles and persists flat/tree preference and collapses folders in tree mode', () => {
    expect(readFileViewMode()).toBe('flat');
    const onChange = vi.fn((next: 'flat' | 'tree') => saveFileViewMode(next));
    const { rerender } = render(<FileViewToggle mode="flat" onChange={onChange} />);
    const btn = screen.getByRole('button', { name: 'Switch to tree view' });
    expect(btn).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(btn);
    expect(onChange).toHaveBeenCalledWith('tree');
    expect(localStorage.getItem(FILE_VIEW_STORAGE_KEY)).toBe('tree');
    expect(readFileViewMode()).toBe('tree');

    rerender(<FileViewToggle mode="tree" onChange={onChange} />);
    expect(screen.getByRole('button', { name: 'Switch to flat list' })).toHaveAttribute('aria-pressed', 'true');

    const files: FlatFileEntry[] = [
      { key: 'r:src/auth/login.ts', path: 'src/auth/login.ts', area: 'readonly', change: 'modified' },
      { key: 'r:src/auth/token.ts', path: 'src/auth/token.ts', area: 'readonly', change: 'added' },
      { key: 'r:README.md', path: 'README.md', area: 'readonly', change: 'modified' },
    ];
    const onSelect = vi.fn();
    const { container } = render(
      <ReadOnlyFileList files={files} selectedPath="" viewMode="tree" onSelect={onSelect} />,
    );

    const dirBtn = screen.getByRole('button', { name: /^src\/auth/ });
    expect(dirBtn).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('button', { name: 'View diff for src/auth/login.ts' })).toBeVisible();
    // In tree mode redundant inline directory suffix is omitted
    expect(container.querySelector('.thread-git-file-dir')).toBeNull();

    // Collapsing via click hides children; ArrowRight re-expands
    fireEvent.click(dirBtn);
    expect(dirBtn).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('button', { name: 'View diff for src/auth/login.ts' })).toBeNull();
    fireEvent.keyDown(dirBtn, { key: 'ArrowRight' });
    expect(dirBtn).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('button', { name: 'View diff for src/auth/login.ts' })).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: 'View diff for src/auth/login.ts' }));
    expect(onSelect).toHaveBeenCalledWith('src/auth/login.ts');
  });
});
