import type { AgentBackendIdDto, ModelOptionDto } from '@pockymoe/shared';
import { ApiError, fetchAgentBackendAgents, fetchAgentBackendModelsFor, fetchAgentBackendStatus, fetchThreadModels } from '../lib/api';
/** Thread models stay scoped; the device's agent list and models are read only
 *  for a thread (every thread runs on its device). */
export function requestThreadPageCatalog({ provider, agentId, cwd, threadId, deviceId, isCurrent }: {
  provider: AgentBackendIdDto;
  agentId: string | null;
  cwd: string | null;
  threadId: string | undefined;
  deviceId: string | null;
  isCurrent: () => boolean;
}) {
  const hostAllowed = Promise.resolve(Boolean(threadId));
  const fallbackModels = async (): Promise<ModelOptionDto[]> => {
    if (!await hostAllowed || !isCurrent()) return [];
    return fetchAgentBackendModelsFor(provider, { ...(provider === 'acp' && agentId ? { agentId } : {}), cwd });
  };
  const modelRequest = threadId ? fetchThreadModels(threadId).catch(async error => {
    if (error instanceof ApiError && error.statusCode === 404) return fallbackModels();
    throw error;
  }) : Promise.resolve([] as ModelOptionDto[]);
  const agentRequest = provider === 'acp' ? hostAllowed.then(allowed =>
    allowed && isCurrent() ? fetchAgentBackendAgents(provider) : [] as ModelOptionDto[],
  ) : Promise.resolve([] as ModelOptionDto[]);
  const statusRequest = hostAllowed.then(allowed => allowed && isCurrent() ? fetchAgentBackendStatus(provider) : null);
  return { modelRequest, agentRequest, statusRequest };
}

/** Seed page context immediately when a route opens with a warm prepared detail,
 * so a concurrent auto-resume mutation invalidating loadThreadDetail cannot
 * drop thread-scoped model and capability loading. */
export function seedRoutePageContext<T extends { provider: AgentBackendIdDto }>(
  claimedProvider: { current: AgentBackendIdDto | null },
  warmThread: T | null | undefined,
  loadPageContext: (seed: { seedThread: T }) => void,
): boolean {
  claimedProvider.current = null;
  if (!warmThread) return false;
  loadPageContext({ seedThread: warmThread });
  return true;
}
