import { useHostScope } from '../../lib/hostCapabilities';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Select, ErrorMark, PathChip, agentDisplayName, agentKeyBase, formatReasoningEffortLabel, matchesSendModKey } from '@pockymoe/thread-ui';
import type { FormEvent, ReactNode } from 'react';
import { useEffect, useId, useRef, useState } from 'react';
import { seedThreadDraft } from '../useThreadDrafts';
import { Link } from 'react-router-dom';

import {
  AgentBackendDto,
  AgentBackendIdDto,
  defaultAgentBackendId,
  ModelOptionDto,
  ReasoningEffortDto,
  ThreadDto,
  WorkspaceDto,
} from '@pockymoe/shared';
import { FormDialog } from '../../components/FormDialog';
import { HarnessSignInDialog } from '../../components/HarnessSignInDialog';
import { useAppShellNav } from '../../components/AppShellNavContext';
import { dshRunModeHint, dshRunModeName, type DshRunMode } from '../../components/DshHarnessPanel';
import {
  ApiError,
  createThread,
  createThreadInWorktree,
  createWorkspaceThread,
  fetchAgentBackendAgents,
  fetchAgentBackends,
  fetchAgentBackendModels,
  fetchAgentBackendModelsFor,
  fetchAgentHarnessCatalog,
  fetchRelayAccess,
  fetchWorkspace,
  fetchWorkspaces,
  installOrUpdateAgentBackend,
  postThreadHarnessAction,
  relayModeActive,
} from '../../lib/api';
import { workspaceShare } from '../../lib/shareRules';
import { currentRelayDeviceIdFromPath, currentRelayScopedPath } from '../../lib/relayRoutes';
import { actOnEnvironment, fetchEnvironments, fetchThreadEnvironment, notifyEnvironmentChanged, servesEnvironments, type EnvironmentConnectionDto } from '../../lib/environmentApi';
import { environmentText as environmentLabel } from '../../lib/environmentI18n';
import { environmentError } from '../../components/environments/model';
import { worktreeNameFromTitle, worktreePathPreview, worktreeText } from '../../lib/worktreeI18n';

function canStart(backend: AgentBackendDto) {
  return backend.enabled && backend.capabilities.sessions.resume && backend.capabilities.turns.start;
}

function chooseProvider(backends: AgentBackendDto[], preferred: AgentBackendIdDto) {
  const match = backends.find((backend) => backend.provider === preferred);
  if (match && canStart(match)) {
    return match.provider;
  }
  return backends.find(canStart)?.provider ?? defaultAgentBackendId;
}

function pickModel(models: ModelOptionDto[]) {
  return models.find((entry) => entry.isDefault) ?? models[0] ?? null;
}

function pickReadyAgent(agents: ModelOptionDto[], preferred?: string) {
  const ready = (entry: ModelOptionDto) => (entry.acpAgent?.availability === 'ready' || entry.acpAgent?.availability === 'adapter_missing');
  return (
    agents.find((entry) => entry.model === preferred && ready(entry)) ??
    agents.find((entry) => entry.isDefault && ready(entry)) ??
    agents.find(ready) ??
    null
  );
}

function errorText(caught: unknown, fallback: string) {
  if (caught instanceof ApiError) {
    return caught.payload.message;
  }
  return caught instanceof Error ? caught.message : fallback;
}

/** The thread exists, but DSH did not accept its selected run mode. */
class RunModeNotApplied extends Error {
  constructor(readonly cause: unknown) {
    super(errorText(cause, ''));
  }
}

/** Creation succeeded. Retain that thread and retry only its environment startup. */
class EnvironmentNotStarted extends Error {}

/** Agents (and their ACP variants, `acp:codex`) an isolated environment runs. */
const isolatedAgentIds = ['codex', 'claude'];

/* Runtimes that list `harnessProtocol` run Codex and Claude natively by default: the
   form offers them first and the ACP agents (ACP Codex and Claude among them) under
   one "ACP agent" choice. Older runtimes list every agent flat, as before. */
const ACP_GROUP = 'acp';
const isNativeEntry = (entry: ModelOptionDto) => entry.acpAgent?.harnessProtocol === 'native';

/** The worktree thread exists; its repository setup failed. Say why, then open it on request. */
class WorktreeSetupFailed extends Error {
  constructor(readonly detail: string) {
    super(worktreeText('setupFailed'));
  }
}

