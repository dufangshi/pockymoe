import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { Link } from 'react-router-dom';
import {
  Box,
  Building2,
  CheckCircle2,
  FolderKanban,
  Mail,
  RefreshCw,
  Share2,
  ShieldCheck,
  UserCheck,
  X,
} from 'lucide-react';
import type { SiteInboxItemDto, SiteInboxItemKind } from '@pockymoe/shared';
import { confirmAsync, ErrorMark, useModalFocus } from '@pockymoe/thread-ui';
import { formatDate, formatNumber, translate, useI18n, type TranslationKey } from '@pockymoe/thread-ui/i18n';
import {
  acceptRelayGrant,
  acceptRelayShare,
  ApiError,
  declineProjectApproval,
  declineRelayGrant,
  declineRelayShare,
  fetchRelaySession,
  markSiteInboxRead,
  revokeRelayGrant,
  revokeRelayShare,
} from '../../lib/api';
import { announceSharingChanged } from '../../lib/sharePending';
import {
  approveRelayShare,
  confirmRecipient,
  recipientAccount,
  safetyCode,
  syncDeviceGrant,
  type ShareKind,
  type ShareRow,
} from '../../lib/signedSharing';
import { isProtectedSharingDevice, type PublicAccount } from '../../lib/sharedDeviceTrust';
import {
  acceptAdminInvitation,
  acceptInvitation,
  approveInvitation,
  declineAdminInvitation,
  declineGenesis,
  declineInvitation,
  signGenesis,
} from '../../lib/orgActions';
import {
  announceOrgsChanged,
  orgApi,
  orgErrorText,
  type InvitationAdmin,
  type MyInvitation,
  type OrgSummary,
} from '../../lib/orgApi';
import { approveMembers } from '../../lib/projectActions';
import { projectApi } from '../../lib/projectApi';
import { finishSandboxSetup, revokeSandbox } from '../../lib/sandboxActions';
import { sandboxApi } from '../../lib/sandboxApi';
import { acceptOffer, offerApi, sandboxFriendErrorText } from '../../lib/sandboxFriend';
import { useReverification } from '../sandboxes/parts';
import { popoverPosition } from '../../lib/popoverPosition';
import { AccountSafetyCode, SafetyCodeEntry } from '../SignedShareDetails';
import { announceSiteInboxChanged, useSiteInbox } from './useSiteInbox';
import './site-inbox.css';

type InboxTab = 'actionable' | 'history';

const KIND_ICON: Record<SiteInboxItemKind, typeof Mail> = {
  share_invite: Share2,
  grant_invite: Share2,
  share_confirm: ShieldCheck,
  org_invite: Building2,
  org_invite_approve: UserCheck,
  org_genesis: Building2,
  org_admin_invite: ShieldCheck,
  sandbox_invite: Box,
  sandbox_offer: Box,
  project_approval: FolderKanban,
};

function actionError(caught: unknown): string {
  if (caught instanceof ApiError) {
    return orgErrorText(caught);
  }
  if (caught instanceof Error && caught.message) {
    return orgErrorText(caught);
  }
  return translate('inbox.actionFailed');
}

function statusTone(status: string): 'ok' | 'warn' | 'muted' {
  if (status === 'approved' || status === 'accepted' || status === 'enrolled') return 'ok';
  if (status === 'pending' || status === 'accepted_waiting_confirm' || status === 'accepted_waiting_approval') return 'warn';
  return 'muted';
}

function statusLabel(status: string): string {
  const key = `inbox.status.${status}` as TranslationKey;
  const translated = translate(key);
  return translated === key ? status : translated;
}

function kindLabel(kind: SiteInboxItemKind): string {
  return translate(`inbox.kind.${kind}` as TranslationKey);
}

/** What the access lets the person do, in the reader's language (the relay's
    `accessSummary` is a fixed English token list). */
function accessText(item: SiteInboxItemDto): string | null {
  const source = (item.payload.row && typeof item.payload.row === 'object'
    ? item.payload.row
    : item.payload) as Record<string, unknown>;
  const parts: string[] = [];
  if (item.kind === 'org_invite' || item.kind === 'org_invite_approve') {
    return translate(item.payload.role === 'admin' ? 'orgs.roleAdmin' : 'orgs.roleMember');
  }
  if (item.kind === 'org_admin_invite' || item.kind === 'org_genesis') return translate('orgs.roleAdmin');
  if (item.kind === 'project_approval') {
    parts.push(translate(item.payload.role === 'contributor' ? 'orgs.contributor' : 'orgs.viewer'));
  }
  if (source.threadAccess === 'control' || source.threadAccess === 'read') {
    parts.push(translate(source.threadAccess === 'control' ? 'inbox.accessControl' : 'inbox.accessRead'));
  }
  if (source.workspaceAccess === 'write') parts.push(translate('sharing.filesWrite'));
  else if (source.workspaceAccess === 'read') parts.push(translate('sharing.filesRead'));
  if (source.canCreateThreads === true) parts.push(translate('sharing.newThreadsShort'));
  return parts.length ? parts.join(' · ') : null;
}

/** The card's headline, built from the item's kind and fields so it follows
    the reader's language; the relay's English `title` is only a fallback. */
