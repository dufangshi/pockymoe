import { translate, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import type { UpstreamConnectionProtocol } from '@pockymoe/thread-ui';
import { ApiError, request } from './api';
import type { ConnectionDiagnosis } from './connectionTest';

export type ConnectionProtocol = UpstreamConnectionProtocol;
/** Model APIs: what harnesses, Content Quality and agents can use. */
export const connectionProtocols: ConnectionProtocol[] = [
  'openai_chat',
  'openai_responses',
  'anthropic',
  'gemini',
];
/** Credentials for the Plane plugin (docs/plane.md): no models. */
export const planeProtocols: ConnectionProtocol[] = ['plane_api', 'plane_feed'];
export const allConnectionProtocols: ConnectionProtocol[] = [
  ...connectionProtocols,
  ...planeProtocols,
];
export function isPlaneProtocol(protocol: string) {
  return (planeProtocols as string[]).includes(protocol);
}

export type ConnectionSource = {
  deviceId: string;
  name: string;
  online: boolean;
  revision: string;
};

export type ModelOverride = {
  contextWindow?: number | undefined;
  displayName?: string | undefined;
  acceptsImages?: boolean | undefined;
  efforts?: string[] | undefined;
  defaultEffort?: string | undefined;
};

export type ModelPolicy = {
  modelIds: string[];
  defaultModel: string;
  overrides: Record<string, ModelOverride>;
  subagentModel?: string | undefined;
  reviewModel?: string | undefined;
};

export type RouteUsage = Record<
  string,
  {
    requests: number;
    inputTokens: number;
    outputTokens: number;
    costUsd: number;
    unpriced: number;
  }
>;

export type ConnectionSummary = {
  dshDefaults?: Record<string, ModelOverride>;
  modelPolicies?: Record<string, ModelPolicy>;
  id: string;
  name: string;
  protocol: ConnectionProtocol;
  baseUrl?: string;
  authType?: 'api_key' | 'bearer';
  model?: string;
  headers?: Record<string, string>;
  hasApiKey?: boolean;
  revision: string;
  local: boolean;
  sources: ConnectionSource[];
  conflict?: boolean;
  legacyHarness?: string;
  /** Owner-declared input modalities per model ID (`text`, `image`, …). */
  modelInputs?: Record<string, string[]>;
  /** What the upstream declared when the Supervisor last inspected it. */
  catalog?: UpstreamCatalog;
  /**
   * This device's agents may call models through it (`pockymoe model`).
   * Absent on Supervisors from before the model proxy.
   */
  agentAccess?: boolean;
};

export type UpstreamCatalog = {
  checkedAt: string;
  /** Wire formats the endpoint serves with this credential. */
  protocols: ConnectionProtocol[];
  models: DiscoveredModel[];
  truncated?: boolean;
};

export type HarnessBinding = {
  sources?: Record<string, string>;
  connectionId?: string | null;
  profileId?: string | null;
  model?: string | null;
  revision?: string | null;
};

export type ConnectionCatalog = {
  threadSources?: Record<string, Record<string, string>>;
  modelPoliciesSupported?: boolean;
  routeUsage?: Record<string, RouteUsage>;
  connections: ConnectionSummary[];
  bindings: Record<string, HarnessBinding>;
  deviceId: string | null;
  catalogAvailable: boolean;
  catalogError?: string;
  /**
   * Whether this device's agents may change its connections, and the owner's other
   * devices may sync them. Absent on Supervisors that cannot allow it.
   */
  agentManagement?: boolean;
  /** Wire formats each managed harness adapter accepts. */
  harnessProtocols?: Record<string, ConnectionProtocol[]>;
  /**
   * Each harness's own sign-in or native configuration on this device. It belongs to
   * that harness only: never a saved connection, never synced or offered to plugins.
   */
  native?: Record<string, NativeUpstream>;
};

/** One thing that uses a connection, and what removing the connection does to it. */
export type RemovalDependency = {
  /** `default`, `group`, `threadSource`, `route` or `setting`. */
  kind: string;
  harness?: string;
  setting?: string;
  action: string;
  /** The harness has no sign-in of its own to fall back to. */
  signInRequired?: boolean;
  /** False: only cleaned up, nothing runs on it. */
  blocking?: boolean;
};

export type RemovalPlan = {
  name: string;
  /** Removing it needs `force`: something falls back to another default. */
  inUse: boolean;
  dependencies: RemovalDependency[];
  /** Plugins using it; they must be changed first, even with `force`. */
  plugins: string[];
  threads: {
    threadId: string;
    title: string;
    harness?: string | null;
    status: string;
    /** It names this connection itself, not its harness's default. */
    pinned?: boolean;
  }[];
  moreThreads?: number;
  templates?: string[];
  /** Identifies this preview; the device refuses when it no longer holds. */
  impact: string;
};

function removalPlan(value: unknown): RemovalPlan | null {
  const plan = value as RemovalPlan | null | undefined;
  return plan &&
    typeof plan.impact === 'string' &&
    Array.isArray(plan.dependencies) &&
    Array.isArray(plan.plugins) &&
    Array.isArray(plan.threads)
    ? plan
    : null;
}

/** A refused removal says what the connection is used by now. */
export function refusedPlan(error: unknown) {
  return error instanceof ApiError
    ? removalPlan(error.payload.details?.plan)
    : null;
}

export type NativeUpstream = {
  available: boolean;
  active: boolean;
  kind: 'oauth' | 'config';
  revision?: string;
};

export type ConnectionDraft = {
  modelPolicies?: Record<string, ModelPolicy>;
  id?: string;
  name: string;
  protocol: ConnectionProtocol;
  baseUrl: string;
  apiKey?: string;
  authType?: 'api_key' | 'bearer';
  model?: string;
  headers?: Record<string, string>;
  modelInputs?: Record<string, string[]>;
  revision?: string;
};

export type DiscoveredModel = {
  inputUsdPerMillion?: number;
  outputUsdPerMillion?: number;
  reasoningSource?: 'catalog';
  id: string;
  name?: string;
  aliases?: string[];
  contextWindow?: number;
  maxOutputTokens?: number;
  input?: string[];
  reasoning?: {
    efforts: { reasoningEffort: string }[];
    default?: string | null;
  };
};

type Discovery = {
  models: DiscoveredModel[];
  truncated?: boolean;
  protocols?: ConnectionProtocol[];
  checkedAt?: string;
};

/** `apiRoot` is `api` or `relay/devices/{id}/api`, matching the other management pages. */
export function connectionsApi(apiRoot: string) {
  const base = `${apiRoot}/management/connections`;
  const post = <T>(path: string, body: unknown, signal?: AbortSignal) =>
    request<T>(`${base}${path}`, {
      method: 'POST',
      body: JSON.stringify(body),
      ...(signal ? { signal } : {}),
    });
  return {
    async list(signal?: AbortSignal) {
      const value = await request<ConnectionCatalog>(base, {
        cache: 'no-store',
        ...(signal ? { signal } : {}),
      }).catch((error: unknown) => {
        // Supervisors released before saved connections do not have this API.
        if (error instanceof ApiError && [404, 405].includes(error.statusCode))
          throw Error(translate('settings.connUpdateSupervisor'));
        throw error;
      });
      if (!Array.isArray(value?.connections))
        throw Error(translate('settings.connUpdateSupervisor'));
      return {
        connections: value.connections,
        ...(value.threadSources ? { threadSources: value.threadSources } : {}),
        modelPoliciesSupported: !!value.modelPoliciesSupported,
        routeUsage: value.routeUsage ?? {},
        bindings: value.bindings ?? {},
        deviceId: value.deviceId ?? null,
        catalogAvailable: !!value.catalogAvailable,
        ...(value.catalogError ? { catalogError: value.catalogError } : {}),
        ...(typeof value.agentManagement === 'boolean'
          ? { agentManagement: value.agentManagement }
          : {}),
        harnessProtocols: { ...harnessProtocols, ...value.harnessProtocols },
        // Older Supervisors report no native state: nothing is assumed.
        ...(value.native && typeof value.native === 'object'
          ? { native: value.native }
          : {}),
      } satisfies ConnectionCatalog;
    },
    setThreadSources: (harness: string, previous: Record<string, string>, sources: Record<string, string>) =>
      request<unknown>(`${base}/thread-sources/${encodeURIComponent(harness)}`, {
        method: 'PUT', body: JSON.stringify({ previous, sources }),
      }),
    save: (draft: ConnectionDraft) => post<ConnectionSummary>('', draft),
    /** What removing it changes; null on a Supervisor that cannot say. */
    removal: (id: string) =>
      request<unknown>(`${base}/${encodeURIComponent(id)}/removal`, {
        cache: 'no-store',
      }).then(removalPlan, (error: unknown) => {
        if (error instanceof ApiError && [404, 405].includes(error.statusCode))
          return null;
        throw error;
      }),
    /** With the plan the owner saw; one that is in use falls back by force. */
    remove: (id: string, plan: RemovalPlan | null) =>
      request<unknown>(
        `${base}/${encodeURIComponent(id)}${
          plan
            ? `?force=${plan.inUse}&impact=${encodeURIComponent(plan.impact)}`
            : ''
        }`,
        { method: 'DELETE' },
      ),
    /** Saved connections reuse their stored key; drafts send their fields. */
    models: (target: { id: string } | ConnectionDraft, signal?: AbortSignal) =>
      'name' in target
        ? post<Discovery>('/models', target, signal)
        : post<Discovery>(
            `/${encodeURIComponent(target.id)}/models`,
            {},
            signal,
          ),
    test: (target: { id: string; model?: string } | ConnectionDraft) =>
      'name' in target
        ? post<ConnectionDiagnosis>('/test', target)
        : post<ConnectionDiagnosis>(
            `/${encodeURIComponent(target.id)}/test`,
            target.model ? { model: target.model } : {},
          ),
    /** Lets this device's agents call the connection, or stops them. */
    setAgentAccess: (id: string, enabled: boolean) =>
      request<ConnectionSummary>(
        `${base}/${encodeURIComponent(id)}/agent-access`,
        { method: 'PUT', body: JSON.stringify({ enabled }) },
      ),
    /** Lets agents and the owner's other devices change connections here. */
    setAgentManagement: (enabled: boolean) =>
      request<{ agentManagement: boolean }>(`${base}/agent-management`, {
        method: 'PUT',
        body: JSON.stringify({ enabled }),
      }),
    /** Switches a harness back to its own sign-in or native configuration. */
    activateNative: (harness: string, revision?: string) =>
      request<{ ok?: boolean }>(
        `${apiRoot}/management/upstreams/native/${encodeURIComponent(harness)}/activate`,
        {
          method: 'POST',
          body: JSON.stringify(revision ? { revision } : {}),
        },
      ),
    apply: (
      id: string,
      harness: string,
      model?: string,
      acceptsImages?: boolean,
      selection?: { revision: string; sources: Record<string, string> },
    ) =>
      post<{ ok: boolean; profileId?: string }>(
        `/${encodeURIComponent(id)}/apply`,
        {
          harness,
          ...selection,
          ...(model ? { model } : {}),
          ...(acceptsImages !== undefined ? { acceptsImages } : {}),
        },
      ),
  };
}

/**
 * Imports a remote connection's credentials onto the current device only. The source
 * authorizes the exact target and revision first; nothing is applied to a harness.
 */
export async function syncConnection(
  apiRoot: string,
  connection: ConnectionSummary,
  source: ConnectionSource,
  currentDeviceId: string,
) {
  const id = encodeURIComponent(connection.id);
  const authorization = await request<{ token: string; expiresAt?: string }>(
    `relay/devices/${encodeURIComponent(source.deviceId)}/api/management/connections/${id}/transfer-authorizations`,
    {
      method: 'POST',
      body: JSON.stringify({
        targetDeviceId: currentDeviceId,
        revision: source.revision,
      }),
    },
  ).catch((error: unknown) => {
    throw new SyncStepError('authorize', error);
  });
  return request<ConnectionSummary>(
    `${apiRoot}/management/connections/${id}/sync`,
    {
      method: 'POST',
      body: JSON.stringify({
        sourceDeviceId: source.deviceId,
        revision: source.revision,
        token: authorization.token,
        ...(connection.local ? { expectedRevision: connection.revision } : {}),
      }),
    },
  ).catch((error: unknown) => {
    throw new SyncStepError('import', error);
  });
}

export class SyncStepError extends Error {
  constructor(
    readonly step: 'authorize' | 'import',
    readonly cause: unknown,
  ) {
    super(cause instanceof Error ? cause.message : String(cause));
  }
}

export type ConnectionState = 'local' | 'remote' | 'offline' | 'conflict';

export function remoteSources(
  connection: ConnectionSummary,
  deviceId: string | null,
) {
  return connection.sources.filter((s) => s.deviceId !== deviceId);
}

/** Online sources that hold a revision this device does not have yet. */
export function syncSources(
  connection: ConnectionSummary,
  deviceId: string | null,
) {
  if (!deviceId) return [];
  const seen = new Set<string>();
  return remoteSources(connection, deviceId).filter((s) => {
    if (!s.online) return false;
    if (connection.local && s.revision === connection.revision) return false;
    if (seen.has(s.revision)) return false;
    seen.add(s.revision);
    return true;
  });
}

export function connectionState(
  connection: ConnectionSummary,
  deviceId: string | null,
): ConnectionState {
  const remote = remoteSources(connection, deviceId);
  if (
    connection.conflict ||
    (connection.local && remote.some((s) => s.revision !== connection.revision))
  )
    return 'conflict';
  if (connection.local) return 'local';
  return remote.some((s) => s.online) ? 'remote' : 'offline';
}

/** Fallback for Supervisors whose catalog omits `harnessProtocols`. */
export const harnessProtocols: Record<string, ConnectionProtocol[]> = {
  codex: ['openai_responses'],
  claude: ['anthropic'],
  gemini: ['gemini'],
  grok: ['openai_responses', 'openai_chat'],
  deepseek: ['anthropic', 'openai_chat', 'openai_responses'],
};

/** The saved format first, then the others the upstream was seen to serve. */
export function servedProtocols(c: ConnectionSummary): ConnectionProtocol[] {
  return [...new Set([c.protocol, ...(c.catalog?.protocols ?? [])])];
}

/** The window the upstream declares for a model, if it does. */
export function declaredContextWindow(c: ConnectionSummary, model?: string) {
  const id = model || c.model;
  return c.catalog?.models.find(
    (m) => m.id === id || m.aliases?.includes(id ?? ''),
  )?.contextWindow;
}

/** Whether a connection's model accepts image input, and where that fact comes from. */
export function modelImageCapability(
  modelId: string,
  modelInputs?: Record<string, string[]>,
  catalogModels?: DiscoveredModel[],
): {
  accepts: boolean;
  defaultAccepts: boolean;
  source: 'custom' | 'catalog' | 'unknown';
} {
  const id = modelId.trim();
  if (!id) return { accepts: false, defaultAccepts: false, source: 'unknown' };
  const discovered = catalogModels?.find(
    (m) => m.id === id || m.aliases?.includes(id),
  );
  const hasCatalogFact = Boolean(
    discovered?.input && discovered.input.length > 0,
  );
  const defaultAccepts = Boolean(
    discovered?.input?.some((kind) => kind.toLowerCase() === 'image'),
  );
  const override = modelInputs?.[id];
  if (override && override.length > 0) {
    return {
      accepts: override.some((kind) => kind.toLowerCase() === 'image'),
      defaultAccepts,
      source: 'custom',
    };
  }
  return {
    accepts: defaultAccepts,
    defaultAccepts,
    source: hasCatalogFact ? 'catalog' : 'unknown',
  };
}

/** Record an explicit per-model image override, or clear it when back to the catalog default. */
export function updateModelImageOverride(
  current: Record<string, string[]>,
  modelId: string,
  accepts: boolean,
  defaultAccepts: boolean,
): Record<string, string[]> {
  const id = modelId.trim();
  if (!id) return current;
  const next = { ...current };
  if (accepts === defaultAccepts) {
    delete next[id];
  } else {
    next[id] = accepts ? ['text', 'image'] : ['text'];
  }
  return next;
}

/** 200192 → "200K", 1048576 → "1M". */
export function tokenCount(tokens: number) {
  if (tokens >= 1_000_000) return `${+(tokens / 1_000_000).toFixed(1)}M`;
  return `${Math.round(tokens / 1000)}K`;
}

/** Compact protocol tag for dense rows; the full label stays in forms and hints. */
export function protocolShort(protocol: string) {
  return (
    {
      openai_chat: 'Chat',
      openai_responses: 'Responses',
      anthropic: 'Anthropic',
      gemini: 'Gemini',
      plane_api: 'Plane API',
      plane_feed: 'Plane feed',
    }[protocol] ?? protocol
  );
}

export function protocolLabel(protocol: string) {
  switch (protocol) {
    case 'openai_chat':
      return translate('settings.connProtocolOpenAIChat');
    case 'openai_responses':
      return translate('settings.connProtocolOpenAIResponses');
    case 'anthropic':
      return translate('settings.connProtocolAnthropic');
    case 'gemini':
      return translate('settings.connProtocolGemini');
    case 'plane_api':
      return translate('settings.connProtocolPlaneApi');
    case 'plane_feed':
      return translate('settings.connProtocolPlaneFeed');
    default:
      return protocol;
  }
}

const errorKeys: Record<string, TranslationKey> = {
  peer_access_disabled: 'settings.connErrorPeerAccess',
  device_not_certified: 'settings.connErrorNotCertified',
  source_offline: 'settings.connErrorSourceOffline',
  sync_conflict: 'settings.connErrorSyncConflict',
  revision_mismatch: 'settings.connErrorRevisionMoved',
  transfer_token_invalid: 'settings.connErrorTokenExpired',
  transfer_token_expired: 'settings.connErrorTokenExpired',
  edit_conflict: 'settings.connErrorEditConflict',
  connection_in_use: 'settings.connErrorInUse',
  harness_busy: 'settings.connErrorHarnessBusy',
  protocol_unsupported: 'settings.connErrorProtocol',
};

export function errorCode(error: unknown) {
  const cause = error instanceof SyncStepError ? error.cause : error;
  return cause instanceof ApiError
    ? (cause.payload as { code?: string })?.code
    : undefined;
}

/** A short actionable message; unknown failures keep the server's own text. */
export function connectionErrorMessage(error: unknown, fallback: string) {
  const cause = error instanceof SyncStepError ? error.cause : error;
  const code = errorCode(error);
  if (code && errorKeys[code]) return translate(errorKeys[code]);
  if (cause instanceof ApiError) {
    if (
      error instanceof SyncStepError &&
      error.step === 'authorize' &&
      [502, 503, 504].includes(cause.statusCode)
    )
      return translate('settings.connErrorSourceOffline');
    if (cause.statusCode === 409 && !code)
      return translate('settings.connErrorChanged');
  }
  return cause instanceof Error && cause.message ? cause.message : fallback;
}
