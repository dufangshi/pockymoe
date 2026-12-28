import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { ErrorMark, Select, confirmAsync } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { ThreadDto, WorkspaceDto } from '@pockymoe/shared';
import { FormDialog } from '../FormDialog';
import { AppShellNavContext, type AppShellNavContextValue } from '../AppShellNavContext';
import { DeviceStateMark } from '../DeviceStateMark';
import { WorkspaceForm, type WorkspaceFormInput } from '../WorkspaceForm';
import { ThreadCreateForm, type ThreadCreateChoices, type ThreadCreateDraft } from '../../pages/thread-create/ThreadCreateForm';
import { ApiError, createWorkspace, fetchRelayPortal, fetchWorkspaceSettings, relayModeActive } from '../../lib/api';
import { HostCapabilitiesProvider } from '../../lib/hostCapabilities';
import { currentRelayDeviceIdFromPath, threadHref, threadsHref } from '../../lib/relayRoutes';
import { onTourRoute } from '../../lib/tourSandbox/tourDevice';
import { useDeviceResource } from '../../lib/useDeviceResource';
import { canStartOn, firstNewThreadDevice, newThreadDevices, type NewThreadDevice } from './newThreadDevices';

/**
 * What a new thread starts with. `deviceId` left out: the page's device
 * (`/devices/:id/...`), or none in local mode. A PR review stop passes its
 * question as the first prompt.
 */
export interface NewThreadRequest {
  deviceId?: string | null | undefined;
  workspaceId?: string | null | undefined;
  title?: string | null | undefined;
  prompt?: string | null | undefined;
  /** The page under the window, when a link opens it (`/threads/new`); the current page otherwise. */
  anchor?: string | undefined;
}

export interface NewWorkspaceRequest {
  deviceId?: string | null | undefined;
  anchor?: string | undefined;
}

interface CreateWindowsApi {
  /** Open the one new-thread window over the current page (docs/ui-principles.md §1, §4). */
  openNewThread(request?: NewThreadRequest): void;
  /** Open the one workspace window; once added, the workspace's threads open. */
  openNewWorkspace(request?: NewWorkspaceRequest): void;
  /** For the tour: its workspace steps are in the workspace window. */
  workspaceWindowOpen: boolean;
  /** For the tour: a step elsewhere closes the workspace window it left open. */
  closeWorkspaceWindow(): void;
}

const CreateWindowsContext = createContext<CreateWindowsApi | null>(null);

const nothing: CreateWindowsApi = { openNewThread() {}, openNewWorkspace() {}, workspaceWindowOpen: false, closeWorkspaceWindow() {} };

/** The app's create windows; a page outside the provider (a unit test) gets inert entries. */
export function useCreateWindows() {
  return useContext(CreateWindowsContext) ?? nothing;
}

type Opened<T> = T & { key: number; deviceId: string | null; anchor: string; opener: Element | null };

const pageDevice = (requested: string | null | undefined) => (requested !== undefined ? requested : currentRelayDeviceIdFromPath());

/**
 * Owns the new-thread and workspace windows for every surface (desktop app,
 * browser, phone). Entry points call `openNewThread` / `openNewWorkspace`; the
 * `/threads/new` and `/workspaces/new` links open them over their page
 * (`NewThreadRoute`, `NewWorkspaceRoute`). Leaving the page closes them.
 */