function itemTitle(item: SiteInboxItemDto): string {
  const actor = item.actorUsername ?? translate('sharing.pendingSomeone');
  const resource = item.resourceLabel ?? '';
  const org = item.orgName ?? asString(item.payload.orgName) ?? '';
  switch (item.kind) {
    case 'share_invite':
    case 'grant_invite':
      return translate(item.status === 'accepted' ? 'inbox.shareStartedTitle' : 'inbox.shareInviteFrom', { actor, resource });
    case 'share_confirm':
      if (item.status === 'declined') return translate('inbox.shareDeclinedBy', { actor, resource });
      if (item.status === 'accepted') return translate('inbox.shareAcceptedBy', { actor, resource });
      if (item.status === 'approved') return translate('inbox.shareConfirmedFor', { actor });
      return translate('inbox.shareConfirmFor', { actor });
    case 'org_invite':
      if (item.payload.role === 'admin') {
        return item.actorUsername
          ? translate('inbox.orgInviteAdminFrom', { actor, org })
          : translate('inbox.orgInviteAdminNoActor', { org });
      }
      return item.actorUsername
        ? translate('inbox.orgInviteFrom', { actor, org })
        : translate('inbox.orgInviteNoActor', { org });
    case 'org_invite_approve':
      return translate(item.payload.role === 'admin' ? 'inbox.orgInviteApproveAdminFor' : 'inbox.orgInviteApproveFor', { actor, org });
    case 'org_genesis':
      return translate('inbox.orgGenesisTitle', { org });
    case 'org_admin_invite':
      if (item.payload.direction === 'outgoing') return translate('inbox.orgAdminInviteAnswered', { actor, org });
      return item.actorUsername
        ? translate('inbox.orgAdminInviteFrom', { actor, org })
        : translate('inbox.orgAdminInviteNoActor', { org });
    case 'sandbox_invite':
      return translate('inbox.sandboxInviteTitle', { name: resource });
    case 'sandbox_offer':
      if (item.payload.direction === 'outgoing') {
        return translate(item.status === 'accepted' ? 'inbox.sandboxOfferAcceptedBy' : 'inbox.sandboxOfferDeclinedBy', { actor, name: resource });
      }
      return translate(item.actionable ? 'inbox.sandboxOfferTitle' : 'inbox.sandboxOfferFrom', { actor, name: resource });
    case 'project_approval':
      // The member's side of an approval the device owner declined.
      if (item.payload.direction === 'incoming') {
        return translate('inbox.projectApprovalDeclined', {
          actor,
          project: asString(item.payload.projectName) ?? resource,
          device: item.deviceName ?? asString(item.payload.deviceName) ?? '',
        });
      }
      return translate('inbox.projectApprovalTitle', { actor, project: asString(item.payload.projectName) ?? resource });
    default:
      return item.title;
  }
}

