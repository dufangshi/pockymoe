import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ShellEventEnvelope, SupervisorSocketClientEnvelope } from '@pockymoe/shared';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { RuntimeManagement } from './RuntimeManagement';
import { HarnessSignInDialog } from './HarnessSignInDialog';

interface MockShellConnection {
  handlers: {
    onConnected?: (event: { type: 'supervisor.connected'; timestamp: string }) => void;
    onShellEvent?: (event: ShellEventEnvelope) => void;
  };
  target?: { deviceId: string | null; threadId: string | null } | undefined;
  sent: SupervisorSocketClientEnvelope[];
  closed: boolean;
  emitConnected: () => void;
  emitEvent: (event: ShellEventEnvelope) => void;
}

const mockSockets = vi.hoisted(() => ({ list: [] as MockShellConnection[] }));
const api = vi.hoisted(() => ({ request: vi.fn(), socket: vi.fn() }));

vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  request: api.request,
  connectShellSocket: api.socket,
  relayModeActive: () => true,
}));

const terminal = vi.hoisted(() => ({ exit: () => {} }));
vi.mock('@pockymoe/thread-ui', async (original) => ({
  ...(await original<typeof import('@pockymoe/thread-ui')>()),
  SingleShellTerminal: ({
    shell,
    onExit,
    shellAdapter,
  }: {
    shell: { id: string };
    onExit: () => void;
    shellAdapter: { connectSocket: (handlers: object) => unknown };
  }) => {
    terminal.exit = onExit;
    return (
      <div data-testid="terminal" data-shell={shell.id}>
        <button type="button" onClick={() => shellAdapter.connectSocket({})}>
          attach
        </button>
      </div>
    );
  },
}));

function installMockSocketFactory() {
  api.socket.mockImplementation(
    (
      handlers: MockShellConnection['handlers'] = {},
      target?: { deviceId: string | null; threadId: string | null },
    ) => {
      const sent: SupervisorSocketClientEnvelope[] = [];
      const listeners = new Map<string, Set<() => void>>();
      const conn: MockShellConnection = {
        handlers,
        target,
        sent,
        closed: false,
        emitConnected() {
          handlers.onConnected?.({
            type: 'supervisor.connected',
            timestamp: new Date().toISOString(),
          });
        },
        emitEvent(event) {
          handlers.onShellEvent?.(event);
        },
      };
      mockSockets.list.push(conn);
      return {
        socket: {
          readyState: WebSocket.OPEN,
          addEventListener(type: string, cb: () => void) {
            if (!listeners.has(type)) listeners.set(type, new Set());
            listeners.get(type)!.add(cb);
          },
          removeEventListener(type: string, cb: () => void) {
            listeners.get(type)?.delete(cb);
          },
          close() {
            conn.closed = true;
            listeners.get('close')?.forEach((cb) => cb());
          },
        },
        send(message: SupervisorSocketClientEnvelope) {
          sent.push(message);
        },
      };
    },
  );
}

const codex = (signInRequired: string | null) => ({
  id: 'codex',
  name: 'Codex',
  transport: 'adapter',
  baseCommand: 'codex',
  adapterCommand: 'codex-acp',
  signInCommand: 'codex login --device-auth',
  signInRequired,
  base: {
    installed: true,
    path: '/usr/bin/codex',
    resolvedPath: '/usr/bin/codex',
    manager: 'manual',
    canUpdate: false,
  },
  adapter: {
    installed: true,
    path: '/usr/bin/codex-acp',
    resolvedPath: '/usr/bin/codex-acp',
    manager: 'pockymoe',
    canUpdate: true,
  },
});

let harnesses: unknown[];
let jobs: Record<string, unknown>;
let shellSeq = 0;

