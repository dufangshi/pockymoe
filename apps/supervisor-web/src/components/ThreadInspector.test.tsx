import { fireEvent, render as baseRender, screen, waitFor, within } from '@testing-library/react';
import type { ReactElement } from 'react';
import { MemoryRouter } from 'react-router-dom';
// The dock reads `?pr=` from the route, so it renders inside a router.
const render = (ui: ReactElement) => { const view = baseRender(ui, { wrapper: MemoryRouter }); return view; };
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import * as schedulesData from '../lib/schedules/data';
import { useThreadInspector } from './ThreadInspector';

vi.mock('../lib/schedules/data', async original => ({ ...await original<typeof import('../lib/schedules/data')>(), useSchedulesAttention: vi.fn() }));
// The panels have their own tests; here they only report what they were given.
vi.mock('./git/ThreadGitPanel', () => ({ ThreadGitPanel: (props: { threadId: string; deviceId?: string | null }) => <p>git {props.deviceId}:{props.threadId}</p> }));
vi.mock('../pages/SchedulesPage', () => ({
  SchedulesContent: (props: { dock?: boolean; contextDeviceId?: string | null; contextThreadId?: string | null }) =>
    <p>schedules dock={String(props.dock)} {props.contextDeviceId}:{props.contextThreadId}</p>,
}));

const thread = (id: string) => ({ id, title: `Thread ${id}`, status: 'idle' as const, provider: 'codex' as const, agentId: 'codex', providerSessionId: null, updatedAt: '2026-11-07', parentThreadId: null });
type HarnessProps = {
  id?: string;
  device?: string;
  filesOpen?: boolean;
  closeFiles?: () => boolean | void;
  gitAvailable?: boolean;
  schedulesAvailable?: boolean;
};
function Harness({
  id = 'one',
  device = 'device-a',
  filesOpen = false,
  closeFiles = () => {},
  gitAvailable = true,
  schedulesAvailable = true,
}: HarnessProps) {
  const { toolPanels, inspector } = useThreadInspector({
    thread: thread(id),
    deviceId: device,
    canManage: true,
    gitAvailable,
    schedulesAvailable,
    filesOpen,
    closeFiles,
  });
  return <>
    <nav aria-label="Rail">
      {toolPanels.map(panel => (
        <button
          key={panel.id}
          data-panel-id={panel.id}
          data-attention={panel.attention}
          aria-label={panel.label}
          title={panel.tooltip ?? panel.label}
          aria-pressed={panel.active}
          onClick={panel.onToggle}
        >
          {panel.icon}
        </button>
      ))}
    </nav>
    {inspector && (
      <aside aria-label={inspector.title}>
        <header>
          <div>
            <strong>{inspector.title}</strong>
            <small>{inspector.subtitle}</small>
          </div>
          {inspector.actions}
          <button onClick={inspector.onClose}>Close panel</button>
        </header>
        {inspector.content}
      </aside>
    )}
  </>;
}

beforeEach(() => {
  vi.clearAllMocks(); localStorage.clear(); setLocale('en', false);
  vi.mocked(schedulesData.useSchedulesAttention).mockReturnValue(undefined);
});

