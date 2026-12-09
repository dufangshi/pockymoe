import { useCallback, useSyncExternalStore } from 'react';
import type { WorkspaceDto } from '@pockymoe/shared';
import { getLocale } from '@pockymoe/thread-ui/i18n';

/*
 * One order for every list of a device's workspaces (docs/workspaces.md):
 * pinned first, then the reader's choice, remembered in this browser.
 */

export type WorkspaceSort = 'opened' | 'created' | 'name';
export const WORKSPACE_SORTS: readonly WorkspaceSort[] = ['opened', 'created', 'name'];
export const WORKSPACE_SORT_STORAGE_KEY = 'pockymoe.workspaceSort.v1';
const DEFAULT_SORT: WorkspaceSort = 'opened';

type Sortable = Pick<WorkspaceDto, 'id' | 'label' | 'createdAt' | 'lastOpenedAt'> & { isFavorite?: boolean | undefined };

function time(value: string | null | undefined) {
  const parsed = value ? Date.parse(value) : NaN;
  return Number.isFinite(parsed) ? parsed : null;
}

/** Newest first; a missing time after every known one. */
function newestFirst(left: string | null | undefined, right: string | null | undefined) {
  const a = time(left), b = time(right);
  if (a === null || b === null) return a === b ? 0 : a === null ? 1 : -1;
  return b - a;
}

function byName(left: Sortable, right: Sortable) {
  return left.label.localeCompare(right.label, getLocale(), { numeric: true, sensitivity: 'base' });
}

export function compareWorkspaces(sort: WorkspaceSort) {
  return (left: Sortable, right: Sortable) => {
    const pinned = Number(Boolean(right.isFavorite)) - Number(Boolean(left.isFavorite));
    if (pinned) return pinned;
    const chosen = sort === 'name' ? byName(left, right)
      // Never opened: after the opened ones, newest added first.
      : sort === 'opened' ? newestFirst(left.lastOpenedAt, right.lastOpenedAt) || newestFirst(left.createdAt, right.createdAt)
      : newestFirst(left.createdAt, right.createdAt);
    return chosen || byName(left, right) || left.id.localeCompare(right.id);
  };
}

export function sortWorkspaces<T extends Sortable>(workspaces: readonly T[], sort: WorkspaceSort): T[] {
  return [...workspaces].sort(compareWorkspaces(sort));
}

export function readWorkspaceSort(): WorkspaceSort {
  try {
    const stored = window.localStorage.getItem(WORKSPACE_SORT_STORAGE_KEY);
    return (WORKSPACE_SORTS as readonly string[]).includes(stored ?? '') ? stored as WorkspaceSort : DEFAULT_SORT;
  } catch {
    return DEFAULT_SORT;
  }
}

const listeners = new Set<() => void>();

function subscribe(changed: () => void) {
  listeners.add(changed);
  const storage = (event: StorageEvent) => { if (event.key === WORKSPACE_SORT_STORAGE_KEY) changed(); };
  window.addEventListener('storage', storage);
  return () => { listeners.delete(changed); window.removeEventListener('storage', storage); };
}

export function writeWorkspaceSort(sort: WorkspaceSort) {
  try {
    window.localStorage.setItem(WORKSPACE_SORT_STORAGE_KEY, sort);
  } catch {
    // Storage is unavailable: the order holds until the page reloads.
    fallback = sort;
  }
  listeners.forEach(changed => changed());
}

let fallback: WorkspaceSort | null = null;
const snapshot = () => fallback ?? readWorkspaceSort();

/** The remembered order, shared by every workspace list on the page and across tabs. */
export function useWorkspaceSort(): [WorkspaceSort, (sort: WorkspaceSort) => void] {
  const sort = useSyncExternalStore(subscribe, snapshot, () => DEFAULT_SORT);
  return [sort, useCallback((next: WorkspaceSort) => writeWorkspaceSort(next), [])];
}
