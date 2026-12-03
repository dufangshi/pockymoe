import { beforeEach, expect, it, vi } from 'vitest';
import { ApiError, fetchAgentBackendAgents, fetchAgentBackendModelsFor, fetchAgentBackendStatus, fetchThreadModels } from '../lib/api';
import { requestThreadPageCatalog, seedRoutePageContext } from './threadPageCatalog';

vi.mock('../lib/api', async original => ({
  ...await original<typeof import('../lib/api')>(),
  fetchAgentBackendAgents: vi.fn(), fetchAgentBackendModelsFor: vi.fn(), fetchAgentBackendStatus: vi.fn(), fetchThreadModels: vi.fn(),
}));
const apiError = (status: number) => new ApiError(status, { code: 'not_found', message: 'Fixture request failed' });
const model = { id: 'thread-model', model: 'thread-model', displayName: 'Thread model', description: '', isDefault: true, hidden: false, supportedReasoningEfforts: [], defaultReasoningEffort: null };
const hostStatus: Awaited<ReturnType<typeof fetchAgentBackendStatus>> = {
  provider: 'acp', displayName: 'Host ACP', description: 'Host-only metadata', enabled: true, isDefault: true,
  status: { state: 'ready', transport: 'stdio', lastStartedAt: null, lastError: null, restartCount: 0 },
  capabilities: {
    sessions: { list: true, read: true, resume: true, importLocal: true },
    turns: { start: true, streamInput: true, steer: true, interrupt: true, compact: true },
    branching: { fork: true, hardRollback: true, resumeAt: true, rewindFiles: true },
    controls: { planMode: true, permissionRequests: true, sandboxMode: true, performanceMode: true, goals: true },
    management: { models: true, mcpStatus: true, skills: true, hooks: true, hookTrust: true, hostConfigFiles: true, providerSettings: true },
    usage: { contextWindow: true, tokenUsage: true, costUsd: true },
  },
  managementSchema: { hostConfigFiles: [{ name: 'host-config', label: 'Host-only config', description: 'Host-only configuration' }], toolboxItems: [], hookCommandTemplates: [], providerConfigFormat: 'json', mcpConfigFormat: 'none', configArchives: true, buildRestart: true },
  installation: { packageName: null, installed: true, installedVersion: 'fixture', latestVersion: null, installCommand: null, updateCommand: null, busy: false, lastError: null },
};
const input: Parameters<typeof requestThreadPageCatalog>[0] = { provider: 'acp', agentId: 'codex', cwd: '/project', threadId: 'thread-one', deviceId: 'device-one', isCurrent: () => true };
const settle = (overrides: Partial<typeof input> = {}) => {
  const { modelRequest, agentRequest, statusRequest } = requestThreadPageCatalog({ ...input, ...overrides });
  return Promise.all([modelRequest, agentRequest, statusRequest]);
};
function expectNoHostDiscovery() {
  expect(fetchAgentBackendAgents).not.toHaveBeenCalled();
  expect(fetchAgentBackendModelsFor).not.toHaveBeenCalled();
  expect(fetchAgentBackendStatus).not.toHaveBeenCalled();
}
beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(fetchThreadModels).mockResolvedValue([model]);
  vi.mocked(fetchAgentBackendAgents).mockResolvedValue([model]);
  vi.mocked(fetchAgentBackendModelsFor).mockResolvedValue([model]);
  vi.mocked(fetchAgentBackendStatus).mockResolvedValue(hostStatus);
});

it('reads the device agents and status for a thread, and falls back to device models after a thread-model 404', async () => {
  vi.mocked(fetchThreadModels).mockRejectedValue(apiError(404));
  expect(await settle()).toEqual([[model], [model], hostStatus]);
  expect(fetchAgentBackendModelsFor).toHaveBeenCalledWith('acp', { agentId: 'codex', cwd: '/project' });
  expect(fetchAgentBackendAgents).toHaveBeenCalledWith('acp');
});
it('uses the thread models when the device answers them', async () => {
  expect(await settle()).toEqual([[model], [model], hostStatus]);
  expect(fetchThreadModels).toHaveBeenCalledWith('thread-one');
  expect(fetchAgentBackendModelsFor).not.toHaveBeenCalled();
});
it('does not fall back on a thread-model server failure', async () => {
  const failure = apiError(500);
  vi.mocked(fetchThreadModels).mockRejectedValue(failure);
  const { modelRequest, agentRequest, statusRequest } = requestThreadPageCatalog(input);
  await expect(modelRequest).rejects.toBe(failure); await agentRequest; await statusRequest;
  expect(fetchAgentBackendModelsFor).not.toHaveBeenCalled();
});
it('suppresses late device requests after navigation changes', async () => {
  vi.mocked(fetchThreadModels).mockRejectedValue(apiError(404));
  expect(await settle({ isCurrent: () => false })).toEqual([[], [], null]);
  expectNoHostDiscovery();
});
it('does not probe without a trusted thread context', async () => {
  expect(await settle({ threadId: undefined })).toEqual([[], [], null]);
  expect(fetchThreadModels).not.toHaveBeenCalled();
  expectNoHostDiscovery();
});
it('seeds thread-scoped catalog immediately for a warm prepared thread without duplicating after detail load', async () => {
  const claimed = { current: 'codex' as 'codex' | 'acp' | null };
  const pending: Promise<unknown>[] = [];
  const loadPageContext = ({ seedThread }: { seedThread: { id: string; provider: 'acp' } }) => {
    claimed.current = seedThread.provider;
    const { modelRequest, agentRequest, statusRequest } = requestThreadPageCatalog({
      ...input,
      threadId: seedThread.id,
      provider: seedThread.provider,
    });
    pending.push(Promise.allSettled([modelRequest, agentRequest, statusRequest]));
  };

  // A cold open clears the claimed provider and leaves loading to loadThreadDetail.
  expect(seedRoutePageContext(claimed, null, loadPageContext)).toBe(false);
  expect(claimed.current).toBeNull();
  expect(fetchThreadModels).not.toHaveBeenCalled();

  // A warm prepared unloaded thread triggers scoped catalog loading immediately,
  // so an auto-resume mutation invalidating loadThreadDetail cannot drop it.
  expect(seedRoutePageContext(claimed, { id: 'created-thread', provider: 'acp' }, loadPageContext)).toBe(true);
  expect(claimed.current).toBe('acp');
  await Promise.all(pending);
  expect(fetchThreadModels).toHaveBeenCalledTimes(1);
  expect(fetchThreadModels).toHaveBeenCalledWith('created-thread');
});