it('exposes one rail entry for Git and schedules, defaults to Git, and reopens the last-used view', async () => {
  render(<Harness />);
  const rail = screen.getByRole('navigation', { name: 'Rail' });
  const railButtons = within(rail).getAllByRole('button');
  expect(railButtons).toHaveLength(1);
  const dockBtn = railButtons[0]!;
  expect(dockBtn).toHaveAttribute('data-panel-id', 'thread-dock');
  expect(dockBtn).toHaveAttribute('aria-label', 'Thread panel');
  expect(dockBtn).toHaveAttribute('title', 'Thread panel (Git · Schedules)');

  // First press opens default view (Git).
  fireEvent.click(dockBtn);
  expect(dockBtn).toHaveAttribute('aria-pressed', 'true');
  await screen.findByText('git device-a:one');
  expect(screen.getByRole('complementary', { name: 'Git' })).toHaveTextContent('git device-a:one');
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBe('git');
  expect(localStorage.getItem('pockymoe.workbench.inspector.last')).toBe('git');

  // Header holds a view switch with icons, names, tooltips and aria-pressed.
  const switcher = screen.getByRole('group', { name: 'Panel views' });
  const gitBtn = within(switcher).getByRole('button', { name: 'Git' });
  const schedBtn = within(switcher).getByRole('button', { name: 'Schedules' });
  expect(within(switcher).getAllByRole('button')).toHaveLength(2);
  expect(gitBtn).toHaveAttribute('aria-pressed', 'true');
  expect(schedBtn).toHaveTextContent('Schedules');

  // Switch to Schedules: renders docked SchedulesContent scoped to this device & thread.
  fireEvent.click(schedBtn);
  await screen.findByText('schedules dock=true device-a:one');
  expect(screen.getByRole('complementary', { name: 'Schedules' })).toHaveTextContent('schedules dock=true device-a:one');
  expect(schedBtn).toHaveAttribute('aria-pressed', 'true');
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBe('schedules');
  expect(localStorage.getItem('pockymoe.workbench.inspector.last')).toBe('schedules');

  // Pressing the single rail entry again closes the dock, clearing open state but remembering Schedules.
  fireEvent.click(dockBtn);
  expect(screen.queryByRole('complementary')).toBeNull();
  expect(dockBtn).toHaveAttribute('aria-pressed', 'false');
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBeNull();
  expect(localStorage.getItem('pockymoe.workbench.inspector.last')).toBe('schedules');

  // Pressing it once more reopens directly on Schedules.
  fireEvent.click(dockBtn);
  await screen.findByText('schedules dock=true device-a:one');
  expect(screen.getByRole('complementary', { name: 'Schedules' })).toHaveTextContent('schedules dock=true device-a:one');
});

it('switches views with arrow keys, Home and End inside the header switch', () => {
  render(<Harness />);
  fireEvent.click(screen.getByRole('button', { name: 'Thread panel' }));
  const switcher = screen.getByRole('group', { name: 'Panel views' });
  const gitBtn = within(switcher).getByRole('button', { name: 'Git' });
  const schedBtn = within(switcher).getByRole('button', { name: 'Schedules' });

  gitBtn.focus();
  fireEvent.keyDown(switcher, { key: 'ArrowRight' });
  expect(document.activeElement).toBe(schedBtn);
  expect(screen.getByRole('complementary', { name: 'Schedules' })).toBeVisible();

  // Wraps back to Git.
  fireEvent.keyDown(switcher, { key: 'ArrowRight' });
  expect(document.activeElement).toBe(gitBtn);
  expect(screen.getByRole('complementary', { name: 'Git' })).toBeVisible();

  // ArrowLeft wraps to Schedules; Home jumps to Git; End jumps to Schedules.
  fireEvent.keyDown(switcher, { key: 'ArrowLeft' });
  expect(document.activeElement).toBe(schedBtn);
  fireEvent.keyDown(switcher, { key: 'Home' });
  expect(document.activeElement).toBe(gitBtn);
  fireEvent.keyDown(switcher, { key: 'End' });
  expect(document.activeElement).toBe(schedBtn);
});

it('offers file views on both headers but keeps mapped sites owner-only and respects an unsaved file veto', () => {
  const open = vi.fn();
  const closeFiles = vi.fn(() => false);
  function Dock({ owner, files }: { owner: boolean; files: boolean }) {
    const { filesHeaderActions, inspector, toolPanels } = useThreadInspector({
      thread: thread('one'), deviceId: 'device', canManage: owner, gitAvailable: true,
      filesOpen: files, closeFiles, fileDock: { view: 'canvas', open },
      webPreview: { managerOpen: false, manage: vi.fn() },
    });
    return <><button onClick={toolPanels[0]!.onToggle}>Dock</button>{files ? filesHeaderActions : inspector?.actions}</>;
  }
  const view = render(<Dock files={false} owner={false} />);
  fireEvent.click(screen.getByText('Dock'));
  expect(screen.queryByText('Web preview')).toBeNull();
  fireEvent.click(screen.getByText('Canvas'));
  expect(open).toHaveBeenCalledWith('canvas');
  view.rerender(<Dock files owner />);
  expect(screen.getByRole('button', { name: 'Canvas' })).toHaveAttribute('aria-pressed', 'true');
  fireEvent.click(screen.getByText('Preview'));
  expect(open).toHaveBeenCalledWith('preview');
  expect(closeFiles).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText('Web preview'));
  expect(closeFiles).toHaveBeenCalledOnce();
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBeNull();
});

