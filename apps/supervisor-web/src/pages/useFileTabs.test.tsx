import { act, render, screen } from '@testing-library/react';
import { MemoryRouter, useLocation, useNavigate } from 'react-router-dom';
import { useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { ThreadGraphWorkspacePanelProps, WorkbenchThread } from '@pockymoe/thread-ui';
import type { OpenFileTab } from '../lib/openTabs';
import { fileTabHref } from './useWorkbenchNavigation';
import { useFileTabs } from './useFileTabs';

type FileTab = NonNullable<ThreadGraphWorkspacePanelProps['fileTab']>;
const viewers = new Map<string, FileTab>();
const mounts = vi.fn();
vi.mock('../components/ThreadFiles', () => ({
  ThreadFiles: ({ focusPathRequest, fileTab }: { focusPathRequest: { path: string }; fileTab: FileTab }) => {
    useState(() => { mounts(focusPathRequest.path); return 0; });
    viewers.set(focusPathRequest.path, fileTab);
    return <p>{`${focusPathRequest.path}${fileTab.closing ? ' asks' : ''}`}</p>;
  },
}));

const THREAD = '/devices/wsl/threads/a', OTHER = '/devices/wsl/threads/b';
let tabs: ReturnType<typeof useFileTabs>, go: ReturnType<typeof useNavigate>, address = '';
let stored: Record<string, OpenFileTab[]>;
function Page({ thread = THREAD, enabled = true }: { thread?: string; enabled?: boolean }) {
  const [files, setFiles] = useState(stored);
  const location = useLocation();
  go = useNavigate();
  address = decodeURIComponent(location.pathname + location.search);
  stored = files;
  const root = thread === THREAD ? 'wsl:a' : 'wsl:b';
  const openTabs = Object.entries(files).map(([key, list]) => ({
    key, title: key, subtitle: '', href: '', status: 'idle', favorite: false,
    files: list.map(file => ({ key: fileTabHref(file), href: fileTabHref(file), path: file.path, name: file.path })),
  } satisfies WorkbenchThread));
  tabs = useFileTabs({
    enabled, thread,
    navigation: { openTabs, updateOpenFiles: (update, key = root) => setFiles(all => ({ ...all, [key]: update(all[key] ?? []) })) },
    view: { detail: { workspace: { absPath: '/code/shop' } }, status: null, plugins: {}, workspaceAdapter: null, device: 'wsl', owner: true } as never,
  });
  return <><output>{tabs.currentFile ?? 'conversation'}</output><section>{tabs.fileView?.content}</section></>;
}
const start = (at = THREAD, props = {}) => render(<MemoryRouter initialEntries={[at]}><Page {...props} /></MemoryRouter>);
const paths = (key = 'wsl:a') => stored[key]!.map(file => file.path);
const shown = () => Array.from(document.querySelectorAll<HTMLElement>('[data-testid="file-tab-page"]:not([hidden])')).map(page => page.textContent);
const file = (path: string, key = 'wsl:a') => tabs.openTabs.find(tab => tab.key === key)!.files!.find(entry => entry.path === path)!;

beforeEach(() => { stored = { 'wsl:a': [], 'wsl:b': [] }; mounts.mockClear(); viewers.clear(); });
afterEach(() => { vi.restoreAllMocks(); });

it('opens files as tabs named in the address, and switches without opening them again', () => {
  start();
  act(() => tabs.openInTab('src/cart.js'));
  expect(address).toBe(`${THREAD}?file=src/cart.js`);
  expect(shown()).toEqual(['src/cart.js']);
  // Inside the workspace by its absolute path is the same tab; a file outside keeps its own path.
  act(() => tabs.openInTab('/code/shop/README.md'));
  act(() => tabs.openInTab('/etc/hosts'));
  act(() => tabs.openInTab('README.md'));
  expect(paths()).toEqual(['src/cart.js', 'README.md', '/etc/hosts']);
  act(() => go(THREAD));
  expect(screen.getByRole('status').textContent).toBe('conversation');
  expect(shown()).toEqual([]);
  act(() => go(-1));
  expect(shown()).toEqual(['README.md']);
  expect(mounts.mock.calls.flat()).toEqual(['src/cart.js', 'README.md', '/etc/hosts']);
});

it('brings an address back after a reload and gives a closed file\'s link its tab again', () => {
  stored['wsl:a'] = [{ thread: THREAD, path: 'README.md' }];
  start(fileTabHref({ thread: THREAD, path: 'src/cart.js' }));
  expect(shown()).toEqual(['src/cart.js']);
  expect(paths()).toEqual(['README.md', 'src/cart.js']);
});

it('closes to the neighbour, then to the conversation, and does not come back', () => {
  start();
  for (const path of ['a.js', 'b.js', 'c.js']) act(() => tabs.openInTab(path));
  act(() => tabs.onCloseFile(file('a.js')));
  expect(address).toBe(`${THREAD}?file=c.js`);
  act(() => tabs.onCloseFile(file('c.js')));
  expect(address).toBe(`${THREAD}?file=b.js`);
  act(() => tabs.onCloseFile(file('b.js')));
  expect(address).toBe(THREAD);
  expect(paths()).toEqual([]);
});

it('asks over the file before closing one with unsaved edits, and closes one of another conversation where it is', () => {
  stored['wsl:b'] = [{ thread: OTHER, path: 'a.js' }];
  start();
  act(() => tabs.openInTab('a.js'));
  act(() => viewers.get('a.js')!.onDirtyChange(true));
  expect(file('a.js').dirty).toBe(true);
  expect(file('a.js', 'wsl:b').dirty).toBeUndefined();
  act(() => go(THREAD));
  act(() => tabs.onCloseFile(file('a.js')));
  expect(shown()).toEqual(['a.js asks']);
  act(() => viewers.get('a.js')!.onKeep());
  expect(shown()).toEqual(['a.js']);
  expect(paths()).toEqual(['a.js']);
  act(() => tabs.onCloseFile(file('a.js', 'wsl:b')));
  expect(paths('wsl:b')).toEqual([]);
  act(() => viewers.get('a.js')!.onClose());
  expect(paths()).toEqual([]);
});

it('keeps the last files as they were, and always one with unsaved edits', () => {
  start();
  act(() => tabs.openInTab('dirty.js'));
  act(() => viewers.get('dirty.js')!.onDirtyChange(true));
  for (let n = 0; n < 7; n += 1) act(() => tabs.openInTab(`${n}.js`));
  const mounted = Array.from(document.querySelectorAll<HTMLElement>('[data-testid="file-tab-page"]')).map(page => page.dataset.path);
  expect(mounted).toContain('dirty.js');
  expect(mounted.length).toBeLessThanOrEqual(6);
});

it('follows a file renamed or deleted from the tree', () => {
  start();
  act(() => tabs.openInTab('README.md'));
  act(() => tabs.openInTab('src/cart.js'));
  act(() => tabs.onFileMoved('src', 'lib'));
  expect(address).toBe(`${THREAD}?file=lib/cart.js`);
  expect(paths()).toEqual(['README.md', 'lib/cart.js']);
  act(() => tabs.onFileMoved('lib/cart.js', null));
  expect(paths()).toEqual(['README.md']);
  expect(address).toBe(`${THREAD}?file=README.md`);
});

it('shows the conversation on a phone and for something that points into it', () => {
  const page = start(fileTabHref({ thread: THREAD, path: 'a.js' }), { enabled: false });
  expect(tabs.currentFile).toBeNull();
  expect(tabs.fileView).toBeUndefined();
  page.unmount();
  start(fileTabHref({ thread: THREAD, path: 'a.js' }));
  expect(tabs.currentFile).not.toBeNull();
  act(() => tabs.showConversation());
  expect(address).toBe(THREAD);
});
