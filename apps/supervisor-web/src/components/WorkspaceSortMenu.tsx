import type { ReactNode } from 'react';
import { ArrowDownAZ, ArrowDownUp, CalendarPlus, ChevronDown, History } from 'lucide-react';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { ManagedObjectMenu, type ManagedAction } from './managed/ManagedObjectMenu';
import { WORKSPACE_SORTS, useWorkspaceSort, type WorkspaceSort } from '../lib/workspaceOrder';

const LABELS = {
  opened: 'files.sortLastOpened',
  created: 'files.sortAdded',
  name: 'files.sortName',
} as const satisfies Record<WorkspaceSort, string>;

const ICONS: Record<WorkspaceSort, ReactNode> = {
  opened: <History />,
  created: <CalendarPlus />,
  name: <ArrowDownAZ />,
};

export function workspaceSortLabel(sort: WorkspaceSort) {
  return translate(LABELS[sort]);
}

/**
 * How a device's workspaces are ordered after the pinned ones (docs/workspaces.md):
 * a switcher like the device switcher, remembered in this browser for every
 * workspace list.
 */
export function WorkspaceSortMenu({ className = '' }: { className?: string }) {
  useI18n();
  const [sort, setSort] = useWorkspaceSort();
  const current = workspaceSortLabel(sort);
  const items: ManagedAction[] = WORKSPACE_SORTS.map(option => ({
    id: `sort-${option}`,
    label: workspaceSortLabel(option),
    icon: ICONS[option],
    checked: option === sort,
    onSelect: () => setSort(option),
  }));
  return (
    <ManagedObjectMenu
      name={translate('files.workspaceSort')}
      items={items}
      className={`workspace-sort-switch ${className}`.trim()}
      trigger={{
        label: translate('files.workspaceSortBy', { order: current }),
        menuLabel: translate('files.workspaceSort'),
        content: <>
          <ArrowDownUp aria-hidden="true" />
          <span className="managed-menu-switch-name">{current}</span>
          <ChevronDown aria-hidden="true" />
        </>,
      }}
    />
  );
}