beforeEach(() => {
  setLocale('en', false);
  api.request.mockReset();
  api.socket.mockReset();
  mockSockets.list.length = 0;
  shellSeq = 0;
  installMockSocketFactory();
  harnesses = [codex('Sign-in required: OpenAI Codex is not signed in.')];
  jobs = {};
  api.request.mockImplementation(async (path: string) => {
    if (path.endsWith('/management/harnesses')) return harnesses;
    if (path.endsWith('/management/jobs')) return jobs;
    if (path.endsWith('/shells/sign-in')) {
      shellSeq += 1;
      return {
        agentId: 'codex',
        command: 'codex login --device-auth',
        shell: { id: `login-${shellSeq}`, status: 'running' },
      };
    }
    if (path.includes('/shells/')) return {};
    return { runningVersion: '0.14.16', canUpdate: false };
  });
});

afterEach(() => {
  vi.useRealTimers();
});

function mountManagement() {
  return render(
    <MemoryRouter>
      <RuntimeManagement view="harnesses" deviceId="a" />
    </MemoryRouter>,
  );
}

describe('RuntimeManagement sign-in entry points', () => {
  it('offers Sign in for a harness with a sign-in command, highlighted when it needs one', async () => {
    mountManagement();
    const button = await screen.findByRole('button', { name: 'Sign in to Codex' });
    expect(button).toHaveClass('harness-sign-in-needed');
    expect(button).toHaveAttribute('title', 'codex login --device-auth');
    expect(screen.getByText('Sign-in needed')).toBeVisible();
  });

  it('a signed-in harness keeps a plain Sign in; one without a command has none', async () => {
    harnesses = [
      codex(null),
      { ...codex(null), id: 'deepseek', name: 'DeepSeek', signInCommand: null },
    ];
    mountManagement();
    const button = await screen.findByRole('button', { name: 'Sign in to Codex' });
    expect(button).not.toHaveClass('harness-sign-in-needed');
    fireEvent.click(screen.getByRole('button', { name: 'DeepSeek' }));
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: /^Sign in to/ })).toBeNull(),
    );
  });

  it('closing the window ends a sign-in that is still running', async () => {
    mountManagement();
    fireEvent.click(await screen.findByRole('button', { name: 'Sign in to Codex' }));
    const dialog = await screen.findByRole('dialog', { name: 'Sign in to Codex' });
    await waitFor(() => expect(mockSockets.list.length).toBeGreaterThan(0));
    fireEvent.click(dialog.querySelector('[data-dialog-cancel]')!);
    await waitFor(() =>
      expect(api.request).toHaveBeenCalledWith(
        'relay/devices/a/api/shells/login-1/terminate',
        { method: 'POST' },
      ),
    );
    expect(screen.queryByRole('dialog', { name: 'Sign in to Codex' })).toBeNull();
  });

  it('says why a sign-in could not start and offers Retry', async () => {
    api.request.mockImplementation(async (path: string) => {
      if (path.endsWith('/management/harnesses')) return harnesses;
      if (path.endsWith('/shells/sign-in')) throw new Error('Executable not found: codex');
      return { runningVersion: '0.14.16', canUpdate: false };
    });
    mountManagement();
    fireEvent.click(await screen.findByRole('button', { name: 'Sign in to Codex' }));
    const dialog = await screen.findByRole('dialog', { name: 'Sign in to Codex' });
    expect(await within(dialog).findByText('Unable to start the sign-in.')).toBeVisible();
    expect(within(dialog).getByRole('button', { name: 'Retry' })).toBeVisible();
  });
});