function asString(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

function asBool(value: unknown): boolean {
  return value === true;
}

function asNumber(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

export interface SiteInboxPanelProps {
  open: boolean;
  anchorRef?: RefObject<HTMLElement | null>;
  align?: 'start' | 'end';
  onClose: (restoreFocus?: boolean) => void;
}

export function SiteInboxPanel({
  open,
  anchorRef,
  align = 'end',
  onClose,
}: SiteInboxPanelProps) {
  useI18n();
  const { data, loading, error, reload } = useSiteInbox(open);
  const panelRef = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const [tab, setTab] = useState<InboxTab>('actionable');
  const [phone, setPhone] = useState(() =>
    typeof window !== 'undefined' && window.matchMedia('(max-width: 639px)').matches,
  );
  const [position, setPosition] = useState({ left: 12, top: 48, maxWidth: 420, maxHeight: 620 });
  const [postAcceptHint, setPostAcceptHint] = useState<Record<string, { owner: string }>>({});
  const markedRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const media = window.matchMedia('(max-width: 639px)');
    const update = () => setPhone(media.matches);
    update();
    media.addEventListener('change', update);
    return () => media.removeEventListener('change', update);
  }, []);

  // Reload on open and choose the most helpful initial tab.
  const initializedOpenRef = useRef(false);
  useEffect(() => {
    if (!open) {
      initializedOpenRef.current = false;
      markedRef.current.clear();
      return;
    }
    reload();
  }, [open, reload]);

  useEffect(() => {
    if (!open || !data || initializedOpenRef.current) return;
    initializedOpenRef.current = true;
    if (data.actionableCount === 0 && data.unreadCount > 0) {
      setTab('history');
    } else {
      setTab('actionable');
    }
  }, [open, data]);

  // Mark ONLY non-actionable informational items as read once the user inspects them.
  // Actionable items strictly remain unread until accepted, declined, or resolved.
  useEffect(() => {
    if (!open || !data) return;
    if (tab !== 'history' && data.actionableCount > 0) return;
    const infoUnreadIds = data.items
      .filter((item) => !item.actionable && item.unread && !markedRef.current.has(item.id))
      .map((item) => item.id);
    if (!infoUnreadIds.length) return;
    for (const id of infoUnreadIds) markedRef.current.add(id);
    void markSiteInboxRead(infoUnreadIds)
      .then(() => {
        announceSiteInboxChanged();
      })
      .catch(() => {
        for (const id of infoUnreadIds) markedRef.current.delete(id);
      });
  }, [open, tab, data]);

  useModalFocus(panelRef, open, () => onClose(true));

  useLayoutEffect(() => {
    if (!open || phone) return;
    function place() {
      const panel = panelRef.current;
      const viewport = window.visualViewport;
      const view = {
        width: viewport?.width ?? window.innerWidth,
        height: viewport?.height ?? window.innerHeight,
        left: viewport?.offsetLeft ?? 0,
        top: viewport?.offsetTop ?? 0,
      };
      const anchor = anchorRef?.current?.getBoundingClientRect();
      if (!anchor || (anchor.width === 0 && anchor.height === 0)) {
        const width = Math.min(420, Math.max(280, view.width - 24));
        const maxHeight = Math.min(620, Math.max(240, view.height - 24));
        setPosition({
          left: Math.max(view.left + 12, view.left + view.width - width - 12),
          top: view.top + 48,
          maxWidth: width,
          maxHeight,
        });
        return;
      }
      const height = Math.min(620, panel ? Math.max(panel.scrollHeight, 320) : 520);
      const next = popoverPosition(
        anchor,
        { width: Math.min(420, view.width - 24), height },
        view,
        12,
        8,
        align,
      );
      // `popoverPosition` answers the whole viewport as room; keep the panel's
      // own cap and stop above the bottom margin from where it opens.
      setPosition({
        ...next,
        maxWidth: Math.min(420, next.maxWidth),
        maxHeight: Math.max(240, Math.min(620, view.top + view.height - 12 - next.top)),
      });
    }
    const handleScroll = (event: Event) => {
      if (!panelRef.current?.contains(event.target as Node)) place();
    };
    place();
    window.addEventListener('resize', place);
    window.addEventListener('scroll', handleScroll, true);
    window.visualViewport?.addEventListener('resize', place);
    window.visualViewport?.addEventListener('scroll', place);
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(place);
    if (panelRef.current) observer?.observe(panelRef.current);
    return () => {
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', handleScroll, true);
      window.visualViewport?.removeEventListener('resize', place);
      window.visualViewport?.removeEventListener('scroll', place);
      observer?.disconnect();
    };
  }, [open, phone, anchorRef, align]);

  // Outside click closes popover without closing on blur or on child confirm/error portals.
  useEffect(() => {
    if (!open) return;
    function handlePointerDown(event: PointerEvent) {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (panelRef.current?.contains(target)) return;
      if (anchorRef?.current?.contains(target)) return;
      if (
        target instanceof Element &&
        target.closest('.error-mark-bubble, [role="alertdialog"], [data-confirm-dialog], .confirm-dialog')
      ) {
        return;
      }
      onClose(false);
    }
    document.addEventListener('pointerdown', handlePointerDown);
    return () => document.removeEventListener('pointerdown', handlePointerDown);
  }, [open, anchorRef, onClose]);

  const items = data?.items ?? [];
  const actionableItems = useMemo(() => items.filter((item) => item.actionable), [items]);
  const historyItems = useMemo(() => items.filter((item) => !item.actionable), [items]);
  const unreadHistoryCount = useMemo(
    () => historyItems.filter((item) => item.unread).length,
    [historyItems],
  );

  if (!open) return null;

  const visibleItems = tab === 'actionable' ? actionableItems : historyItems;

  return createPortal(
    <>
      {phone ? (
        <div
          className="site-inbox-scrim"
          aria-hidden="true"
          onClick={() => onClose(false)}
        />
      ) : null}
      <div
        ref={panelRef}
        role="dialog"
        aria-modal={phone ? 'true' : undefined}
        aria-labelledby={titleId}
        className={`site-inbox-panel ${phone ? 'is-sheet' : ''}`.trim()}
        style={
          phone
            ? undefined
            : {
                left: position.left,
                top: position.top,
                maxWidth: position.maxWidth,
                maxHeight: position.maxHeight,
              }
        }
        data-testid="site-inbox-panel"
      >
        {phone ? <div className="site-inbox-grabber" aria-hidden="true" /> : null}
        <header className="site-inbox-header">
          <Mail size={16} aria-hidden="true" />
          <h2 id={titleId} className="site-inbox-title">
            {translate('inbox.title')}
          </h2>
          <div className="site-inbox-header-actions">
            {error ? <ErrorMark message={error} onRetry={reload} /> : null}
            <button
              type="button"
              className="site-inbox-icon-btn"
              disabled={loading}
              aria-label={translate('inbox.refresh')}
              title={translate('inbox.refresh')}
              onClick={reload}
            >
              <RefreshCw size={15} aria-hidden="true" />
            </button>
            <button
              type="button"
              className="site-inbox-icon-btn"
              aria-label={translate('inbox.close')}
              title={translate('inbox.close')}
              onClick={() => onClose(true)}
            >
              <X size={16} aria-hidden="true" />
            </button>
          </div>
        </header>

        <div className="site-inbox-tabs" role="tablist" aria-label={translate('inbox.title')}>
          <button
            type="button"
            role="tab"
            id={`${titleId}-tab-actionable`}
            aria-selected={tab === 'actionable'}
            aria-controls={`${titleId}-panel`}
            tabIndex={tab === 'actionable' ? 0 : -1}
            className="site-inbox-tab"
            onClick={() => setTab('actionable')}
            onKeyDown={(event) => {
              if (event.key === 'ArrowRight' || event.key === 'End') {
                event.preventDefault();
                setTab('history');
                document.getElementById(`${titleId}-tab-history`)?.focus();
              }
            }}
          >
            <span>{translate('inbox.tabActionable')}</span>
            <span className={`site-inbox-tab-count ${actionableItems.length > 0 ? 'is-accent' : ''}`.trim()}>
              {actionableItems.length}
            </span>
          </button>
          <button
            type="button"
            role="tab"
            id={`${titleId}-tab-history`}
            aria-selected={tab === 'history'}
            aria-controls={`${titleId}-panel`}
            tabIndex={tab === 'history' ? 0 : -1}
            className="site-inbox-tab"
            onClick={() => setTab('history')}
            onKeyDown={(event) => {
              if (event.key === 'ArrowLeft' || event.key === 'Home') {
                event.preventDefault();
                setTab('actionable');
                document.getElementById(`${titleId}-tab-actionable`)?.focus();
              }
            }}
          >
            <span>{translate('inbox.tabHistory')}</span>
            <span className={`site-inbox-tab-count ${unreadHistoryCount > 0 ? 'is-accent' : ''}`.trim()}>
              {historyItems.length}
            </span>
          </button>
        </div>

        <div
          id={`${titleId}-panel`}
          role="tabpanel"
          aria-labelledby={`${titleId}-tab-${tab}`}
          className="site-inbox-body"
        >
          {Object.entries(postAcceptHint).map(([id, hint]) => (
            <div key={id} className="site-inbox-banner" role="status">
              <span>{translate('inbox.shareAcceptedWaitOwner', { owner: hint.owner })}</span>
              <AccountSafetyCode />
            </div>
          ))}
          {visibleItems.length === 0 ? (
            <div className="site-inbox-empty" data-testid="site-inbox-empty">
              <CheckCircle2 size={24} aria-hidden="true" />
              <p className="site-inbox-empty-title">
                {translate(tab === 'actionable' ? 'inbox.emptyActionableTitle' : 'inbox.emptyHistoryTitle')}
              </p>
              <p className="site-inbox-empty-body">
                {translate(tab === 'actionable' ? 'inbox.emptyActionableBody' : 'inbox.emptyHistoryBody')}
              </p>
            </div>
          ) : (
            visibleItems.map((item) => (
              <SiteInboxCard
                key={item.id}
                item={item}
                onClosePanel={() => onClose(false)}
                onShareAcceptedPending={(owner) =>
                  setPostAcceptHint((prev) => ({ ...prev, [item.id]: { owner } }))
                }
              />
            ))
          )}
        </div>
      </div>
    </>,
    document.body,
  );
}