const requestId = () => globalThis.crypto?.randomUUID?.() ?? `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;

// The isolation contract supports these ACP agents without probing the Host.
const isolatedAcpDefaults: ModelOptionDto[] = ['codex', 'claude'].map(id => ({
  id, model: id, displayName: id === 'codex' ? 'OpenAI Codex' : 'Claude Code',
  description: '', isDefault: id === 'codex', hidden: false,
  supportedReasoningEfforts: [], defaultReasoningEffort: null, selectionKind: 'agent',
}));

function Field({
  id,
  label,
  children,
}: {
  id?: string;
  label: string;
  children: ReactNode;
}) {
  const { locale: i18nLocale } = useI18n();
  return (
    <div>
      <label className="host-form-label text-xs font-medium" htmlFor={id}>
        {label}
      </label>
      {children}
    </div>
  );
}

/** A workspace path in a picker: home as `~`, and when long the first and last
    segments with an ellipsis between (docs/ui-principles.md §14). */
export function shortPath(path: string, max = 44) {
  const home = path.replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)/, '~');
  if (home.length <= max) return home;
  const parts = home.split('/');
  if (parts.length <= 4) return home;
  const head = parts.slice(0, 3).join('/');
  const tail = parts.slice(-2).join('/');
  return `${head}/…/${tail}`;
}

export function ThreadCreateForm({
  initialWorkspaceId,
  initialTitle = '',
  initialPrompt = '',
  onCreated,
  onCancel,
  variant = 'panel',
}: {
  initialWorkspaceId?: string | null | undefined;
  initialTitle?: string | null | undefined;
  initialPrompt?: string | null | undefined;
  onCreated: (thread: ThreadDto) => void;
  onCancel?: () => void;
  variant?: 'panel' | 'dialog';
}) {
  const { locale: i18nLocale } = useI18n();
  const shellNav = useAppShellNav();
  const formId = useId();
  const compact = variant === 'dialog';
  const controlClass = compact
    ? 'host-form-control mt-1.5 h-10 w-full rounded-lg border px-3 text-sm outline-none transition'
    : 'host-form-control mt-2 w-full rounded-lg border px-4 py-3 outline-none transition';
  const defaultBackend = shellNav?.defaultBackend ?? defaultAgentBackendId;

  const hostScope = useHostScope();
  const [workspaces, setWorkspaces] = useState<WorkspaceDto[]>([]);
  const [backends, setBackends] = useState<AgentBackendDto[]>([]);
  const [agentOptions, setAgentOptions] = useState<ModelOptionDto[]>([]);
  const [models, setModels] = useState<ModelOptionDto[]>([]);
  const [provider, setProvider] = useState<AgentBackendIdDto>(defaultBackend);
  const [workspaceId, setWorkspaceId] = useState('');
  // A workspace share starts threads only in its workspace, through that workspace's route.
  const [sharedWorkspaceId, setSharedWorkspaceId] = useState<string | null>(null);
  const [agentId, setAgentId] = useState('');
  const [model, setModel] = useState('');
  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffortDto | null>(null);
  // DSH run modes (agent presets); applied to the new thread before its first turn.
  const [runModes, setRunModes] = useState<DshRunMode[]>([]);
  const [runMode, setRunMode] = useState('');
  // Created, but startup or run mode still has to be applied: never create twice.
  const [created, setCreated] = useState<ThreadDto | null>(null);
  const [environmentDeviceId] = useState(currentRelayDeviceIdFromPath);
  const [environmentConnectionId, setEnvironmentConnectionId] = useState('');
  const [environmentConnections, setEnvironmentConnections] = useState<EnvironmentConnectionDto[]>([]);
  const [environmentLoading, setEnvironmentLoading] = useState(true);
  const [environmentLoadError, setEnvironmentLoadError] = useState<string | null>(null);
  const [environmentLoadAttempt, setEnvironmentLoadAttempt] = useState(0);
  // A new thread in its own worktree (docs/worktrees.md); the request id makes a
  // retried submit return the first worktree instead of creating a second.
  const [worktreeOn, setWorktreeOn] = useState(false);
  const [worktreeBranch, setWorktreeBranch] = useState('');
  const [worktreeBase, setWorktreeBase] = useState('');
  const worktreeRequests = useRef(new Map<string, string>());
  const [setupFailed, setSetupFailed] = useState(false);
  const [title, setTitle] = useState(() => initialTitle ?? '');
  // The first prompt, optional: written here, the thread is created and sent in
  // one step (quick start); left empty, the thread opens with an empty composer.
  const [firstPrompt, setFirstPrompt] = useState(() => (initialPrompt ?? '').slice(0, 20_000));
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [runtimeBusyProvider, setRuntimeBusyProvider] = useState<AgentBackendIdDto | null>(null);
  const [installingAgentId, setInstallingAgentId] = useState<string | null>(null);
  // Why loading or an action failed, as a mark after its control: the runtime
  // button for 'runtime', Create for the rest ('load' and 'models' can retry).
  const [error, setError] = useState<{ at: 'load' | 'models' | 'runtime' | 'create'; message: string; detail?: string } | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const [modelsAttempt, setModelsAttempt] = useState(0);
  const [adapterPrompt, setAdapterPrompt] = useState<{ entry: ModelOptionDto; createAfter: boolean } | null>(null);
  const [adapterError, setAdapterError] = useState<string | null>(null);
  // The device lists Codex and Claude by protocol (native, or ACP under the ACP agent).
  const [agentsByProtocol, setAgentsByProtocol] = useState(false);
  // The ACP agent last chosen, restored when the "ACP agent" choice is picked again.
  const lastAcpAgent = useRef('');
  // Sign in from the picker: the device's owner only (`/api/shells/*`), in the
  // same window as Settings → Harnesses.
  const [signInEntry, setSignInEntry] = useState<ModelOptionDto | null>(null);
  const [signInOwner, setSignInOwner] = useState(false);
  useEffect(() => {
    if (hostScope) { setSignInOwner(false); return; }
    if (!relayModeActive()) { setSignInOwner(true); return; }
    if (!environmentDeviceId) { setSignInOwner(false); return; }
    let cancelled = false;
    fetchRelayAccess({ deviceId: environmentDeviceId }).then(
      (access) => { if (!cancelled) setSignInOwner(access.kind === 'owner'); },
      () => { if (!cancelled) setSignInOwner(false); },
    );
    return () => { cancelled = true; };
  }, [environmentDeviceId, Boolean(hostScope)]);
  async function afterSignIn() {
    setSignInEntry(null);
    try {
      const agents = await fetchAgentBackendAgents('acp');
      if (!alive.current) return;
      setAgentOptions(agents);
      setModelsAttempt(value => value + 1);
    } catch {
      /* The list keeps its last state; reopening the form reloads it. */
    }
  }
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);

  const selectedBackend = backends.find((backend) => backend.provider === provider);
  const acpAdvertised = backends.some((backend) => backend.provider === 'acp');
  const selectedWorkspace = workspaces.find((workspace) => workspace.id === workspaceId) ?? null;
  const selectedModel = models.find((entry) => entry.model === model) ?? null;
  const isolatedCreation = Boolean(environmentConnectionId);
  const visibleAgentOptions = isolatedCreation
    ? [...agentOptions, ...isolatedAcpDefaults.filter(entry => !agentOptions.some(agent => agent.model === entry.model))]
    : agentOptions;
  const isAcpAgentSelection =
    provider === 'acp' && visibleAgentOptions.some((entry) => entry.selectionKind === 'agent');
  const selectedAgent = visibleAgentOptions.find((entry) => entry.model === agentId) ?? null;
  const protocolAware = visibleAgentOptions.some((entry) => Boolean(entry.acpAgent?.harnessProtocol));
  const nativeAgents = protocolAware ? visibleAgentOptions.filter(isNativeEntry) : [];
  const acpAgents = protocolAware ? visibleAgentOptions.filter((entry) => !isNativeEntry(entry)) : visibleAgentOptions;
  const agentGroup = selectedAgent && isNativeEntry(selectedAgent) ? selectedAgent.model : ACP_GROUP;
  // Only the ACP harness to choose from: the agent choice below says everything.
  const backendChoiceHidden = (protocolAware || agentsByProtocol) && provider === 'acp';
  const backendCanStart = (backend: AgentBackendDto) => isolatedCreation ? backend.enabled : canStart(backend);
  const fieldsLocked = busy || Boolean(created);
  // Owner threads on the host only: shares, host scopes and isolated environments make no worktrees.
  const worktreeAvailable = !hostScope && !sharedWorkspaceId && !isolatedCreation;
  const useWorktree = worktreeAvailable && worktreeOn;
  const environmentSupported = provider === 'codex' || provider === 'claude'
    || (provider === 'acp' && (!agentId || isolatedAgentIds.includes(agentKeyBase(agentId)) || selectedAgent?.acpAgent?.transport === 'custom'));
  const environmentUnavailable = sharedWorkspaceId ? environmentLabel('readOnly')
    : !environmentSupported ? environmentLabel('unsupportedHarness')
    : environmentConnectionId && !environmentConnections.some(connection => connection.id === environmentConnectionId && connection.configured) ? environmentLabel('setupHint') : null;

  useEffect(() => {
    if (hostScope || sharedWorkspaceId) { setEnvironmentConnections([]); setEnvironmentLoading(false); return; }
    const controller = new AbortController();
    setEnvironmentLoading(true); setEnvironmentLoadError(null);
    void fetchEnvironments(environmentDeviceId, controller.signal).then(snapshot => {
      if (!controller.signal.aborted) setEnvironmentConnections(snapshot.connections.filter(connection => connection.configured && servesEnvironments(connection)));
    }).catch(cause => { if (!controller.signal.aborted) setEnvironmentLoadError(environmentError(cause, 'loadFailed')); })
      .finally(() => { if (!controller.signal.aborted) setEnvironmentLoading(false); });
    return () => controller.abort();
  }, [environmentDeviceId, environmentLoadAttempt, Boolean(hostScope), sharedWorkspaceId]);

  function applyModels(records: ModelOptionDto[]) {
    const next = pickModel(records);
    setModels(records);
    setModel(next?.model ?? '');
    setReasoningEffort(next?.defaultReasoningEffort ?? null);
  }

  useEffect(() => {
    setTitle(initialTitle ?? '');
  }, [initialTitle]);

  useEffect(() => {
    let cancelled = false;
    const device = currentRelayDeviceIdFromPath();
    const shared = device && relayModeActive() && initialWorkspaceId && !hostScope
      ? fetchRelayAccess({ deviceId: device, workspaceId: initialWorkspaceId })
        .then((access) => (workspaceShare(access) ? access.workspaceId : null), () => null)
      : Promise.resolve(null);
    shared
      // A workspace share's first device request names its workspace, so the
      // encrypted handshake runs under that resource before the harness list.
      .then(async (sharedId): Promise<[WorkspaceDto[], AgentBackendDto[], string | null]> => {
        if (!sharedId) return [...await Promise.all([fetchWorkspaces(), fetchAgentBackends()]), null];
        const record = await fetchWorkspace(sharedId);
        return [[record], await fetchAgentBackends(), sharedId];
      })
      .then(async ([workspaceRecords, backendRecords, sharedId]): Promise<[WorkspaceDto[], AgentBackendDto[], string | null, boolean]> => {
        // A runtime whose ACP agent list names protocols runs Codex and Claude
        // natively inside it; its single-agent backends (OpenAI Codex, Claude
        // Agent, OpenCode) are the same agents, so the form offers the list only.
        const acp = backendRecords.find((backend) => backend.provider === 'acp');
        const agents = acp && canStart(acp) ? await fetchAgentBackendAgents('acp').catch(() => []) : [];
        return [workspaceRecords, backendRecords, sharedId, agents.some((entry) => Boolean(entry.acpAgent?.harnessProtocol))];
      })
      .then(([workspaceRecords, backendRecords, sharedId, protocolAgents]) => {
        if (cancelled) {
          return;
        }
        setSharedWorkspaceId(sharedId);
        setAgentsByProtocol(protocolAgents);
        setProvider(protocolAgents ? 'acp' : chooseProvider(backendRecords, defaultBackend));
        setBackends(backendRecords);
        setWorkspaces(workspaceRecords);
        const requested = initialWorkspaceId ?? null;
        setWorkspaceId(
          requested === null
            ? (workspaceRecords[0]?.id ?? '')
            : workspaceRecords.some((workspace) => workspace.id === requested)
              ? requested
              : '',
        );
      })
      .catch((caught) => {
        if (!cancelled) {
          setError({ at: 'load', message: errorText(caught, translate("workbench.unableToLoadCreationFormData")) });
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [defaultBackend, initialWorkspaceId, hostScope, loadAttempt]);

  useEffect(() => {
    if (isolatedCreation) {
      // Keep known IDs; Host model/agent endpoints execute local probes.
      if (provider === 'acp') setAgentId(current => current || isolatedAcpDefaults[0]!.model);
      setRunModes([]); setRunMode('');
      return;
    }
    if (!provider || !workspaceId) {
      return;
    }
    let cancelled = false;
    const controller = new AbortController();
    setModels([]);
    setModel('');
    setReasoningEffort(null);
    setError(null);
    if (provider === 'acp') {
      fetchAgentBackendAgents(provider, controller.signal)
        .then((agents) => {
          if (cancelled) {
            return;
          }
          setAgentOptions(agents);
          setAgentId((current) => pickReadyAgent(agents, current)?.model ?? '');
        })
        .catch((caught) => {
          if (!cancelled) {
            setAgentOptions([]);
            setAgentId('');
            setError({ at: 'models', message: errorText(caught, translate("workbench.unableToLoadACPAgents")) });
          }
        });
      return () => {
        cancelled = true;
        controller.abort();
      };
    }
    setAgentOptions([]);
    setAgentId('');
    fetchAgentBackendModelsFor(
      provider,
      { ...(selectedWorkspace ? { cwd: selectedWorkspace.absPath } : {}), signal: controller.signal },
    )
      .then((records) => {
        if (!cancelled) {
          applyModels(records);
        }
      })
      .catch((caught) => {
        if (!cancelled) {
          applyModels([]);
          setError({ at: 'models', message: errorText(caught, translate("workbench.unableToLoadBackendModels")) });
        }
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [provider, workspaceId, selectedWorkspace?.absPath, modelsAttempt, isolatedCreation]);

  useEffect(() => {
    if (isolatedCreation || provider !== 'acp' || !agentId || !selectedWorkspace) {
      return;
    }
    let cancelled = false;
    const controller = new AbortController();
    setModels([]);
    setModel('');
    setReasoningEffort(null);
    setRunModes([]);
    setRunMode('');
    setError(null);
    // Nothing to ask yet: the adapter (ACP) or the agent's own CLI (native) is missing.
    if (selectedAgent?.acpAgent?.availability === 'adapter_missing' || selectedAgent?.acpAgent?.availability === 'base_missing') return;
    fetchAgentBackendModelsFor('acp', { agentId, cwd: selectedWorkspace.absPath, signal: controller.signal })
      .then((records) => {
        if (cancelled) return;
        applyModels(records);
        if (hostScope || agentId !== 'deepseek') return;
        // The model probe booted DSH, so its run modes are cached by now.
        // They are optional: without them the thread uses DSH's default mode.
        // Applying one is a device-owner action on Relay.
        const device = currentRelayDeviceIdFromPath();
        const owner = device
          ? fetchRelayAccess({ deviceId: device }).then((access) => access.kind === 'owner', () => false)
          : Promise.resolve(true);
        return Promise.all([owner, fetchAgentHarnessCatalog<{ runModes?: DshRunMode[] }>('acp', {
          agentId,
          cwd: selectedWorkspace.absPath,
          signal: controller.signal,
        })]).then(([isOwner, catalog]) => {
          if (cancelled || !isOwner) return;
          const modes = catalog?.runModes ?? [];
          setRunModes(modes);
          setRunMode(modes.find((mode) => mode.isDefault && !mode.broken)?.id ?? '');
        }, () => undefined);
      })
      .catch((caught) => {
        if (!cancelled) {
          setError({ at: 'models', message: errorText(caught, translate("workbench.unableToLoadAgentModels")) });
        }
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [agentId, provider, selectedWorkspace, selectedAgent?.acpAgent?.availability, modelsAttempt, isolatedCreation]);

  async function reloadBackends(nextProvider: AgentBackendIdDto = provider) {
    const records = await fetchAgentBackends();
    setBackends(records);
    const requested = records.find((backend) => backend.provider === nextProvider);
    const selected =
      requested && canStart(requested)
        ? nextProvider
        : chooseProvider(records, defaultBackend);
    setProvider(selected);
    if (selected === 'acp') {
      const agents = await fetchAgentBackendAgents('acp');
      setAgentOptions(agents);
      setAgentId(pickReadyAgent(agents)?.model ?? '');
      return;
    }
    applyModels(await fetchAgentBackendModels(selected));
  }

  async function handleRuntimeAction(backend: AgentBackendDto) {
    if (isolatedCreation) return;
    const action = backend.installation.installed ? 'update' : 'install';
    setRuntimeBusyProvider(backend.provider);
    setError(null);
    try {
      await installOrUpdateAgentBackend(backend.provider, action);
      await reloadBackends(backend.provider);
    } catch (caught) {
      setError({ at: 'runtime', message: errorText(caught, `Unable to ${action} ${backend.displayName}.`) });
      try {
        await reloadBackends(provider);
      } catch {
        /* keep install error */
      }
    } finally {
      setRuntimeBusyProvider(null);
    }
  }

  async function createSelectedThread(nextModel = model, nextEffort = reasoningEffort) {
    const trimmed = title.trim();
    // The backend binds isolation before it initializes any native session.
    const input = {
      workspaceId, provider, ...(provider === 'acp' ? { agentId } : {}), model: nextModel,
      ...(nextEffort ? { reasoningEffort: nextEffort } : {}), approvalMode: 'yolo',
      ...(trimmed ? { title: trimmed } : {}),
      ...(environmentConnectionId ? { environmentConnectionId } : {}),
    } as const;
    const thread = created ?? await (sharedWorkspaceId && sharedWorkspaceId === workspaceId
      ? createWorkspaceThread(sharedWorkspaceId, input)
      : useWorktree ? createInWorktree(input)
      : createThread(input));
    if (!alive.current) return;
    if (environmentConnectionId) {
      // Preserve the thread before any GET/start failure; all retries reuse it.
      setCreated(thread);
      try {
        const binding = await fetchThreadEnvironment(thread.id, environmentDeviceId);
        if (!alive.current) return;
        const environment = binding.environment;
        if (!environment || environment.connectionId !== environmentConnectionId || environment.threadId !== thread.id) {
          throw new EnvironmentNotStarted(environmentLabel('createdEnvironmentMissing'));
        }
        if (environment.state !== 'running' && environment.state !== 'starting') {
          if (!['stopped', 'error', 'interrupted'].includes(environment.state)) throw new EnvironmentNotStarted(environmentLabel('createdEnvironmentNotReady'));
          const started = await actOnEnvironment(environment.id, 'start', environmentDeviceId);
          if (!['running', 'starting'].includes(started.state)) throw new EnvironmentNotStarted(environmentLabel('createdEnvironmentNotReady'));
        }
        notifyEnvironmentChanged(thread.id, environmentDeviceId);
      } catch (caught) {
        throw caught instanceof EnvironmentNotStarted ? caught : new EnvironmentNotStarted(environmentError(caught));
      }
    }
    if (!alive.current) return;
    const mode = runModes.find((entry) => entry.id === runMode);
    // Always explicit: the cached default can be stale once DSH's own default changes.
    if (provider === 'acp' && agentId === 'deepseek' && mode) {
      setCreated(thread);
      try {
        await postThreadHarnessAction(thread.id, { kind: 'selectRunMode', id: mode.id });
      } catch (caught) {
        throw new RunModeNotApplied(caught);
      }
    }
    if (!alive.current) return;
    setCreated(null);
    if (firstPrompt.trim()) {
      seedThreadDraft(`${currentRelayDeviceIdFromPath() ?? 'local'}:${thread.id}`, firstPrompt, true);
    }
    onCreated(thread);
  }
  function chooseAcpAgent(model: string) {
    lastAcpAgent.current = model;
    setAgentId(model);
  }
  function chooseAgentGroup(group: string) {
    if (group !== ACP_GROUP) { setAgentId(group); return; }
    const next = isolatedCreation
      ? acpAgents.find((entry) => entry.model === lastAcpAgent.current) ?? acpAgents[0]
      : pickReadyAgent(acpAgents, lastAcpAgent.current);
    setAgentId(next?.model ?? '');
  }
  // Never isolated (useWorktree excludes it), so the input carries no environment.
  async function createInWorktree(thread: Parameters<typeof createThread>[0]) {
    const options = {
      ...(worktreeBranch.trim() ? { branch: worktreeBranch.trim() } : {}),
      ...(worktreeBase.trim() ? { base: worktreeBase.trim() } : {}),
    };
    const key = JSON.stringify([thread, options]);
    const clientRequestId = worktreeRequests.current.get(key) ?? requestId();
    worktreeRequests.current.set(key, clientRequestId);
    const started = await createThreadInWorktree(thread, { ...options, clientRequestId });
    if (started.setup && !started.setup.completed) {
      // Keep the thread; the reason (and the setup's output) stay on the form.
      setCreated(started.thread);
      setSetupFailed(true);
      throw new WorktreeSetupFailed([started.setup.error, ...(started.setup.output ?? [])].filter(Boolean).join('\n').slice(0, 4000));
    }
    return started.thread;
  }
  function askAdapterInstall(entry: ModelOptionDto, createAfter: boolean) {
    setAdapterError(null);
    setAdapterPrompt({ entry, createAfter });
  }
  async function confirmAdapterInstall() {
    if (!adapterPrompt || busy || isolatedCreation) return;
    const { entry, createAfter } = adapterPrompt;
    setBusy(true);
    setInstallingAgentId(entry.id);
    setAdapterError(null);
    try {
      await installOrUpdateAgentBackend('acp', 'install', entry.id);
      if (!alive.current) return;
      const agents = await fetchAgentBackendAgents('acp');
      if (!alive.current) return;
      const installed = agents.find(candidate => candidate.id === entry.id);
      if (installed?.acpAgent?.availability !== 'ready') throw new Error(translate('workbench.adapterInstallNotReady'));
      const records = await fetchAgentBackendModelsFor('acp', { agentId: installed.model, cwd: selectedWorkspace?.absPath ?? null });
      if (!alive.current) return;
      const next = records.find(record => record.model === model) ?? pickModel(records);
      if (!next) throw new Error(translate('workbench.unableToLoadAgentModels'));
      setAgentOptions(agents);
      setAgentId(installed.model);
      applyModels(records);
      if (createAfter) await createSelectedThread(next.model, next.defaultReasoningEffort ?? null);
      if (alive.current) setAdapterPrompt(null);
    } catch (caught) {
      if (alive.current) setAdapterError(errorText(caught, translate('workbench.adapterInstallFailed')));
    } finally {
      if (alive.current) { setInstallingAgentId(null); setBusy(false); }
    }
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    if (environmentConnectionId && environmentUnavailable) { setError({ at: 'create', message: environmentUnavailable }); return; }
    if (!selectedBackend || !backendCanStart(selectedBackend)) {
      setError({ at: 'create', message: translate("workbench.chooseAnAvailableBackendBeforeCreatingA") });
      return;
    }
    if (hostScope && selectedAgent?.acpAgent?.availability === 'adapter_missing') return;
    if (!isolatedCreation && provider === 'acp' && selectedAgent?.acpAgent?.availability === 'adapter_missing') {
      askAdapterInstall(selectedAgent, true);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await createSelectedThread();
    } catch (caught) {
      setError({
        at: 'create',
        message: caught instanceof WorktreeSetupFailed ? caught.message
          : caught instanceof RunModeNotApplied
          ? translate("workbench.dshRunModeNotApplied", { value1: errorText(caught.cause, '') })
          : caught instanceof EnvironmentNotStarted ? environmentLabel('createdEnvironmentFailed')
          : isolatedCreation ? environmentError(caught)
          : errorText(caught, translate("workbench.unableToCreateThread")),
        ...(caught instanceof EnvironmentNotStarted ? { detail: caught.message } : caught instanceof WorktreeSetupFailed ? { detail: caught.detail } : {}),
      });
    } finally {
      setBusy(false);
    }
  }

  if (loading) {
    return (
      <div className="host-empty-state rounded-lg border px-6 py-12 text-center">
        {translate("workbench.loadingCreationForm")}</div>
    );
  }

  const backendUnavailable = selectedBackend && !backendCanStart(selectedBackend);
  const selectedBackendAction = selectedBackend?.installation.installed ? translate("workbench.update") : translate("workbench.install");
  const selectedBackendActionAvailable = !hostScope && selectedBackend
    ? selectedBackend.installation.installed
      ? Boolean(selectedBackend.installation.updateCommand)
      : Boolean(selectedBackend.installation.installCommand)
    : false;
  const selectedBackendBusy = selectedBackend
    ? runtimeBusyProvider === selectedBackend.provider || selectedBackend.installation.busy
    : false;
  const selectedBackendBusyLabel = selectedBackend?.installation.installed
    ? translate("workbench.updating")
    : translate("workbench.installing");

  return (
    <form
      onSubmit={handleSubmit}
      className={compact ? 'thread-create-form flex min-h-0 flex-col gap-3 text-sm' : 'space-y-5'}
    >
      {compact ? (
        <div className="shrink-0 pr-8">
          {/* One name for one thing (§13): a thread, created here. */}
          <h2 className="text-base font-semibold text-[var(--theme-fg)]">{translate("workbench.newThread")}</h2>
        </div>
      ) : null}

      <div className={compact ? 'min-h-0 space-y-3 overflow-y-auto overscroll-contain pr-1' : 'space-y-5'}>
      <Field id={`${formId}-thread-first-prompt`} label={translate("workbench.firstPrompt")}>
        <textarea
          id={`${formId}-thread-first-prompt`}
          disabled={fieldsLocked}
          value={firstPrompt}
          rows={compact ? 2 : 3}
          onChange={(event) => setFirstPrompt(event.target.value)}
          onKeyDown={(event) => {
            // The composer's own send keys: Ctrl or Command with Enter creates and sends.
            if (event.key === 'Enter' && matchesSendModKey(event) && !event.nativeEvent.isComposing) {
              event.preventDefault();
              event.currentTarget.form?.requestSubmit();
            }
          }}
          placeholder={translate("workbench.firstPromptPlaceholder")}
          className={`${controlClass} min-h-[4.5rem] resize-y py-2 leading-6`}
        />
      </Field>
      {!backendChoiceHidden ? <fieldset>
        <legend className="host-form-label text-xs font-medium">{translate("workbench.backend")}</legend>
        {compact ? (
          <Select
            id={`${formId}-thread-backend`}
            disabled={fieldsLocked || runtimeBusyProvider !== null}
            value={provider}
            onValueChange={(selectedValue) => setProvider(selectedValue as AgentBackendIdDto)}
            className={controlClass}
          >
            {backends.map((backend) => (
              <option key={backend.provider} value={backend.provider} disabled={!backendCanStart(backend)}>
                {backend.displayName}
                {backendCanStart(backend) ? '' : translate("workbench.notAvailable")}
              </option>
            ))}
            {!acpAdvertised ? (
              <option value="acp" disabled>
                {translate("workbench.aCPAgentEnableOnDevice")}</option>
            ) : null}
          </Select>
        ) : (
          <div aria-label={translate("workbench.backend")} className="product-segmented mt-2 !grid w-full grid-cols-2 sm:!flex" role="radiogroup">
            {backends.map((backend) => {
              const selected = backend.provider === provider;
              return (
                <label
                  className="product-segment relative min-w-0 flex-1 disabled:cursor-not-allowed disabled:opacity-45"
                  key={backend.provider}
                >
                  <input
                    checked={selected}
                    className="sr-only"
                    disabled={!backendCanStart(backend) || fieldsLocked || runtimeBusyProvider !== null}
                    name={`${formId}-backend`}
                    onChange={() => setProvider(backend.provider)}
                    type="radio"
                    value={backend.provider}
                  />
                  {backend.displayName}
                </label>
              );
            })}
          </div>
        )}

        {selectedBackend && provider !== 'acp' && !isolatedCreation ? (
          <div className="mt-3 flex flex-col gap-2 border-b border-[var(--theme-border)] pb-4 sm:flex-row sm:items-center sm:justify-between">
            <p className="flex min-w-0 items-center gap-1.5 text-xs leading-5 text-[var(--theme-fg-muted)]">
              {selectedBackend.installation.installed
                ? translate("workbench.installed", { value1: selectedBackend.installation.installedVersion ? ` · ${selectedBackend.installation.installedVersion}` : '' })
                : translate("workbench.runtimeIsNotInstalled")}
              {/* The runtime's last failure is behind a mark, not a sentence. */}
              {!selectedBackend.installation.installed && (selectedBackend.installation.lastError ?? selectedBackend.status.lastError)
                ? <ErrorMark message={(selectedBackend.installation.lastError ?? selectedBackend.status.lastError)!} />
                : null}
            </p>
            {selectedBackendActionAvailable ? (
              <span className="flex shrink-0 items-center gap-2">
                <button
                  aria-label={`${selectedBackendAction} ${selectedBackend.displayName}`}
                  className="host-secondary-button min-h-10 shrink-0 rounded-md border px-3 text-xs font-semibold transition disabled:cursor-not-allowed disabled:opacity-50"
                  disabled={fieldsLocked || selectedBackendBusy || runtimeBusyProvider !== null}
                  onClick={() => void handleRuntimeAction(selectedBackend)}
                  type="button"
                >
                  {selectedBackendBusy ? selectedBackendBusyLabel : translate("workbench.runtime", { value1: selectedBackendAction })}
                </button>
                {error?.at === 'runtime' ? <ErrorMark message={error.message} /> : null}
              </span>
            ) : null}
          </div>
        ) : null}
        {!acpAdvertised && !isolatedCreation ? (
          <p className="mt-2 text-xs leading-5 text-[var(--theme-fg-muted)]">
            {translate("workbench.aCPIsNotEnabledOnThisSupervisor")}<code className="mx-1 font-mono">acp</code>
            {translate("workbench.to")} <code className="font-mono">POCKYMOE_ENABLED_AGENT_PROVIDERS</code>.
          </p>
        ) : null}
      </fieldset> : null}

      <Field id={`${formId}-thread-workspace`} label={translate("workbench.workspace")}>
        <Select
          id={`${formId}-thread-workspace`}
          disabled={fieldsLocked}
          value={workspaceId}
          onValueChange={(selectedValue) => setWorkspaceId(selectedValue)}
          className={controlClass}
        >
          {!workspaceId ? <option value="">{translate("workbench.chooseAWorkspace")}</option> : null}
          {workspaces.map((workspace) => (
            <option key={workspace.id} value={workspace.id}>
              {workspace.label} · {shortPath(workspace.absPath)}
            </option>
          ))}
        </Select>
        {!hostScope && workspaces.length === 0 ? (
          <p className="mt-2 text-xs leading-5 text-[var(--theme-fg-muted)]">
            {translate("workbench.addAWorkspaceBeforeCreatingAThread")}{' '}
            <Link className="font-semibold text-[var(--theme-accent-strong)] hover:underline" to={currentRelayScopedPath('/workspaces/new')}>
              {translate("workbench.addWorkspace")}</Link>
          </p>
        ) : initialWorkspaceId && !workspaces.some((workspace) => workspace.id === initialWorkspaceId) ? (
          <p className="mt-2 text-xs leading-5 text-[var(--status-warning-fg)]" role="status">
            {translate("workbench.theRequestedWorkspaceIsUnavailableChooseAnother")}</p>
        ) : null}
      </Field>

      {isAcpAgentSelection ? (
        <fieldset>
          <legend className="host-form-label text-xs font-medium">{translate("workbench.agent")}</legend>
          {protocolAware ? (
            <div className="mt-2 flex min-w-0 items-center gap-2">
              <div aria-label={translate("workbench.agent")} className="product-segmented !grid min-w-0 flex-1 grid-cols-3 sm:!flex" role="radiogroup">
                {[...nativeAgents.map((entry) => ({ value: entry.model, label: entry.displayName })), { value: ACP_GROUP, label: translate("workbench.acpAgentGroup") }].map((choice) => (
                  <label className="product-segment relative min-w-0 flex-1 truncate" key={choice.value}>
                    <input
                      checked={agentGroup === choice.value}
                      className="sr-only"
                      disabled={fieldsLocked || installingAgentId !== null}
                      name={`${formId}-agent-group`}
                      onChange={() => chooseAgentGroup(choice.value)}
                      type="radio"
                      value={choice.value}
                    />
                    {choice.label}
                  </label>
                ))}
              </div>
              {/* A native agent needs only its own CLI; without it, say so here. */}
              {!isolatedCreation && selectedAgent && isNativeEntry(selectedAgent) && selectedAgent.acpAgent?.availability !== 'ready'
                ? <ErrorMark kind="unavailable" message={translate("workbench.baseAgentMissing")} detail={selectedAgent.acpAgent?.baseCommand || undefined} />
                : null}
            </div>
          ) : null}
          {agentGroup === ACP_GROUP ? <div
            className={`mt-2 ${compact ? 'max-h-32' : 'max-h-64'} divide-y divide-[var(--theme-border)] overflow-y-auto overscroll-contain rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface)]`}
            role="radiogroup"
            aria-label={translate(protocolAware ? "workbench.acpAgentGroup" : "workbench.agent")}
          >
            {acpAgents.map((entry) => {
              const meta = entry.acpAgent;
              const ready = isolatedCreation || meta?.availability === 'ready' || meta?.availability === 'adapter_missing';
              const adapterMissing = meta?.availability === 'adapter_missing';
              const installing = installingAgentId === entry.id || meta?.busy === true;
              const signInNeeded = !isolatedCreation && meta?.availability === 'ready' && meta.connectionStatus === 'sign_in_required';
              const canSignIn = signInNeeded && signInOwner && Boolean(meta?.signInCommand);
              const selected = entry.model === agentId;
              const statusLabel =
                isolatedCreation ? environmentLabel('harnessUnverified') : meta?.availability === 'base_missing'
                  ? translate("workbench.baseAgentMissing")
                  : adapterMissing
                    ? translate("workbench.adapterNeeded")
                    : meta?.availability === 'server_unavailable'
                      ? translate("workbench.aCPUnavailable")
                      : signInNeeded ? translate("workbench.signInNeeded") : meta?.statusMessage === 'Ready' ? translate("workbench.ready") : meta?.statusMessage?.startsWith('ACP verification failed:') ? translate("workbench.connectionFailed") : translate("workbench.installed_7bb440");
              return (
                <div key={entry.id} className="flex min-w-0 items-stretch gap-2 px-2 py-2">
                  <label
                    title={isolatedCreation ? undefined : meta?.statusMessage}
                    className={`product-radio-option relative min-w-0 flex-1 rounded-md px-2.5 py-2 text-left outline-none transition ${
                      selected
                        ? 'bg-[var(--theme-surface-strong)] text-[var(--theme-fg)]'
                        : ready
                          ? 'text-[var(--theme-fg)] hover:bg-[var(--theme-hover)]'
                          : 'cursor-not-allowed text-[var(--theme-fg-muted)] opacity-70'
                    }`}
                  >
                    <input
                      checked={selected}
                      className="sr-only"
                      disabled={!ready || fieldsLocked || installingAgentId !== null}
                      name={`${formId}-agent`}
                      onChange={() => chooseAcpAgent(entry.model)}
                      type="radio"
                      value={entry.model}
                    />
                    <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                      <span className="truncate font-medium">{agentDisplayName(entry.model, entry.displayName)}</span>
                      <span className="host-pill rounded-full px-2 py-0.5 text-[0.68rem]">{statusLabel}</span>
                    </span>
                    {!isolatedCreation && <span className="mt-1 block truncate font-mono text-[0.68rem] text-[var(--theme-fg-muted)]">
                      {meta?.serverCommand ?? translate("workbench.unavailable")}
                    </span>}
                    {/* How to sign in stays visible: a title is not reachable by touch. */}
                    {signInNeeded && <span className="mt-1 block text-[0.68rem] leading-4 text-[var(--theme-fg-muted)]">
                      {canSignIn
                        ? translate("workbench.signInFromTheWeb", { value1: meta?.signInCommand })
                        : meta?.signInCommand
                          ? translate("workbench.signInWithCommand", { value1: meta?.signInCommand })
                          : translate("workbench.signInWithTheAgentCli")}
                    </span>}
                  </label>
                  {canSignIn ? (
                    <button
                      type="button"
                      onClick={() => setSignInEntry(entry)}
                      disabled={fieldsLocked || installingAgentId !== null}
                      aria-label={translate('devices.signInTo', { value1: entry.displayName })}
                      className="host-secondary-button my-auto min-h-11 shrink-0 rounded-md border px-3 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-60"
                    >
                      {translate('workbench.signInAction')}
                    </button>
                  ) : null}
                  {!hostScope && !isolatedCreation && adapterMissing && meta?.installCommand ? (
                    <button
                      type="button"
                      onClick={() => askAdapterInstall(entry, false)}
                      disabled={fieldsLocked || installing || installingAgentId !== null}
                      className="host-secondary-button my-auto min-h-11 shrink-0 rounded-md border px-3 text-xs font-medium transition disabled:cursor-not-allowed disabled:opacity-60"
                    >
                      {installing ? translate("workbench.installing") : translate("workbench.installAdapter")}
                    </button>
                  ) : null}
                </div>
              );
            })}
          </div> : null}
        </fieldset>
      ) : null}

      {!hostScope && <Field id={`${formId}-environment`} label={environmentLabel('executionEnvironment')}>
        <Select id={`${formId}-environment`} value={environmentConnectionId} disabled={fieldsLocked || environmentLoading || runtimeBusyProvider !== null}
          onValueChange={value => { setEnvironmentConnectionId(value); setError(null); }} className={controlClass}
          options={[
            { value: '', label: environmentLabel('host') },
            ...environmentConnections.map(connection => ({ value: connection.id, label: connection.name, disabled: !environmentSupported || !!sharedWorkspaceId })),
          ]} />
        <div className="mt-1.5 flex items-start gap-1.5 text-xs leading-5 text-[var(--theme-fg-muted)]">
          <span>{environmentLoading ? environmentLabel('loading') : environmentLabel('newThreadEnvironmentHint')}</span>
          {environmentUnavailable ? <ErrorMark kind="unavailable" message={environmentUnavailable} />
            : environmentLoadError ? <ErrorMark kind="unavailable" message={environmentLoadError} onRetry={() => setEnvironmentLoadAttempt(value => value + 1)} />
              : !environmentLoading && !environmentConnections.length ? <ErrorMark kind="unavailable" message={environmentLabel('setupHint')} /> : null}
        </div>
      </Field>}

      {worktreeAvailable ? (
        <div className="thread-create-worktree">
          <label className="flex min-h-11 cursor-pointer items-center gap-2.5 text-sm font-medium">
            <input
              id={`${formId}-worktree`}
              type="checkbox"
              role="switch"
              checked={worktreeOn}
              disabled={fieldsLocked}
              onChange={(event) => { setWorktreeOn(event.currentTarget.checked); setError(null); }}
              className="h-5 w-5 shrink-0 accent-[var(--theme-accent-solid)] disabled:cursor-not-allowed disabled:opacity-50"
            />
            {worktreeText('toggle')}
          </label>
          {worktreeOn ? (
            <>
              {selectedWorkspace && worktreeNameFromTitle(title) ? (
                <PathChip
                  path={worktreePathPreview(selectedWorkspace.absPath, worktreeNameFromTitle(title)!)}
                  display={shortPath(worktreePathPreview(selectedWorkspace.absPath, worktreeNameFromTitle(title)!), 60)}
                  className="mb-2 max-w-full text-xs"
                />
              ) : null}
              <div className="grid gap-3 sm:grid-cols-2">
                <Field id={`${formId}-worktree-branch`} label={worktreeText('branch')}>
                  <input id={`${formId}-worktree-branch`} value={worktreeBranch} disabled={fieldsLocked}
                    onChange={(event) => setWorktreeBranch(event.target.value)}
                    placeholder={`agent/${worktreeNameFromTitle(title) ?? '…'}`}
                    className={controlClass} autoComplete="off" spellCheck={false} />
                </Field>
                <Field id={`${formId}-worktree-base`} label={worktreeText('base')}>
                  <input id={`${formId}-worktree-base`} value={worktreeBase} disabled={fieldsLocked}
                    onChange={(event) => setWorktreeBase(event.target.value)}
                    placeholder="HEAD" title={worktreeText('baseHint')}
                    className={controlClass} autoComplete="off" spellCheck={false} />
                </Field>
              </div>
            </>
          ) : (
            <p className="-mt-1 text-xs leading-5 text-[var(--theme-fg-muted)]">{worktreeText('hint')}</p>
          )}
        </div>
      ) : null}

      <div className={selectedModel?.supportedReasoningEfforts.length ? 'grid gap-5 sm:grid-cols-2' : ''}>
        <Field id={`${formId}-thread-model`} label={translate("workbench.model")}>
          {isolatedCreation ? <>
            <input id={`${formId}-thread-model`} value={model} disabled={fieldsLocked}
              onChange={event => { setModel(event.target.value); setReasoningEffort(null); }}
              className={controlClass} autoComplete="off" spellCheck={false} />
            <p className="mt-1.5 text-xs leading-5 text-[var(--theme-fg-muted)]">{environmentLabel('isolatedModelHint')}</p>
          </> : <Select
            id={`${formId}-thread-model`}
            value={model}
            disabled={fieldsLocked || models.length === 0}
            onValueChange={(selectedValue) => {
              const next = models.find((entry) => entry.model === selectedValue) ?? null;
              setModel(selectedValue);
              setReasoningEffort((current) =>
                current && next?.supportedReasoningEfforts.some((entry) => entry.reasoningEffort === current)
                  ? current
                  : (next?.defaultReasoningEffort ?? null),
              );
            }}
            className={controlClass}
          >
            {models.length === 0 ? <option value="">{translate(selectedAgent?.acpAgent?.availability === 'adapter_missing' ? "workbench.adapterNeeded" : "workbench.noModelsAvailable")}</option> : null}
            {models.map((entry) => (
              <option key={entry.id} value={entry.model}>
                {entry.displayName}
              </option>
            ))}
          </Select>}
        </Field>

        {selectedModel && selectedModel.supportedReasoningEfforts.length > 0 ? (
          <Field id={`${formId}-thread-effort`} label={translate("workbench.reasoningEffort")}>
            <Select
              id={`${formId}-thread-effort`}
              disabled={fieldsLocked}
              value={reasoningEffort ?? ''}
              onValueChange={(selectedValue) =>
                setReasoningEffort((selectedValue || null) as ReasoningEffortDto | null)
              }
              className={controlClass}
            >
              {selectedModel.supportedReasoningEfforts.map((entry) => (
                <option key={entry.reasoningEffort} value={entry.reasoningEffort}>
                  {entry.reasoningEffort ? formatReasoningEffortLabel(entry.reasoningEffort) : translate("workbench.providerDefault")}
                </option>
              ))}
            </Select>
          </Field>
        ) : null}

        {provider === 'acp' && agentId === 'deepseek' && runModes.length > 0 ? (
          <Field id={`${formId}-thread-run-mode`} label={translate("settings.dshRunMode")}>
            <Select
              id={`${formId}-thread-run-mode`}
              disabled={busy || Boolean(created)}
              value={runMode}
              onValueChange={(selectedValue) => setRunMode(selectedValue)}
              className={controlClass}
            >
              {runModes.map((mode) => (
                <option key={mode.id} value={mode.id} disabled={Boolean(mode.broken)}>{dshRunModeName(mode)}</option>
              ))}
            </Select>
            <p className="host-muted mt-1 text-xs">
              {dshRunModeHint(runModes.find((mode) => mode.id === runMode))}
            </p>
          </Field>
        ) : null}
      </div>

      <Field id={`${formId}-thread-title`} label={translate("workbench.title")}>
        <input
          id={`${formId}-thread-title`}
          disabled={fieldsLocked}
          value={title}
          onChange={(event) => setTitle(event.target.value)}
          placeholder={translate("workbench.optionalFallsBackToFirstPrompt")}
          className={controlClass}
        />
      </Field>

      {signInEntry && (
        <HarnessSignInDialog
          deviceId={relayModeActive() ? environmentDeviceId : null}
          agentId={signInEntry.id}
          name={signInEntry.displayName}
          onClose={() => void afterSignIn()}
        />
      )}
      {adapterPrompt ? (
        <FormDialog title={translate('workbench.adapterInstallTitle')}
          description={translate('workbench.adapterInstallDescription', { agent: adapterPrompt.entry.displayName })}
          busy={busy} onClose={() => { setAdapterPrompt(null); setAdapterError(null); }}>
          <div className="mt-4 flex items-center justify-end gap-2">
            <button type="button" disabled={busy} onClick={() => setAdapterPrompt(null)} className="host-secondary-button min-h-11 rounded-md border px-4 text-sm disabled:opacity-50">{translate('workbench.cancel')}</button>
            <button type="button" disabled={busy} onClick={() => void confirmAdapterInstall()} className="ui-action-primary min-h-11 rounded-md px-4 text-sm font-semibold disabled:opacity-50">
              {busy ? translate('workbench.installing') : adapterError ? translate('workbench.adapterInstallRetry') : translate('workbench.adapterInstallConfirm')}
            </button>
            {adapterError ? <ErrorMark message={adapterError} /> : null}
          </div>
        </FormDialog>
      ) : null}

      </div>

      <div className="thread-create-actions flex shrink-0 flex-wrap items-center gap-2 pt-1">
        <button
          type="submit"
          disabled={
            busy ||
            Boolean(environmentConnectionId && environmentUnavailable) ||
            Boolean(hostScope && selectedAgent?.acpAgent?.availability === 'adapter_missing') ||
            !selectedBackend ||
            !backendCanStart(selectedBackend) ||
            !workspaceId ||
            (isolatedCreation ? !model.trim() : selectedAgent?.acpAgent?.availability !== 'adapter_missing' && (!model || !selectedModel)) ||
            (!isolatedCreation && provider === 'acp' && !['ready', 'adapter_missing'].includes(selectedAgent?.acpAgent?.availability ?? ''))
          }
          className={
            compact
              ? 'ui-action-primary min-h-11 rounded-md px-4 text-sm font-semibold transition disabled:cursor-not-allowed'
              : 'ui-action-primary min-h-11 rounded-md px-5 font-semibold transition disabled:cursor-not-allowed'
          }
        >
          {busy ? created && environmentConnectionId ? environmentLabel('startingCreatedEnvironment') : translate("workbench.creating")
            : created ? environmentConnectionId ? environmentLabel('retryEnvironmentStart') : setupFailed ? worktreeText('openThread') : translate("workbench.retryRunMode")
            : firstPrompt.trim() ? translate("workbench.createAndSend") : translate("workbench.createThread_ea3fa3")}
        </button>
        {error && error.at !== 'runtime' ? (
          <ErrorMark
            message={error.message}
            detail={error.detail}
            onRetry={error.at === 'load' ? () => { setError(null); setLoading(true); setLoadAttempt((value) => value + 1); }
              : error.at === 'models' ? () => { setError(null); setModelsAttempt((value) => value + 1); }
              : undefined}
          />
        ) : backendUnavailable ? (
          <ErrorMark kind="unavailable" message={translate("workbench.selectAnAvailableBackendBeforeCreatingA")} />
        ) : null}
        {created && !busy && !setupFailed ? (
          <button
            type="button"
            onClick={() => onCreated(created)}
            className="host-secondary-button min-h-11 rounded-md border px-3 text-sm font-medium transition"
          >
            {translate("workbench.openCreatedThread")}
          </button>
        ) : null}
        {onCancel ? (
          <button
            type="button"
            onClick={onCancel}
            disabled={busy}
            className={
              compact
                ? 'host-secondary-button min-h-11 rounded-md border px-3 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-60'
                : 'host-secondary-button min-h-11 rounded-md border px-5 font-medium transition disabled:cursor-not-allowed disabled:opacity-60'
            }
          >
            {translate("workbench.cancel")}</button>
        ) : null}
      </div>
    </form>
  );
}
