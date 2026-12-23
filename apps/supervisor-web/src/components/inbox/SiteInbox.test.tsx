import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MemoryRouter } from 'react-router-dom';
import type { SiteInboxItemDto, SiteInboxResponseDto } from '@pockymoe/shared';
import { SiteInboxTrigger } from './SiteInboxTrigger';
import { resetInboxNotice, SiteInboxNotice } from './SiteInboxNotice';
import { announceSiteInboxChanged, resetSiteInboxStore } from './useSiteInbox';

const mocks = vi.hoisted(() => ({
  inbox: { unreadCount: 0, actionableCount: 0, items: [] as SiteInboxItemDto[] } as SiteInboxResponseDto,
  fetchSiteInbox: vi.fn<() => Promise<SiteInboxResponseDto>>(),
  markSiteInboxRead: vi.fn<(ids?: string[]) => Promise<{ ok: true; marked: number }>>(async () => ({ ok: true as const, marked: 1 })),
  acceptRelayShare: vi.fn<(id: string) => Promise<unknown>>(async () => ({ id: 's1', acceptanceState: 'accepted' as const })),
  declineRelayShare: vi.fn<(id: string) => Promise<unknown>>(async () => ({ id: 's1', acceptanceState: 'declined' as const })),
  acceptRelayGrant: vi.fn<(id: string) => Promise<unknown>>(async () => ({ id: 'g1', acceptanceState: 'accepted' as const })),
  declineRelayGrant: vi.fn<(id: string) => Promise<unknown>>(async () => ({ id: 'g1', acceptanceState: 'declined' as const })),
  declineProjectApproval: vi.fn<(a: string, h: string) => Promise<unknown>>(async () => ({ ok: true as const, status: 'declined' as const })),
  fetchRelaySession: vi.fn<() => Promise<unknown>>(async () => ({ authenticated: true, user: { id: 'u1', username: 'alice' } })),
  confirmAsync: vi.fn<(opts: unknown) => Promise<boolean>>(async () => true),
  acceptAdminInvitation: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ id: 'ai1', status: 'accepted' })),
  declineAdminInvitation: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ id: 'ai1', status: 'declined' })),
  signGenesis: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ id: 'org1' })),
  declineGenesis: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ ok: true, status: 'declined' })),
  acceptInvitation: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ revision: 1, rosterHash: 'h1' })),
  declineInvitation: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ status: 'declined' })),
  approveInvitation: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ userId: 'u2', invitedRole: 'member', accountKeyId: 'k2' })),
  cancelInvitation: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ ok: true })),
  finishSandboxSetup: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => true),
  revokeSandbox: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ admin: false, sentToProvisioner: true })),
  sandboxList: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({
    provisioner: { deviceId: 'prov-1', delegation: {} },
    sandboxes: [{ id: 'sbx-1', orgId: 'org1', deviceId: 'sbx-dev', name: 'Build Box', online: true }],
  })),
  deviceAttachments: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({
    attachments: [{
      id: 'att-1',
      orgId: 'org1',
      projectId: 'proj-1',
      deviceId: 'dev-1',
      members: [{ userId: 'u2', username: 'bob', role: 'contributor', certificateHash: 'ch-1', approved: false }],
    }],
  })),
  approveMembers: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => []),
  acceptOffer: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => 'dev-new'),
  declineOffer: vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => ({ offer: { status: 'declined' } })),
}));

vi.mock('../../lib/sandboxFriend', () => ({
  acceptOffer: (...args: unknown[]) => mocks.acceptOffer(...args),
  offerApi: { decline: (...args: unknown[]) => mocks.declineOffer(...args) },
  sandboxFriendErrorText: (_e: unknown, fallback?: string) => fallback ?? 'failed',
}));

