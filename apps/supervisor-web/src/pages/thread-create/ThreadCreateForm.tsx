import { useHostScope } from '../../lib/hostCapabilities';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Select, ErrorMark, PathChip, agentDisplayName, formatReasoningEffortLabel, matchesSendModKey, permissionHint, PERMISSION_LABEL } from '@pockymoe/thread-ui';
import type { FormEvent, ReactNode } from 'react';
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { mySetupHref } from '../../lib/devicesRoute';
import { seedThreadDraft } from '../useThreadDrafts';
import { Link } from 'react-router-dom';
import { Plus } from 'lucide-react';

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
import { currentRelayDeviceIdFromPath } from '../../lib/relayRoutes';
import { worktreeNameFromTitle, worktreePathPreview, worktreeText } from '../../lib/worktreeI18n';
import { readWorkspaceSort, sortWorkspaces, useWorkspaceSort } from '../../lib/workspaceOrder';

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

/* Runtimes that list `harnessProtocol` run Codex and Claude natively by default: the
   form offers them first and the ACP agents (ACP Codex and Claude among them) under
   one "ACP agent" choice. Older runtimes list every agent flat, as before. */
const ACP_GROUP = 'acp';
const isNativeEntry = (entry: ModelOptionDto) => entry.acpAgent?.harnessProtocol === 'native';

/** Harnesses that keep their sign-in in the device's shared keyring cannot run with a person's own sign-ins (docs/device-profiles.md#launching). */
const PROFILE_UNSUPPORTED = new Set(['cursor', 'copilot']);
/**
 * What a recipient with their own sign-ins may pick: not Cursor or Copilot,
 * and Codex and Claude only as their ACP adapters (the device pins a person's
 * thread to the adapter even when the native one is asked for).
 */
export function profileHarnessShown(entry: ModelOptionDto) {
  if (isNativeEntry(entry)) return false;
  const id = (entry.acpAgent?.baseAgentId ?? entry.model).replace(/^acp:/, '');
  return !PROFILE_UNSUPPORTED.has(id);
}

/** The worktree thread exists; its repository setup failed. Say why, then open it on request. */
class WorktreeSetupFailed extends Error {
  constructor(readonly detail: string) {
    super(worktreeText('setupFailed'));
  }
}

