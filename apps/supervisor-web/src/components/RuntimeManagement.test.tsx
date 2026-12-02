import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { Link, MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { markDeviceResourceCacheStale } from '../lib/useDeviceResource';
import { RuntimeManagement } from './RuntimeManagement';

const api = vi.hoisted(() => ({ request: vi.fn(), relay: true }));
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  request: api.request,
  relayModeActive: () => api.relay,
}));
function mount(path: string) {
  return render(<MemoryRouter initialEntries={[path]}>
    <Link to="/devices/b/workspaces">Device B</Link>
    <Link to="/relay-devices">Devices</Link>
    <RuntimeManagement />
  </MemoryRouter>);
}
beforeEach(() => {
  api.relay = true;
  api.request.mockReset();
  localStorage.setItem('remote-codex-relay-device-id', 'remembered-device');
  api.request.mockImplementation(async (path: string) => path.endsWith('/harnesses') ? [] : {
    runningVersion: path.includes('/devices/b/') ? 'B-version' : 'A-version', canUpdate: true,
  });
});

it('distinguishes a prolonged restart disconnect and recovers without another click', async () => {
  let offline = false, completed = false;
  api.request.mockImplementation(async (path: string) => {
    if (offline) throw new Error('Device offline');
    if (path.endsWith('/harnesses')) return [];
    if (path.endsWith('/jobs')) return {};
    return { runningVersion: '0.12.38', canUpdate: true, job: { phase: completed ? 'completed' : 'restarting', action: 'update' } };
  });
  const view = mount('/devices/a/workspaces');
  await screen.findByText(/Restarting Supervisor/);
  vi.useFakeTimers();
  try {
    // The component's interval was created before fake timers; remount under them.
    view.unmount();
    const next = mount('/devices/a/workspaces');
    await act(async () => {});
    offline = true;
    await act(async () => { await vi.advanceTimersByTimeAsync(35_000); });
    expect(screen.getByText(/Waiting for the device to reconnect/)).toBeVisible();
    expect(screen.getByText(/has not returned yet/)).toBeVisible();
    completed = true; offline = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(2500); });
    expect(screen.getByText(/Update completed/)).toBeVisible();
    expect(screen.queryByText(/Waiting for the device/)).not.toBeInTheDocument();
    next.unmount();
  } finally { vi.useRealTimers(); }
});

it('offers the native migration on the last npm release even when it matches latest', async () => {
  api.request.mockImplementation(async (path: string) => path.endsWith('/harnesses') ? [] : {
    runningVersion: '0.12.77', installedVersion: '0.12.77', latestVersion: '0.12.77', canUpdate: true,
    canRestart: false, nativeMigration: true,
    reason: 'This device still runs from the retired npm package. Update installs the native GitHub runtime and moves its service to it.',
  });
  mount('/devices/a/workspaces');
  expect(await screen.findByRole('button', { name: 'Update' })).toBeEnabled();
  expect(screen.getByText(/retired npm package/)).toBeVisible();
  expect(screen.queryByRole('button', { name: /Restart Supervisor/ })).not.toBeInTheDocument();
});