function SiteInboxCard({
  item,
  onClosePanel,
  onShareAcceptedPending,
}: {
  item: SiteInboxItemDto;
  onClosePanel: () => void;
  onShareAcceptedPending: (owner: string) => void;
}) {
  const Icon = KIND_ICON[item.kind] ?? Mail;
  const access = accessText(item);
  const formattedTime = useMemo(() => {
    try {
      return formatDate(item.updatedAt || item.createdAt, { dateStyle: 'short', timeStyle: 'short' });
    } catch {
      return item.updatedAt || item.createdAt;
    }
  }, [item.updatedAt, item.createdAt]);

  return (
    <article
      className="site-inbox-card"
      data-kind={item.kind}
      data-status={item.status}
      data-unread={item.unread ? 'true' : 'false'}
      data-testid={`inbox-item-${item.id}`}
    >
      <div className="site-inbox-card-top">
        {item.unread ? <span className="site-inbox-dot" aria-hidden="true" /> : null}
        <span className="site-inbox-kind">
          <Icon size={13} aria-hidden="true" />
          {kindLabel(item.kind)}
        </span>
        {!item.actionable ? (
          <span className="site-inbox-pill" data-tone={statusTone(item.status)}>
            {statusLabel(item.status)}
          </span>
        ) : null}
        <time className="site-inbox-time" dateTime={item.updatedAt || item.createdAt}>
          {formattedTime}
        </time>
      </div>

      <p className="site-inbox-card-title">{itemTitle(item)}</p>
      {item.kind === 'sandbox_invite' && item.actorUsername ? (
        <p className="site-inbox-card-summary">
          {translate('inbox.sandboxInviteFrom', { actor: item.actorUsername, org: item.orgName ?? '' })}
        </p>
      ) : null}
      {item.kind === 'sandbox_offer' && item.actionable ? <SandboxOfferSummary item={item} /> : null}
      {/* Accepting an invitation to join as admin is the consent to become one (no second step). */}
      {item.kind === 'org_invite' && item.actionable && item.payload.role === 'admin' ? (
        <p className="site-inbox-card-summary" data-testid="inbox-admin-consent">{translate('orgs.adminInviteConsent')}</p>
      ) : null}

      <div className="site-inbox-meta">
        {item.orgName && item.kind !== 'sandbox_invite' ? <span className="site-inbox-pill">{item.orgName}</span> : null}
        {item.deviceName && item.kind !== 'sandbox_invite' && item.kind !== 'sandbox_offer' ? <span className="site-inbox-pill">{item.deviceName}</span> : null}
        {access ? <span className="site-inbox-pill">{access}</span> : null}
      </div>

      {item.actionable ? (
        <ActionableControls
          item={item}
          onShareAcceptedPending={onShareAcceptedPending}
        />
      ) : (
        <HistoryFooter item={item} onClosePanel={onClosePanel} />
      )}
    </article>
  );
}

function ActionableControls({
  item,
  onShareAcceptedPending,
}: {
  item: SiteInboxItemDto;
  onShareAcceptedPending: (owner: string) => void;
}) {
  switch (item.kind) {
    case 'share_invite':
    case 'grant_invite':
      return <ShareInviteControls item={item} onShareAcceptedPending={onShareAcceptedPending} />;
    case 'share_confirm':
      return <ShareConfirmControls item={item} />;
    case 'org_invite':
      return <OrgInviteControls item={item} />;
    case 'org_invite_approve':
      return <OrgInviteApproveControls item={item} />;
    case 'org_genesis':
      return <OrgGenesisControls item={item} />;
    case 'org_admin_invite':
      return <OrgAdminInviteControls item={item} />;
    case 'sandbox_invite':
      return <SandboxInviteControls item={item} />;
    case 'sandbox_offer':
      return <SandboxOfferControls item={item} />;
    case 'project_approval':
      return <ProjectApprovalControls item={item} />;
  }
}