describe('HarnessSignInDialog card flow', () => {
  it('renders Codex link, copy buttons, large code, live countdown, folded Details, and transitions to Signed in', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText, readText: vi.fn() },
      configurable: true,
    });

    mountManagement();
    fireEvent.click(await screen.findByRole('button', { name: 'Sign in to Codex' }));
    const dialog = await screen.findByRole('dialog', { name: 'Sign in to Codex' });
    expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/shells/sign-in', {
      method: 'POST',
      body: JSON.stringify({ agentId: 'codex' }),
    });

    // Wait for stream socket to open on the right device outside any thread.
    await waitFor(() => expect(mockSockets.list.length).toBe(1));
    const stream = mockSockets.list[0]!;
    expect(stream.target).toEqual({ deviceId: 'a', threadId: null });

    act(() => {
      stream.emitConnected();
    });
    expect(stream.sent[0]).toEqual({
      type: 'shell.attach',
      shellId: 'login-1',
      cols: 120,
      rows: 30,
    });

    act(() => {
      stream.emitEvent({
        type: 'shell.connected',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: { viewerId: 'viewer-1' },
      });
      stream.emitEvent({
        type: 'shell.output',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: {
          data: [
            '1. Open this link in your browser and sign in to your account',
            '   https://auth.openai.com/codex/device',
            '',
            '2. Enter this one-time code (expires in 15 minutes)',
            '   EG5M-8MQVY',
          ].join('\r\n'),
        },
      });
    });

    // Verified HTTPS link button + copy link + large code + copy code + countdown.
    const link = await within(dialog).findByRole('link', { name: 'Open sign-in page' });
    expect(link).toHaveAttribute('href', 'https://auth.openai.com/codex/device');
    expect(link).toHaveAttribute('target', '_blank');
    expect(within(dialog).getByTestId('harness-sign-in-code')).toHaveTextContent('EG5M-8MQVY');
    expect(within(dialog).getByTestId('harness-sign-in-countdown')).toHaveTextContent(
      /Expires in 1[45]:\d\d/,
    );

    // Details is folded by default while card steps are recognized.
    const detailsToggle = within(dialog).getByRole('button', { name: /Details/i });
    expect(detailsToggle).toHaveAttribute('aria-expanded', 'false');
    expect(within(dialog).queryByTestId('terminal')).toBeNull();

    // Shared CopyButton copies the link and the code cleanly.
    fireEvent.click(within(dialog).getByRole('button', { name: 'Copy link' }));
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith('https://auth.openai.com/codex/device'),
    );
    fireEvent.click(within(dialog).getByRole('button', { name: 'Copy code' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('EG5M-8MQVY'));

    // Expanding Details mounts the live terminal on the same device.
    fireEvent.click(detailsToggle);
    expect(detailsToggle).toHaveAttribute('aria-expanded', 'true');
    expect(await within(dialog).findByTestId('terminal')).toHaveAttribute('data-shell', 'login-1');

    // Shell exits -> checking -> signed in!
    jobs = { codex: { action: 'signIn', state: 'running' } };
    act(() => {
      stream.emitEvent({
        type: 'shell.exited',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: { threadId: '', state: 'exited' },
      });
    });

    expect(await within(dialog).findByText(/Checking the sign-in/)).toBeVisible();
    jobs = { codex: { action: 'signIn', state: 'completed', signedIn: true } };
    harnesses = [codex(null)];
    expect(
      await within(dialog).findByText('Signed in to Codex', {}, { timeout: 3000 }),
    ).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: 'Done' }));
    expect(api.request).not.toHaveBeenCalledWith(
      expect.stringContaining('/terminate'),
      expect.anything(),
    );
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Sign in to Codex' })).not.toHaveClass(
        'harness-sign-in-needed',
      ),
    );
  });

  it('supports Paste and Submit into shell.input for authorization-code flows (Claude / Gemini / Antigravity)', async () => {
    const readText = vi.fn().mockResolvedValue('auth-code-998877');
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: vi.fn(), readText },
      configurable: true,
    });

    api.request.mockImplementation(async (path: string) => {
      if (path.endsWith('/shells/sign-in')) {
        return {
          agentId: 'claude',
          command: 'claude auth login',
          shell: { id: 'login-claude', status: 'running' },
        };
      }
      if (path.endsWith('/management/jobs')) return jobs;
      return {};
    });

    render(
      <HarnessSignInDialog
        deviceId="dev-1"
        agentId="claude"
        name="Claude Agent"
        onClose={vi.fn()}
      />,
    );

    const dialog = await screen.findByRole('dialog', { name: 'Sign in to Claude Agent' });
    await waitFor(() => expect(mockSockets.list.length).toBe(1));
    const stream = mockSockets.list[0]!;

    act(() => {
      stream.emitConnected();
      stream.emitEvent({
        type: 'shell.connected',
        shellId: 'login-claude',
        timestamp: new Date().toISOString(),
        payload: { viewerId: 'v-claude' },
      });
      stream.emitEvent({
        type: 'shell.output',
        shellId: 'login-claude',
        timestamp: new Date().toISOString(),
        payload: {
          data: [
            "Browser didn't open? Use the URL below to sign in",
            'https://claude.ai/oauth/authorize?client_id=abc&state=123',
            'Paste code here if prompted >',
          ].join('\n'),
        },
      });
    });

    const openLink = await within(dialog).findByRole('link', { name: 'Open sign-in page' });
    expect(openLink).toHaveAttribute(
      'href',
      'https://claude.ai/oauth/authorize?client_id=abc&state=123',
    );

    fireEvent.click(within(dialog).getByRole('button', { name: 'Paste' }));
    const input = within(dialog).getByRole('textbox', { name: 'Paste the code from the browser' });
    await waitFor(() => expect(input).toHaveValue('auth-code-998877'));

    fireEvent.click(within(dialog).getByRole('button', { name: 'Submit' }));
    expect(stream.sent).toContainEqual({
      type: 'shell.input',
      shellId: 'login-claude',
      viewerId: 'v-claude',
      data: 'auth-code-998877\r',
    });
    expect(
      within(dialog).getByText('Code submitted. Waiting for sign-in to complete…'),
    ).toBeVisible();
  });

  it('shows the CLI last lines and a working Retry button when sign-in fails', async () => {
    render(
      <HarnessSignInDialog deviceId="dev-1" agentId="codex" name="Codex" onClose={vi.fn()} />,
    );
    const dialog = await screen.findByRole('dialog', { name: 'Sign in to Codex' });
    await waitFor(() => expect(mockSockets.list.length).toBe(1));
    const stream = mockSockets.list[0]!;

    jobs = {
      codex: {
        action: 'signIn',
        state: 'completed',
        signedIn: false,
        message: 'Codex is still not signed in.',
      },
    };

    act(() => {
      stream.emitConnected();
      stream.emitEvent({
        type: 'shell.connected',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: { viewerId: 'v-1' },
      });
      stream.emitEvent({
        type: 'shell.output',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: {
          data: 'Error: device authorization timed out\nPlease try again.\n',
        },
      });
      stream.emitEvent({
        type: 'shell.exited',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: { threadId: '', state: 'exited' },
      });
    });

    expect(
      await within(dialog).findByText('Sign-in did not finish', {}, { timeout: 3000 }),
    ).toBeVisible();
    expect(within(dialog).getByTestId('harness-sign-in-tail')).toHaveTextContent(
      'Error: device authorization timed out',
    );

    // Retry starts a fresh sign-in shell.
    fireEvent.click(within(dialog).getByRole('button', { name: 'Retry' }));
    await waitFor(() => expect(shellSeq).toBe(2));
    await waitFor(() => expect(mockSockets.list.length).toBe(2));
  });

  it('keeps the terminal open as fallback for unrecognized output and never promotes untrusted URLs', async () => {
    render(
      <HarnessSignInDialog deviceId="dev-1" agentId="codex" name="Codex" onClose={vi.fn()} />,
    );
    const dialog = await screen.findByRole('dialog', { name: 'Sign in to Codex' });
    await waitFor(() => expect(mockSockets.list.length).toBe(1));
    const stream = mockSockets.list[0]!;

    act(() => {
      stream.emitConnected();
      stream.emitEvent({
        type: 'shell.connected',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: { viewerId: 'v-1' },
      });
      stream.emitEvent({
        type: 'shell.output',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: {
          data: 'Open https://evil-phish.example/codex/device to sign in\n',
        },
      });
    });

    // Never promoted to a link button; warning shown; Details opens automatically.
    expect(within(dialog).queryByRole('link', { name: 'Open sign-in page' })).toBeNull();
    expect(within(dialog).getByTestId('harness-sign-in-untrusted-warning')).toBeVisible();
    await waitFor(
      () => expect(within(dialog).getByTestId('terminal')).toBeVisible(),
      { timeout: 1500 },
    );
  });

  it('ticks the countdown down and shows the expired state with Retry when time runs out', async () => {
    vi.useFakeTimers();
    render(
      <HarnessSignInDialog deviceId="dev-1" agentId="codex" name="Codex" onClose={vi.fn()} />,
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const dialog = screen.getByRole('dialog', { name: 'Sign in to Codex' });
    const stream = mockSockets.list[0]!;
    act(() => {
      stream.emitConnected();
      stream.emitEvent({
        type: 'shell.connected',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: { viewerId: 'v-1' },
      });
      stream.emitEvent({
        type: 'shell.output',
        shellId: 'login-1',
        timestamp: new Date().toISOString(),
        payload: {
          data: [
            '1. Open https://auth.openai.com/codex/device',
            '2. Enter this one-time code (expires in 2 seconds)',
            '   EG5M-8MQVY',
          ].join('\n'),
        },
      });
    });

    expect(within(dialog).getByTestId('harness-sign-in-countdown')).toHaveTextContent(
      'Expires in 0:02',
    );
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(within(dialog).getByTestId('harness-sign-in-countdown')).toHaveTextContent(
      'Expires in 0:01',
    );
    act(() => {
      vi.advanceTimersByTime(1500);
    });
    expect(
      within(dialog).getByText('Code expired. Retry to request a new code.'),
    ).toBeVisible();
    expect(within(dialog).getByRole('button', { name: 'Retry' })).toBeVisible();
  });
});