vi.mock('../../lib/api', () => ({
  ApiError: class extends Error {
    statusCode: number;
    payload: { code: string; message: string };
    constructor(statusCode: number, message: string, code = 'error') {
      super(message);
      this.statusCode = statusCode;
      this.payload = { code, message };
    }
  },
  relayModeActive: () => true,
  fetchSiteInbox: () => mocks.fetchSiteInbox(),
  markSiteInboxRead: (ids?: string[]) => mocks.markSiteInboxRead(ids),
  acceptRelayShare: (id: string) => mocks.acceptRelayShare(id),
  declineRelayShare: (id: string) => mocks.declineRelayShare(id),
  acceptRelayGrant: (id: string) => mocks.acceptRelayGrant(id),
  declineRelayGrant: (id: string) => mocks.declineRelayGrant(id),
  declineProjectApproval: (a: string, h: string) => mocks.declineProjectApproval(a, h),
  setSelectedRelayDeviceId: vi.fn(),
  setSelectedRelayThreadId: vi.fn(),
  fetchRelaySession: () => mocks.fetchRelaySession(),
}));

vi.mock('@pockymoe/thread-ui', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@pockymoe/thread-ui')>();
  return {
    ...actual,
    confirmAsync: (opts: unknown) => mocks.confirmAsync(opts),
  };
});

vi.mock('../../lib/orgActions', () => ({
  acceptAdminInvitation: (...args: unknown[]) => mocks.acceptAdminInvitation(...args),
  declineAdminInvitation: (...args: unknown[]) => mocks.declineAdminInvitation(...args),
  signGenesis: (...args: unknown[]) => mocks.signGenesis(...args),
  declineGenesis: (...args: unknown[]) => mocks.declineGenesis(...args),
  acceptInvitation: (...args: unknown[]) => mocks.acceptInvitation(...args),
  declineInvitation: (...args: unknown[]) => mocks.declineInvitation(...args),
  approveInvitation: (...args: unknown[]) => mocks.approveInvitation(...args),
}));

vi.mock('../../lib/orgApi', () => ({
  ORGS_CHANGED: 'pockymoe-orgs-changed',
  announceOrgsChanged: vi.fn(),
  orgErrorText: (e: unknown) => (e instanceof Error ? e.message : 'failed'),
  orgApi: {
    cancelInvitation: (...args: unknown[]) => mocks.cancelInvitation(...args),
  },
}));

vi.mock('../../lib/projectActions', () => ({
  approveMembers: (...args: unknown[]) => mocks.approveMembers(...args),
}));

vi.mock('../../lib/projectApi', () => ({
  PROJECTS_CHANGED: 'pockymoe-projects-changed',
  projectApi: {
    deviceAttachments: (...args: unknown[]) => mocks.deviceAttachments(...args),
  },
}));

vi.mock('../../lib/sandboxActions', () => ({
  finishSandboxSetup: (...args: unknown[]) => mocks.finishSandboxSetup(...args),
  revokeSandbox: (...args: unknown[]) => mocks.revokeSandbox(...args),
}));

vi.mock('../../lib/sandboxApi', () => ({
  SANDBOXES_CHANGED: 'pockymoe-sandboxes-changed',
  sandboxApi: {
    list: (...args: unknown[]) => mocks.sandboxList(...args),
  },
}));

