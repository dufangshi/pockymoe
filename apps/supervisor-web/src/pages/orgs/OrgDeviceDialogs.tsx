import type { RelayDeviceDto, WorkspaceDto } from '@pockymoe/shared';
import { ErrorMark, Select } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Plus, Shield, Terminal, X } from 'lucide-react';
import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { FormDialog } from '../../components/FormDialog';
import { fetchRelayPortal, request } from '../../lib/api';
import { addDeviceToOrg, saveOrgDevicePolicy, updateOrgDeviceCeiling } from '../../lib/orgActions';
import { orgErrorText, type OrgDeviceItem } from '../../lib/orgApi';
import { clampOrgDeviceAccess, type AttachmentScope, type OrgDeviceAccess, type OrgDeviceMemberOverride, type OrgDeviceVisibility, type WorkspaceAccess } from '../../lib/orgProtocol';
import type { OrgData } from './useOrgs';

const WS_RANK: Record<WorkspaceAccess, number> = { none: 0, read: 1, write: 2 };

export function orgAccessSummary(access: OrgDeviceAccess): string {
  const parts: string[] = [
    translate(access.threadAccess === 'control' ? 'orgs.devices.tagControl' : 'orgs.devices.tagRead'),
  ];
  if (access.workspaceAccess === 'write') parts.push(translate('orgs.devices.tagFilesWrite'));
  else if (access.workspaceAccess === 'read') parts.push(translate('orgs.devices.tagFilesRead'));
  if (access.canCreateThreads && access.threadAccess === 'control') parts.push(translate('orgs.devices.tagCreateThreads'));
  if (access.allowTerminal && access.threadAccess === 'control') parts.push(translate('orgs.devices.tagTerminal'));
  return parts.join(' · ');
}

function expiryValueToMs(value: string, existing: number | null): number | null {
  if (value === 'keep') return existing;
  if (value === 'never') return null;
  const days = Number(value);
  return Number.isFinite(days) && days > 0 ? Date.now() + days * 86_400_000 : null;
}