function ShareInviteControls({
  item,
  onShareAcceptedPending,
}: {
  item: SiteInboxItemDto;
  onShareAcceptedPending: (owner: string) => void;
}) {
  const [busy, setBusy] = useState<'accept' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const isGrant = item.kind === 'grant_invite';
  const targetId = isGrant ? asString(item.payload.grantId) : asString(item.payload.shareId);
  const owner = item.actorUsername ?? asString(item.payload.ownerUsername) ?? translate('sharing.pendingSomeone');

  async function accept() {
    if (!targetId) return;
    setBusy('accept');
    setError(null);
    try {
      const result = isGrant ? await acceptRelayGrant(targetId) : await acceptRelayShare(targetId);
      if (result.pending) {
        onShareAcceptedPending(owner);
      }
      announceSharingChanged();
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  async function decline() {
    if (!targetId) return;
    setBusy('decline');
    setError(null);
    try {
      if (isGrant) await declineRelayGrant(targetId);
      else await declineRelayShare(targetId);
      announceSharingChanged();
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="site-inbox-actions">
      <button
        type="button"
        className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null || !targetId}
        onClick={() => void accept()}
      >
        {busy === 'accept' ? translate('inbox.accepting') : translate('inbox.accept')}
      </button>
      <button
        type="button"
        className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null || !targetId}
        onClick={() => void decline()}
      >
        {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
      </button>
      {error ? <ErrorMark message={error} /> : null}
    </div>
  );
}

function ShareConfirmControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [expectedCode, setExpectedCode] = useState('');
  const [account, setAccount] = useState<PublicAccount | null>(null);
  const [protectedDevice, setProtectedDevice] = useState(false);
  const [ready, setReady] = useState(false);

  const shareKind: ShareKind = item.payload.shareKind === 'grant' ? 'grant' : 'share';
  const shareId = asString(item.payload.shareId) ?? '';
  const row = item.payload.row as ShareRow | undefined;
  const recipientUserId = asString(item.payload.recipientUserId) ?? row?.targetUserId ?? '';
  const recipientUsername = asString(item.payload.recipientUsername) ?? item.actorUsername ?? '';
  const payloadKeyId = asString(item.payload.recipientAccountKeyId);
  const payloadPublicKey = asString(item.payload.recipientAccountPublicKey);
  const deviceId = item.deviceId ?? row?.deviceId ?? '';
  const deviceName = item.deviceName ?? row?.deviceName ?? deviceId;
  const offline = row?.deviceConnected === false;

  useEffect(() => {
    let active = true;
    setReady(false);
    void (async () => {
      const prot = deviceId ? await isProtectedSharingDevice(deviceId).catch(() => false) : false;
      let acc: PublicAccount | null =
        payloadKeyId && payloadPublicKey
          ? { accountKeyId: payloadKeyId, accountPublicKey: payloadPublicKey }
          : null;
      if (!acc && shareId) {
        acc = await recipientAccount(shareKind, shareId).catch(() => null);
      }
      const code = acc ? await safetyCode(acc.accountKeyId).catch(() => '') : '';
      if (!active) return;
      setProtectedDevice(prot);
      setAccount(acc);
      setExpectedCode(code);
      setReady(true);
    })();
    return () => {
      active = false;
    };
  }, [deviceId, payloadKeyId, payloadPublicKey, shareId, shareKind]);

  const unavailable = protectedDevice && offline
    ? translate('inbox.shareConfirmOffline', { device: deviceName })
    : undefined;

  async function approve(confirmedCode: string) {
    if (!shareId || !row) return;
    setBusy(true);
    setError(null);
    try {
      if (account) {
        await confirmRecipient(account, recipientUserId);
        if (protectedDevice) {
          await syncDeviceGrant(shareKind, row, account);
        }
        await approveRelayShare(shareKind, shareId, confirmedCode);
      } else {
        await approveRelayShare(shareKind, shareId, null);
      }
      announceSharingChanged();
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(false);
    }
  }

  async function stopSharing() {
    if (!shareId) return;
    const confirmed = await confirmAsync({
      title: translate('sharing.stopSharing'),
      description: translate('sharing.stopSharingConfirm', { name: recipientUsername, device: deviceName }),
      confirmLabel: translate('sharing.stopSharing'),
      tone: 'danger',
    });
    if (!confirmed) return;
    setBusy(true);
    setError(null);
    try {
      if (shareKind === 'grant') await revokeRelayGrant(shareId);
      else await revokeRelayShare(shareId);
      announceSharingChanged();
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(false);
    }
  }

  if (ready && !account) {
    return (
      <div className="site-inbox-actions">
        <p className="site-inbox-card-summary">
          {translate('sharing.statePendingNoAccount', { name: recipientUsername })}
        </p>
        {!protectedDevice ? (
          <button
            type="button"
            className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
            disabled={busy}
            onClick={() => void approve('')}
          >
            {translate('sharing.approveWithoutCode')}
          </button>
        ) : null}
        <button
          type="button"
          className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy}
          onClick={() => void stopSharing()}
        >
          {translate('sharing.stopSharing')}
        </button>
        {error ? <ErrorMark message={error} /> : null}
      </div>
    );
  }

  return (
    <SafetyCodeEntry
      name={recipientUsername}
      expected={expectedCode}
      busy={busy || !ready}
      unavailable={unavailable}
      error={error ?? undefined}
      onApprove={(code) => void approve(code)}
      onStopSharing={() => void stopSharing()}
    />
  );
}

function OrgInviteControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState<'accept' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const invitation = useMemo<MyInvitation | null>(() => {
    const p = item.payload;
    const id = asString(p.id);
    const orgId = asString(p.orgId) ?? item.orgId ?? null;
    const orgName = asString(p.orgName) ?? item.orgName ?? '';
    const rosterPin = p.rosterPin as MyInvitation['rosterPin'] | undefined;
    if (!id || !orgId || !rosterPin) return null;
    return {
      id,
      orgId,
      orgName,
      role: p.role === 'admin' ? 'admin' : 'member',
      status: p.status === 'accepted' ? 'accepted' : 'sent',
      invitedByUsername: asString(p.invitedByUsername) ?? item.actorUsername,
      expiresAt: asString(p.expiresAt) ?? '',
      requireSafetyCode: asBool(p.requireSafetyCode),
      admins: Array.isArray(p.admins) ? (p.admins as InvitationAdmin[]) : [],
      rosterPin,
    };
  }, [item]);

  const initialAdmin = useMemo(() => {
    if (!invitation?.admins.length) return null;
    return (
      invitation.admins.find((a) => a.username && a.username === invitation.invitedByUsername) ??
      invitation.admins[0]!
    );
  }, [invitation]);

  const [selectedAdminKey, setSelectedAdminKey] = useState<string>(initialAdmin?.accountKeyId ?? '');
  const [expectedCode, setExpectedCode] = useState('');

  useEffect(() => {
    if (initialAdmin?.accountKeyId && !selectedAdminKey) {
      setSelectedAdminKey(initialAdmin.accountKeyId);
    }
  }, [initialAdmin, selectedAdminKey]);

  const selectedAdmin = useMemo(
    () => invitation?.admins.find((a) => a.accountKeyId === selectedAdminKey) ?? initialAdmin,
    [invitation, selectedAdminKey, initialAdmin],
  );

  useEffect(() => {
    let active = true;
    if (!selectedAdmin) {
      setExpectedCode('');
      return;
    }
    void safetyCode(selectedAdmin.accountKeyId)
      .then((code) => {
        if (active) setExpectedCode(code);
      })
      .catch(() => {
        if (active) setExpectedCode('');
      });
    return () => {
      active = false;
    };
  }, [selectedAdmin]);

  if (!invitation) return null;

  async function accept(confirmedCode?: string) {
    if (!invitation) return;
    setBusy('accept');
    setError(null);
    try {
      if (invitation.requireSafetyCode) {
        if (!selectedAdmin || !confirmedCode) return;
        await acceptInvitation(invitation, selectedAdmin.accountKeyId, confirmedCode);
      } else {
        await acceptInvitation(invitation);
      }
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  async function decline() {
    if (!invitation) return;
    setBusy('decline');
    setError(null);
    try {
      await declineInvitation(invitation);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  if (invitation.requireSafetyCode && selectedAdmin) {
    const adminName = selectedAdmin.username ?? selectedAdmin.label;
    return (
      <>
        {invitation.admins.length > 1 ? (
          <div className="site-inbox-admin-picks" role="group" aria-label={translate('orgs.checkWhichAdmin')}>
            {invitation.admins.map((admin) => (
              <button
                key={admin.accountKeyId}
                type="button"
                className="site-inbox-admin-pick"
                aria-pressed={admin.accountKeyId === selectedAdmin.accountKeyId}
                onClick={() => setSelectedAdminKey(admin.accountKeyId)}
              >
                {admin.username ?? admin.label}
              </button>
            ))}
          </div>
        ) : null}
        <SafetyCodeEntry
          name={adminName}
          expected={expectedCode}
          busy={busy !== null}
          error={error ?? undefined}
          mismatchText={translate('orgs.adminCodeMismatch', { name: adminName })}
          onApprove={(code) => void accept(code)}
          onStopSharing={() => void decline()}
          stopLabel={translate('inbox.decline')}
        />
        <div className="site-inbox-actions">
          <button
            type="button"
            className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
            disabled={busy !== null}
            onClick={() => void decline()}
          >
            {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
          </button>
        </div>
      </>
    );
  }

  return (
    <div className="site-inbox-actions">
      <button
        type="button"
        className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null}
        onClick={() => void accept()}
      >
        {busy === 'accept' ? translate('inbox.accepting') : translate('inbox.accept')}
      </button>
      <button
        type="button"
        className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null}
        onClick={() => void decline()}
      >
        {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
      </button>
      {error ? <ErrorMark message={error} /> : null}
    </div>
  );
}

function OrgInviteApproveControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState<'approve' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [expectedCode, setExpectedCode] = useState('');

  const orgId = asString(item.payload.orgId) ?? item.orgId ?? '';
  const invitationId = asString(item.payload.invitationId) ?? '';
  const invitedUserId = asString(item.payload.invitedUserId) ?? '';
  const invitedUsername = asString(item.payload.invitedUsername) ?? item.actorUsername ?? '';
  const role = item.payload.role === 'admin' ? 'admin' : 'member';
  const requireSafetyCode = asBool(item.payload.requireSafetyCode);
  const accountKeyId = asString(item.payload.accountKeyId);
  const accountPublicKey = asString(item.payload.accountPublicKey);

  useEffect(() => {
    let active = true;
    if (!accountKeyId) {
      setExpectedCode('');
      return;
    }
    void safetyCode(accountKeyId)
      .then((code) => {
        if (active) setExpectedCode(code);
      })
      .catch(() => {
        if (active) setExpectedCode('');
      });
    return () => {
      active = false;
    };
  }, [accountKeyId]);

  async function approve(code: string | null) {
    if (!orgId || !invitationId || !invitedUserId || !accountKeyId || !accountPublicKey) return;
    setBusy('approve');
    setError(null);
    try {
      await approveInvitation(
        orgId,
        invitationId,
        { userId: invitedUserId, accountKeyId, accountPublicKey, label: invitedUsername || invitedUserId },
        code,
        role,
      );
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  async function cancel() {
    if (!orgId || !invitationId) return;
    setBusy('decline');
    setError(null);
    try {
      await orgApi.cancelInvitation(orgId, invitationId);
      announceOrgsChanged();
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  if (requireSafetyCode && accountKeyId && accountPublicKey) {
    return (
      <>
        <SafetyCodeEntry
          name={invitedUsername}
          expected={expectedCode}
          busy={busy !== null}
          error={error ?? undefined}
          onApprove={(code) => void approve(code)}
          onStopSharing={() => void cancel()}
          stopLabel={translate('inbox.decline')}
        />
        <div className="site-inbox-actions">
          <button
            type="button"
            className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
            disabled={busy !== null}
            onClick={() => void cancel()}
          >
            {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
          </button>
        </div>
      </>
    );
  }

  return (
    <div className="site-inbox-actions">
      <button
        type="button"
        className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null || !accountKeyId || !accountPublicKey}
        onClick={() => void approve(null)}
      >
        {busy === 'approve' ? translate('inbox.approving') : translate('inbox.approve')}
      </button>
      <button
        type="button"
        className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null}
        onClick={() => void cancel()}
      >
        {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
      </button>
      {error ? <ErrorMark message={error} /> : null}
    </div>
  );
}

function OrgGenesisControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState<'accept' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const org = item.payload.org as OrgSummary | undefined;
  const orgId = org?.id ?? item.orgId ?? '';

  async function accept() {
    if (!org) return;
    setBusy('accept');
    setError(null);
    try {
      const session = await fetchRelaySession();
      const username = session.user?.username ?? '';
      await signGenesis(org, username);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  async function decline() {
    if (!orgId) return;
    setBusy('decline');
    setError(null);
    try {
      await declineGenesis(orgId);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  return (
    <>
      <p className="site-inbox-card-summary">{translate('inbox.orgGenesisBody')}</p>
      <div className="site-inbox-actions">
        <button
          type="button"
          className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !org}
          onClick={() => void accept()}
        >
          {busy === 'accept' ? translate('inbox.signingGenesis') : translate('inbox.signGenesis')}
        </button>
        <button
          type="button"
          className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !orgId}
          onClick={() => void decline()}
        >
          {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
        </button>
        {error ? <ErrorMark message={error} /> : null}
      </div>
    </>
  );
}

function OrgAdminInviteControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState<'accept' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const orgId = asString(item.payload.orgId) ?? item.orgId ?? '';
  const invitationId = asString(item.payload.invitationId) ?? '';
  const revision = asNumber(item.payload.rosterRevision);

  async function accept() {
    if (!orgId || !invitationId) return;
    setBusy('accept');
    setError(null);
    try {
      await acceptAdminInvitation(orgId, invitationId);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  async function decline() {
    if (!orgId || !invitationId) return;
    setBusy('decline');
    setError(null);
    try {
      await declineAdminInvitation(orgId, invitationId);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  return (
    <>
      {revision > 0 ? (
        <p className="site-inbox-card-summary">
          {translate('inbox.orgAdminInviteBody', { revision })}
        </p>
      ) : null}
      <div className="site-inbox-actions">
        <button
          type="button"
          className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !orgId || !invitationId}
          onClick={() => void accept()}
        >
          {busy === 'accept' ? translate('inbox.accepting') : translate('inbox.accept')}
        </button>
        <button
          type="button"
          className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !orgId || !invitationId}
          onClick={() => void decline()}
        >
          {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
        </button>
        {error ? <ErrorMark message={error} /> : null}
      </div>
    </>
  );
}

function SandboxInviteControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState<'accept' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const orgId = asString(item.payload.orgId) ?? item.orgId ?? '';
  const orgName = asString(item.payload.orgName) ?? item.orgName ?? '';
  const sandboxId = asString(item.payload.sandboxId) ?? '';
  const sandboxName = asString(item.payload.name) ?? item.resourceLabel ?? '';
  const online = item.payload.online !== false;
  const provisionerOnline = item.payload.provisionerOnline !== false;

  async function finishSetup() {
    if (!orgId || !sandboxId) return;
    setBusy('accept');
    setError(null);
    try {
      const list = await sandboxApi.list(orgId);
      const view = list.sandboxes.find((s) => s.id === sandboxId);
      if (!view) throw new Error(translate('inbox.actionFailed'));
      await finishSandboxSetup(view, list.provisioner);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  async function decline() {
    if (!orgId || !sandboxId) return;
    const confirmed = await confirmAsync({
      title: translate('inbox.sandboxDeclineTitle', { name: sandboxName }),
      description: translate('inbox.sandboxDeclineBody', { org: orgName }),
      confirmLabel: translate('inbox.decline'),
      tone: 'danger',
    });
    if (!confirmed) return;
    setBusy('decline');
    setError(null);
    try {
      const list = await sandboxApi.list(orgId);
      const view = list.sandboxes.find((s) => s.id === sandboxId);
      if (!view) throw new Error(translate('inbox.actionFailed'));
      await revokeSandbox(view, list.provisioner);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  return (
    <>
      {!provisionerOnline ? (
        <p className="site-inbox-card-summary">{translate('inbox.sandboxProvisionerOffline')}</p>
      ) : !online ? (
        <p className="site-inbox-card-summary">{translate('inbox.sandboxDeviceOffline')}</p>
      ) : null}
      <div className="site-inbox-actions">
        <button
          type="button"
          className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !orgId || !sandboxId}
          onClick={() => void finishSetup()}
        >
          {busy === 'accept' ? translate('inbox.finishingSetup') : translate('inbox.finishSetup')}
        </button>
        <button
          type="button"
          className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !orgId || !sandboxId}
          onClick={() => void decline()}
        >
          {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
        </button>
        {error ? <ErrorMark message={error} /> : null}
      </div>
    </>
  );
}

const GIB = 2 ** 30;

/** Whose computer runs the offered sandbox, its size, and what of the owner's it can read. */
function SandboxOfferSummary({ item }: { item: SiteInboxItemDto }) {
  const actor = item.actorUsername ?? asString(item.payload.creatorUsername) ?? '';
  const size = translate('inbox.sandboxOfferSize', {
    cpu: formatNumber(asNumber(item.payload.cpu)),
    memory: formatNumber(Math.round((asNumber(item.payload.memoryBytes) / GIB) * 10) / 10),
  });
  return (
    <>
      <p className="site-inbox-card-summary" data-testid="inbox-sandbox-offer-host">
        {translate('inbox.sandboxOfferBody', { actor, host: asString(item.payload.hostDeviceName) ?? item.deviceName ?? '', size })}
      </p>
      {asBool(item.payload.hostMounts) ? (
        <p className="site-inbox-card-summary">{translate('inbox.sandboxOfferMounts', { actor })}</p>
      ) : null}
    </>
  );
}

/**
 * Accept: this browser makes a device of my account and its enrolment (as Add
 * device does) and sends them to the owner's computer, verified as theirs,
 * over the encrypted device channel. Decline tells the owner.
 */
function SandboxOfferControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState<'accept' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const reverification = useReverification();
  const offerId = asString(item.payload.offerId) ?? '';
  const name = asString(item.payload.name) ?? item.resourceLabel ?? '';
  const actor = item.actorUsername ?? asString(item.payload.creatorUsername) ?? '';
  const hostOnline = item.payload.hostOnline !== false;
  const ready = !!offerId && !!asString(item.payload.sandboxId) && !!asString(item.payload.hostDeviceId) && !!asString(item.payload.creatorAccountKeyId);

  async function accept() {
    if (!ready) return;
    setBusy('accept');
    setError(null);
    try {
      await acceptOffer({
        offerId,
        name,
        sandboxId: asString(item.payload.sandboxId) ?? '',
        hostDeviceId: asString(item.payload.hostDeviceId) ?? '',
        creatorAccountKeyId: asString(item.payload.creatorAccountKeyId) ?? '',
      }, reverification.run);
      announceSiteInboxChanged();
    } catch (caught) {
      if (!(caught instanceof DOMException && caught.name === 'AbortError')) setError(sandboxFriendErrorText(caught, actionError(caught)));
    } finally {
      setBusy(null);
    }
  }

  async function decline() {
    const confirmed = await confirmAsync({
      title: translate('inbox.sandboxOfferDeclineTitle', { name }),
      description: translate('inbox.sandboxOfferDeclineBody', { actor }),
      confirmLabel: translate('inbox.decline'),
      tone: 'danger',
    });
    if (!confirmed) return;
    setBusy('decline');
    setError(null);
    try {
      await offerApi.decline(offerId);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(sandboxFriendErrorText(caught, actionError(caught)));
    } finally {
      setBusy(null);
    }
  }

  return (
    <>
      {!hostOnline ? <p className="site-inbox-card-summary">{translate('inbox.sandboxOfferHostOffline', { actor })}</p> : null}
      <div className="site-inbox-actions">
        <button
          type="button"
          className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !ready || !hostOnline}
          onClick={() => void accept()}
        >
          {busy === 'accept' ? translate('inbox.accepting') : translate('inbox.accept')}
        </button>
        <button
          type="button"
          className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
          disabled={busy !== null || !offerId}
          onClick={() => void decline()}
        >
          {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
        </button>
        {error ? <ErrorMark message={error} /> : null}
      </div>
      {reverification.window}
    </>
  );
}

function ProjectApprovalControls({ item }: { item: SiteInboxItemDto }) {
  const [busy, setBusy] = useState<'approve' | 'decline' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const attachmentId = asString(item.payload.attachmentId) ?? '';
  const deviceId = asString(item.payload.deviceId) ?? item.deviceId ?? '';
  const deviceName = asString(item.payload.deviceName) ?? item.deviceName ?? deviceId;
  const projectName = asString(item.payload.projectName) ?? item.resourceLabel ?? '';
  const memberUsername = asString(item.payload.memberUsername) ?? item.actorUsername ?? '';
  const certificateHash = asString(item.payload.certificateHash) ?? '';

  async function approve() {
    if (!attachmentId || !deviceId || !certificateHash) return;
    setBusy('approve');
    setError(null);
    try {
      const { attachments } = await projectApi.deviceAttachments(deviceId);
      const stored = attachments.find((a) => a.id === attachmentId);
      const member = stored?.members?.find((m) => m.certificateHash === certificateHash);
      if (!stored || !member) throw new Error(translate('inbox.actionFailed'));
      await approveMembers(stored, [member]);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  async function decline() {
    if (!attachmentId || !certificateHash) return;
    const confirmed = await confirmAsync({
      title: translate('inbox.projectDeclineConfirmTitle', { actor: memberUsername }),
      description: translate('inbox.projectDeclineConfirmBody', {
        actor: memberUsername,
        project: projectName,
        device: deviceName,
      }),
      confirmLabel: translate('inbox.decline'),
      tone: 'danger',
    });
    if (!confirmed) return;
    setBusy('decline');
    setError(null);
    try {
      await declineProjectApproval(attachmentId, certificateHash);
      announceSiteInboxChanged();
    } catch (caught) {
      setError(actionError(caught));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="site-inbox-actions">
      <button
        type="button"
        className="relay-button-primary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null || !attachmentId || !certificateHash}
        onClick={() => void approve()}
      >
        {busy === 'approve' ? translate('inbox.approving') : translate('inbox.approve')}
      </button>
      <button
        type="button"
        className="relay-button-secondary min-h-9 px-3 py-1.5 text-xs"
        disabled={busy !== null || !attachmentId || !certificateHash}
        onClick={() => void decline()}
      >
        {busy === 'decline' ? translate('inbox.declining') : translate('inbox.decline')}
      </button>
      {error ? <ErrorMark message={error} /> : null}
    </div>
  );
}

function HistoryFooter({
  item,
  onClosePanel,
}: {
  item: SiteInboxItemDto;
  onClosePanel: () => void;
}) {
  if (item.status === 'accepted_waiting_confirm') {
    return (
      <div className="site-inbox-banner">
        <span>{translate('inbox.waitingOwnerCheck')}</span>
        <AccountSafetyCode />
      </div>
    );
  }
  if (item.status === 'accepted_waiting_approval') {
    return (
      <div className="site-inbox-banner">
        <span>{translate('inbox.waitingAdminApproval')}</span>
        <AccountSafetyCode hint={translate('orgs.yourCodeForAdmins')} />
      </div>
    );
  }
  if ((item.kind === 'org_invite' || item.kind === 'org_admin_invite' || item.kind === 'org_genesis') && item.orgId && (item.status === 'approved' || item.status === 'accepted')) {
    return (
      <div className="site-inbox-actions">
        <Link
          className="site-inbox-link"
          to={`/desktop/orgs/${encodeURIComponent(item.orgId)}`}
          onClick={onClosePanel}
        >
          {translate('inbox.openOrg')}
        </Link>
      </div>
    );
  }
  if (item.kind === 'sandbox_invite' && item.deviceId && (item.status === 'accepted' || item.status === 'enrolled')) {
    return (
      <div className="site-inbox-actions">
        <Link
          className="site-inbox-link"
          to={`/desktop/devices/${encodeURIComponent(item.deviceId)}?tab=sandbox`}
          onClick={onClosePanel}
        >
          {translate('inbox.openSandbox')}
        </Link>
      </div>
    );
  }
  // The friend's new device, once accepted.
  if (item.kind === 'sandbox_offer' && item.payload.direction === 'incoming' && item.status === 'accepted' && asString(item.payload.deviceId)) {
    return (
      <div className="site-inbox-actions">
        <Link
          className="site-inbox-link"
          to={`/desktop/devices/${encodeURIComponent(asString(item.payload.deviceId) ?? '')}`}
          onClick={onClosePanel}
        >
          {translate('inbox.openDevice')}
        </Link>
      </div>
    );
  }
  if ((item.kind === 'share_invite' || item.kind === 'grant_invite') && item.status === 'accepted') {
    return (
      <div className="site-inbox-actions">
        <Link
          className="site-inbox-link"
          to="/desktop/devices?tab=shared"
          onClick={onClosePanel}
        >
          {translate('inbox.openDevices')}
        </Link>
      </div>
    );
  }
  return null;
}
