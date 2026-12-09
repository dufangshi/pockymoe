import { OWNER_UNLOCKED_EVENT } from '../lib/ownerUnlockRecovery';
import { CopyButton, ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Hourglass, ShieldAlert, ShieldCheck, ShieldQuestion } from 'lucide-react';
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { RelayPortalSummaryDto } from '@pockymoe/shared';
import {
  isProtectedSharingDevice,
  sharingGrantDevices,
  sharingOwnerAccountKeyId,
  type PublicAccount,
} from '../lib/sharedDeviceTrust';
import { currentAccount } from '../lib/accountVault';
import { clearTransportKeyCache } from '../lib/relayTransportCrypto';
import { sharedInviteUrl } from '../lib/sharedInvite';
import { announceSharingChanged } from '../lib/sharePending';
import { useRequireSafetyCode } from '../lib/sharingPreferences';
import { sharingDeviceName, sharingDeviceText } from '../lib/sharingDeviceI18n';
import {
  approveRelayShare,
  confirmRecipient,
  recipientVerified,
  safetyCode,
  recipientAccount,
  RecipientAccountMissingError,
  deviceGrants,
  reconcileGrants,
  syncDeviceGrant,
  deleteDeviceGrant,
  type ShareKind,
  type ShareRow,
  type Reconciliation,
  type DeviceGrant,
} from '../lib/signedSharing';
import { ConfirmDialog } from './ConfirmDialog';
import { revokeRelayShare, revokeRelayGrant } from '../lib/api';
import './signed-share.css';

const button = 'relay-button-secondary min-h-10 px-3 py-2 text-xs';

/** What the owner's browser found out about one share: whether its device is
    protected, the recipient's account key (null without one), the code to
    expect, whether this browser checked it, and the device's grant. */
interface ShareCheck {
  protectedDevice: boolean;
  account: PublicAccount | null;
  code: string;
  verifiedHere: boolean;
  entry: Reconciliation | undefined;
}

/** One state, one sentence and one action (docs/account-key-trust.md#safety-code-check). */
export type ShareState =
  | 'waitingAccept' | 'pending' | 'missing' | 'different' | 'changed' | 'noAccount' | 'unverified' | 'verified';

/** The fields a check depends on. A portal refresh builds new row objects every
    few seconds; equal content must neither clear nor reload the details. */
export function shareSignature(kind: ShareKind, row: ShareRow) {
  const grant = row as Partial<import('@pockymoe/shared').RelayAccessGrantDto>;
  return JSON.stringify([
    kind, row.id, row.deviceId, row.deviceConnected === false, row.targetUserId, row.threadId ?? null,
    row.workspaceId ?? null, row.threadAccess, row.workspaceAccess, row.expiresAt ?? null,
    grant.scope ?? 'thread', grant.workspaceScope ?? null, grant.workspaceIds ?? null,
    grant.canCreateThreads ?? false, row.acceptanceState ?? 'accepted', grant.ownProfile === true, row.pending === true, row.verifiedAt ?? null,
  ]);
}

async function loadCheck(kind: ShareKind, row: ShareRow): Promise<ShareCheck> {
  const protectedDevice = await isProtectedSharingDevice(row.deviceId);
  let account: PublicAccount | null = null;
  try {
    account = await recipientAccount(kind, row.id);
  } catch (error) {
    if (!(error instanceof RecipientAccountMissingError)) throw error;
  }
  const [code, verifiedHere] = account
    ? await Promise.all([safetyCode(account.accountKeyId), recipientVerified(account, row.targetUserId)])
    : ['', false];
  const entry = protectedDevice && account && row.deviceConnected !== false
    ? reconcileGrants([{ kind, row, account }], await deviceGrants(row.deviceId, row.deviceName))[0]
    : undefined;
  return { protectedDevice, account, code, verifiedHere, entry };
}