export function CreateWindowsProvider({ children, shellNav }: { children: ReactNode; shellNav: AppShellNavContextValue }) {
  const location = useLocation();
  const navigate = useNavigate();
  const [thread, setThread] = useState<(Opened<NewThreadRequest> & { overSettings: boolean }) | null>(null);
  // Settings opened from the new-thread window (an agent to install) is a window of the
  // same layer: the new-thread window steps aside for it and comes back as it was.
  const settingsOpen = Boolean(shellNav.settingsOpen || shellNav.deviceSettingsOpen);
  const settingsNow = useRef(settingsOpen);
  settingsNow.current = settingsOpen;
  const kept = useRef<KeptThread | null>(null);
  // A workspace window opened from the new-thread window is stacked on it and returns its workspace there.
  const [workspace, setWorkspace] = useState<Opened<NewWorkspaceRequest> & { stacked: boolean } | null>(null);
  const [addedWorkspace, setAddedWorkspace] = useState<WorkspaceDto | null>(null);
  const pathname = useRef(location.pathname);
  pathname.current = location.pathname;
  const counter = useRef(0);

  const openNewThread = useCallback((request: NewThreadRequest = {}) => {
    setAddedWorkspace(null);
    setWorkspace(null);
    setThread({ ...request, deviceId: pageDevice(request.deviceId), key: ++counter.current, anchor: request.anchor ?? pathname.current, opener: document.activeElement, overSettings: settingsNow.current });
  }, []);
  const openNewWorkspace = useCallback((request: NewWorkspaceRequest = {}) => {
    setWorkspace({ ...request, deviceId: pageDevice(request.deviceId), key: ++counter.current, anchor: request.anchor ?? pathname.current, opener: document.activeElement, stacked: false });
  }, []);

  // A link inside a window (a recipient's own setup) leads to another page: the windows stay behind.
  // Only a change of page counts: a link's window opens (from a child's effect) before this first runs.
  const seenPath = useRef(location.pathname);
  useEffect(() => {
    const now = location.pathname;
    if (seenPath.current === now) return;
    seenPath.current = now;
    setThread(current => (current && current.anchor !== now ? null : current));
    setWorkspace(current => (current && current.anchor !== now ? null : current));
  }, [location.pathname]);

  const restore = (opener: Element | null) => () => { if (opener instanceof HTMLElement && opener.isConnected) opener.focus(); };

  const api = useMemo<CreateWindowsApi>(() => ({
    openNewThread, openNewWorkspace, workspaceWindowOpen: Boolean(workspace), closeWorkspaceWindow: () => setWorkspace(null),
  }), [openNewThread, openNewWorkspace, workspace]);

  return (
    <CreateWindowsContext.Provider value={api}>
      {children}
      {/* The windows read the shell's preferences (the default harness) wherever they are drawn. */}
      <AppShellNavContext.Provider value={shellNav}>
      {thread && (!settingsOpen || thread.overSettings) ? (
        <NewThreadWindow
          key={thread.key}
          request={thread}
          kept={kept}
          addedWorkspace={addedWorkspace}
          onRestoreFocus={restore(thread.opener)}
          onAddWorkspace={(deviceId) => setWorkspace({ deviceId, key: ++counter.current, anchor: thread.anchor, opener: document.activeElement, stacked: true })}
          onClose={() => setThread(null)}
          onCreated={(created, deviceId) => {
            setThread(null);
            navigate(threadHref(created.id, deviceId));
          }}
        />
      ) : null}
      {workspace ? (
        <WorkspaceWindow
          key={workspace.key}
          stacked={workspace.stacked}
          deviceId={workspace.deviceId}
          onRestoreFocus={restore(workspace.opener)}
          onClose={() => setWorkspace(null)}
          onCreated={(created) => {
            setWorkspace(null);
            if (workspace.stacked) setAddedWorkspace(created);
            else navigate(threadsHref(created.id, workspace.deviceId));
          }}
        />
      ) : null}
      </AppShellNavContext.Provider>
    </CreateWindowsContext.Provider>
  );
}

/** What a window that stepped aside had: its device, words and choices. */
interface KeptThread { key: number; deviceId: string | null; draft: ThreadCreateDraft; choices: ThreadCreateChoices | null }