it('shows schedules attention on the single rail entry and on its view in the header switch', async () => {
  vi.mocked(schedulesData.useSchedulesAttention).mockReturnValue({ status: 'failed', label: 'Schedules · run failed' });

  render(<Harness />);
  const dockBtn = await screen.findByRole('button', { name: 'Thread panel · Schedules · run failed' });
  expect(dockBtn).toHaveAttribute('data-attention', 'failed');

  fireEvent.click(dockBtn);
  const switcher = screen.getByRole('group', { name: 'Panel views' });
  expect(within(switcher).getByRole('button', { name: 'Schedules · run failed' })).toHaveAttribute('data-attention', 'failed');
  expect(within(switcher).getByRole('button', { name: 'Git' })).not.toHaveAttribute('data-attention');
});

it('never carries content across threads and falls back cleanly when last view is unavailable', async () => {
  localStorage.setItem('pockymoe.workbench.inspector.last', 'schedules');
  const view = render(<Harness schedulesAvailable={false} />);
  // Schedules unavailable -> falls back to Git.
  fireEvent.click(screen.getByRole('button', { name: 'Thread panel' }));
  expect(await screen.findByText('git device-a:one')).toBeVisible();
  expect(JSON.stringify(localStorage)).not.toContain('device-a');

  view.rerender(<Harness id="two" device="device-b" schedulesAvailable />);
  expect(await screen.findByText('git device-b:two')).toBeVisible();
  expect(screen.queryByText('git device-a:one')).toBeNull();
  expect(screen.getByText('Thread two')).toBeVisible();
  await waitFor(() => expect(screen.getByText('Thread two')).toBeVisible());

  fireEvent.click(screen.getByRole('button', { name: 'Close panel' }));
  expect(screen.queryByRole('complementary')).toBeNull();
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBeNull();
});

it('shares the dock with Files: opening one closes the other', async () => {
  const closeFiles = vi.fn();
  const view = render(<Harness filesOpen closeFiles={closeFiles} />);
  fireEvent.click(screen.getByRole('button', { name: 'Thread panel' }));
  expect(closeFiles).toHaveBeenCalledOnce();
  view.rerender(<Harness closeFiles={closeFiles} />);
  expect(await screen.findByText('git device-a:one')).toBeVisible();
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBe('git');
  view.rerender(<Harness filesOpen closeFiles={closeFiles} />);
  expect(screen.queryByRole('complementary')).toBeNull();
  expect(screen.getByRole('button', { name: 'Thread panel' })).toHaveAttribute('aria-pressed', 'false');
  // Files replaced Git: a reload must not bring Git back.
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBeNull();
});

it('keeps Files and switches nothing when closing Files is refused', () => {
  // ThreadDetailPage refuses when unsaved documents in another workspace would be left.
  const closeFiles = vi.fn(() => false);
  render(<Harness filesOpen closeFiles={closeFiles} />);
  fireEvent.click(screen.getByRole('button', { name: 'Thread panel' }));
  expect(closeFiles).toHaveBeenCalledOnce();
  expect(screen.getByRole('button', { name: 'Thread panel' })).toHaveAttribute('aria-pressed', 'false');
  expect(screen.queryByRole('complementary')).toBeNull();
  expect(localStorage.getItem('pockymoe.workbench.inspector')).toBeNull();
});

it('sets compactHeader only when the header switch replaces the title row', () => {
  function CompactHarness({ schedulesAvailable = true }: { schedulesAvailable?: boolean }) {
    const { toolPanels, inspector } = useThreadInspector({
      thread: thread('one'),
      deviceId: 'device-a',
      canManage: true,
      gitAvailable: true,
      schedulesAvailable,
      filesOpen: false,
      closeFiles: () => {},
    });
    return (
      <>
        <button onClick={toolPanels[0]!.onToggle}>Toggle dock</button>
        {inspector ? <div data-testid="compact-flag">{String(Boolean(inspector.compactHeader))}</div> : null}
      </>
    );
  }
  const view = render(<CompactHarness />);
  fireEvent.click(screen.getByRole('button', { name: 'Toggle dock' }));
  expect(screen.getByTestId('compact-flag')).toHaveTextContent('true');
  view.rerender(<CompactHarness schedulesAvailable={false} />);
  expect(screen.getByTestId('compact-flag')).toHaveTextContent('false');
});