export function shareState(row: ShareRow, check: ShareCheck | undefined): ShareState | null {
  if (row.acceptanceState === 'pending') return 'waitingAccept';
  if (row.pending === true) return 'pending';
  if (!check) return null;
  if (check.protectedDevice && !check.account) return 'noAccount';
  const state = check.entry?.state;
  if (state === 'missing' || state === 'different' || state === 'changed') return state;
  if (!check.account) return null;
  return check.verifiedHere ? 'verified' : 'unverified';
}

const STATE_ICON = { waitingAccept: Hourglass, pending: Hourglass, missing: ShieldAlert, different: ShieldAlert, changed: ShieldAlert, noAccount: ShieldAlert, unverified: ShieldQuestion, verified: ShieldCheck };

/** The owner's view of one share's trust: a single status with what it means
    for the recipient and the one action that fixes it. */
export function SignedShareDetails({
  kind,
  row,
  onStopSharing,
  quietWhenLocked = false,
}: {
  kind: ShareKind;
  row: ShareRow;
  onStopSharing?: (() => void) | undefined;
  /** The page already says once that this browser has not unlocked the
      account (`SharingAccountNotice`); a check that fails for it adds no mark. */
  quietWhenLocked?: boolean | undefined;
}) {
  useI18n();
  const requireCode = useRequireSafetyCode();
  const signature = useMemo(() => shareSignature(kind, row), [kind, row]);
  const rowRef = useRef(row);
  rowRef.current = row;
  // The last result stays on screen while a refresh checks again.
  const [check, setCheck] = useState<ShareCheck>();
  const [loadError, setLoadError] = useState<string>();
  const [accountLocked, setAccountLocked] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const [inviteError, setInviteError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [stopConfirmation, setStopConfirmation] = useState(false);
  const [revision, setRevision] = useState(0);
  const [copied, setCopied] = useState(false);
  const [inviteOwnerKeyId, setInviteOwnerKeyId] = useState<string>();
  // Approved here; the portal says so on its next refresh.
  const [approved, setApproved] = useState(false);
  useEffect(() => {
    const refresh = () => setRevision((r) => r + 1);
    window.addEventListener(OWNER_UNLOCKED_EVENT, refresh);
    return () =>
      window.removeEventListener(OWNER_UNLOCKED_EVENT, refresh);
  }, []);
  useEffect(() => {
    let active = true;
    const current = rowRef.current;
    if (current.deviceConnected !== false) void sharingOwnerAccountKeyId(current.deviceId)
      .then((value) => { if (active) setInviteOwnerKeyId(value); }).catch(() => {});
    void loadCheck(kind, current)
      .then((next) => {
        if (!active) return;
        setCheck(next);
        setLoadError(undefined);
      })
      .catch(async (error: unknown) => {
        const locked = !(await currentAccount().catch(() => null));
        if (!active) return;
        setAccountLocked(locked);
        setLoadError(error instanceof Error ? error.message : translate('sharing.deviceCertificateInvalid'));
      });
    return () => {
      active = false;
    };
  }, [kind, signature, revision]);
  useEffect(() => { if (row.pending !== true) setApproved(false); }, [row.pending]);

  const shown = approved && row.pending === true ? { ...row, pending: false } : row;
  const state = shareState(shown, check);
  const name = row.targetUsername;
  const device = row.deviceName;
  const offline = row.deviceConnected === false;
  const needsDevice = Boolean(check?.protectedDevice) && (state === 'pending' || state === 'missing' || state === 'different' || state === 'changed');
  const unavailable = needsDevice && offline ? sharingDeviceText('signNeedsDevice', { device }) : undefined;

  function run(action: () => Promise<unknown>) {
    setBusy(true);
    setActionError(undefined);
    clearTransportKeyCache(row.deviceId);
    void action()
      .then(() => {
        announceSharingChanged();
        setRevision((r) => r + 1);
      })
      .catch((error: unknown) => setActionError(error instanceof Error ? error.message : translate('sharing.approveFailed')))
      .finally(() => setBusy(false));
  }
  /** The owner confirmed the displayed code: remember the recipient's key, sign the device grant when
      the device needs one, then let the relay start (or record) the share. */
  function approveWithCode(confirmedCode: string) {
    const account = check?.account;
    if (!account) return;
    const signs = Boolean(check?.protectedDevice) && state !== 'unverified';
    run(async () => {
      await confirmRecipient(account, row.targetUserId);
      if (signs) await syncDeviceGrant(kind, row, account);
      await approveRelayShare(kind, row.id, confirmedCode);
      if (row.pending === true) setApproved(true);
    });
  }
  const sign = () => run(() => syncDeviceGrant(kind, row, check?.account ?? undefined));
  const approveWithoutCode = () => run(async () => {
    await approveRelayShare(kind, row.id, null);
    setApproved(true);
  });

  const stopSharing = () => {
    if (onStopSharing) { onStopSharing(); return; }
    setStopConfirmation(true);
  };
  // Confirmation stays disabled until the recipient key has loaded.
  const codeAction = () => check?.account || !check
    ? <SafetyCodeEntry key={check?.account?.accountKeyId ?? "loading"} onStopSharing={stopSharing} name={name} expected={check?.code ?? ''} busy={busy || !check} unavailable={unavailable} error={actionError} onApprove={approveWithCode} />
    : null;
  const buttonAction = (label: string, onClick: () => void) => (
    <div className="signed-share-actions">
      <button className={button} disabled={busy || Boolean(unavailable)} onClick={onClick} type="button">{label}</button>
      {unavailable ? <ErrorMark kind="unavailable" message={unavailable} /> : actionError ? <ErrorMark message={actionError} /> : null}
    </div>
  );
  // Without this browser's own check, signing a missing or replaced grant asks
  // for the code when the owner keeps the check on.
  const signAction = (label: string) => check?.verifiedHere || !requireCode
    ? buttonAction(label, sign)
    : codeAction();

  let body: { title: string; text?: string; action?: React.ReactNode; tone: 'warn' | 'ok' | 'muted' } | null = null;
  switch (state) {
    case 'waitingAccept':
      body = {
        tone: 'muted',
        title: translate('sharing.stateWaitingAcceptTitle', { name }),
        text: translate('sharing.stateWaitingAcceptText', { name }),
      };
      break;
    case 'pending':
      body = check?.account || !check
        ? {
          tone: 'warn',
          title: translate('sharing.statePendingTitle', { name }),
          text: translate('sharing.statePendingText', { name }),
          action: codeAction(),
        }
        : {
          tone: 'warn',
          title: translate('sharing.statePendingTitle', { name }),
          text: translate('sharing.statePendingNoAccount', { name }),
          action: check.protectedDevice ? null : buttonAction(translate('sharing.approveWithoutCode'), approveWithoutCode),
        };
      break;
    case 'missing':
      body = { tone: 'warn', title: translate('sharing.stateMissingTitle', { name }), text: translate('sharing.stateMissingText', { device }), action: signAction(translate('sharing.signOntoDevice')) };
      break;
    case 'changed':
      body = { tone: 'warn', title: translate('sharing.stateChangedTitle', { name }), text: translate('sharing.stateChangedText', { name, device }), action: requireCode ? codeAction() : buttonAction(translate('sharing.signOntoDevice'), sign) };
      break;
    case 'different':
      body = { tone: 'warn', title: translate('sharing.stateDifferentTitle', { device }), text: translate('sharing.stateDifferentText', { name }), action: buttonAction(translate('sharing.signCurrentPermissions'), sign) };
      break;
    case 'noAccount':
      body = { tone: 'warn', title: translate('sharing.stateMissingTitle', { name }), text: translate('sharing.stateNoAccount', { name }) };
      break;
    case 'unverified':
      body = { tone: 'muted', title: translate('sharing.stateUnverifiedTitle'), text: translate('sharing.stateUnverifiedText', { name }), action: codeAction() };
      break;
    case 'verified':
      body = { tone: 'ok', title: translate('sharing.stateVerified') };
      break;
  }
  const Icon = state ? STATE_ICON[state] : null;
  return (
    <div className="signed-share">
      <ConfirmDialog open={stopConfirmation} title={translate('sharing.stopSharing')} description={translate('sharing.stopSharingConfirm', { name, device })} confirmLabel={translate('sharing.stopSharing')} busy={busy} error={actionError ?? null} onCancel={() => { if (!busy) setStopConfirmation(false); }} onConfirm={() => run(async () => { if (kind === 'share') await revokeRelayShare(row.id); else await revokeRelayGrant(row.id); setStopConfirmation(false); })} />
      {body && Icon ? (
        <section className="signed-share-state" data-tone={body.tone} data-state={state} aria-label={body.title}>
          <p className="signed-share-title">
            <Icon size={14} aria-hidden="true" />
            <span>{body.title}</span>
            {state === 'verified' && check?.code ? <code className="signed-share-code">{check.code}</code> : null}
          </p>
          {body.text ? <p className="signed-share-text">{body.text}</p> : null}
          {body.action}
          {state === 'pending' && requireCode ? <p className="signed-share-hint">{translate('sharing.checkOffHint')}</p> : null}
        </section>
      ) : null}
      {!check && loadError && !(quietWhenLocked && accountLocked) ? (
        <p className="flex items-center gap-1.5 text-[var(--theme-fg-muted)]">
          {sharingDeviceText('checkUnavailableOn', { device })}
          <ErrorMark message={loadError} onRetry={() => setRevision((r) => r + 1)} />
        </p>
      ) : null}
      {inviteOwnerKeyId && <div className="signed-share-actions"><button
        className={button}
        disabled={busy || offline}
        type="button"
        onClick={() => {
          setBusy(true);
          setInviteError(undefined);
          void sharingOwnerAccountKeyId(row.deviceId)
            .then((ownerAccountKeyId) =>
              navigator.clipboard.writeText(
                sharedInviteUrl(location.origin, {
                  deviceId: row.deviceId,
                  ownerAccountKeyId,
                  ...(row.threadId ? { threadId: row.threadId }
                    : 'scope' in row && row.scope === 'workspace' && row.workspaceId ? { workspaceId: row.workspaceId } : {}),
                }),
              ),
            )
            .then(() => setCopied(true))
            .catch((e: unknown) => setInviteError(e instanceof Error ? e.message : translate('sharing.deviceCertificateInvalid')))
            .finally(() => setBusy(false));
        }}
      >
        {translate(copied ? 'sharing.inviteCopied' : 'sharing.copyInvite')}
      </button>{inviteError ? <ErrorMark message={inviteError} /> : null}</div>}
    </div>
  );
}

/** The owner compares both displays through a trusted channel and explicitly
    confirms. No software comparison can establish that human check. */
export function SafetyCodeEntry({ name, expected, busy, unavailable, error, onApprove, onStopSharing, mismatchText, stopLabel }: {
  name: string;
  expected: string;
  busy: boolean;
  unavailable?: string | undefined;
  error?: string | undefined;
  onApprove: (confirmedCode: string) => void;
  onStopSharing?: (() => void) | undefined;
  /** What a mismatch means where the check is used (an invitation rather than a share). */
  mismatchText?: string | undefined;
  stopLabel?: string | undefined;
}) {
  useI18n();
  const [mismatch, setMismatch] = useState(false);
  useEffect(() => setMismatch(false), [expected]);
  return <div className="signed-share-entry">
    <div className="signed-share-code-confirmation"><code>{expected}</code>{expected ? <CopyButton value={expected} label={translate('sharing.copyCode')} /> : null}</div>
    <p className="signed-share-entry-label">{translate('sharing.confirmCodeWith', { name })}</p>
    <div className="signed-share-actions">
      <button className="relay-button-primary min-h-10 px-3 py-2 text-xs" type="button" disabled={busy || Boolean(unavailable) || !expected} onClick={() => { setMismatch(false); onApprove(expected); }}>{translate('sharing.codeAgrees')}</button>
      <button className={button} type="button" disabled={busy || !expected} onClick={() => setMismatch(true)}>{translate('sharing.codeDisagrees')}</button>
      {unavailable ? <ErrorMark kind="unavailable" message={unavailable} /> : error ? <ErrorMark message={error} /> : null}
    </div>
    {mismatch ? <div role="alert" className="signed-share-problem"><p>{mismatchText ?? translate('sharing.codeMismatch', { name })}</p>{onStopSharing ? <button className="signed-share-stop" type="button" disabled={busy} onClick={onStopSharing}>{stopLabel ?? translate('sharing.stopSharing')}</button> : null}</div> : null}
  </div>;
}

/** Device grants without a relay row: listed for revocation, shares and grants
    in one pass. Reloads only when my shares or their devices' presence change,
    not on every portal refresh. A background check: a device the relay reports
    offline is not asked, and one that does not answer keeps its last result
    without a mark (docs/ui-principles.md §11). Devices come from the vault, not
    the relay's list, so a relay cannot hide one. */
export function OrphanDeviceGrants({
  portal,
  kind,
}: {
  portal: RelayPortalSummaryDto;
  /** Only one kind; both when omitted. */
  kind?: ShareKind | undefined;
}) {
  useI18n();
  const [orphans, setOrphans] = useState<
    { deviceId: string; grant: DeviceGrant }[]
  >([]);
  // Only an account whose certificates fail to verify says why; a failed
  // revoke is a mark after its button.
  const [error, setError] = useState<string>();
  const [revokeError, setRevokeError] = useState<{ grantId: string; message: string }>();
  const [revision, setRevision] = useState(0);
  const [busy, setBusy] = useState(false);
  const kinds: ShareKind[] = kind ? [kind] : ['share', 'grant'];
  const kindsKey = kinds.join(',');
  const rows = kinds.flatMap((k) => (k === 'share' ? portal.sharedByMe : (portal.grantsByMe ?? [])).map((row) => ({ kind: k, row })));
  const rowsKey = rows.map(({ kind: k, row }) => `${k}:${row.deviceId}:${row.id}`).sort().join('|');
  const presenceKey = portal.devices.map((d) => `${d.id}:${d.connected}`).sort().join('|');
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const devicesRef = useRef(portal.devices);
  devicesRef.current = portal.devices;
  useEffect(() => {
    const refresh = () => setRevision((r) => r + 1);
    window.addEventListener(OWNER_UNLOCKED_EVENT, refresh);
    return () =>
      window.removeEventListener(OWNER_UNLOCKED_EVENT, refresh);
  }, []);
  useEffect(() => {
    let active = true;
    const wanted = kindsKey.split(',') as ShareKind[];
    void (async () => {
      const found: { deviceId: string; grant: DeviceGrant }[] = [];
      const unread = new Set<string>();
      const devices = devicesRef.current;
      const offline = new Set(devices.filter((d) => d.connected === false).map((d) => d.id));
      await Promise.all((await sharingGrantDevices()).map(async (deviceId) => {
        if (offline.has(deviceId)) { unread.add(deviceId); return; }
        let grants: DeviceGrant[];
        try {
          grants = await deviceGrants(deviceId, sharingDeviceName(deviceId, devices));
        } catch {
          unread.add(deviceId);
          return;
        }
        for (const grant of grants.filter(
          (g) =>
            wanted.includes(g.relayRef.kind) &&
            (g.expiresAt === null || g.expiresAt > Date.now()),
        )) {
          if (
            !rowsRef.current.some(
              ({ kind: k, row: r }) => k === grant.relayRef.kind && r.deviceId === deviceId && r.id === grant.relayRef.id,
            )
          )
            found.push({ deviceId, grant });
        }
      }));
      if (active) {
        // A device that was not read keeps what it showed before.
        setOrphans((previous) => [
          ...found,
          ...previous.filter((o) => unread.has(o.deviceId) &&
            !rowsRef.current.some(({ kind: k, row: r }) => k === o.grant.relayRef.kind && r.id === o.grant.relayRef.id)),
        ]);
        setError(undefined);
      }
    })().catch((e: unknown) => {
      if (active)
        setError(
          e instanceof Error ? e.message : translate('sharing.deviceCertificateInvalid'),
        );
    });
    return () => {
      active = false;
    };
  }, [rowsKey, presenceKey, kindsKey, revision]);
  if (!orphans.length && !error) return null;
  return (
    <div className="space-y-3">
      {orphans.map(({ deviceId, grant }) => {
        const deviceName = sharingDeviceName(deviceId, portal.devices);
        return (
        <section key={grant.grantId} className="signed-share-state" data-tone="warn" aria-label={translate('sharing.stillActive')}>
          <p className="signed-share-title">
            <ShieldAlert size={14} aria-hidden="true" />
            <span>{translate('sharing.orphanGrant', { name: grant.grantee.label, device: deviceName })}</span>
          </p>
          <div className="signed-share-actions">
            <button
              className={button}
              disabled={busy}
              onClick={() => {
                setBusy(true);
                setRevokeError(undefined);
                void deleteDeviceGrant(deviceId, grant.grantId, deviceName)
                  .then(() => setRevision((r) => r + 1))
                  .catch((e: unknown) =>
                    setRevokeError({
                      grantId: grant.grantId,
                      message: e instanceof Error
                        ? e.message
                        : translate('sharing.deviceCertificateInvalid'),
                    }),
                  )
                  .finally(() => setBusy(false));
              }}
            >
              {translate('sharing.revoke')}
            </button>
            {revokeError?.grantId === grant.grantId && <ErrorMark message={revokeError.message} />}
          </div>
        </section>
        );
      })}
      {error && (
        <p className="flex items-center gap-1.5 text-sm text-[var(--theme-fg-muted)]">
          {translate('devices.unavailable')}
          <ErrorMark message={error} onRetry={() => setRevision((r) => r + 1)} />
        </p>
      )}
    </div>
  );
}

/** This account's own safety code, the one people who share with it ask for. */
export function AccountSafetyCode({ revision, hint }: { revision?: unknown; hint?: string }) {
  useI18n();
  const [code, setCode] = useState('');
  const [error, setError] = useState<string>();
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let active = true;
    void currentAccount()
      .then(async (account) => {
        const next = account ? await safetyCode(account.accountKeyId) : '';
        if (active) {
          setCode(next);
          setError(undefined);
        }
      })
      .catch((e: unknown) => {
        if (active)
          setError(
            e instanceof Error ? e.message : translate('sharing.deviceCertificateInvalid'),
          );
      });
    return () => {
      active = false;
    };
  }, [revision, attempt]);
  return (
    <div className="space-y-2 text-sm">
      <h3 className="flex items-center gap-1.5 font-medium">
        {translate('sharing.pendingYourCode')}
        {error && <ErrorMark message={error} onRetry={() => setAttempt((value) => value + 1)} />}
      </h3>
      {code ? (
        <>
          <p className="flex items-center gap-2">
            <code className="signed-share-own-code">{code}</code>
            <CopyButton value={code} label={translate('sharing.copyCode')} />
          </p>
          <p className="text-xs text-[var(--theme-fg-muted)]">{hint ?? translate('sharing.yourSafetyCodeHint')}</p>
        </>
      ) : (
        !error && <p>{translate('sharing.accountNotConfigured')}</p>
      )}
    </div>
  );
}