function NewThreadWindow({ request, kept, addedWorkspace, onAddWorkspace, onClose, onCreated, onRestoreFocus }: {
  request: Opened<NewThreadRequest>;
  kept: { current: KeptThread | null };
  addedWorkspace: WorkspaceDto | null;
  onAddWorkspace(deviceId: string | null): void;
  onClose(): void;
  onCreated(thread: ThreadDto, deviceId: string | null): void;
  onRestoreFocus(): void;
}) {
  useI18n();
  // Local mode has one Supervisor, and the tour one sample device: nothing to choose.
  const picking = relayModeActive() && !onTourRoute();
  const [before] = useState(() => (kept.current?.key === request.key ? kept.current : null));
  const [deviceId, setDeviceId] = useState<string | null>(before ? before.deviceId : request.deviceId);
  const portal = useDeviceResource('account', 'new-thread-devices', async () => newThreadDevices(await fetchRelayPortal()), { enabled: picking });
  const devices = portal.data ?? null;
  // No page device (the map, the devices overview): the first device that can take one.
  useEffect(() => {
    if (picking && !deviceId && devices) setDeviceId(firstNewThreadDevice(devices));
  }, [picking, deviceId, devices]);
  const [busy, setBusy] = useState(false);
  const draft = useRef<ThreadCreateDraft>(before?.draft ?? { title: request.title ?? '', prompt: request.prompt ?? '', agentId: '' });
  // What carries over to another device: the words and the harness; the rest is that device's.
  const [carried, setCarried] = useState<ThreadCreateDraft>(draft.current);
  const [workspaceFor, setWorkspaceFor] = useState<{ deviceId: string | null; workspace: WorkspaceDto } | null>(null);
  useEffect(() => { if (addedWorkspace) setWorkspaceFor({ deviceId, workspace: addedWorkspace }); }, [addedWorkspace]); // eslint-disable-line react-hooks/exhaustive-deps
  const onDraftChange = useCallback((next: ThreadCreateDraft, choices: ThreadCreateChoices) => {
    draft.current = next;
    kept.current = { key: request.key, deviceId, draft: next, choices };
  }, [kept, request.key, deviceId]);
  function chooseDevice(next: string) {
    if (next === deviceId) return;
    setCarried(draft.current);
    setWorkspaceFor(null);
    setDeviceId(next);
  }
  // Closing drops what was written: ask first (docs/ui-principles.md §4).
  const asking = useRef(false);
  async function close() {
    const { prompt } = draft.current;
    if (!prompt.trim() || prompt === (request.prompt ?? '')) { onClose(); return; }
    if (asking.current) return;
    asking.current = true;
    const leave = await confirmAsync({
      title: translate('workbench.closeNewThreadTitle'), description: translate('workbench.closeNewThreadBody'), confirmLabel: translate('workbench.closeNewThreadConfirm'),
    });
    asking.current = false;
    if (leave) onClose();
  }
  const deviceField = picking ? (
    <NewThreadDevicePicker devices={devices} current={deviceId} error={portal.error} onRetry={() => void portal.reload()} disabled={busy} onChange={chooseDevice} />
  ) : null;
  const ready = !picking || deviceId;
  return (
    <FormDialog secondary testId="create-thread-dialog" className="new-thread-window sm:!max-w-[40rem]" title={translate('workbench.newThread')} busy={busy} onClose={() => void close()} onRestoreFocus={onRestoreFocus}>
      {ready ? (
        <HostCapabilitiesProvider scope={deviceId ?? 'local'}>
          <ThreadCreateForm
            key={deviceId ?? 'local'}
            deviceId={deviceId}
            deviceField={deviceField}
            // The page's workspace belongs to the page's device.
            initialWorkspaceId={deviceId === request.deviceId ? request.workspaceId ?? null : null}
            {...(before?.choices && before.deviceId === deviceId ? { initialChoices: before.choices } : {})}
            initialTitle={carried.title}
            initialPrompt={carried.prompt}
            {...(carried.agentId ? { initialAgentId: carried.agentId } : {})}
            addedWorkspace={workspaceFor && workspaceFor.deviceId === deviceId ? workspaceFor.workspace : null}
            onAddWorkspace={() => onAddWorkspace(deviceId)}
            onDraftChange={onDraftChange}
            onBusyChange={setBusy}
            onCancel={() => void close()}
            onCreated={(thread) => onCreated(thread, deviceId)}
          />
        </HostCapabilitiesProvider>
      ) : (
        <div className="thread-create-form space-y-3 text-sm">
          <div className="option-chips">{deviceField}</div>
          {devices ? <p className="host-muted text-xs leading-5" role="status">{translate('workbench.noDeviceForNewThread')}</p> : null}
          <div className="form-dialog-actions">
            <button type="button" data-dialog-cancel onClick={onClose} className="host-secondary-button min-h-11 rounded-md border px-4 text-sm font-medium transition">{translate('workbench.cancel')}</button>
          </div>
        </div>
      )}
    </FormDialog>
  );
}

function deviceDetail(device: NewThreadDevice) {
  if (device.sandboxOrg) return translate('sandboxes.deviceLabel', { org: device.sandboxOrg });
  const via = device.via;
  if (!via) return null;
  if (via.kind === 'org') return translate('orgs.devices.switcherViaOrg', { org: via.org, owner: via.owner });
  if (via.kind === 'project') return translate('projects.switcherVia', { project: via.project, org: via.org, owner: via.owner });
  return via.owner ? translate('devices.sharedBy', { owner: via.owner }) : translate('devices.sharedMark');
}

/**
 * The device the new thread starts on, first in the row of options: the account's
 * devices and those shared with it. One that is offline or whose share does not
 * allow new threads stays listed, greyed, with the reason (§11).
 */