it('offers repair when npm is old but the running process already matches latest', async () => {
  api.request.mockImplementation(async (path: string) => path.endsWith('/harnesses') ? [] : {
    runningVersion: '0.12.32', installedVersion: '0.12.30', latestVersion: '0.12.32', canUpdate: true,
  });
  mount('/devices/a/workspaces');
  expect(await screen.findByText(/Installed 0.12.30; running 0.12.32/)).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Update' }));
  fireEvent.click(screen.getByRole('button', { name: 'Update' }));
  await waitFor(() => expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/management/supervisor/update', expect.objectContaining({method:'POST'})));
});
// docs/ui-principles.md §13: no English sentence in the Chinese interface.
it.each([
  [{ phase: 'scheduled', action: 'update' }, '已请求更新…'],
  [{ phase: 'preparing', action: 'restart' }, '正在准备重启：保存进行中的任务…'],
  [{ phase: 'completed', action: 'update' }, '更新已完成'],
])('says what a Supervisor job is doing in the reader\'s language: %j', async (job, text) => {
  setLocale('zh-CN', false);
  try {
    api.request.mockImplementation(async (path: string) => path.endsWith('/harnesses') ? [] : { runningVersion: '0.13.41', canUpdate: true, job });
    mount('/devices/a/workspaces');
    expect(await screen.findByText(text)).toBeVisible();
    expect(screen.queryByText(/requested|Preparing|completed/)).toBeNull();
  } finally { setLocale('en', false); }
});
it('explains a failed Supervisor job in the reader\'s language', async () => {
  setLocale('zh-CN', false);
  try {
    api.request.mockImplementation(async (path: string) => path.endsWith('/harnesses') ? [] : { runningVersion: '0.13.41', canUpdate: true, job: { phase: 'rolled-back', action: 'update', error: 'disk full' } });
    mount('/devices/a/workspaces');
    expect(await screen.findByText('上次更新失败，已恢复之前的服务。disk full')).toBeInTheDocument();
    expect(screen.queryByText(/Last update failed/)).toBeNull();
  } finally { setLocale('en', false); }
});
describe('device-scoped runtime settings', () => {
  it('pins requests to the route and discards old device state and late responses', async () => {
    let resolveOld!: (value: unknown) => void;
    api.request.mockImplementation((path: string) => {
      if (path === 'relay/devices/a/api/management/supervisor') return new Promise(resolve => { resolveOld = resolve; });
      return Promise.resolve(path.endsWith('/harnesses') ? [] : {runningVersion:'B-version', canUpdate:true});
    });
    mount('/devices/a/threads/thread-a');
    await waitFor(() => expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/management/harnesses', expect.anything()));
    fireEvent.click(screen.getByRole('link', {name:'Device B'}));
    expect(await screen.findByText('Running B-version')).toBeVisible();
    await act(async () => resolveOld({runningVersion:'OLD-A-version',canUpdate:true}));
    expect(screen.queryByText(/OLD-A-version/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', {name:'Check updates'}));
    await waitFor(() => expect(api.request).toHaveBeenCalledWith('relay/devices/b/api/management/supervisor/check', expect.objectContaining({method:'POST'})));
    fireEvent.click(screen.getByRole('link', {name:'Devices'}));
    // No device on this page and none chosen: nothing to manage, and never the remembered one.
    expect(screen.queryByRole('region', { name: 'Runtime management' })).not.toBeInTheDocument();
    expect(screen.queryByText('Running B-version')).not.toBeInTheDocument();
    expect(api.request.mock.calls.every(([path]) => String(path).startsWith('relay/devices/a/') || String(path).startsWith('relay/devices/b/'))).toBe(true);
  });
});
it('shared device access exposes no restart or update controls', async () => {
  const { ApiError } = await import('../lib/api');
  api.request.mockRejectedValue(new ApiError(403,{code:'forbidden',message:'Owner only'}));
  mount('/devices/a/threads/shared');
  expect(await screen.findByText(/Only the device owner/)).toBeVisible();
  expect(screen.queryByRole('button',{name:/Restart|Check updates|Update/})).not.toBeInTheDocument();
  expect(api.request.mock.calls.every(([,options])=>options.method!=='POST')).toBe(true);
});

it('shows a missing adapter and its install action after a successful base update', async () => {
  api.request.mockImplementation((path: string) => Promise.resolve(path.endsWith('/harnesses') ? [{
    id:'codex', name:'OpenAI Codex', transport:'adapter',
    base:{path:'/usr/local/bin/codex',resolvedPath:'/usr/local/bin/codex',version:'0.154.0',manager:'npm',canUpdate:true},
    adapter:{installed:false,canInstall:true,canUpdate:false,reason:'Executable not found: codex-acp',updateCommand:'npm install --prefix /home/u/.local/share/remote-codex/adapters'},
    job:{state:'completed',action:'update'},
  }] : {}));
  mount('/devices/a/threads/thread-a');
  expect(await screen.findByText('ACP adapter required')).toBeVisible();
  expect(screen.getByText('0.154.0 · npm global package')).toBeVisible();
  expect(screen.getByText(/Not installed/)).toBeVisible();
  expect(screen.queryByText(/^Ready/)).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button',{name:'Install OpenAI Codex adapter'}));
  fireEvent.click(screen.getByRole('button',{name:/^Install$/}));
  await waitFor(()=>expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/management/harnesses/codex',expect.objectContaining({method:'POST',body:JSON.stringify({action:'update',component:'adapter'})})));
});

it('keeps the repair entry visible for an older device returning adapter null', async () => {
  api.request.mockImplementation((path: string) => Promise.resolve(path.endsWith('/harnesses') ? [{id:'codex',name:'OpenAI Codex',transport:'adapter',base:{path:'/usr/bin/codex',resolvedPath:'/usr/bin/codex',version:'0.150.0',manager:'npm',canUpdate:true},adapter:null}] : {}));
  mount('/devices/a/threads/thread-a');
  expect(await screen.findByText(/Adapter not detected/)).toBeVisible();
  const install=await screen.findByRole('button',{name:'Install OpenAI Codex adapter'});
  expect(install).toBeVisible();
  fireEvent.click(install);
  fireEvent.click(screen.getByRole('button',{name:/^Install$/}));
  await waitFor(()=>expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/agent-runtimes/acp/install?agentId=codex',expect.objectContaining({method:'POST'})));
});

it('explains a command missing from PATH and blocks the adapter until it is installed', async () => {
  api.request.mockImplementation((path: string) => Promise.resolve(path.endsWith('/harnesses') ? [{
    id:'codex', name:'OpenAI Codex', transport:'adapter', baseCommand:'codex', adapterCommand:'codex-acp',
    base:{installed:false,canInstall:true,canUpdate:false,path:'',resolvedPath:'',manager:'pockymoe',reason:''},
    adapter:{installed:true,canInstall:true,canUpdate:true,version:'2.1.1',manager:'pockymoe',path:'/home/u/.local/share/remote-codex/adapters/bin/codex-acp',resolvedPath:'/x'},
    job:{state:'failed',action:'update',component:'adapter',error:'Install the base agent first: codex'},
  }] : {}));
  mount('/devices/a/threads/thread-a');
  const components = await screen.findByRole('list', {name:'OpenAI Codex components'});
  expect(components).toHaveTextContent('Command-line toolcodex');
  expect(components).toHaveTextContent('2.1.1 · Managed by Pockymoe');
  expect(screen.getByText(/cannot find codex on its PATH/)).toBeVisible();
  // The adapter's Update stays greyed; the mark after it says why.
  expect(screen.getByRole('button',{name:'Update OpenAI Codex adapter'})).toBeDisabled();
  fireEvent.click(within(components).getByRole('button',{name:'Why it is unavailable'}));
  expect(screen.getByRole('dialog',{name:'Why it is unavailable'})).toHaveTextContent('Install the command-line tool first.');
  expect(screen.getByRole('button',{name:'Install OpenAI Codex'})).toBeEnabled();
  expect(screen.queryByRole('button',{name:'Restart OpenAI Codex'})).not.toBeInTheDocument();
  expect(screen.getByText('Last operation failed: Install the base agent first: codex')).toHaveAttribute('role','alert');
  expect(screen.getByRole('button',{name:'OpenAI Codex'})).toHaveAttribute('title','Not installed');
});

it('installs DSH as one managed package with no separate adapter', async () => {
  api.request.mockImplementation((path: string) => Promise.resolve(path.endsWith('/harnesses') ? [{
    id:'deepseek', name:'DeepSeek Harness', transport:'native', baseCommand:'dsh',
    base:{installed:false,canInstall:true,canUpdate:false,path:'',resolvedPath:'',manager:'pockymoe',reason:''},
    adapter:null,
  }] : {}));
  mount('/devices/a/threads/thread-a');
  fireEvent.click(await screen.findByRole('button',{name:'DeepSeek Harness'}));
  const install = await screen.findByRole('button',{name:'Install DeepSeek Harness'});
  expect(install).toBeEnabled();
  expect(screen.queryByRole('button',{name:/DeepSeek Harness adapter/})).not.toBeInTheDocument();
  fireEvent.click(install);
  fireEvent.click(screen.getByRole('button',{name:/^Install$/}));
  await waitFor(()=>expect(api.request).toHaveBeenCalledWith('relay/devices/a/api/management/harnesses/deepseek',expect.objectContaining({method:'POST',body:JSON.stringify({action:'install',component:'base'})})));
});

it('lets a pockymoe-managed DSH update in place and open its embedded console', async () => {
  api.request.mockImplementation((path: string) => {
    if (path.endsWith('/harnesses')) {
      return Promise.resolve([{
        id:'deepseek', name:'DeepSeek Harness', transport:'native', baseCommand:'dsh',
        base:{path:'/home/u/.local/share/remote-codex/harnesses/bin/dsh',resolvedPath:'/home/u/.local/share/remote-codex/harnesses/lib/node_modules/@deepseek-ai/dsh/lib/bin.js',version:'0.2.1-rc.2',manager:'pockymoe',canUpdate:true,updateCommand:'npm install --global --prefix /home/u/.local/share/remote-codex/harnesses @deepseek-ai/dsh@latest --no-audit --no-fund'},
        adapter:null,
      }]);
    }
    if (path.endsWith('/harnesses/deepseek/console')) {
      return Promise.resolve({ console: { port: 4545, path: '/' } });
    }
    return Promise.resolve({});
  });
  mount('/devices/a/threads/thread-a');
  fireEvent.click(await screen.findByRole('button',{name:'DeepSeek Harness'}));
  const components = await screen.findByRole('list', {name:'DeepSeek Harness components'});
  expect(components).toHaveTextContent('0.2.1-rc.2 · Managed by Pockymoe');
  expect(screen.getByRole('button',{name:'Update DeepSeek Harness'})).toBeEnabled();
  const openBtn = screen.getByRole('button',{name:'Open console'});
  expect(openBtn).toBeEnabled();
  fireEvent.click(openBtn);
  expect(await screen.findByTestId('dsh-console-sheet')).toBeVisible();
  await waitFor(() =>
    expect(api.request).toHaveBeenCalledWith(
      'relay/devices/a/api/management/harnesses/deepseek/console',
      expect.objectContaining({ method: 'POST', body: '{}' }),
    ),
  );
});

describe('non-popping harness loading and separate supervisor read', () => {
  it('shows a skeleton with no hard-coded chips on first load, and renders Supervisor without waiting for harnesses', async () => {
    let resolveHarnesses!: (value: unknown) => void;
    api.request.mockImplementation((path: string) => {
      if (path.endsWith('/harnesses')) return new Promise(resolve => { resolveHarnesses = resolve; });
      return Promise.resolve({ runningVersion: '0.14.6', canUpdate: true });
    });
    mount('/devices/a/workspaces');
    // Fast supervisor answer renders immediately without waiting for slow harnesses.
    expect(await screen.findByText('Running 0.14.6')).toBeVisible();
    expect(screen.getByTestId('settings-skeleton')).toBeVisible();
    for (const fake of ['Codex', 'Claude Code', 'Gemini CLI', 'Grok Build']) {
      expect(screen.queryByRole('button', { name: fake })).toBeNull();
    }

    await act(async () => {
      resolveHarnesses([
        { id: 'opencode', name: 'OpenCode', transport: 'acp', base: { installed: true, path: '/bin/opencode', resolvedPath: '/bin/opencode', manager: 'npm', canUpdate: false }, adapter: null },
        { id: 'deepseek', name: 'DeepSeek Harness', transport: 'native', base: { installed: true, path: '/bin/dsh', resolvedPath: '/bin/dsh', manager: 'pockymoe', canUpdate: true }, adapter: null },
      ]);
    });
    expect(screen.queryByTestId('settings-skeleton')).toBeNull();
    // Defaults to the first harness in the device's order when codex is absent.
    expect(screen.getByRole('button', { name: 'OpenCode' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('list', { name: 'OpenCode components' })).toBeVisible();
  });

  it('renders the cached harness list and remembered selection immediately on remount', async () => {
    const list = [
      { id: 'claude', name: 'Claude Code', transport: 'adapter', base: { installed: true, path: '/bin/claude', resolvedPath: '/bin/claude', manager: 'npm', canUpdate: false }, adapter: { installed: true, path: '/bin/a', resolvedPath: '/bin/a', manager: 'pockymoe', canUpdate: false } },
      { id: 'deepseek', name: 'DeepSeek Harness', transport: 'native', base: { installed: true, path: '/bin/dsh', resolvedPath: '/bin/dsh', manager: 'pockymoe', canUpdate: false }, adapter: null },
    ];
    let resolveRefresh!: (value: unknown) => void;
    let harnessCalls = 0;
    api.request.mockImplementation((path: string) => {
      if (path.endsWith('/harnesses')) {
        harnessCalls += 1;
        return harnessCalls === 1 ? Promise.resolve(list) : new Promise(resolve => { resolveRefresh = resolve; });
      }
      return Promise.resolve({ runningVersion: '0.14.6', canUpdate: true });
    });

    const first = render(<MemoryRouter initialEntries={['/devices/a/workspaces']}><RuntimeManagement view="harnesses" /></MemoryRouter>);
    fireEvent.click(await screen.findByRole('button', { name: 'DeepSeek Harness' }));
    expect(screen.getByRole('button', { name: 'DeepSeek Harness' })).toHaveAttribute('aria-pressed', 'true');
    expect(harnessCalls).toBe(1);
    first.unmount();

    // Reopening while fresh renders cached chips + remembered harness at once with no duplicate request.
    const fresh = render(<MemoryRouter initialEntries={['/devices/a/workspaces']}><RuntimeManagement view="harnesses" /></MemoryRouter>);
    expect(screen.queryByTestId('settings-skeleton')).toBeNull();
    expect(screen.getByRole('button', { name: 'DeepSeek Harness' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('list', { name: 'DeepSeek Harness components' })).toBeVisible();
    expect(harnessCalls).toBe(1);
    fresh.unmount();

    // Once stale, reopening still renders cached chips at once while refreshing in the background.
    markDeviceResourceCacheStale('a', 'management/harnesses');
    render(<MemoryRouter initialEntries={['/devices/a/workspaces']}><RuntimeManagement view="harnesses" /></MemoryRouter>);
    expect(screen.queryByTestId('settings-skeleton')).toBeNull();
    expect(screen.getByRole('button', { name: 'DeepSeek Harness' })).toHaveAttribute('aria-pressed', 'true');
    expect(harnessCalls).toBe(2);
    await act(async () => { resolveRefresh(list); });
    expect(screen.getByRole('button', { name: 'DeepSeek Harness' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('requests no harnesses in device or supervisor views', async () => {
    const deviceView = render(<MemoryRouter initialEntries={['/devices/a/workspaces']}><RuntimeManagement view="device" /></MemoryRouter>);
    expect(await screen.findByText('Running A-version')).toBeVisible();
    expect(api.request.mock.calls.some(([path]) => String(path).endsWith('/harnesses'))).toBe(false);
    deviceView.unmount();

    api.request.mockClear();
    render(<MemoryRouter initialEntries={['/devices/a/workspaces']}><RuntimeManagement view="supervisor" /></MemoryRouter>);
    expect(await screen.findByText('Running A-version')).toBeVisible();
    expect(api.request.mock.calls.some(([path]) => String(path).endsWith('/harnesses'))).toBe(false);
  });
});

describe('Antigravity file sign-in storage setting', () => {
  const makeAntigravity = (
    fileTokenStorage: {
      enabled: boolean;
      path: string;
      fileExists: boolean;
      location: 'keyring' | 'file' | 'both' | 'none';
      signInRequiredForFileMode: boolean;
      envVarIgnored: boolean;
    },
    job?: Record<string, unknown>,
  ) => ({
    id: 'antigravity',
    name: 'Google Antigravity',
    transport: 'native',
    baseCommand: 'agy',
    signInCommand: 'agy acp --login',
    base: {
      installed: true,
      path: '/home/owner/.local/bin/agy',
      resolvedPath: '/home/owner/.local/bin/agy',
      version: '1.5.21',
      manager: 'native',
      canUpdate: false,
    },
    adapter: null,
    fileTokenStorage,
    ...(job ? { job } : {}),
  });

  it('defaults off, toggles via PATCH, shows keyring one-time sign-in prompt and Sign in button', async () => {
    const initial = makeAntigravity({
      enabled: false,
      path: '/home/owner/.gemini/antigravity-cli/antigravity-oauth-token',
      fileExists: false,
      location: 'keyring',
      signInRequiredForFileMode: false,
      envVarIgnored: false,
    });
    const afterEnable = {
      ...initial.fileTokenStorage,
      enabled: true,
      signInRequiredForFileMode: true,
    };
    api.request.mockImplementation(async (path: string, init?: RequestInit) => {
      if (path.endsWith('/harnesses')) return [initial];
      if (path.endsWith('/harnesses/antigravity/settings') && init?.method === 'PATCH') {
        expect(JSON.parse(String(init.body))).toEqual({ fileTokenStorage: true });
        return afterEnable;
      }
      return { runningVersion: '0.14.15', canUpdate: true };
    });

    render(
      <MemoryRouter initialEntries={['/devices/a/workspaces']}>
        <RuntimeManagement view="harnesses" />
      </MemoryRouter>,
    );

    const toggle = await screen.findByRole('switch', {
      name: 'Keep sign-in in a file (lets isolated environments use it)',
    });
    expect(toggle).not.toBeChecked();
    expect(screen.getByText(/OAuth token with broad Google Cloud access/)).toBeVisible();
    expect(screen.getByTestId('antigravity-signin-location')).toHaveTextContent('OS keyring');
    expect(screen.queryByTestId('antigravity-file-signin-required')).toBeNull();

    fireEvent.click(toggle);
    await waitFor(() =>
      expect(api.request).toHaveBeenCalledWith(
        'relay/devices/a/api/management/harnesses/antigravity/settings',
        expect.objectContaining({ method: 'PATCH' }),
      ),
    );
    expect(await screen.findByText('Saved')).toBeVisible();
    expect(toggle).toBeChecked();
    expect(screen.getByTestId('antigravity-file-signin-required')).toHaveTextContent(
      'File mode cannot see your existing keyring sign-in. Sign in once to save credentials to the file.',
    );
    const signInBtn = screen.getByTestId('antigravity-file-signin-action');
    expect(signInBtn).toBeVisible();
  });

  it.each([
    ['keyring', 'OS keyring'],
    ['file', 'File'],
    ['both', 'OS keyring and file'],
    ['none', 'Not signed in'],
  ] as const)('displays storage location %s as %s', async (location, label) => {
    const harness = makeAntigravity({
      enabled: location === 'file' || location === 'both',
      path: '/home/owner/.gemini/antigravity-cli/antigravity-oauth-token',
      fileExists: location === 'file' || location === 'both',
      location,
      signInRequiredForFileMode: false,
      envVarIgnored: false,
    });
    api.request.mockImplementation(async (path: string) =>
      path.endsWith('/harnesses') ? [harness] : { runningVersion: '0.14.15', canUpdate: true },
    );
    render(
      <MemoryRouter initialEntries={['/devices/a/workspaces']}>
        <RuntimeManagement view="harnesses" />
      </MemoryRouter>,
    );
    expect(await screen.findByTestId('antigravity-signin-location')).toHaveTextContent(label);
  });

  it('surfaces envVarIgnored warning and renders Chinese copy cleanly in zh-CN', async () => {
    setLocale('zh-CN', false);
    try {
      const harness = makeAntigravity(
        {
          enabled: true,
          path: '/home/owner/.gemini/antigravity-cli/antigravity-oauth-token',
          fileExists: false,
          location: 'keyring',
          signInRequiredForFileMode: true,
          envVarIgnored: true,
        },
        { state: 'completed', action: 'signIn', signedIn: true, fileStorageIgnored: true },
      );
      api.request.mockImplementation(async (path: string) =>
        path.endsWith('/harnesses') ? [harness] : { runningVersion: '0.14.15', canUpdate: true },
      );
      render(
        <MemoryRouter initialEntries={['/devices/a/workspaces']}>
          <RuntimeManagement view="harnesses" />
        </MemoryRouter>,
      );
      expect(await screen.findByRole('switch', { name: '将登录保存在文件中（供隔离环境使用）' })).toBeChecked();
      expect(screen.getByTestId('antigravity-signin-location')).toHaveTextContent('系统密钥环');
      expect(screen.getByRole('alert')).toHaveTextContent(/AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true/);
      expect(screen.queryByText(/Keep sign-in in a file|File mode cannot see/)).toBeNull();
    } finally {
      setLocale('en', false);
    }
  });
});