/** Add one of your own devices to an organization, or update an existing org device's ceiling. */
export function AddOrgDeviceDialog({
  data,
  editing,
  onClose,
}: {
  data: OrgData;
  editing?: OrgDeviceItem;
  onClose: () => void;
}) {
  useI18n();
  const [ownedDevices, setOwnedDevices] = useState<RelayDeviceDto[] | null>(null);
  const [deviceId, setDeviceId] = useState(editing?.deviceId ?? '');
  const [scope, setScope] = useState<AttachmentScope>(editing?.scope ?? 'device');
  const [workspaces, setWorkspaces] = useState<WorkspaceDto[]>([]);
  const [workspaceId, setWorkspaceId] = useState(editing?.workspaceId ?? '');
  const [threadAccess, setThreadAccess] = useState<'read' | 'control'>(editing?.ceiling.threadAccess ?? 'control');
  const [workspaceAccess, setWorkspaceAccess] = useState<WorkspaceAccess>(editing?.ceiling.workspaceAccess ?? 'read');
  const [canCreateThreads, setCanCreateThreads] = useState(editing?.ceiling.canCreateThreads ?? true);
  const [allowTerminal, setAllowTerminal] = useState(editing?.ceiling.allowTerminal ?? false);
  const [expiry, setExpiry] = useState(editing?.expiresAt ? 'keep' : 'never');
  // Optional initial policy when the device owner is also an org admin.
  const [visibility, setVisibility] = useState<OrgDeviceVisibility>('allMembers');
  const [projectIds, setProjectIds] = useState<string[]>([]);
  const [memberUserIds, setMemberUserIds] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  useEffect(() => {
    if (editing) return;
    let active = true;
    fetchRelayPortal()
      .then((portal) => {
        if (!active) return;
        const alreadyWhole = new Set(
          data.orgDevices.filter((d) => d.status === 'live' && d.scope === 'device').map((d) => d.deviceId),
        );
        const eligible = (portal.devices ?? []).filter(
          (d) => d.ownerUserId === data.me.userId && !d.sandbox && !alreadyWhole.has(d.id),
        );
        setOwnedDevices(eligible);
        if (eligible.length && !deviceId) setDeviceId(eligible[0]!.id);
      })
      .catch((e: unknown) => { if (active) setError(orgErrorText(e)); });
    return () => { active = false; };
  }, [editing, data.me.userId, data.orgDevices]);

  const selectedDevice = useMemo(
    () => ownedDevices?.find((d) => d.id === deviceId),
    [ownedDevices, deviceId],
  );

  useEffect(() => {
    if (editing || scope !== 'workspace' || !deviceId || !selectedDevice?.connected) {
      setWorkspaces([]);
      return;
    }
    let active = true;
    request<WorkspaceDto[]>('api/workspaces', undefined, { deviceId })
      .then((list) => {
        if (!active) return;
        setWorkspaces(list);
        if (list.length && !list.some((w) => w.id === workspaceId)) setWorkspaceId(list[0]!.id);
      })
      .catch(() => { if (active) setWorkspaces([]); });
    return () => { active = false; };
  }, [editing, scope, deviceId, selectedDevice?.connected]);

  const control = threadAccess === 'control';
  const effectiveCeiling: OrgDeviceAccess = {
    threadAccess,
    workspaceAccess,
    canCreateThreads: control && canCreateThreads,
    allowTerminal: control && allowTerminal,
  };
  const openProjects = data.projects.filter((p) => !p.closedAt);
  const otherMembers = data.members.filter((m) => m.userId !== data.me.userId);
  const canSubmit = editing
    ? true
    : Boolean(deviceId) && (scope === 'device' || Boolean(workspaceId));

  const toggleId = (list: string[], id: string, set: (next: string[]) => void) =>
    set(list.includes(id) ? list.filter((x) => x !== id) : [...list, id]);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!canSubmit || busy) return;
    setBusy(true);
    setError(undefined);
    const expiresAt = expiryValueToMs(expiry, editing?.expiresAt ?? null);
    const work = editing
      ? updateOrgDeviceCeiling(data.org.id, editing, { ceiling: effectiveCeiling, expiresAt })
      : addDeviceToOrg({
          orgId: data.org.id,
          deviceId,
          deviceConnected: selectedDevice?.connected ?? false,
          scope,
          workspaceId: scope === 'workspace' ? workspaceId : null,
          workspaceLabel: scope === 'workspace' ? (workspaces.find((w) => w.id === workspaceId)?.label ?? workspaceId) : null,
          ceiling: effectiveCeiling,
          expiresAt,
          ...(data.trust.admin
            ? {
                initialPolicy: {
                  visibility,
                  projectIds,
                  memberUserIds,
                  defaultAccess: effectiveCeiling,
                },
              }
            : {}),
        });
    void work.then(onClose).catch((e: unknown) => {
      setError(orgErrorText(e));
      setBusy(false);
    });
  };

  const expiryOptions = [
    ...(editing?.expiresAt ? [{ value: 'keep', label: translate('projects.expiryKeep', { date: new Date(editing.expiresAt).toLocaleDateString() }) }] : []),
    { value: 'never', label: translate('projects.expiryNone') },
    { value: '7', label: translate('projects.expiryDays', { count: 7 }) },
    { value: '30', label: translate('projects.expiryDays', { count: 30 }) },
    { value: '90', label: translate('projects.expiryDays', { count: 90 }) },
  ];

  return (
    <FormDialog
      secondary
      className="sm:!max-w-xl"
      title={editing
        ? translate('orgs.devices.editCeilingTitle', { device: editing.deviceName })
        : translate('orgs.devices.addTitle', { org: data.org.name })}
      onClose={onClose}
      busy={busy}
    >
      <form className="orgs-form" onSubmit={submit} data-testid={editing ? 'edit-org-device-dialog' : 'add-org-device-dialog'}>
        {!editing ? (
          <>
            <div className="orgs-field">
              <span className="orgs-field-label">{translate('orgs.devices.selectDevice')}</span>
              {ownedDevices === null ? (
                <div className="product-skeleton h-10 w-full" role="status" aria-busy="true" />
              ) : ownedDevices.length === 0 ? (
                <p className="orgs-note">{translate('orgs.devices.noOwnedDevices')}</p>
              ) : (
                <Select
                  aria-label={translate('orgs.devices.selectDevice')}
                  value={deviceId}
                  placeholder={translate('orgs.devices.chooseDevice')}
                  onValueChange={setDeviceId}
                  options={ownedDevices.map((d) => ({
                    value: d.id,
                    label: `${d.name}${d.connected ? '' : ` (${translate('desktopDevices.offline')})`}`,
                  }))}
                />
              )}
            </div>

            {deviceId ? (
              <div className="orgs-field">
                <span className="orgs-field-label" id="org-device-scope">{translate('projects.scope')}</span>
                <span className="product-segmented" role="radiogroup" aria-labelledby="org-device-scope">
                  {(['device', 'workspace'] as const).map((s) => (
                    <button
                      key={s}
                      type="button"
                      role="radio"
                      className="product-segment"
                      aria-checked={scope === s}
                      onClick={() => setScope(s)}
                    >
                      {translate(s === 'device' ? 'projects.scopeDevice' : 'projects.scopeWorkspace')}
                    </button>
                  ))}
                </span>
                {scope === 'workspace' ? (
                  workspaces.length ? (
                    <Select
                      aria-label={translate('projects.scopeWorkspace')}
                      value={workspaceId}
                      onValueChange={setWorkspaceId}
                      options={workspaces.map((w) => ({ value: w.id, label: w.label || w.id }))}
                    />
                  ) : (
                    <p className="orgs-note">
                      {translate(selectedDevice?.connected ? 'projects.noWorkspaces' : 'projects.workspacesOffline')}
                    </p>
                  )
                ) : null}
              </div>
            ) : null}
          </>
        ) : null}

        <div className="orgs-field-box">
          <div className="orgs-field">
            <span className="orgs-field-label">{translate('orgs.devices.ceilingHeading')}</span>
            <p className="orgs-muted">{translate('orgs.devices.ceilingHint')}</p>
          </div>

          <div className="orgs-field">
            <span className="orgs-field-label" id="ceiling-thread">{translate('projects.threadAccess')}</span>
            <span className="product-segmented is-compact" role="radiogroup" aria-labelledby="ceiling-thread">
              {(['read', 'control'] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  role="radio"
                  className="product-segment"
                  aria-checked={threadAccess === v}
                  onClick={() => setThreadAccess(v)}
                >
                  {translate(v === 'control' ? 'projects.threadControl' : 'projects.threadRead')}
                </button>
              ))}
            </span>
          </div>

          <div className="orgs-field">
            <span className="orgs-field-label" id="ceiling-files">{translate('projects.workspaceAccess')}</span>
            <span className="product-segmented is-compact" role="radiogroup" aria-labelledby="ceiling-files">
              {(['none', 'read', 'write'] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  role="radio"
                  className="product-segment"
                  aria-checked={workspaceAccess === v}
                  onClick={() => setWorkspaceAccess(v)}
                >
                  {translate(v === 'write' ? 'projects.filesWrite' : v === 'read' ? 'projects.filesRead' : 'projects.filesNone')}
                </button>
              ))}
            </span>
          </div>

          <label className={`orgs-switch-row${!control ? ' is-disabled' : ''}`}>
            <span className="orgs-switch-copy">
              <span className="orgs-switch-label">{translate('projects.canCreateThreads')}</span>
              {!control ? <span className="orgs-switch-hint">{translate('projects.canCreateNeedsControl')}</span> : null}
            </span>
            <input
              type="checkbox"
              className="orgs-checkbox-box"
              disabled={!control}
              checked={control && canCreateThreads}
              onChange={(e) => setCanCreateThreads(e.target.checked)}
            />
          </label>

          <label className={`orgs-switch-row${!control ? ' is-disabled' : ''}`}>
            <span className="orgs-switch-copy">
              <span className="orgs-switch-label">{translate('orgs.devices.allowTerminal')}</span>
              <span className="orgs-switch-hint">
                {translate(control ? 'orgs.devices.allowTerminalCeilingHint' : 'orgs.devices.allowTerminalNeedsControl')}
              </span>
            </span>
            <input
              type="checkbox"
              className="orgs-checkbox-box"
              disabled={!control}
              checked={control && allowTerminal}
              onChange={(e) => setAllowTerminal(e.target.checked)}
            />
          </label>
        </div>

        <div className="orgs-field">
          <span className="orgs-field-label">{translate('projects.expiry')}</span>
          <Select aria-label={translate('projects.expiry')} value={expiry} onValueChange={setExpiry} options={expiryOptions} />
        </div>

        {!editing && data.trust.admin ? (
          <div className="orgs-field-box">
            <div className="orgs-field">
              <span className="orgs-field-label" id="initial-visibility">{translate('orgs.devices.initialVisibility')}</span>
              <span className="product-segmented is-compact" role="radiogroup" aria-labelledby="initial-visibility">
                {(['allMembers', 'projects', 'members'] as const).map((v) => (
                  <button
                    key={v}
                    type="button"
                    role="radio"
                    className="product-segment"
                    aria-checked={visibility === v}
                    onClick={() => setVisibility(v)}
                  >
                    {translate(
                      v === 'allMembers' ? 'orgs.devices.visAllLabel' : v === 'projects' ? 'orgs.devices.visProjectsLabel' : 'orgs.devices.visMembersLabel',
                    )}
                  </button>
                ))}
              </span>
            </div>
            {visibility === 'projects' ? (
              <div className="orgs-checklist">
                {openProjects.length ? openProjects.map((p) => {
                  const checked = projectIds.includes(p.id);
                  return (
                    <label key={p.id} className="orgs-check-pill" data-checked={checked}>
                      <input type="checkbox" checked={checked} onChange={() => toggleId(projectIds, p.id, setProjectIds)} />
                      {p.name}
                    </label>
                  );
                }) : <p className="orgs-muted">{translate('orgs.noProjects')}</p>}
              </div>
            ) : null}
            {visibility === 'members' ? (
              <div className="orgs-checklist">
                {otherMembers.map((m) => {
                  const checked = memberUserIds.includes(m.userId);
                  return (
                    <label key={m.userId} className="orgs-check-pill" data-checked={checked}>
                      <input type="checkbox" checked={checked} onChange={() => toggleId(memberUserIds, m.userId, setMemberUserIds)} />
                      {m.username}
                    </label>
                  );
                })}
              </div>
            ) : null}
          </div>
        ) : null}

        <div className="form-dialog-actions">
          <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClose}>
            {translate('orgs.cancel')}
          </button>
          {error ? <ErrorMark message={error} /> : null}
          <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={!canSubmit || busy}>
            {busy ? translate('orgs.signing') : translate(editing ? 'orgs.devices.saveCeiling' : 'orgs.devices.saveDevice')}
          </button>
        </div>
      </form>
    </FormDialog>
  );
}