function item(partial: Partial<SiteInboxItemDto> & Pick<SiteInboxItemDto, 'id' | 'kind' | 'title'>): SiteInboxItemDto {
  return {
    status: 'pending',
    actionable: true,
    unread: true,
    createdAt: '2026-12-01T10:00:00.000Z',
    updatedAt: '2026-12-01T10:00:00.000Z',
    summary: 'Summary text',
    actorUsername: 'bob',
    payload: {},
    ...partial,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  resetSiteInboxStore();
  resetInboxNotice();
  mocks.inbox = { unreadCount: 0, actionableCount: 0, items: [] };
  mocks.fetchSiteInbox.mockImplementation(async () => mocks.inbox);
  vi.stubGlobal('matchMedia', () => ({
    matches: false,
    addEventListener() {},
    removeEventListener() {},
  }));
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('SiteInboxTrigger & SiteInboxPanel', () => {
  it('renders nothing in dynamic mode when unreadCount is 0, and shows a chip when unreadCount > 0', async () => {
    const view = render(
      <MemoryRouter>
        <SiteInboxTrigger mode="dynamic" />
      </MemoryRouter>,
    );
    await waitFor(() => expect(mocks.fetchSiteInbox).toHaveBeenCalled());
    expect(screen.queryByTestId('site-inbox-dynamic-trigger')).toBeNull();
    view.unmount();

    resetSiteInboxStore();
    mocks.inbox = {
      unreadCount: 2,
      actionableCount: 2,
      items: [
        item({ id: 'share:s1', kind: 'share_invite', title: 'Bob shared Debug API', payload: { shareId: 's1' } }),
        item({ id: 'promo:ai1', kind: 'org_admin_invite', title: 'Bob invited you as admin', orgId: 'org1', payload: { orgId: 'org1', invitationId: 'ai1', rosterRevision: 2 } }),
      ],
    };

    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="dynamic" />
      </MemoryRouter>,
    );
    const chip = await screen.findByTestId('site-inbox-dynamic-trigger');
    expect(chip).toHaveTextContent('2');
  });

  it('always renders permanent trigger and only marks non-actionable history items as read', async () => {
    mocks.inbox = {
      unreadCount: 2,
      actionableCount: 1,
      items: [
        item({ id: 'share:s1', kind: 'share_invite', title: 'Pending share', actionable: true, unread: true, payload: { shareId: 's1' } }),
        item({ id: 'share_confirm:share:s2:declined', kind: 'share_confirm', title: 'Declined notice', status: 'declined', actionable: false, unread: true, payload: {} }),
      ],
    };

    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="permanent" />
      </MemoryRouter>,
    );

    const trigger = await screen.findByTestId('site-inbox-permanent-trigger');
    expect(trigger).toHaveTextContent('2');
    fireEvent.click(trigger);

    expect(await screen.findByTestId('site-inbox-panel')).toBeInTheDocument();
    // Actionable tab is shown first; actionable item is NOT sent to markSiteInboxRead.
    expect(screen.getByTestId('inbox-item-share:s1')).toBeInTheDocument();
    expect(mocks.markSiteInboxRead).not.toHaveBeenCalled();

    // Switching to History marks ONLY the non-actionable informational item as read.
    fireEvent.click(screen.getByRole('tab', { name: /History/i }));
    await waitFor(() =>
      expect(mocks.markSiteInboxRead).toHaveBeenCalledWith(['share_confirm:share:s2:declined']),
    );
    expect(screen.getByTestId('inbox-item-share_confirm:share:s2:declined')).toBeInTheDocument();

    // Escape closes the panel.
    fireEvent.keyDown(document, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('site-inbox-panel')).toBeNull());
  });

  it('supports inline accept/decline for share, grant, org admin invite, genesis, sandbox, and project approval', async () => {
    mocks.inbox = {
      unreadCount: 6,
      actionableCount: 6,
      items: [
        item({ id: 'share:s1', kind: 'share_invite', title: 'Share invite', payload: { shareId: 's1', ownerUsername: 'bob' } }),
        item({ id: 'grant:g1', kind: 'grant_invite', title: 'Grant invite', payload: { grantId: 'g1', ownerUsername: 'bob' } }),
        item({ id: 'org_admin:ai1', kind: 'org_admin_invite', title: 'Admin invite', orgId: 'org1', payload: { orgId: 'org1', invitationId: 'ai1', rosterRevision: 2 } }),
        item({ id: 'org_gen:org1', kind: 'org_genesis', title: 'Genesis', orgId: 'org1', payload: { org: { id: 'org1', name: 'Acme' } } }),
        item({ id: 'sbx:sbx-1', kind: 'sandbox_invite', title: 'Sandbox setup', orgId: 'org1', payload: { orgId: 'org1', orgName: 'Acme', sandboxId: 'sbx-1', name: 'Build Box', online: true, provisionerOnline: true } }),
        item({ id: 'proj:att-1:ch-1', kind: 'project_approval', title: 'Project approval', deviceId: 'dev-1', payload: { attachmentId: 'att-1', deviceId: 'dev-1', deviceName: 'Mac', projectName: 'Core', memberUsername: 'bob', certificateHash: 'ch-1' } }),
      ],
    };

    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="permanent" />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByTestId('site-inbox-permanent-trigger'));

    // Accept share_invite
    const shareCard = await screen.findByTestId('inbox-item-share:s1');
    fireEvent.click(shareCard.querySelector('button.relay-button-primary')!);
    await waitFor(() => expect(mocks.acceptRelayShare).toHaveBeenCalledWith('s1'));

    // Accept grant_invite
    const grantCard = screen.getByTestId('inbox-item-grant:g1');
    fireEvent.click(grantCard.querySelector('button.relay-button-primary')!);
    await waitFor(() => expect(mocks.acceptRelayGrant).toHaveBeenCalledWith('g1'));

    // Accept org_admin_invite
    const adminCard = screen.getByTestId('inbox-item-org_admin:ai1');
    fireEvent.click(adminCard.querySelector('button.relay-button-primary')!);
    await waitFor(() => expect(mocks.acceptAdminInvitation).toHaveBeenCalledWith('org1', 'ai1'));

    // Decline org_genesis
    const genesisCard = screen.getByTestId('inbox-item-org_gen:org1');
    fireEvent.click(genesisCard.querySelector('button.relay-button-secondary')!);
    await waitFor(() => expect(mocks.declineGenesis).toHaveBeenCalledWith('org1'));

    // Finish setup sandbox_invite
    const sbxCard = screen.getByTestId('inbox-item-sbx:sbx-1');
    fireEvent.click(sbxCard.querySelector('button.relay-button-primary')!);
    await waitFor(() => expect(mocks.finishSandboxSetup).toHaveBeenCalled());

    // Decline project_approval (with confirmAsync)
    const projCard = screen.getByTestId('inbox-item-proj:att-1:ch-1');
    fireEvent.click(projCard.querySelector('button.relay-button-secondary')!);
    await waitFor(() => expect(mocks.declineProjectApproval).toHaveBeenCalledWith('att-1', 'ch-1'));
  });

  it('opens an accepted share from its history card', async () => {
    mocks.inbox = {
      unreadCount: 0,
      actionableCount: 0,
      items: [
        item({ id: 'share_invite:s1', kind: 'share_invite', title: '', status: 'accepted', actionable: false, unread: false, resourceLabel: 'Debug API', deviceId: 'dev-1',
          scope: 'thread', payload: { shareId: 's1', threadId: 't1' } }),
        item({ id: 'grant_invite:g1', kind: 'grant_invite', title: '', status: 'accepted', actionable: false, unread: false, resourceLabel: 'Web app', deviceId: 'dev-1',
          scope: 'workspace', payload: { grantId: 'g1', workspaceId: 'web' } }),
        item({ id: 'org_invite_approve:i1', kind: 'org_invite_approve', title: '', status: 'joined', actionable: false, unread: true, orgName: 'Acme', actorUsername: 'dave',
          payload: { role: 'member' } }),
      ],
    };
    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="permanent" />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByTestId('site-inbox-permanent-trigger'));
    fireEvent.click(screen.getByRole('tab', { name: /History/ }));
    const thread = await screen.findByTestId('inbox-item-share_invite:s1');
    expect(within(thread).getByRole('link', { name: 'Open' })).toHaveAttribute('href', '/devices/dev-1/threads/t1');
    expect(within(screen.getByTestId('inbox-item-grant_invite:g1')).getByRole('link', { name: 'Open' })).toHaveAttribute('href', '/devices/dev-1/threads?workspaceId=web');
    // A member who joined by accepting is news for the admins, with nothing to approve.
    const joined = screen.getByTestId('inbox-item-org_invite_approve:i1');
    expect(joined).toHaveTextContent('dave joined “Acme”');
    expect(within(joined).queryByRole('button')).toBeNull();
  });

  it('titles cards from the item kind and fields, not the relay English title', async () => {
    mocks.inbox = {
      unreadCount: 2,
      actionableCount: 1,
      items: [
        item({ id: 'share_invite:s1', kind: 'share_invite', title: 'RELAY TEXT', resourceLabel: 'Debug API', deviceName: 'Mac',
          payload: { shareId: 's1', threadAccess: 'control', workspaceAccess: 'write' } }),
        item({ id: 'share_confirm:share:s2:declined', kind: 'share_confirm', title: 'RELAY TEXT', status: 'declined', actionable: false,
          resourceLabel: 'Notes', actorUsername: 'carol', payload: { row: { threadAccess: 'read', workspaceAccess: 'none' } } }),
      ],
    };
    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="permanent" />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByTestId('site-inbox-permanent-trigger'));
    expect(await screen.findByText('bob wants to share “Debug API” with you')).toBeVisible();
    expect(screen.getByText('Control · Edit files')).toBeVisible();
    expect(screen.queryByText('RELAY TEXT')).toBeNull();
    fireEvent.click(screen.getByRole('tab', { name: /History/ }));
    expect(await screen.findByText('carol declined “Notes”')).toBeVisible();
  });

  it('says when an invitation joins as admin, and tells a member their project approval was declined', async () => {
    mocks.inbox = {
      unreadCount: 3,
      actionableCount: 2,
      items: [
        item({ id: 'org_invite:i1', kind: 'org_invite', title: 'RELAY TEXT', orgName: 'Acme', actorUsername: 'carol',
          payload: { id: 'i1', orgId: 'org1', orgName: 'Acme', role: 'admin', status: 'sent', admins: [], rosterPin: { revision: 1, rosterHash: 'h' } } }),
        item({ id: 'org_invite_approve:i2', kind: 'org_invite_approve', title: 'RELAY TEXT', orgName: 'Acme', actorUsername: 'dave',
          payload: { invitationId: 'i2', orgId: 'org1', invitedUserId: 'u4', invitedUsername: 'dave', role: 'admin', accountKeyId: 'k4', accountPublicKey: 'pk4' } }),
        item({ id: 'project_approval_declined:att-1:ch-1', kind: 'project_approval', title: 'RELAY TEXT', status: 'declined', actionable: false,
          actorUsername: 'alice', deviceName: 'laptop', orgName: 'Acme',
          payload: { direction: 'incoming', projectName: 'Web', deviceName: 'laptop', role: 'viewer' } }),
      ],
    };
    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="permanent" />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByTestId('site-inbox-permanent-trigger'));
    expect(await screen.findByText('carol invited you to join “Acme” as an admin')).toBeVisible();
    expect(screen.getByTestId('inbox-admin-consent')).toHaveTextContent('Accepting means you agree to become an admin.');
    expect(screen.getByText('Approve dave joining “Acme” as an admin')).toBeVisible();
    // Approving an admin-role invitation approves it as admin in one step.
    const approveCard = screen.getByTestId('inbox-item-org_invite_approve:i2');
    fireEvent.click(within(approveCard).getByRole('button', { name: 'Approve' }));
    await waitFor(() => expect(mocks.approveInvitation).toHaveBeenCalledWith(
      'org1', 'i2', { userId: 'u4', accountKeyId: 'k4', accountPublicKey: 'pk4', label: 'dave' }, 'admin'));

    fireEvent.click(screen.getByRole('tab', { name: /History/ }));
    const declined = await screen.findByTestId('inbox-item-project_approval_declined:att-1:ch-1');
    expect(within(declined).getByText('alice did not approve you using laptop through project “Web”')).toBeVisible();
    expect(within(declined).getByText('Declined')).toBeVisible();
    expect(within(declined).queryByRole('button', { name: 'Approve' })).toBeNull();
    expect(declined).toHaveAttribute('data-unread', 'true');
  });

  it('renders as a bottom sheet on phone widths', async () => {
    vi.stubGlobal('matchMedia', (query: string) => ({
      matches: query.includes('max-width: 639px'),
      addEventListener() {},
      removeEventListener() {},
    }));
    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="permanent" />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByTestId('site-inbox-permanent-trigger'));
    const panel = await screen.findByTestId('site-inbox-panel');
    expect(panel.classList.contains('is-sheet')).toBe(true);
  });

  it('offers a friend\'s sandbox with whose computer runs it, accepts it and declines another', async () => {
    const offer = (id: string, extra: Record<string, unknown> = {}) => item({
      id: `sandbox_offer:${id}`,
      kind: 'sandbox_offer',
      title: 'Sandbox',
      actorUsername: 'alice',
      deviceId: 'host-1',
      deviceName: 'Studio',
      resourceLabel: 'dev-box',
      payload: {
        offerId: id, direction: 'incoming', sandboxId: 'sbx-1', name: 'dev-box', hostDeviceId: 'host-1', hostDeviceName: 'Studio',
        creatorUsername: 'alice', creatorAccountKeyId: 'k-alice', cpu: 2, memoryBytes: 4 * 2 ** 30, hostMounts: true, hostOnline: true,
        ...extra,
      },
    });
    mocks.inbox = {
      unreadCount: 3,
      actionableCount: 2,
      items: [
        offer('o1'),
        offer('o2', { hostOnline: false }),
        item({ id: 'sandbox_offer:o3', kind: 'sandbox_offer', title: 'Sandbox', status: 'declined', actionable: false, unread: false, actorUsername: 'carol', resourceLabel: 'ci-box', payload: { offerId: 'o3', direction: 'outgoing' } }),
      ],
    };
    render(
      <MemoryRouter>
        <SiteInboxTrigger mode="permanent" />
      </MemoryRouter>,
    );
    fireEvent.click(await screen.findByTestId('site-inbox-permanent-trigger'));
    const card = await screen.findByTestId('inbox-item-sandbox_offer:o1');
    expect(within(card).getByText('alice made sandbox dev-box for you')).toBeInTheDocument();
    expect(within(card).getByTestId('inbox-sandbox-offer-host')).toHaveTextContent("It runs on alice's computer (Studio), 2 CPU / 4 GiB.");
    expect(within(card).getByText("It can read some of alice's files or sign-ins.")).toBeInTheDocument();
    fireEvent.click(within(card).getByRole('button', { name: 'Accept' }));
    await waitFor(() => expect(mocks.acceptOffer).toHaveBeenCalled());
    expect(mocks.acceptOffer.mock.calls[0]![0]).toEqual({ offerId: 'o1', name: 'dev-box', sandboxId: 'sbx-1', hostDeviceId: 'host-1', creatorAccountKeyId: 'k-alice' });

    // The owner's computer is offline: nothing can be delivered, so Accept waits.
    const offline = screen.getByTestId('inbox-item-sandbox_offer:o2');
    expect(within(offline).getByText("alice's computer is offline. Accept when it is back.")).toBeInTheDocument();
    expect(within(offline).getByRole('button', { name: 'Accept' })).toBeDisabled();
    fireEvent.click(within(offline).getByRole('button', { name: 'Decline' }));
    await waitFor(() => expect(mocks.declineOffer).toHaveBeenCalledWith('o2'));

    // The owner's notice of an answer.
    fireEvent.click(screen.getByRole('tab', { name: /History/ }));
    expect(await screen.findByText('carol declined sandbox ci-box')).toBeInTheDocument();
  });
});