function NewThreadDevicePicker({ devices, current, error, disabled, onChange, onRetry }: {
  devices: readonly NewThreadDevice[] | null;
  current: string | null;
  error: unknown;
  disabled: boolean;
  onChange(deviceId: string): void;
  onRetry(): void;
}) {
  useI18n();
  const listed = devices ?? [];
  // The page's device is shown before the list arrives (and if the list leaves it out).
  const rows = current && !listed.some(device => device.id === current)
    ? [{ id: current, name: current.slice(0, 8), connected: true, owned: true, via: null, allowed: true, workspaceIds: null } satisfies NewThreadDevice, ...listed]
    : listed;
  const options = rows.map(device => {
    const reason = device.id === current || canStartOn(device) ? undefined
      : !device.connected ? translate('devices.manageOffline') : translate('workbench.newThreadNotAllowed');
    const detail = deviceDetail(device);
    return {
      value: device.id,
      text: device.name,
      label: <span className="new-thread-device-option">
        <DeviceStateMark showLabel={false} state={device.connected ? 'online' : 'offline'} />
        <span className="new-thread-device-name">{device.name}</span>
        {detail ? <span className="new-thread-device-detail">{detail}</span> : null}
      </span>,
      ...(reason ? { disabled: true, disabledReason: reason } : {}),
    };
  });
  const message = error ? (error instanceof Error ? error.message : translate('devices.unableToLoadDevices')) : null;
  return (
    <span className="new-thread-device" data-testid="new-thread-device">
      <Select
        aria-label={translate('devices.device')}
        value={current ?? ''}
        disabled={disabled || !devices}
        placeholder={translate('workbench.chooseADevice')}
        options={options}
        onValueChange={onChange}
        className="option-chip"
      />
      {message ? <ErrorMark message={message} onRetry={onRetry} /> : null}
    </span>
  );
}

/**
 * The one workspace window (§1): add a folder under the device's default
 * location, an existing path, or a cloned Git repository, on `deviceId`.
 */
function WorkspaceWindow({ deviceId, stacked, onClose, onCreated, onRestoreFocus }: {
  deviceId: string | null;
  stacked: boolean;
  onClose(): void;
  onCreated(workspace: WorkspaceDto): void;
  onRestoreFocus(): void;
}) {
  useI18n();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [devHome, setDevHome] = useState<string | null>(null);
  const device = deviceId ?? undefined;
  const portal = useDeviceResource('account', 'new-thread-devices', async () => newThreadDevices(await fetchRelayPortal()), { enabled: relayModeActive() && !onTourRoute() && Boolean(deviceId) });
  const named = portal.data?.find(entry => entry.id === deviceId);
  useEffect(() => {
    let active = true;
    fetchWorkspaceSettings(device)
      .then((settings) => { if (active) setDevHome(settings.devHome); })
      .catch(() => { if (active) setDevHome(null); });
    return () => { active = false; };
  }, [device]);

  async function submit(input: WorkspaceFormInput) {
    setBusy(true);
    setError(null);
    try {
      const body = input.mode === 'git'
        ? { gitUrl: input.gitUrl, ...(input.label ? { label: input.label } : {}) }
        : {
            absPath: input.mode === 'folder' && devHome ? `${devHome.replace(/[\\/]+$/, '')}/${input.absPath}` : input.absPath,
            ...(input.label ? { label: input.label } : {}),
          };
      const workspace = await createWorkspace(body, device);
      onCreated(workspace);
    } catch (caught) {
      setError(caught instanceof ApiError ? caught.payload.message : caught instanceof Error ? caught.message : translate('files.unableToCreateWorkspace'));
    } finally {
      setBusy(false);
    }
  }

  return (
    <FormDialog
      secondary
      className="workspace-window sm:!max-w-[32rem]"
      tourHost
      testId="workspace-window"
      stacked={stacked}
      title={translate('files.addAWorkspace')}
      // Which device it is added to, when there is more than one to mean.
      meta={named ? <span className="workspace-window-device"><DeviceStateMark showLabel={false} state={named.connected ? 'online' : 'offline'} />{translate('files.workspaceDevice', { device: named.name })}</span> : undefined}
      busy={busy}
      onClose={onClose}
      onRestoreFocus={onRestoreFocus}
    >
      <WorkspaceForm busy={busy} error={error} newFolderRoot={devHome} onCancel={onClose} onInputChange={() => setError(null)} onSubmit={submit} />
    </FormDialog>
  );
}