const requestId = () => globalThis.crypto?.randomUUID?.() ?? `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;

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

/** What the window keeps when the device changes: the reader's words, and the harness they picked. */
export interface ThreadCreateDraft { title: string; prompt: string; agentId: string }

/**
 * The new-thread form, the body of the one new-thread window (`NewThreadWindow`,
 * components/create/CreateWindows.tsx). Every request goes to `deviceId`.
 */
export function ThreadCreateForm({
  deviceId,
  deviceField,
  initialWorkspaceId,
  initialTitle = '',
  initialPrompt = '',
  initialAgentId,
  addedWorkspace,
  onAddWorkspace,
  onDraftChange,
  onBusyChange,
  onCreated,
  onCancel,
}: {
  /** The device the thread starts on; left out, the page's device (`/devices/:id/...`). Null: this Supervisor (local mode). */
  deviceId?: string | null | undefined;
  /** The device picker, drawn above the workspace (the window's). */
  deviceField?: ReactNode;
  initialWorkspaceId?: string | null | undefined;
  initialTitle?: string | null | undefined;
  initialPrompt?: string | null | undefined;
  /** The harness picked on another device, chosen again here when it is ready. */
  initialAgentId?: string | undefined;
  /** A workspace just added from this window: listed and selected. */
  addedWorkspace?: WorkspaceDto | null | undefined;
  /** Opens the workspace window for this device (the `+` beside the workspace). */
  onAddWorkspace?: (() => void) | undefined;
  onDraftChange?: ((draft: ThreadCreateDraft) => void) | undefined;
  /** True while creating: the window does not close then. */
  onBusyChange?: ((busy: boolean) => void) | undefined;
  onCreated: (thread: ThreadDto) => void;
  onCancel?: () => void;
}) {
  const { locale: i18nLocale } = useI18n();
  const shellNav = useAppShellNav();
  const formId = useId();
  const controlClass = 'host-form-control mt-1.5 h-10 w-full rounded-lg border px-3 text-sm outline-none transition';
  const defaultBackend = shellNav?.defaultBackend ?? defaultAgentBackendId;

  const hostScope = useHostScope();
  const [workspaces, setWorkspaces] = useState<WorkspaceDto[]>([]);
  // The order of the Workspaces page: pinned, then the reader's choice.
  const [workspaceSort] = useWorkspaceSort();
  const [backends, setBackends] = useState<AgentBackendDto[]>([]);
  const [allAgentOptions, setAgentOptions] = useState<ModelOptionDto[]>([]);
  // A recipient whose grant gives them their own sign-ins on this device.
  const [profileHolder, setProfileHolder] = useState(false);
  // Who reads the form is known: until then the harness list is not drawn,
  // so a holder never sees harnesses they cannot use, or the owner's sign-in hints.
  const [accessKnown, setAccessKnown] = useState(false);
  const agentOptions = useMemo(() => (profileHolder ? allAgentOptions.filter(profileHarnessShown) : allAgentOptions), [allAgentOptions, profileHolder]);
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
  // Full access unless this thread is told to ask; the choice is not remembered.
  const [askFirst, setAskFirst] = useState(false);
  const [created, setCreated] = useState<ThreadDto | null>(null);
  const [routeDeviceId] = useState(() => (deviceId !== undefined ? deviceId : currentRelayDeviceIdFromPath()));
  // Requests name the device only when the window chose one; otherwise they go where the page's go.
  const device = deviceId ?? undefined;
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
    setProfileHolder(false);
    setAccessKnown(false);
    if (hostScope) { setSignInOwner(false); setAccessKnown(true); return; }
    if (!relayModeActive()) { setSignInOwner(true); setAccessKnown(true); return; }
    if (!routeDeviceId) { setSignInOwner(false); setAccessKnown(true); return; }
    let cancelled = false;
    fetchRelayAccess({ deviceId: routeDeviceId }).then(
      (access) => { if (!cancelled) { setSignInOwner(access.kind === 'owner'); setProfileHolder(access.kind === 'shared' && access.ownProfile === true); setAccessKnown(true); } },
      () => { if (!cancelled) { setSignInOwner(false); setAccessKnown(true); } },
    );
    return () => { cancelled = true; };
  }, [routeDeviceId, Boolean(hostScope)]);
  async function afterSignIn() {
    setSignInEntry(null);
    try {
      const agents = await fetchAgentBackendAgents('acp', undefined, device);
      if (!alive.current) return;
      setAgentOptions(agents);
      setModelsAttempt(value => value + 1);
    } catch {
      /* The list keeps its last state; reopening the form reloads it. */
    }
  }
  // A hidden harness never stays chosen: pick the first one the holder may use.
  useEffect(() => {
    if (!profileHolder || !agentId || agentOptions.some((entry) => entry.model === agentId)) return;
    setAgentId(pickReadyAgent(agentOptions)?.model ?? '');
  }, [profileHolder, agentOptions, agentId]);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => { onDraftChange?.({ title, prompt: firstPrompt, agentId }); }, [title, firstPrompt, agentId, onDraftChange]);
  useEffect(() => { onBusyChange?.(busy); }, [busy, onBusyChange]);
  // A workspace added from the window: listed (the list may not have it yet) and chosen.
  useEffect(() => {
    if (!addedWorkspace) return;
    setWorkspaces((current) => (current.some((entry) => entry.id === addedWorkspace.id) ? current : [...current, addedWorkspace]));
    setWorkspaceId(addedWorkspace.id);
  }, [addedWorkspace]);

  const selectedBackend = backends.find((backend) => backend.provider === provider);
  const acpAdvertised = backends.some((backend) => backend.provider === 'acp');
  const selectedWorkspace = workspaces.find((workspace) => workspace.id === workspaceId) ?? null;
  const selectedModel = models.find((entry) => entry.model === model) ?? null;
  const isAcpAgentSelection =
    provider === 'acp' && agentOptions.some((entry) => entry.selectionKind === 'agent');
  const selectedAgent = agentOptions.find((entry) => entry.model === agentId) ?? null;
  const protocolAware = agentOptions.some((entry) => Boolean(entry.acpAgent?.harnessProtocol));
  const nativeAgents = protocolAware ? agentOptions.filter(isNativeEntry) : [];
  const acpAgents = protocolAware ? agentOptions.filter((entry) => !isNativeEntry(entry)) : agentOptions;
  const agentGroup = selectedAgent && isNativeEntry(selectedAgent) ? selectedAgent.model : ACP_GROUP;
  // Only the ACP harness to choose from: the agent choice below says everything.
  const backendChoiceHidden = (protocolAware || agentsByProtocol) && provider === 'acp';

  const fieldsLocked = busy || Boolean(created);
  // Owners add workspaces; a workspace share and a host scope cannot.
  const canAddWorkspace = Boolean(onAddWorkspace) && !hostScope && !sharedWorkspaceId;
  // Owner threads on the host only: shares and host scopes make no worktrees.
  const worktreeAvailable = !hostScope && !sharedWorkspaceId;
  const useWorktree = worktreeAvailable && worktreeOn;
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
    const shared = routeDeviceId && relayModeActive() && initialWorkspaceId && !hostScope
      ? fetchRelayAccess({ deviceId: routeDeviceId, workspaceId: initialWorkspaceId })
        .then((access) => (workspaceShare(access) ? access.workspaceId : null), () => null)
      : Promise.resolve(null);
    shared
      // A workspace share's first device request names its workspace, so the
      // encrypted handshake runs under that resource before the harness list.
      .then(async (sharedId): Promise<[WorkspaceDto[], AgentBackendDto[], string | null]> => {
        if (!sharedId) return [...await Promise.all([fetchWorkspaces(device), fetchAgentBackends(device)]), null];
        const record = await fetchWorkspace(sharedId, device);
        return [[record], await fetchAgentBackends(device), sharedId];
      })
      .then(async ([workspaceRecords, backendRecords, sharedId]): Promise<[WorkspaceDto[], AgentBackendDto[], string | null, boolean]> => {
        // A runtime whose ACP agent list names protocols runs Codex and Claude
        // natively inside it; its single-agent backends (OpenAI Codex, Claude
        // Agent, OpenCode) are the same agents, so the form offers the list only.
        const acp = backendRecords.find((backend) => backend.provider === 'acp');
        const agents = acp && canStart(acp) ? await fetchAgentBackendAgents('acp', undefined, device).catch(() => []) : [];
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
            ? (sortWorkspaces(workspaceRecords, readWorkspaceSort())[0]?.id ?? '')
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
      fetchAgentBackendAgents(provider, controller.signal, device)
        .then((agents) => {
          if (cancelled) {
            return;
          }
          setAgentOptions(agents);
          setAgentId((current) => pickReadyAgent(agents, current || initialAgentId)?.model ?? '');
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
      { ...(selectedWorkspace ? { cwd: selectedWorkspace.absPath } : {}), signal: controller.signal, ...(device !== undefined ? { deviceId: device } : {}) },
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
  }, [provider, workspaceId, selectedWorkspace?.absPath, modelsAttempt]);

  useEffect(() => {
    if (provider !== 'acp' || !agentId || !selectedWorkspace) {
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
    const query = { agentId, cwd: selectedWorkspace.absPath, signal: controller.signal, ...(device !== undefined ? { deviceId: device } : {}) };
    const canSelect = !hostScope && agentId === 'deepseek';
    const owner = canSelect && routeDeviceId
      ? fetchRelayAccess({ deviceId: routeDeviceId }).then((access) => access.kind === 'owner', () => false)
      : Promise.resolve(canSelect);
    const catalog = canSelect
      ? fetchAgentHarnessCatalog<{ models?: ModelOptionDto[]; runModes?: DshRunMode[] }>('acp', query).catch(() => null)
      : null;
    Promise.all([owner, catalog])
      .then(async ([isOwner, inventory]) => {
        if (cancelled) return;
        const records = inventory?.models ?? await fetchAgentBackendModelsFor('acp', query);
        if (cancelled) return;
        applyModels(records);
        if (!isOwner) return;
        const modes = inventory?.runModes ?? [];
        setRunModes(modes);
        setRunMode(modes.find((mode) => mode.isDefault && !mode.broken)?.id ?? '');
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
  }, [agentId, provider, selectedWorkspace, selectedAgent?.acpAgent?.availability, modelsAttempt]);

  async function reloadBackends(nextProvider: AgentBackendIdDto = provider) {
    const records = await fetchAgentBackends(device);
    setBackends(records);
    const requested = records.find((backend) => backend.provider === nextProvider);
    const selected =
      requested && canStart(requested)
        ? nextProvider
        : chooseProvider(records, defaultBackend);
    setProvider(selected);
    if (selected === 'acp') {
      const agents = await fetchAgentBackendAgents('acp', undefined, device);
      setAgentOptions(agents);
      setAgentId(pickReadyAgent(agents)?.model ?? '');
      return;
    }
    applyModels(await fetchAgentBackendModels(selected, device));
  }

  async function handleRuntimeAction(backend: AgentBackendDto) {
    const action = backend.installation.installed ? 'update' : 'install';
    setRuntimeBusyProvider(backend.provider);
    setError(null);
    try {
      await (device !== undefined
        ? installOrUpdateAgentBackend(backend.provider, action, undefined, device)
        : installOrUpdateAgentBackend(backend.provider, action));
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
    const input = {
      workspaceId, provider, ...(provider === 'acp' ? { agentId } : {}), model: nextModel,
      ...(nextEffort ? { reasoningEffort: nextEffort } : {}), approvalMode: askFirst ? 'guarded' : 'yolo',
      ...(trimmed ? { title: trimmed } : {}),
    } as const;
    const thread = created ?? await (sharedWorkspaceId && sharedWorkspaceId === workspaceId
      ? (device !== undefined ? createWorkspaceThread(sharedWorkspaceId, input, device) : createWorkspaceThread(sharedWorkspaceId, input))
      : useWorktree ? createInWorktree(input)
      : device !== undefined ? createThread(input, device) : createThread(input));
    if (!alive.current) return;
    if (!alive.current) return;
    const mode = runModes.find((entry) => entry.id === runMode);
    // Always explicit: the cached default can be stale once DSH's own default changes.
    if (provider === 'acp' && agentId === 'deepseek' && mode) {
      setCreated(thread);
      try {
        const action = { kind: 'selectRunMode', id: mode.id };
        await (device !== undefined ? postThreadHarnessAction(thread.id, action, device) : postThreadHarnessAction(thread.id, action));
      } catch (caught) {
        throw new RunModeNotApplied(caught);
      }
    }
    if (!alive.current) return;
    setCreated(null);
    if (firstPrompt.trim()) {
      seedThreadDraft(`${routeDeviceId ?? 'local'}:${thread.id}`, firstPrompt, true);
    }
    onCreated(thread);
  }
  function chooseAcpAgent(model: string) {
    lastAcpAgent.current = model;
    setAgentId(model);
  }
  function chooseAgentGroup(group: string) {
    if (group !== ACP_GROUP) { setAgentId(group); return; }
    const next = pickReadyAgent(acpAgents, lastAcpAgent.current);
    setAgentId(next?.model ?? '');
  }
  async function createInWorktree(thread: Parameters<typeof createThread>[0]) {
    const options = {
      ...(worktreeBranch.trim() ? { branch: worktreeBranch.trim() } : {}),
      ...(worktreeBase.trim() ? { base: worktreeBase.trim() } : {}),
    };
    const key = JSON.stringify([thread, options]);
    const clientRequestId = worktreeRequests.current.get(key) ?? requestId();
    worktreeRequests.current.set(key, clientRequestId);
    const worktree = { ...options, clientRequestId };
    const started = await (device !== undefined ? createThreadInWorktree(thread, worktree, device) : createThreadInWorktree(thread, worktree));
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
    if (!adapterPrompt || busy) return;
    const { entry, createAfter } = adapterPrompt;
    setBusy(true);
    setInstallingAgentId(entry.id);
    setAdapterError(null);
    try {
      await (device !== undefined
        ? installOrUpdateAgentBackend('acp', 'install', entry.id, device)
        : installOrUpdateAgentBackend('acp', 'install', entry.id));
      if (!alive.current) return;
      const agents = await fetchAgentBackendAgents('acp', undefined, device);
      if (!alive.current) return;
      const installed = agents.find(candidate => candidate.id === entry.id);
      if (installed?.acpAgent?.availability !== 'ready') throw new Error(translate('workbench.adapterInstallNotReady'));
      const records = await fetchAgentBackendModelsFor('acp', { agentId: installed.model, cwd: selectedWorkspace?.absPath ?? null, ...(device !== undefined ? { deviceId: device } : {}) });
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
    if (!selectedBackend || !canStart(selectedBackend)) {
      setError({ at: 'create', message: translate("workbench.chooseAnAvailableBackendBeforeCreatingA") });
      return;
    }
    if (hostScope && selectedAgent?.acpAgent?.availability === 'adapter_missing') return;
    if (provider === 'acp' && selectedAgent?.acpAgent?.availability === 'adapter_missing') {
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
          : errorText(caught, translate("workbench.unableToCreateThread")),
        ...(caught instanceof WorktreeSetupFailed ? { detail: caught.detail } : {}),
      });
    } finally {
      setBusy(false);
    }
  }

  if (loading) {
    // The device stays switchable while a slow one answers.
    return (
      <div className="thread-create-form space-y-3 text-sm">
        {deviceField}
        <div className="host-empty-state rounded-lg border px-6 py-10 text-center" role="status">
          {translate("workbench.loadingCreationForm")}</div>
      </div>
    );
  }

  const backendUnavailable = selectedBackend && !canStart(selectedBackend);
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
    // The window's body scrolls; the actions stay at its bottom edge (§4).
    <form onSubmit={handleSubmit} className="thread-create-form text-sm">
      <div className="space-y-3">
      <Field id={`${formId}-thread-first-prompt`} label={translate("workbench.firstPrompt")}>
        <textarea
          id={`${formId}-thread-first-prompt`}
          disabled={fieldsLocked}
          value={firstPrompt}
          rows={2}
          onChange={(event) => setFirstPrompt(event.target.value)}
          onKeyDown={(event) => {
            // The composer's own send keys: Ctrl or Command with Enter creates and sends.
            if (event.key === 'Enter' && matchesSendModKey(event) && !event.nativeEvent.isComposing) {
              event.preventDefault();
              event.currentTarget.form?.requestSubmit();
            }
          }}
          placeholder={translate("workbench.firstPromptPlaceholder")}
          className="host-form-control mt-1.5 min-h-[4.5rem] w-full resize-y rounded-lg border px-3 py-2 text-sm leading-6 outline-none transition"
        />
      </Field>
      {!backendChoiceHidden ? <fieldset>
        <legend className="host-form-label text-xs font-medium">{translate("workbench.backend")}</legend>
        <Select
            id={`${formId}-thread-backend`}
            disabled={fieldsLocked || runtimeBusyProvider !== null}
            value={provider}
            onValueChange={(selectedValue) => setProvider(selectedValue as AgentBackendIdDto)}
            className={controlClass}
          >
            {backends.map((backend) => (
              <option key={backend.provider} value={backend.provider} disabled={!canStart(backend)}>
                {backend.displayName}
                {canStart(backend) ? '' : translate("workbench.notAvailable")}
              </option>
            ))}
            {!acpAdvertised ? (
              <option value="acp" disabled>
                {translate("workbench.aCPAgentEnableOnDevice")}</option>
            ) : null}
          </Select>

        {selectedBackend && provider !== 'acp' ? (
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
        {!acpAdvertised ? (
          <p className="mt-2 text-xs leading-5 text-[var(--theme-fg-muted)]">
            {translate("workbench.aCPIsNotEnabledOnThisSupervisor")}<code className="mx-1 font-mono">acp</code>
            {translate("workbench.to")} <code className="font-mono">POCKYMOE_ENABLED_AGENT_PROVIDERS</code>.
          </p>
        ) : null}
      </fieldset> : null}

      {deviceField}
      <Field id={`${formId}-thread-workspace`} label={translate("workbench.workspace")}>
        <div className="flex min-w-0 items-end gap-2">
          <Select
            id={`${formId}-thread-workspace`}
            disabled={fieldsLocked}
            value={workspaceId}
            onValueChange={(selectedValue) => setWorkspaceId(selectedValue)}
            className={`${controlClass} min-w-0 flex-1`}
          >
            {!workspaceId ? <option value="">{translate("workbench.chooseAWorkspace")}</option> : null}
            {sortWorkspaces(workspaces, workspaceSort).map((workspace) => (
              <option key={workspace.id} value={workspace.id}>
                {workspace.label} · {shortPath(workspace.absPath)}
              </option>
            ))}
          </Select>
          {/* A workspace is added in its own window, stacked on this one, for this device. */}
          {canAddWorkspace ? (
            <button
              type="button"
              onClick={onAddWorkspace}
              disabled={fieldsLocked}
              aria-label={translate("files.addWorkspace")}
              title={translate("files.addWorkspace")}
              className="host-secondary-button inline-flex h-10 w-10 shrink-0 items-center justify-center rounded-lg border transition disabled:cursor-not-allowed disabled:opacity-60"
              data-testid="thread-create-add-workspace"
            >
              <Plus data-icon="add" aria-hidden="true" className="h-4 w-4" />
            </button>
          ) : null}
        </div>
        {!hostScope && workspaces.length === 0 ? (
          <p className="mt-2 text-xs leading-5 text-[var(--theme-fg-muted)]">
            {translate("workbench.addAWorkspaceBeforeCreatingAThread")}
          </p>
        ) : initialWorkspaceId && !workspaces.some((workspace) => workspace.id === initialWorkspaceId) ? (
          <p className="mt-2 text-xs leading-5 text-[var(--status-warning-fg)]" role="status">
            {translate("workbench.theRequestedWorkspaceIsUnavailableChooseAnother")}</p>
        ) : null}
      </Field>

      {isAcpAgentSelection ? (
        <fieldset>
          <legend className="host-form-label text-xs font-medium">{translate("workbench.agent")}</legend>
          {!accessKnown ? <div className="product-skeleton mt-2 h-24 w-full rounded-lg" role="status" aria-busy="true" data-testid="thread-create-agents-loading" /> : null}
          {accessKnown && protocolAware ? (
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
              {selectedAgent && isNativeEntry(selectedAgent) && selectedAgent.acpAgent?.availability !== 'ready'
                ? <ErrorMark kind="unavailable" message={translate("workbench.baseAgentMissing")} detail={selectedAgent.acpAgent?.baseCommand || undefined} />
                : null}
            </div>
          ) : null}
          {accessKnown && agentGroup === ACP_GROUP ? <div
            className={`mt-2 max-h-32 divide-y divide-[var(--theme-border)] overflow-y-auto overscroll-contain rounded-lg border border-[var(--theme-border)] bg-[var(--theme-surface)]`}
            role="radiogroup"
            aria-label={translate(protocolAware ? "workbench.acpAgentGroup" : "workbench.agent")}
          >
            {acpAgents.map((entry) => {
              const meta = entry.acpAgent;
              const ready = meta?.availability === 'ready' || meta?.availability === 'adapter_missing';
              const adapterMissing = meta?.availability === 'adapter_missing';
              const installing = installingAgentId === entry.id || meta?.busy === true;
              const signInNeeded = meta?.availability === 'ready' && meta.connectionStatus === 'sign_in_required';
              const canSignIn = signInNeeded && signInOwner && Boolean(meta?.signInCommand);
              const selected = entry.model === agentId;
              const statusLabel =
                meta?.availability === 'base_missing'
                  ? translate("workbench.baseAgentMissing")
                  : adapterMissing
                    ? translate("workbench.adapterNeeded")
                    : meta?.availability === 'server_unavailable'
                      ? translate("workbench.aCPUnavailable")
                      : signInNeeded ? translate("workbench.signInNeeded") : meta?.statusMessage === 'Ready' ? translate("workbench.ready") : meta?.statusMessage?.startsWith('ACP verification failed:') ? translate("workbench.connectionFailed") : translate("workbench.installed_7bb440");
              return (
                <div key={entry.id} className="flex min-w-0 items-stretch gap-2 px-2 py-2">
                  <label
                    title={meta?.statusMessage}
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
                    <span className="mt-1 block truncate font-mono text-[0.68rem] text-[var(--theme-fg-muted)]">
                      {meta?.serverCommand ?? translate("workbench.unavailable")}
                    </span>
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
                  {/* A recipient signs in to their own setup, on its page (docs/device-profiles.md#web). */}
                  {signInNeeded && profileHolder && routeDeviceId ? (
                    <Link
                      to={mySetupHref(routeDeviceId)}
                      className="host-secondary-button my-auto inline-flex min-h-11 shrink-0 items-center rounded-md border px-3 text-xs font-medium transition"
                      data-testid="thread-create-my-setup"
                    >
                      {translate('profiles.mySetup')}
                    </Link>
                  ) : null}
                  {!hostScope && adapterMissing && meta?.installCommand ? (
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
          <Select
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
          </Select>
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

      <fieldset>
        <legend className="host-form-label text-xs font-medium">{translate('chat.permission')}</legend>
        <div aria-label={translate('chat.permission')} className="product-segmented mt-1.5 !grid grid-cols-2 sm:!flex" role="radiogroup">
          {(['full', 'ask'] as const).map((mode) => (
            <label className="product-segment relative min-w-0 flex-1 truncate" key={mode}>
              <input type="radio" className="sr-only" name={`${formId}-permission`} value={mode} disabled={fieldsLocked}
                checked={askFirst === (mode === 'ask')} onChange={() => setAskFirst(mode === 'ask')} />
              {translate(PERMISSION_LABEL[mode])}
            </label>
          ))}
        </div>
        <p className="host-muted mt-1.5 text-xs">{translate(permissionHint(askFirst ? 'ask' : 'full', provider === 'acp' ? agentId : provider))}</p>
      </fieldset>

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
          deviceId={relayModeActive() ? routeDeviceId : null}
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

      {/* One footer for form windows (§4): a lead action, then Cancel and the primary action. */}
      <div className="form-dialog-actions thread-create-actions">
        {created && !busy && !setupFailed ? (
          <button
            type="button"
            onClick={() => onCreated(created)}
            className="host-secondary-button form-dialog-actions-lead min-h-11 rounded-md border px-3 text-sm font-medium transition"
          >
            {translate("workbench.openCreatedThread")}
          </button>
        ) : null}
        {onCancel ? (
          <button
            type="button"
            onClick={onCancel}
            disabled={busy}
            data-dialog-cancel
            className="host-secondary-button min-h-11 rounded-md border px-4 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-60"
          >
            {translate("workbench.cancel")}</button>
        ) : null}
        <button
          type="submit"
          disabled={
            busy ||
            Boolean(hostScope && selectedAgent?.acpAgent?.availability === 'adapter_missing') ||
            !selectedBackend ||
            !canStart(selectedBackend) ||
            !workspaceId ||
            (selectedAgent?.acpAgent?.availability !== 'adapter_missing' && (!model || !selectedModel)) ||
            (provider === 'acp' && !['ready', 'adapter_missing'].includes(selectedAgent?.acpAgent?.availability ?? ''))
          }
          className="ui-action-primary min-h-11 rounded-md px-4 text-sm font-semibold transition disabled:cursor-not-allowed"
        >
          {busy ? translate("workbench.creating")
            : created ? setupFailed ? worktreeText('openThread') : translate("workbench.retryRunMode")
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
      </div>
    </form>
  );
}