/** Org admin configures visibility, default permissions, terminal toggle, and per-member overrides within owner ceiling. */
export function OrgDevicePolicyDialog({
  data,
  item,
  onClose,
}: {
  data: OrgData;
  item: OrgDeviceItem;
  onClose: () => void;
}) {
  useI18n();
  const ceiling = item.ceiling;
  const initialDefault = item.policy
    ? clampOrgDeviceAccess(item.policy.defaultAccess, ceiling)
    : clampOrgDeviceAccess({ threadAccess: 'read', workspaceAccess: 'none', canCreateThreads: false, allowTerminal: false }, ceiling);

  const [visibility, setVisibility] = useState<OrgDeviceVisibility>(item.policy?.visibility ?? 'allMembers');
  const [projectIds, setProjectIds] = useState<string[]>(item.policy?.projectIds ?? []);
  const [memberUserIds, setMemberUserIds] = useState<string[]>(item.policy?.memberUserIds ?? []);
  const [defaultAccess, setDefaultAccess] = useState<OrgDeviceAccess>(initialDefault);
  const [overrides, setOverrides] = useState<OrgDeviceMemberOverride[]>(item.policy?.overrides ?? []);
  const [newOverrideUser, setNewOverrideUser] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  const openProjects = data.projects.filter((p) => !p.closedAt);
  const eligibleMembers = data.members.filter((m) => m.userId !== item.ownerUserId);
  const overrideCandidates = eligibleMembers.filter((m) => !overrides.some((o) => o.userId === m.userId));
  const control = defaultAccess.threadAccess === 'control' && ceiling.threadAccess === 'control';
  const terminalAllowedByCeiling = ceiling.allowTerminal && ceiling.threadAccess === 'control';

  const toggleId = (list: string[], id: string, set: (next: string[]) => void) =>
    set(list.includes(id) ? list.filter((x) => x !== id) : [...list, id]);

  const updateDefault = (patch: Partial<OrgDeviceAccess>) => {
    setDefaultAccess((cur) => clampOrgDeviceAccess({ ...cur, ...patch }, ceiling));
  };

  const addOverride = () => {
    if (!newOverrideUser) return;
    setOverrides((cur) => [...cur, { userId: newOverrideUser, deny: true }]);
    setNewOverrideUser('');
  };

  const updateOverride = (userId: string, patch: Partial<OrgDeviceMemberOverride>) => {
    setOverrides((cur) => cur.map((o) => (o.userId === userId ? { ...o, ...patch } : o)));
  };

  const removeOverride = (userId: string) => {
    setOverrides((cur) => cur.filter((o) => o.userId !== userId));
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(undefined);
    const clampedDefault = clampOrgDeviceAccess(defaultAccess, ceiling);
    const clampedOverrides: OrgDeviceMemberOverride[] = overrides.map((o) => {
      if (o.deny) return { userId: o.userId, deny: true };
      const resolved = clampOrgDeviceAccess(
        {
          threadAccess: o.threadAccess ?? clampedDefault.threadAccess,
          workspaceAccess: o.workspaceAccess ?? clampedDefault.workspaceAccess,
          canCreateThreads: o.canCreateThreads ?? clampedDefault.canCreateThreads,
          allowTerminal: o.allowTerminal ?? clampedDefault.allowTerminal,
        },
        ceiling,
      );
      return {
        userId: o.userId,
        deny: false,
        threadAccess: resolved.threadAccess,
        workspaceAccess: resolved.workspaceAccess,
        canCreateThreads: resolved.canCreateThreads,
        allowTerminal: resolved.allowTerminal,
      };
    });
    void saveOrgDevicePolicy(data.org.id, item, {
      visibility,
      projectIds,
      memberUserIds,
      defaultAccess: clampedDefault,
      overrides: clampedOverrides,
    })
      .then(onClose)
      .catch((e: unknown) => {
        setError(orgErrorText(e));
        setBusy(false);
      });
  };

  return (
    <FormDialog
      secondary
      className="sm:!max-w-xl"
      title={translate('orgs.devices.configurePolicyTitle', { device: item.deviceName })}
      onClose={onClose}
      busy={busy}
    >
      <form className="orgs-form" onSubmit={submit} data-testid="org-device-policy-dialog">
        <div className="orgs-ceiling-bar">
          <Shield size={15} aria-hidden />
          <span>{translate('orgs.devices.ceilingSummary', { summary: orgAccessSummary(ceiling) })}</span>
        </div>

        <div className="orgs-field-box">
          <div className="orgs-field">
            <span className="orgs-field-label" id="policy-visibility">{translate('orgs.devices.visibilityHeading')}</span>
            <span className="product-segmented is-compact" role="radiogroup" aria-labelledby="policy-visibility">
              {(['allMembers', 'projects', 'members'] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  role="radio"
                  className="product-segment"
                  aria-checked={visibility === v}
                  onClick={() => setVisibility(v)}
                >
                  {translate(
                    v === 'allMembers' ? 'orgs.devices.visAllLabel' : v === 'projects' ? 'orgs.devices.visProjectsLabel' : 'orgs.devices.visMembersLabel',
                  )}
                </button>
              ))}
            </span>
          </div>

          {visibility === 'projects' ? (
            <div className="orgs-field">
              <span className="orgs-field-label">{translate('orgs.devices.selectProjects')}</span>
              <div className="orgs-checklist">
                {openProjects.length ? openProjects.map((p) => {
                  const checked = projectIds.includes(p.id);
                  return (
                    <label key={p.id} className="orgs-check-pill" data-checked={checked}>
                      <input type="checkbox" checked={checked} onChange={() => toggleId(projectIds, p.id, setProjectIds)} />
                      {p.name}
                    </label>
                  );
                }) : <p className="orgs-muted">{translate('orgs.noProjects')}</p>}
              </div>
            </div>
          ) : null}

          {visibility === 'members' ? (
            <div className="orgs-field">
              <span className="orgs-field-label">{translate('orgs.devices.selectMembers')}</span>
              <div className="orgs-checklist">
                {eligibleMembers.map((m) => {
                  const checked = memberUserIds.includes(m.userId);
                  return (
                    <label key={m.userId} className="orgs-check-pill" data-checked={checked}>
                      <input type="checkbox" checked={checked} onChange={() => toggleId(memberUserIds, m.userId, setMemberUserIds)} />
                      {m.username}
                    </label>
                  );
                })}
              </div>
            </div>
          ) : null}
        </div>

        <div className="orgs-field-box">
          <span className="orgs-field-label">{translate('orgs.devices.defaultPermissions')}</span>

          <div className="orgs-field">
            <span className="orgs-muted" id="policy-thread">{translate('projects.threadAccess')}</span>
            <span className="product-segmented is-compact" role="radiogroup" aria-labelledby="policy-thread">
              {(['read', 'control'] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  role="radio"
                  className="product-segment"
                  disabled={v === 'control' && ceiling.threadAccess !== 'control'}
                  aria-checked={defaultAccess.threadAccess === v}
                  onClick={() => updateDefault({ threadAccess: v })}
                >
                  {translate(v === 'control' ? 'projects.threadControl' : 'projects.threadRead')}
                </button>
              ))}
            </span>
          </div>

          <div className="orgs-field">
            <span className="orgs-muted" id="policy-files">{translate('projects.workspaceAccess')}</span>
            <span className="product-segmented is-compact" role="radiogroup" aria-labelledby="policy-files">
              {(['none', 'read', 'write'] as const).map((v) => (
                <button
                  key={v}
                  type="button"
                  role="radio"
                  className="product-segment"
                  disabled={WS_RANK[v] > WS_RANK[ceiling.workspaceAccess]}
                  aria-checked={defaultAccess.workspaceAccess === v}
                  onClick={() => updateDefault({ workspaceAccess: v })}
                >
                  {translate(v === 'write' ? 'projects.filesWrite' : v === 'read' ? 'projects.filesRead' : 'projects.filesNone')}
                </button>
              ))}
            </span>
          </div>

          <label className={`orgs-switch-row${!control || !ceiling.canCreateThreads ? ' is-disabled' : ''}`}>
            <span className="orgs-switch-copy">
              <span className="orgs-switch-label">{translate('projects.canCreateThreads')}</span>
              {!control ? <span className="orgs-switch-hint">{translate('projects.canCreateNeedsControl')}</span> : null}
            </span>
            <input
              type="checkbox"
              className="orgs-checkbox-box"
              disabled={!control || !ceiling.canCreateThreads}
              checked={control && defaultAccess.canCreateThreads}
              onChange={(e) => updateDefault({ canCreateThreads: e.target.checked })}
            />
          </label>

          <label className={`orgs-switch-row${!terminalAllowedByCeiling || !control ? ' is-disabled' : ''}`}>
            <span className="orgs-switch-copy">
              <span className="orgs-switch-label">
                <Terminal size={13} aria-hidden style={{ display: 'inline', verticalAlign: '-2px', marginRight: 5 }} />
                {translate('orgs.devices.allowTerminal')}
              </span>
              {!terminalAllowedByCeiling ? (
                <span className="orgs-switch-hint">{translate('orgs.devices.allowTerminalBlockedByCeiling')}</span>
              ) : !control ? (
                <span className="orgs-switch-hint">{translate('orgs.devices.allowTerminalNeedsControl')}</span>
              ) : null}
            </span>
            <input
              type="checkbox"
              className="orgs-checkbox-box"
              disabled={!terminalAllowedByCeiling || !control}
              checked={terminalAllowedByCeiling && control && defaultAccess.allowTerminal}
              onChange={(e) => updateDefault({ allowTerminal: e.target.checked })}
            />
          </label>
        </div>

        <div className="orgs-field-box">
          <div className="orgs-field">
            <span className="orgs-field-label">{translate('orgs.devices.overridesHeading')}</span>
            <p className="orgs-muted">{translate('orgs.devices.overridesHint')}</p>
          </div>

          {overrides.length ? (
            <div className="orgs-override-list">
              {overrides.map((o) => {
                const name = data.members.find((m) => m.userId === o.userId)?.username ?? o.userId;
                const ovControl = !o.deny && (o.threadAccess ?? defaultAccess.threadAccess) === 'control' && ceiling.threadAccess === 'control';
                return (
                  <div key={o.userId} className="orgs-override-row" data-testid="org-device-override-row">
                    <div className="orgs-override-head">
                      <strong>{name}</strong>
                      <span className="product-segmented is-compact" role="radiogroup" aria-label={name}>
                        <button
                          type="button"
                          role="radio"
                          className="product-segment"
                          aria-checked={o.deny}
                          onClick={() => updateOverride(o.userId, { deny: true })}
                        >
                          {translate('orgs.devices.overrideDeny')}
                        </button>
                        <button
                          type="button"
                          role="radio"
                          className="product-segment"
                          aria-checked={!o.deny}
                          onClick={() => updateOverride(o.userId, {
                            deny: false,
                            threadAccess: o.threadAccess ?? defaultAccess.threadAccess,
                            workspaceAccess: o.workspaceAccess ?? defaultAccess.workspaceAccess,
                            canCreateThreads: o.canCreateThreads ?? defaultAccess.canCreateThreads,
                            allowTerminal: o.allowTerminal ?? defaultAccess.allowTerminal,
                          })}
                        >
                          {translate('orgs.devices.overrideCustom')}
                        </button>
                      </span>
                      <button type="button" className="orgs-icon-button" aria-label={translate('orgs.cancel')} onClick={() => removeOverride(o.userId)}>
                        <X size={14} aria-hidden />
                      </button>
                    </div>
                    {!o.deny ? (
                      <div className="orgs-override-controls">
                        <span className="product-segmented is-compact" role="radiogroup" aria-label={`${name} ${translate('projects.threadAccess')}`}>
                          {(['read', 'control'] as const).map((v) => (
                            <button
                              key={v}
                              type="button"
                              role="radio"
                              className="product-segment"
                              disabled={v === 'control' && ceiling.threadAccess !== 'control'}
                              aria-checked={(o.threadAccess ?? defaultAccess.threadAccess) === v}
                              onClick={() => updateOverride(o.userId, {
                                threadAccess: v,
                                ...(v === 'read' ? { canCreateThreads: false, allowTerminal: false } : {}),
                              })}
                            >
                              {translate(v === 'control' ? 'projects.threadControl' : 'projects.threadRead')}
                            </button>
                          ))}
                        </span>
                        <label className="orgs-check-pill" data-checked={Boolean(ovControl && (o.allowTerminal ?? false))}>
                          <input
                            type="checkbox"
                            disabled={!terminalAllowedByCeiling || !ovControl}
                            checked={Boolean(terminalAllowedByCeiling && ovControl && (o.allowTerminal ?? false))}
                            onChange={(e) => updateOverride(o.userId, { allowTerminal: e.target.checked })}
                          />
                          {translate('orgs.devices.tagTerminal')}
                        </label>
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          ) : null}

          {overrideCandidates.length ? (
            <div className="orgs-add-member">
              <Select
                aria-label={translate('orgs.devices.addOverride')}
                value={newOverrideUser}
                placeholder={translate('orgs.chooseMember')}
                onValueChange={setNewOverrideUser}
                options={overrideCandidates.map((m) => ({ value: m.userId, label: m.username }))}
              />
              <button type="button" className="relay-button-secondary min-h-10 px-3 text-sm" disabled={!newOverrideUser} onClick={addOverride}>
                <Plus size={14} aria-hidden />{translate('orgs.devices.addOverride')}
              </button>
            </div>
          ) : null}
        </div>

        <div className="form-dialog-actions">
          <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" data-dialog-cancel disabled={busy} onClick={onClose}>
            {translate('orgs.cancel')}
          </button>
          {error ? <ErrorMark message={error} /> : null}
          <button type="submit" className="relay-button-primary min-h-10 px-4 text-sm" disabled={busy}>
            {busy ? translate('orgs.signing') : translate('orgs.devices.savePolicy')}
          </button>
        </div>
      </form>
    </FormDialog>
  );
}
