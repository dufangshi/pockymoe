import { beforeEach, describe, expect, it } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { readWorkspaceSort, sortWorkspaces, useWorkspaceSort, WORKSPACE_SORT_STORAGE_KEY } from './workspaceOrder';

const row = (id: string, extra: Partial<{ label: string; isFavorite: boolean; createdAt: string; lastOpenedAt: string | null }> = {}) => ({
  id, label: id, isFavorite: false, createdAt: '2026-01-01T00:00:00Z', lastOpenedAt: null, ...extra,
});

describe('workspace order', () => {
  beforeEach(() => localStorage.clear());

  it('puts pinned first, then the opened ones by last open, then never-opened by date added', () => {
    const rows = [
      row('never-old', { createdAt: '2026-01-01T00:00:00Z' }),
      row('never-new', { createdAt: '2026-06-01T00:00:00Z' }),
      row('opened', { lastOpenedAt: '2026-03-01T00:00:00Z' }),
      row('opened-later', { lastOpenedAt: '2026-04-01T00:00:00Z' }),
      row('pinned', { isFavorite: true, createdAt: '2025-01-01T00:00:00Z' }),
    ];
    expect(sortWorkspaces(rows, 'opened').map(r => r.id)).toEqual(['pinned', 'opened-later', 'opened', 'never-new', 'never-old']);
    expect(sortWorkspaces(rows, 'created').map(r => r.id)).toEqual(['pinned', 'never-new', 'never-old', 'opened', 'opened-later']);
  });

  it('sorts names naturally and ignores case', () => {
    const rows = [row('a', { label: 'web 10' }), row('b', { label: 'Web 9' }), row('c', { label: 'api' })];
    expect(sortWorkspaces(rows, 'name').map(r => r.label)).toEqual(['api', 'Web 9', 'web 10']);
  });

  it('reads an unknown stored choice as the default and shares a change with every list', () => {
    localStorage.setItem(WORKSPACE_SORT_STORAGE_KEY, 'size');
    expect(readWorkspaceSort()).toBe('opened');
    const first = renderHook(() => useWorkspaceSort());
    const second = renderHook(() => useWorkspaceSort());
    act(() => first.result.current[1]('name'));
    expect(second.result.current[0]).toBe('name');
    expect(localStorage.getItem(WORKSPACE_SORT_STORAGE_KEY)).toBe('name');
  });
});
