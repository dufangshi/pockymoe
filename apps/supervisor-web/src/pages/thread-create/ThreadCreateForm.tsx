import { useHostScope } from '../../lib/hostCapabilities';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { AgentChip, ComposerSheetWindow, ErrorMark, ModelChip, PathChip, PermissionChip, Select, agentDisplayName, matchesSendModKey, themeAgentKey, useAgentArt, useTouchKeyboard } from '@pockymoe/thread-ui';
import type { FormEvent, ReactNode } from 'react';
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { mySetupHref } from '../../lib/devicesRoute';
import { seedThreadDraft } from '../useThreadDrafts';
import { Link } from 'react-router-dom';
import { ChevronDown, Folder, GitBranch, Plus, TriangleAlert } from 'lucide-react';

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
import { modelFactsOf, useModelPricing } from '../useModelFacts';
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

/** One that can start, else the default: shown with what it still needs. */
function pickAgent(agents: ModelOptionDto[], preferred?: string) {
  return pickReadyAgent(agents, preferred) ?? agents.find((entry) => entry.isDefault) ?? agents[0] ?? null;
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
   list has them first and the ACP agents (ACP Codex and Claude among them) under an
   "ACP agent" heading. Older runtimes list every agent flat. */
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

/** An agent's mark in the agent list, which is drawn outside the window. */
function AgentMark({ agent }: { agent: string }) {
  const root = useRef<HTMLSpanElement>(null);
  useAgentArt(root, [agent]);
  return <span ref={root} className="new-thread-agent-mark"><AgentChip agent={themeAgentKey(agent)} /></span>;
}

/** Why the chosen agent cannot start a thread yet; null when it can. */
type AgentProblem = 'signIn' | 'adapter' | 'cli' | 'unreachable';
function agentProblem(entry: ModelOptionDto): AgentProblem | null {
  const meta = entry.acpAgent;
  if (meta?.availability === 'base_missing') return 'cli';
  if (meta?.availability === 'adapter_missing') return 'adapter';
  if (meta?.availability !== 'ready') return 'unreachable';
  return meta.connectionStatus === 'sign_in_required' ? 'signIn' : null;
}
const PROBLEM_NOTE = {
  signIn: 'workbench.signInNeeded',
  adapter: 'workbench.adapterNeeded',
  cli: 'workbench.agentNotInstalled',
  unreachable: 'workbench.unavailable',
} as const;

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
/** The other choices, kept while the window steps aside for Settings; not across devices. */
export interface ThreadCreateChoices { workspaceId: string; askFirst: boolean; worktreeOn: boolean; worktreeBranch: string; worktreeBase: string }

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
  initialChoices,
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
  /** Choices made before the window stepped aside for Settings. */
  initialChoices?: ThreadCreateChoices | undefined;
  /** A workspace just added from this window: listed and selected. */
  addedWorkspace?: WorkspaceDto | null | undefined;
  /** Opens the workspace window for this device (the `+` beside the workspace). */
  onAddWorkspace?: (() => void) | undefined;
  onDraftChange?: ((draft: ThreadCreateDraft, choices: ThreadCreateChoices) => void) | undefined;
  /** True while creating: the window does not close then. */
  onBusyChange?: ((busy: boolean) => void) | undefined;
  onCreated: (thread: ThreadDto) => void;
  onCancel?: () => void;
}) {
  const { locale: i18nLocale } = useI18n();
  const shellNav = useAppShellNav();
  const formId = useId();
  const defaultBackend = shellNav?.defaultBackend ?? defaultAgentBackendId;

  const hostScope = useHostScope();
  const [workspaces, setWorkspaces] = useState<WorkspaceDto[]>([]);
  // The order of the Workspaces page: pinned, then the reader's choice.
  const [workspaceSort] = useWorkspaceSort();
  const [backends, setBackends] = useState<AgentBackendDto[]>([]);
  const [allAgentOptions, setAgentOptions] = useState<ModelOptionDto[]>([]);
  // Read at least once for the chosen workspace: before that the buttons are placeholders.
  const [agentsRead, setAgentsRead] = useState(false);
  // A recipient whose grant gives them their own sign-ins on this device.
  const [profileHolder, setProfileHolder] = useState(false);
  // Who reads the form is known: until then the harness list is not drawn,
  // so a holder never sees harnesses they cannot use, or the owner's sign-in hints.
  const [accessKnown, setAccessKnown] = useState(false);
  const agentOptions = useMemo(() => (profileHolder ? allAgentOptions.filter(profileHarnessShown) : allAgentOptions), [allAgentOptions, profileHolder]);
  const [models, setModels] = useState<ModelOptionDto[]>([]);
  const [modelsRead, setModelsRead] = useState(false);
  const [provider, setProvider] = useState<AgentBackendIdDto>(defaultBackend);
  const [workspaceId, setWorkspaceId] = useState('');
  // A workspace share starts threads only in its workspace, through that workspace's route.
  const [sharedWorkspaceId, setSharedWorkspaceId] = useState<string | null>(null);
  const [agentId, setAgentId] = useState(initialChoices ? initialAgentId ?? '' : '');
  const [model, setModel] = useState('');
  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffortDto | null>(null);
  // DSH run modes (agent presets); applied to the new thread before its first turn.
  const [runModes, setRunModes] = useState<DshRunMode[]>([]);
  const [runMode, setRunMode] = useState('');
  // Created, but startup or run mode still has to be applied: never create twice.
  // Full access unless this thread is told to ask; the choice is not remembered.
  const [askFirst, setAskFirst] = useState(initialChoices?.askFirst ?? false);
  const [created, setCreated] = useState<ThreadDto | null>(null);
  const [routeDeviceId] = useState(() => (deviceId !== undefined ? deviceId : currentRelayDeviceIdFromPath()));
  // Requests name the device only when the window chose one; otherwise they go where the page's go.
  const device = deviceId ?? undefined;
  // A new thread in its own worktree (docs/worktrees.md); the request id makes a
  // retried submit return the first worktree instead of creating a second.
  const [worktreeOn, setWorktreeOn] = useState(initialChoices?.worktreeOn ?? false);
  const [worktreeBranch, setWorktreeBranch] = useState(initialChoices?.worktreeBranch ?? '');
  const [worktreeBase, setWorktreeBase] = useState(initialChoices?.worktreeBase ?? '');
  const worktreeRequests = useRef(new Map<string, string>());
  const [setupFailed, setSetupFailed] = useState(false);
  const [title, setTitle] = useState(() => initialTitle ?? '');
  // The title is under "More"; one that came with the link or the last device is in view.
  const [moreOpen, setMoreOpen] = useState(() => Boolean(initialTitle));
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
  async function refreshAgents() {
    try {
      const agents = await fetchAgentBackendAgents('acp', undefined, device);
      if (!alive.current) return;
      setAgentOptions(agents);
      setModelsAttempt(value => value + 1);
    } catch {
      /* The list keeps its last state; reopening the form reloads it. */
    }
  }
  // The prompt takes focus; on a touch keyboard the window does, or the keyboard would open at once.
  const form = useRef<HTMLFormElement>(null);
  const sheetWindow = useRef<HTMLElement | null>(null);
  const prompt = useRef<HTMLTextAreaElement>(null);
  const touchKeyboard = useTouchKeyboard();
  useEffect(() => {
    sheetWindow.current = form.current?.closest<HTMLElement>('[role="dialog"]') ?? null;
    const field = prompt.current;
    if (touchKeyboard) { sheetWindow.current?.focus({ preventScroll: true }); return; }
    if (!field) return;
    field.focus({ preventScroll: true });
    field.setSelectionRange(field.value.length, field.value.length);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  // Prices and context windows in the model picker: the device's owner only, like the endpoint.
  const pricing = useModelPricing(routeDeviceId, signInOwner);
  // A hidden harness never stays chosen: pick the first one the holder may use.
  useEffect(() => {
    if (!profileHolder || !agentId || agentOptions.some((entry) => entry.model === agentId)) return;
    setAgentId(pickAgent(agentOptions)?.model ?? '');
  }, [profileHolder, agentOptions, agentId]);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => {
    onDraftChange?.({ title, prompt: firstPrompt, agentId }, { workspaceId, askFirst, worktreeOn, worktreeBranch, worktreeBase });
  }, [title, firstPrompt, agentId, workspaceId, askFirst, worktreeOn, worktreeBranch, worktreeBase, onDraftChange]);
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
  // Only the ACP harness to choose from: the agent choice says everything.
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
    setModelsRead(true);
    setModel(next?.model ?? '');
    setReasoningEffort(next?.defaultReasoningEffort ?? null);
  }

  useEffect(() => {
    setTitle(initialTitle ?? '');
    if (initialTitle) setMoreOpen(true);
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
        const requested = initialChoices?.workspaceId || (initialWorkspaceId ?? null);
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
    setModelsRead(false);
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
          setAgentsRead(true);
          // The reader's choice stays, also when it cannot start yet: the line under the buttons says why.
          setAgentId((current) => (agents.some((entry) => entry.model === current) ? current : pickAgent(agents, initialAgentId)?.model ?? ''));
        })
        .catch((caught) => {
          if (!cancelled) {
            setAgentOptions([]);
            setAgentsRead(true);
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
    setModelsRead(false);
    setModel('');
    setReasoningEffort(null);
    setRunModes([]);
    setRunMode('');
    setError(null);
    // Nothing to ask yet: the adapter (ACP) or the agent's own CLI is missing.
    if (selectedAgent && selectedAgent.acpAgent?.availability !== 'ready') return;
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
      setAgentsRead(true);
      setAgentId(pickAgent(agents)?.model ?? '');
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

  const backendUnavailable = !loading && selectedBackend && !canStart(selectedBackend);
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

  const agentName = selectedAgent ? agentDisplayName(selectedAgent.model, selectedAgent.displayName) : selectedBackend?.displayName ?? '';
  const problem = selectedAgent ? agentProblem(selectedAgent) : null;
  const agentReady = provider !== 'acp' || selectedAgent?.acpAgent?.availability === 'ready';
  const agentsPending = loading || !accessKnown || (provider === 'acp' && Boolean(workspaceId) && !agentsRead);
  const modelsPending = agentReady && !modelsRead && Boolean(workspaceId) && !error;
  const optionsLocked = fieldsLocked || installingAgentId !== null;
  const retryModels = () => { setError(null); setModelsAttempt((value) => value + 1); };
  const openHarnessSettings = signInOwner && shellNav?.openSettingsSection
    ? () => shellNav.openSettingsSection!('harnesses', routeDeviceId)
    : null;
  const worktreeName = worktreeNameFromTitle(title);

  /* What keeps the chosen agent from starting, in words, with the way to fix it
     (docs/ui-principles.md §4): a grey button alone does not say it. */
  function agentNotice(): ReactNode {
    if (agentsPending) return null;
    const meta = selectedAgent?.acpAgent;
    const settings = openHarnessSettings
      ? <button type="button" className="new-thread-notice-action" onClick={openHarnessSettings}>{translate('settings.harnessSettings')}</button>
      : <span>{translate('workbench.askDeviceOwner')}</span>;
    if (error?.at === 'models') return notice(
      agentName ? translate('workbench.agentModelsFailed', { agent: agentName }) : error.message,
      <ErrorMark message={error.message} onRetry={retryModels} />,
    );
    if (provider === 'acp' && !selectedAgent) return workspaceId ? notice(translate('workbench.noAgentsOnDevice'), settings) : null;
    if (problem === 'cli') return notice(
      translate('workbench.agentCliMissing', { agent: agentName, command: meta?.baseCommand || agentName }), settings);
    if (problem === 'unreachable') return notice(
      translate('workbench.agentUnreachable', { agent: agentName }),
      <>{settings}{meta?.statusMessage ? <ErrorMark message={meta.statusMessage} /> : null}</>);
    if (problem === 'adapter') return notice(
      translate('workbench.agentAdapterMissing', { agent: agentName }),
      hostScope || !meta?.installCommand ? <span>{translate('workbench.askDeviceOwner')}</span> : (
        <button type="button" className="new-thread-notice-action" onClick={() => askAdapterInstall(selectedAgent!, false)}
          disabled={optionsLocked || meta.busy}>
          {installingAgentId === selectedAgent!.id || meta.busy ? translate('workbench.installing') : translate('workbench.installAdapter')}
        </button>
      ));
    if (problem === 'signIn') return notice(
      translate('workbench.agentSignInFirst', { agent: agentName }),
      signInOwner && meta?.signInCommand ? (
        <button type="button" className="new-thread-notice-action" onClick={() => setSignInEntry(selectedAgent)} disabled={optionsLocked}
          aria-label={translate('devices.signInTo', { value1: agentName })} title={translate('workbench.signInFromTheWeb', { value1: meta.signInCommand })}>
          {translate('workbench.signInAction')}
        </button>
      ) : profileHolder && routeDeviceId ? (
        // A recipient signs in to their own setup, on its page (docs/device-profiles.md#web).
        <Link to={mySetupHref(routeDeviceId)} className="new-thread-notice-action" data-testid="thread-create-my-setup">{translate('profiles.mySetup')}</Link>
      ) : (
        <span>{meta?.signInCommand ? translate('workbench.signInWithCommand', { value1: meta.signInCommand }) : translate('workbench.signInWithTheAgentCli')}</span>
      ));
    if (modelsRead && models.length === 0) return notice(
      translate('workbench.agentNoModels', { agent: agentName }),
      <>
        <button type="button" className="new-thread-notice-action" onClick={retryModels}>{translate('common.retry')}</button>
        {openHarnessSettings ? settings : null}
      </>);
    return null;
  }
  function notice(text: string, action: ReactNode) {
    return (
      <div className="new-thread-notice" role="status" data-testid="thread-create-agent-notice">
        <TriangleAlert data-icon="warning" aria-hidden="true" />
        <div><span>{text}</span>{action}</div>
      </div>
    );
  }

  const agentOption = (entry: ModelOptionDto, group?: string) => {
    const name = agentDisplayName(entry.model, entry.displayName);
    const needs = agentProblem(entry);
    const note = needs ? translate(PROBLEM_NOTE[needs])
      : entry.acpAgent?.statusMessage?.startsWith('ACP verification failed:') ? translate('workbench.connectionFailed') : null;
    return {
      value: entry.model,
      text: name,
      ...(group ? { group } : {}),
      label: (
        <span className="new-thread-option">
          <AgentMark agent={entry.model} />
          <span className="new-thread-option-name">{name}</span>
          {note ? <span className="new-thread-option-note">{note}</span> : null}
        </span>
      ),
    };
  };
  const lines = (label: string, detail: string) => <span className="option-chip-lines"><span>{label}</span><small>{detail}</small></span>;

  return (
    // The window's body scrolls; the actions stay at its bottom edge (§4).
    <ComposerSheetWindow.Provider value={sheetWindow}>
    <form ref={form} onSubmit={handleSubmit} className="thread-create-form text-sm">
      <div className="space-y-3">
      <textarea
        ref={prompt}
        id={`${formId}-thread-first-prompt`}
        aria-label={translate("workbench.firstPrompt")}
        disabled={fieldsLocked}
        value={firstPrompt}
        rows={5}
        onChange={(event) => setFirstPrompt(event.target.value)}
        onKeyDown={(event) => {
          // The composer's own send keys: Ctrl or Command with Enter creates and sends.
          if (event.key === 'Enter' && matchesSendModKey(event) && !event.nativeEvent.isComposing) {
            event.preventDefault();
            event.currentTarget.form?.requestSubmit();
          }
        }}
        placeholder={translate("workbench.firstPromptPlaceholder")}
        className="host-form-control new-thread-prompt w-full rounded-lg border px-3 py-2 outline-none transition"
      />

      {/* Everything else is one row of small buttons with their values. */}
      <div className="option-chips" data-testid="thread-create-options">
        {deviceField}
        {loading ? (
          <span className="product-skeleton new-thread-chip-skeleton" role="status" aria-label={translate("workbench.loadingCreationForm")} />
        ) : (
          <span className="new-thread-workspace">
            <span className="option-chip-field">
              <Folder data-icon="folder" aria-hidden="true" />
              <Select
                id={`${formId}-thread-workspace`}
                aria-label={translate("workbench.workspace")}
                disabled={fieldsLocked}
                value={workspaceId}
                placeholder={translate("workbench.chooseAWorkspace")}
                onValueChange={setWorkspaceId}
                className="option-chip"
                options={sortWorkspaces(workspaces, workspaceSort).map((workspace) => ({
                  value: workspace.id,
                  text: `${workspace.label} · ${shortPath(workspace.absPath)}`,
                  label: lines(workspace.label, shortPath(workspace.absPath)),
                }))}
              />
            </span>
            {/* A workspace is added in its own window, stacked on this one, for this device. */}
            {canAddWorkspace ? (
              <button
                type="button"
                onClick={onAddWorkspace}
                disabled={fieldsLocked}
                aria-label={translate("files.addWorkspace")}
                title={translate("files.addWorkspace")}
                className="option-chip new-thread-add-workspace"
                data-testid="thread-create-add-workspace"
              >
                <Plus data-icon="add" aria-hidden="true" />
              </button>
            ) : null}
          </span>
        )}
        {!loading && !backendChoiceHidden ? (
          <Select
            id={`${formId}-thread-backend`}
            aria-label={translate("workbench.backend")}
            disabled={fieldsLocked || runtimeBusyProvider !== null}
            value={provider}
            onValueChange={(selectedValue) => setProvider(selectedValue as AgentBackendIdDto)}
            className="option-chip"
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
        ) : null}
        {agentsPending ? (
          <span className="product-skeleton new-thread-chip-skeleton" aria-busy="true" data-testid="thread-create-agents-loading" />
        ) : isAcpAgentSelection ? (
          <Select
            id={`${formId}-thread-agent`}
            aria-label={translate("workbench.agent")}
            disabled={optionsLocked}
            value={agentId}
            onValueChange={setAgentId}
            className="option-chip"
            options={protocolAware
              ? [
                ...agentOptions.filter(isNativeEntry).map((entry) => agentOption(entry)),
                ...agentOptions.filter((entry) => !isNativeEntry(entry)).map((entry) => agentOption(entry, translate("workbench.acpAgentGroup"))),
              ]
              : agentOptions.map((entry) => agentOption(entry))}
          />
        ) : null}
        {!agentsPending && agentReady && (models.length > 0 || modelsPending) ? (
          <ModelChip
            model={model}
            models={models}
            effort={reasoningEffort}
            facts={signInOwner ? (option) => modelFactsOf(pricing, option) : undefined}
            disabled={fieldsLocked}
            placeholder={translate('workbench.loadingModels')}
            onChange={(next) => {
              if (next.model) setModel(next.model);
              if (next.reasoningEffort !== undefined) setReasoningEffort(next.reasoningEffort);
            }}
          />
        ) : null}
        {provider === 'acp' && agentId === 'deepseek' && runModes.length > 0 ? (
          <Select
            id={`${formId}-thread-run-mode`}
            aria-label={translate("settings.dshRunMode")}
            disabled={fieldsLocked}
            value={runMode}
            onValueChange={setRunMode}
            className="option-chip"
            options={runModes.map((mode) => ({
              value: mode.id,
              text: dshRunModeName(mode),
              label: lines(dshRunModeName(mode), dshRunModeHint(mode)),
              disabled: Boolean(mode.broken),
            }))}
          />
        ) : null}
        {!loading ? (
          <PermissionChip value={askFirst ? 'ask' : 'full'} agent={provider === 'acp' ? agentId : provider} disabled={fieldsLocked}
            onChange={(mode) => setAskFirst(mode === 'ask')} />
        ) : null}
        {!loading && worktreeAvailable ? (
          <span className="option-chip-field">
            <GitBranch data-icon="branch" aria-hidden="true" />
            <Select
              id={`${formId}-worktree`}
              aria-label={worktreeText('where')}
              disabled={fieldsLocked}
              value={worktreeOn ? 'worktree' : 'folder'}
              onValueChange={(next) => { setWorktreeOn(next === 'worktree'); setError(null); }}
              className="option-chip"
              options={[
                { value: 'folder', text: worktreeText('folder'), label: lines(worktreeText('folder'), worktreeText('folderHint')) },
                { value: 'worktree', text: worktreeText('toggle'), label: lines(worktreeText('toggle'), worktreeText('hint')) },
              ]}
            />
          </span>
        ) : null}
        {/* Which branch it starts from matters only for a new worktree. */}
        {!loading && useWorktree ? (
          <>
            <label className="option-chip-input" title={worktreeText('baseHint')}>
              <span>{worktreeText('base')}</span>
              <input className="option-chip-value" value={worktreeBase} disabled={fieldsLocked}
                onChange={(event) => setWorktreeBase(event.target.value)}
                placeholder="HEAD" autoComplete="off" autoCapitalize="none" spellCheck={false} />
            </label>
            <label className="option-chip-input">
              <span>{worktreeText('branch')}</span>
              <input className="option-chip-value" value={worktreeBranch} disabled={fieldsLocked}
                onChange={(event) => setWorktreeBranch(event.target.value)}
                placeholder={`agent/${worktreeName ?? '…'}`} autoComplete="off" autoCapitalize="none" spellCheck={false} />
            </label>
          </>
        ) : null}
        <button type="button" className="option-chip new-thread-more" aria-expanded={moreOpen} aria-controls={`${formId}-more`}
          onClick={() => setMoreOpen((open) => !open)}>
          <span className="option-chip-text">{!moreOpen && title.trim() ? title.trim() : translate('workbench.moreOptions')}</span>
          <ChevronDown data-icon="chevron-down" aria-hidden="true" />
        </button>
      </div>

      {agentNotice()}
      {!loading && !hostScope && workspaces.length === 0 ? (
        <p className="text-xs leading-5 text-[var(--theme-fg-muted)]">
          {translate("workbench.addAWorkspaceBeforeCreatingAThread")}
        </p>
      ) : !loading && initialWorkspaceId && !workspaces.some((workspace) => workspace.id === initialWorkspaceId) ? (
        <p className="text-xs leading-5 text-[var(--status-warning-fg)]" role="status">
          {translate("workbench.theRequestedWorkspaceIsUnavailableChooseAnother")}</p>
      ) : null}
      {useWorktree && selectedWorkspace && worktreeName ? (
        <PathChip
          path={worktreePathPreview(selectedWorkspace.absPath, worktreeName)}
          display={shortPath(worktreePathPreview(selectedWorkspace.absPath, worktreeName), 60)}
          className="max-w-full text-xs"
        />
      ) : null}
      {!loading && selectedBackend && provider !== 'acp' ? (
        <div className="flex flex-wrap items-center justify-between gap-2">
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
      {!loading && !backendChoiceHidden && !acpAdvertised ? (
        <p className="text-xs leading-5 text-[var(--theme-fg-muted)]">
          {translate("workbench.aCPIsNotEnabledOnThisSupervisor")}<code className="mx-1 font-mono">acp</code>
          {translate("workbench.to")} <code className="font-mono">POCKYMOE_ENABLED_AGENT_PROVIDERS</code>.
        </p>
      ) : null}
      <div id={`${formId}-more`} hidden={!moreOpen}>
        <label className="host-form-label text-xs font-medium" htmlFor={`${formId}-thread-title`}>{translate("workbench.title")}</label>
        <input
          id={`${formId}-thread-title`}
          disabled={fieldsLocked}
          value={title}
          onChange={(event) => setTitle(event.target.value)}
          placeholder={translate("workbench.optionalFallsBackToFirstPrompt")}
          className="host-form-control mt-1.5 h-10 w-full rounded-lg border px-3 text-sm outline-none transition"
        />
      </div>

      {signInEntry && (
        <HarnessSignInDialog
          deviceId={relayModeActive() ? routeDeviceId : null}
          agentId={signInEntry.id}
          name={signInEntry.displayName}
          onClose={() => { setSignInEntry(null); void refreshAgents(); }}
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
            busy || loading ||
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
        {error && error.at !== 'runtime' && error.at !== 'models' ? (
          <ErrorMark
            message={error.message}
            detail={error.detail}
            onRetry={error.at === 'load' ? () => { setError(null); setLoading(true); setLoadAttempt((value) => value + 1); }
              : undefined}
          />
        ) : backendUnavailable ? (
          <ErrorMark kind="unavailable" message={translate("workbench.selectAnAvailableBackendBeforeCreatingA")} />
        ) : null}
      </div>
    </form>
    </ComposerSheetWindow.Provider>
  );
}