describe('HarnessSignInDialog in a personal setup (docs/device-profiles.md#sign-in-terminal)', () => {
  it('starts, ends and checks the sign-in only through /api/profile', async () => {
    let profileJob: unknown = { action: 'signIn', state: 'running' };
    api.request.mockImplementation(async (path: string) => {
      if (path.endsWith('/profile/sign-in')) return { agentId: 'claude', command: 'claude /login', shell: { id: 'p-1', status: 'running' } };
      if (path.endsWith('/profile')) return { kind: 'person', state: 'active', harnesses: [{ id: 'claude', job: profileJob }], git: {} };
      return {};
    });
    const closed = vi.fn();
    render(<MemoryRouter><HarnessSignInDialog deviceId="a" agentId="claude" name="Claude" route="profile" onClose={closed} /></MemoryRouter>);
    const dialog = await screen.findByRole('dialog', { name: 'Sign in to Claude' });
    expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/profile/sign-in', { method: 'POST', body: JSON.stringify({ agentId: 'claude' }) });
    await waitFor(() => expect(mockSockets.list.length).toBe(1));
    act(() => {
      mockSockets.list[0]!.emitEvent({ type: 'shell.exited', shellId: 'p-1', timestamp: new Date().toISOString(), payload: { threadId: '', state: 'exited' } });
    });
    expect(await within(dialog).findByText(/Checking the sign-in/)).toBeVisible();
    profileJob = { action: 'signIn', state: 'completed', signedIn: true };
    expect(await within(dialog).findByText('Signed in to Claude', {}, { timeout: 3000 })).toBeVisible();
    // The owner's routes are never asked.
    // (An earlier test's window may still end its own sign-in late; count from this one's start.)
    const all = api.request.mock.calls.map((call) => String(call[0]));
    const paths = all.slice(all.indexOf('relay/devices/a/api/profile/sign-in'));
    expect(paths.filter((path) => path.startsWith('relay/devices/a/') && (path.includes('/shells/') || path.includes('/management/')))).toEqual([]);
  });

  it('closing a running setup sign-in ends it with DELETE /api/profile/sign-in/{id}', async () => {
    api.request.mockImplementation(async (path: string) => {
      if (path.endsWith('/profile/sign-in')) return { agentId: 'github-cli', command: 'gh auth login', shell: { id: 'p-2', status: 'running' } };
      return {};
    });
    render(<MemoryRouter><HarnessSignInDialog deviceId="a" agentId="github-cli" name="GitHub CLI" route="profile" onClose={() => {}} /></MemoryRouter>);
    const dialog = await screen.findByRole('dialog', { name: 'Sign in to GitHub CLI' });
    await waitFor(() => expect(mockSockets.list.length).toBe(1));
    fireEvent.click(dialog.querySelector('[data-dialog-cancel]')!);
    await waitFor(() => expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/profile/sign-in/p-2', { method: 'DELETE' }));
  });
});