describe('SiteInboxNotice', () => {
  const share = (id: string, extra: Partial<SiteInboxItemDto> = {}) => item({
    id: `share_invite:${id}`, kind: 'share_invite', title: '', resourceLabel: `Thread ${id}`, deviceId: 'dev-1', scope: 'thread',
    payload: { shareId: id, threadId: `t-${id}`, threadAccess: 'control', workspaceAccess: 'none' }, ...extra,
  });
  const inbox = (...items: SiteInboxItemDto[]) => {
    const waiting = items.filter((entry) => entry.actionable).length;
    return { unreadCount: waiting, actionableCount: waiting, items };
  };
  // The page's avatar, at the foot of the desktop rail.
  const placeAvatar = (avatar: HTMLElement | null) => {
    if (avatar) avatar.getBoundingClientRect = () => ({ left: 4, right: 44, top: 716, bottom: 756, width: 40, height: 40 }) as DOMRect;
  };
  const show = (path = '/desktop/devices') => render(
    <MemoryRouter initialEntries={[path]}><button ref={placeAvatar} data-account-avatar="" data-account-rail="true" /><SiteInboxNotice /></MemoryRouter>,
  );

  it('shows a waiting invitation at once, accepts it in place and then offers to open it', async () => {
    mocks.inbox = inbox(share('s1'));
    mocks.acceptRelayShare.mockImplementation(async () => {
      mocks.inbox = inbox(share('s1', { status: 'accepted', actionable: false, unread: false }));
      return { id: 's1', acceptanceState: 'accepted' };
    });
    show();
    const notice = await screen.findByTestId('site-inbox-notice');
    expect(notice).toHaveTextContent('bob wants to share “Thread s1” with you');
    // Beside the avatar, never over it, and without taking the focus from the page.
    expect(notice).toHaveStyle({ left: '54px', bottom: '12px' });
    expect(notice).not.toContainElement(document.activeElement as HTMLElement);
    fireEvent.click(within(notice).getByRole('button', { name: 'Accept' }));
    const open = await within(notice).findByRole('link', { name: 'Open' });
    expect(mocks.acceptRelayShare).toHaveBeenCalledWith('s1');
    expect(open).toHaveAttribute('href', '/devices/dev-1/threads/t-s1');
    fireEvent.click(open);
    await waitFor(() => expect(screen.queryByTestId('site-inbox-notice')).toBeNull());
  });

  it('goes on to the next invitation after a declined one', async () => {
    mocks.inbox = inbox(share('s1'), share('s2'));
    mocks.declineRelayShare.mockImplementation(async () => {
      mocks.inbox = inbox(share('s2'), share('s1', { status: 'declined', actionable: false, unread: false }));
      return { id: 's1', acceptanceState: 'declined' };
    });
    show();
    const notice = await screen.findByTestId('site-inbox-notice');
    expect(notice).toHaveTextContent('1 more is waiting');
    fireEvent.click(within(notice).getByRole('button', { name: 'Decline' }));
    await waitFor(() => expect(screen.getByTestId('site-inbox-notice')).toHaveTextContent('Thread s2'));
    expect(screen.getByTestId('site-inbox-notice')).not.toHaveTextContent('waiting');
  });

  it('stays away once put off, until something new arrives', async () => {
    mocks.inbox = inbox(share('s1'), share('s2'));
    const view = show();
    fireEvent.click(within(await screen.findByTestId('site-inbox-notice')).getByRole('button', { name: 'Later' }));
    expect(screen.queryByTestId('site-inbox-notice')).toBeNull();
    // Another page of the same visit does not ask again.
    view.unmount();
    show('/workspaces');
    await waitFor(() => expect(mocks.fetchSiteInbox).toHaveBeenCalled());
    expect(screen.queryByTestId('site-inbox-notice')).toBeNull();
    mocks.inbox = inbox(share('s3'), share('s1'), share('s2'));
    announceSiteInboxChanged();
    expect(await screen.findByTestId('site-inbox-notice')).toHaveTextContent('Thread s3');
  });

  it('says nothing about history, and leaves the invitation page to ask by itself', async () => {
    mocks.inbox = inbox(share('s1', { status: 'accepted', actionable: false }));
    const view = show();
    await waitFor(() => expect(mocks.fetchSiteInbox).toHaveBeenCalled());
    expect(screen.queryByTestId('site-inbox-notice')).toBeNull();
    view.unmount();
    resetSiteInboxStore();
    mocks.inbox = inbox(share('s1'));
    show('/shared-pending?kind=share&id=s1');
    await waitFor(() => expect(mocks.fetchSiteInbox).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId('site-inbox-notice')).toBeNull();
  });

  it('opens the whole inbox and steps aside for it', async () => {
    mocks.inbox = inbox(share('s1'), share('s2'));
    show();
    fireEvent.click(within(await screen.findByTestId('site-inbox-notice')).getByRole('button', { name: '1 more is waiting' }));
    const panel = await screen.findByTestId('site-inbox-panel');
    expect(within(panel).getAllByRole('button', { name: 'Accept' })).toHaveLength(2);
    expect(screen.queryByTestId('site-inbox-notice')).toBeNull();
  });
});
