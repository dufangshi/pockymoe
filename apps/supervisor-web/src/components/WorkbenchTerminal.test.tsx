import { render } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import type { TerminalPaths } from '@pockymoe/thread-ui';
import type { ThreadDetailDto } from '@pockymoe/shared';
import { fetchWorkspaceFileTree } from '../lib/api';
import { WorkbenchTerminal } from './WorkbenchTerminal';

const panel = vi.hoisted(() => vi.fn((_props: { paths?: unknown }) => null));
vi.mock('@pockymoe/thread-ui', async original => ({ ...await original<object>(), ThreadShellPanel: panel }));
vi.mock('../lib/api', () => ({
  connectShellSocket: vi.fn(), createThreadShell: vi.fn(), fetchThreadShellState: vi.fn(), terminateShell: vi.fn(), updateShell: vi.fn(),
  fetchWorkspaceFileTree: vi.fn(),
}));

const detail = { thread: { id: 't1' }, workspace: { id: 'w1', absPath: '/repo' } } as unknown as ThreadDetailDto;
const show = (onOpenFile?: TerminalPaths['open']) => render(
  <WorkbenchTerminal deviceId="dev" detail={detail} canControl open onClose={() => {}} effectiveTheme="dark"
    targetLabel="" openRequest={null} onOpenFile={onOpenFile} />);
const paths = () => panel.mock.lastCall![0].paths as TerminalPaths | undefined;
beforeEach(() => { panel.mockClear(); });

it('checks the paths in the output against the terminal device and workspace, and opens them', async () => {
  vi.mocked(fetchWorkspaceFileTree).mockResolvedValue({ children: [{ path: 'src/a.ts' }] } as never);
  const open = vi.fn();
  show(open);
  expect(paths()?.root).toBe('/repo');
  expect(await paths()!.resolve('src/a.ts')).toBe(true);
  expect(await paths()!.resolve('src/gone.ts')).toBe(false);
  expect(fetchWorkspaceFileTree).toHaveBeenCalledExactlyOnceWith('w1', { path: 'src' }, 'dev');
  paths()!.open({ path: 'src/a.ts', line: 3 });
  expect(open).toHaveBeenCalledWith({ path: 'src/a.ts', line: 3 });
});

it('makes no file links without access to the files', () => {
  show();
  expect(paths()).toBeUndefined();
});
