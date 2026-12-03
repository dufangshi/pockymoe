# Orgs and projects

An org is a set of accounts with at least one admin. A project belongs to an
org and has members, each a `viewer` or a `contributor`. A device owner may
attach the device, or some of its workspaces, to projects of one org, up to an
access ceiling the owner chooses. Members then reach the attached device or
workspaces within that ceiling.

The rule behind every record: **the owner sets the ceiling, admins choose who is
inside it, anyone in the chain can cut, and only the owner can widen.**

This document describes the signed records and how they are verified. They are
self-verifying, so a device bound to its owner's account key
([account key trust](account-key-trust.md)) can check every one of them without
trusting the relay; whoever delivers them can only withhold, never forge.

Code: `crates/protocol/src/org.rs` (records, signing inputs, chain, fork and
access rules; tests in `org_tests.rs`) and
`apps/supervisor-web/src/lib/orgProtocol.ts` (the same signing inputs, hashes,
chain with pins and forks, admin-signed record rules, revocation state and
clamp, which the browser applies to everything it shows or signs; tests in
`orgProtocol.test.ts`). Interop vectors are the `org` section of the three shared
fixture files listed in [account key trust](account-key-trust.md).

## Conventions

The same as the account-key records: `B64` is base64url without padding; times
are milliseconds since the epoch, from 0 to 2^53 − 1; signatures are ECDSA
P-256 with SHA-256, as raw 64-byte `r||s`; public keys are B64 SPKI DER, and
`accountKeyId = B64(SHA256(SPKI DER))`. Every record has `version: 1`. JSON
field names are camelCase, unknown fields are refused, and absent optional
values are `null`.

A signing input is the domain line followed by the fields, joined with `\n`. An
absent optional value is written as `-`. A record is refused if any text field
holds a control character, so the join is unambiguous.

Field shapes:

| Field | Shape |
| --- | --- |
| `orgId`, `projectId`, `channelId`, `projectA`, `projectB` | Canonical lowercase UUID v4 |
| `attachmentId` | B64 of 16 bytes |
| `accountKeyId`, `signerAccountKeyId`, `ownerAccountKeyId`, hashes | B64 of 32 bytes |
| `userId`, `label`, `deviceId`, `workspaceId` | 1 to 256 bytes, no control characters, not `-` |
| `revision`, `rosterRevision` | 1 to 1024 |

Size limits: a roster revision is at most 64 KiB of JSON and lists at most 64
admins; every other record is at most 8 KiB. A chain has at most 1024 revisions.

An account named in a record (an admin or a member) is
`{userId, label, accountKeyId, accountPublicKey}`, and `accountKeyId` must match
the public key.

## Records

| Record | Signed by | Shape |
| --- | --- | --- |
| Roster revision | Revision 1: an admin it lists. Revision n+1: an admin of revision n | `{version, orgId, revision, prevHash, admins, closed, createdAt, signerAccountKeyId, signature}` |
| Attachment | Device owner's account key | `{version, attachmentId, deviceId, ownerAccountKeyId, orgId, projectId, rosterPin: {revision, rosterHash}, scope: "device" \| "workspace", workspaceId, ceiling: {threadAccess: "read" \| "control", workspaceAccess: "none" \| "read" \| "write", canCreateThreads}, requireApproval, createdAt, expiresAt, signature}` |
| Membership certificate | An admin | `{version, orgId, projectId, member, role: "viewer" \| "contributor", issuedAt, rosterRevision, signerAccountKeyId, signature}` |
| Owner approval | Device owner's account key | `{version, attachmentId, orgId, projectId, memberAccountKeyId, certificateHash, approvedAt, ownerAccountKeyId, signature}` |
| Org revocation | An admin | `{version, orgId, kind: "membership" \| "attachment" \| "project" \| "channel" \| "sandbox" \| "provisioner" \| "orgDevice", subjectId, revokedAt, rosterRevision, signerAccountKeyId, signature}` |
| Project channel | An admin | `{version, channelId, orgId, projectA, projectB, direction: "both" \| "aToB", createdAt, rosterRevision, signerAccountKeyId, signature}` |
| Org device | Device owner's account key | `{version, orgDeviceId, deviceId, ownerAccountKeyId, orgId, rosterPin: {revision, rosterHash}, scope: "device" \| "workspace", workspaceId, ceiling: {threadAccess, workspaceAccess, canCreateThreads, allowTerminal}, createdAt, expiresAt, signature}` |
| Org device policy | An admin | `{version, orgId, orgDeviceId, visibility: "allMembers" \| "projects" \| "members", projectIds, memberUserIds, defaultAccess, overrides, issuedAt, rosterRevision, signerAccountKeyId, signature}` |

`rosterRevision` is the roster revision that the signing admin's browser held.

### Signing inputs

| Record | Input |
| --- | --- |
| Roster revision | `pockymoe-org-roster-v1\n{orgId}\n{revision}\n{prevHash\|-}\n{closed}\n{createdAt}\n{signerAccountKeyId}\n{adminCount}`, then `\n{accountKeyId}\n{accountPublicKey}\n{userId}\n{label}` for each admin |
| Attachment | `pockymoe-project-attach-v1\n{attachmentId}\n{deviceId}\n{ownerAccountKeyId}\n{orgId}\n{projectId}\n{rosterPin.revision}\n{rosterPin.rosterHash}\n{scope}\n{workspaceId\|-}\n{threadAccess}\n{workspaceAccess}\n{canCreateThreads}\n{requireApproval}\n{createdAt}\n{expiresAt\|-}` |
| Membership certificate | `pockymoe-project-member-v1\n{orgId}\n{projectId}\n{member.userId}\n{member.label}\n{member.accountKeyId}\n{member.accountPublicKey}\n{role}\n{issuedAt}\n{rosterRevision}\n{signerAccountKeyId}` |
| Owner approval | `pockymoe-project-approve-v1\n{ownerAccountKeyId}\n{attachmentId}\n{orgId}\n{projectId}\n{memberAccountKeyId}\n{certificateHash}\n{approvedAt}` |
| Org revocation | `pockymoe-org-revoke-v1\n{orgId}\n{kind}\n{subjectId}\n{revokedAt}\n{rosterRevision}\n{signerAccountKeyId}` |
| Project channel | `pockymoe-org-channel-v1\n{channelId}\n{orgId}\n{projectA}\n{projectB}\n{direction}\n{createdAt}\n{rosterRevision}\n{signerAccountKeyId}` |
| Org device | `pockymoe-org-device-v1\n{orgDeviceId}\n{deviceId}\n{ownerAccountKeyId}\n{orgId}\n{rosterPin.revision}\n{rosterPin.rosterHash}\n{scope}\n{workspaceId\|-}\n{threadAccess}\n{workspaceAccess}\n{canCreateThreads}\n{allowTerminal}\n{createdAt}\n{expiresAt\|-}` |
| Org device policy | `pockymoe-org-device-policy-v1\n{orgId}\n{orgDeviceId}\n{visibility}\n{projectIds.length}` then one line per project ID, `\n{memberUserIds.length}` then one line per user ID, `\n{defaultAccess.threadAccess}\n{defaultAccess.workspaceAccess}\n{defaultAccess.canCreateThreads}\n{defaultAccess.allowTerminal}\n{overrides.length}`, then six lines per override `\n{userId}\n{deny}\n{threadAccess\|-}\n{workspaceAccess\|-}\n{canCreateThreads\|-}\n{allowTerminal\|-}`, then `\n{issuedAt}\n{rosterRevision}\n{signerAccountKeyId}`. Project IDs, user IDs and overrides (by `userId`) are sorted ascending without duplicates. |

Booleans are `true` or `false`. `rosterHash = B64(SHA256(roster signing input))`
and `certificateHash = B64(SHA256(membership signing input))`. The signature is
not hashed, so re-signing the same content gives the same revision.

## The roster chain

An org's admins on a device are its signed roster chain, not a relay list.

- **Genesis.** Only a relay operator creates an org and names its first admin,
  but the operator has no account key and signs nothing. Revision 1 is signed
  by the first admin's own account key, lists that admin (and may list others),
  and has `prevHash: null` and `closed: false`. Verifiers check only that
  revision 1 is signed by a key it lists, so the relay cannot choose an org's
  admins on a bound device; members confirm an admin's safety code before they
  pin the roster.
- **Revisions.** Revision n+1 has `prevHash = rosterHash(n)` and a `createdAt`
  no earlier than revision n's, and is signed by an admin of revision n. Admins
  are listed in `accountKeyId` order, with no repeated key or user. A revision
  lists at least one admin unless it is the final one with `closed: true`; after
  that the chain accepts nothing more. Removing an admin is a new revision
  without them; they can no longer sign the next one.
- **Pins.** A verifier holds a chain verified from revision 1 and may require it
  to contain a pinned `{revision, rosterHash}`. A chain that ends before the pin
  is a rollback (`roster_below_pin`); one with another hash at the pinned
  revision is refused (`roster_pin_mismatch`). An attachment carries the pin the
  owner attached under.
- **Forks.** Two different revisions with the same number, each validly signed
  by an admin of the revision before it, are a fork, for example a just-removed
  admin signing from an old head. A fork freezes the org on that verifier: it
  accepts no roster extension, membership or channel any more, and keeps
  honouring those it accepted before. A forged or unsigned alternative is only
  refused and does not freeze anything, so nobody without an admin key can
  freeze an org.

## Verification rules

**Admin-signed records.** The signer must be an admin of the record's
`rosterRevision`, which the verifier's chain must hold. Records that grant
(membership certificates, channels) also require the signer to be an admin of
the chain's head. Otherwise a removed admin could keep granting by naming a
revision from before the removal. A removed admin's certificates therefore stop
verifying on the next roster revision; to keep the memberships they certified,
the removing admin re-signs them in the same step, and "also revoke what they
added" simply skips that. Revocations only narrow access, so they stay valid
after their signer is removed, and a frozen or closed org still accepts them.
A bound device, though, newly accepts a revocation only from an admin of the
current head ([on a device](#org-state-delivery)): a revocation's `revokedAt` is
chosen by its signer and proves nothing about when they held office. So the
removing admin also re-signs, in the same step, the removed admin's revocations
that devices may not have yet (the relay's stored list for the org), just as
they re-sign the certificates to keep; the Web does both
([removing an admin](#removing-an-admin)).
A grant is refused once the org is closed.

**Attachments.** The signature must verify under the device's pinned owner key,
`deviceId` must be this device's relay device ID, the org must be the chain's,
and the chain must contain `rosterPin`. `scope: "device"` has
`workspaceId: null`; `scope: "workspace"` names one workspace, and several
workspaces are several attachments. `canCreateThreads` in the ceiling needs
`threadAccess: "control"`. An attachment with `expiresAt` ends at that time
(`expiresAt` must be after `createdAt`).

**One org per device.** A device serves projects of at most one org, whatever
the scope, because workspaces on one device are not a security boundary
([agent isolation](agent-isolation.md)). A verifier passes the org of the
device's other live attachments when it admits a new one and refuses another
org (`device_in_other_org`). When it computes access, it refuses everything if
the owner has signed attachments of two orgs for the device.

**Membership certificates** do not expire. Per `(project, accountKeyId)` the
newest valid `issuedAt` applies. A membership revocation ends every certificate
for that member and project issued before its `revokedAt`, so a role change or a
re-invitation is a new certificate plus a revocation dated at its `issuedAt`,
and an older certificate cannot be replayed.

**Owner approval.** An attachment with `requireApproval: true` ("New members
need my approval") counts a membership only if the device owner also signed an
approval naming that attachment, member and exact `certificateHash`. A new
certificate for the same member, including a role change, needs a new approval.

**Revocation subjects.** `membership`: `{projectId}/{accountKeyId}`;
`attachment`: `attachmentId`; `project`: `projectId` (the project is closed, and
all of its attachments, memberships and channels end); `channel`: `channelId`;
`sandbox`: `{sandboxId}/{revision}`, which the sandbox's assignee may also
sign; `provisioner`: the delegation's hash. Both have their own rules
([sandboxes](sandboxes.md#verification-rules)).

**Channels** join two different projects of the same org. `both` is two-way and
lists the projects in ascending order, so a pair has one form; `aToB` lets only
`projectA` reach `projectB`. What a channel carries (inbox messages only, to
start) is decided by the project messaging path, not by the record.

## Effective access

For a member on a device, each live attachment whose project the member
belongs to gives one row: the member's role clamped field by field to the
ceiling.

| Field | `viewer` | `contributor` | With the ceiling |
| --- | --- | --- | --- |
| `threadAccess` | `read` | `control` | the lower of the two |
| `workspaceAccess` | `read` | `write` | the lower of the two |
| `canCreateThreads` | false | true | both, and only with `control` |

The row has the shape of a device grant: `scope: "device"` with
`workspaceScope: "all"`, or `scope: "workspace"` with the attachment's
`workspaceId`. The rows go into `effective_access_from_rows_in` together with
grant rows, so access from projects, org devices and shares is a union, and
`access_allows` applies its fixed rules unchanged (owner-only routes stay
owner-only). Terminal routes (`/api/threads/{id}/shell`, `/api/shells/*`,
WebSocket `shell.*`) stay strictly forbidden on ordinary personal shares and
project attachments (`allowTerminal: false`), and are permitted for a member
only when an active `OrgDeviceRecord` **and** its admin-signed
`OrgDevicePolicyRecord` both explicitly grant `allowTerminal: true` alongside
`threadAccess: "control"`; harness sign-in shells (`/api/shells/sign-in`),
web panels and terminal plugins remain owner-only. Being an org admin gives no
access by itself. A closed org gives nothing.

### Org devices

In addition to attaching a device to a specific project, a device owner who is
an organization member can attach a regular device directly to the organization
with an owner-signed `OrgDeviceRecord` (setting an upper-bound ceiling including
optional `allowTerminal`). Org admins configure visibility (`allMembers`,
`projects`, or `members`), default permissions, and per-member overrides (deny
or custom permissions) through an admin-signed `OrgDevicePolicyRecord`, always
clamped field by field to the owner's ceiling. Before any policy is saved,
access defaults to `allMembers` read-only (threads and files read, within the
ceiling; `canCreateThreads: false`, `allowTerminal: false`). The newest policy
by `issuedAt` counts. When its signer is no longer an admin of the roster head,
the device gives members nothing until an admin signs a new policy: it never
falls back to an older or to the default, wider, policy
(`current_org_device_policy`). A device serves at most one organization across
both project attachments and org devices.

When access rows are merged, `allowTerminal` survives only from a row whose own
scope is the merged scope: a workspace-scoped org device that grants the
terminal, next to a device-wide share, does not open every shell on the device
(`merge_access`). A terminal runs as the device owner's system account, so it
reaches every file on the device whatever the workspace scope; the policy
window says so whenever it grants one.

Only a member whose org key is the account's current, confirmed key counts,
on the relay and on the device; the device counts roster admins and the
relay's confirmed member list, never project certificates alone, so removing a
member ends their access even when no other member is left. Harness sign-in
shells stay owner-only on the device: a non-owner reaches `/api/shells/{id}`
and `shell.*` messages only for a thread's shell. A `PATCH` must carry a newer
`createdAt` than the stored record (`409 stale_org_device`), and a device keeps
the newer of two policies it is given. On a device that is not protected (the
relay is its only gate), the relay cannot tell a thread's shell from a sign-in
shell by its ID, so a member with device-wide terminal access could rename or
end the owner's sign-in shell there, though not read or type into it.

Relay routes (`crates/relay/src/org_devices.rs`, tables `relay_org_devices` and
`relay_org_device_policies`): `GET /relay/orgs/{orgId}/devices`,
`POST /relay/orgs/{orgId}/devices`, `PATCH /relay/orgs/{orgId}/devices/{orgDeviceId}`,
`PUT /relay/orgs/{orgId}/devices/{orgDeviceId}/policy`, and
`DELETE /relay/orgs/{orgId}/devices/{orgDeviceId}`. Accessible org devices are
returned under `orgDevices` in `GET /relay/devices` and `GET /relay/portal` with
`via: {orgId, orgName, kind: "orgDevice", orgDeviceId}` and pushed to bound
devices in `relay.org-state`.

## The relay

The relay keeps orgs, members, invitations and projects, and stores every
signed record verbatim after verifying it with the same rules
(`pockymoe_protocol::org`), so browsers and devices can verify it again. It
forwards a project member's requests to an attached device within the owner's
ceiling, and sends attached devices the org state they verify themselves.

Code: `crates/relay/src/orgs.rs` (orgs, members, invitations and projects;
tests in `orgs_tests.rs`), `crates/relay/src/org_access.rs` (attachments,
project access, org-state pushes and owner notifications; tests in
`org_access_tests.rs`), `crates/relay/src/sandboxes.rs` (org sandboxes and
the provisioner, [sandboxes](sandboxes.md#relay-and-device-wire-contract);
tests in `sandboxes_tests.rs`) and `crates/relay/src/admin/orgs.rs` (the
operator's routes).

### Creating an org

1. A relay operator creates the org with `POST /relay/admin/orgs`
   `{name, firstAdmin}` (a user ID, username or email). The first admin must be
   an enabled account with an account key. The relay makes the org ID (a UUID
   v4); the org waits for its genesis (`state: "awaitingGenesis"`), and only the
   named person sees it, in `GET /relay/orgs` with `namedFirstAdmin: true`.
   Nobody else can create an org, and the operator, who has no account key,
   signs nothing and is never a member: operator sessions are refused on every
   org route.
2. The named admin's browser signs revision 1 with their own account key and
   sends it to `POST /relay/orgs/{orgId}/rosters` `{roster}`. The relay accepts
   it only from that person, signed by the account key their vault holds now,
   and listing exactly them under their own user ID (`genesis_signer_mismatch`
   otherwise). They become the org's first member, an admin. The pending
   genesis appointment also surfaces in their Site Inbox (`GET /relay/inbox`,
   `kind: "org_genesis"`), where they can sign & accept or decline via
   `POST /relay/orgs/{orgId}/genesis/decline`.

### Roster revisions

Later revisions go to the same route. The caller must sign with their own key
(`signer_not_caller`) and be or have been a member. The relay verifies the
stored chain from revision 1 and offers the revision to it:

- The next revision extends the chain if an admin of the head signed it. Every
  admin it lists must be a member whose account key an admin confirmed
  (`admin_not_member`); a promoted admin is therefore always a member first.
  The relay then sets each member's role to `admin` or `member` as the head
  lists them. A `closed: true` revision closes the org.
- A revision the chain already holds answers `unchanged: true`.
- A different revision with a stored number, validly signed by an admin of the
  revision before it, is a fork: the relay keeps it as evidence
  (`relay_org_roster_forks`, served as `forks` in the org state), marks the org
  frozen at that revision and answers `409 org_fork`. A frozen org accepts no
  roster extension and no membership certificate, but still takes revocations.
  A forged alternative is only refused. Nothing unfreezes an org.
- Gaps, broken links, unknown revisions and closed orgs are refused with the
  codes of the protocol checks.

### Members and invitations

An admin invites with `POST /relay/orgs/{orgId}/invitations`
`{login, role, projects: [{projectId, role}]}`. The answer is `202 {ok: true}`
whether or not the login names an account and whether or not that person is
already a member or invited. An unknown login is kept as an invitation nobody
can accept, so the admins' list (which shows the login as typed) does not tell
the cases apart either. Invitations expire after 14 days; at most 100 wait per
org. `role` and `projects` are what the admin intends: an invitee joins as a
member, unless the invitation's role is `admin` and the approving admin commits
the revision that adds them (step 3); project memberships are certificates
admins sign afterwards.

Both sides check a safety code (the same code as for shares,
[account key trust](account-key-trust.md#safety-code-check)):

1. `GET /relay/invitations` lists the caller's waiting invitations with the
   org's current admins (`userId`, `username`, `label`, `accountKeyId`,
   `accountPublicKey`) and the head's `rosterPin`.
2. The invitee accepts with `POST /relay/invitations/{id}/accept`
   `{adminAccountKeyId, safetyCode, rosterPin}`: the code of one admin, which
   that admin told them. It is required while the org's `requireSafetyCode` is
   on (the default) and checked whenever it is given; a `rosterPin` that is no
   longer the head is refused (`roster_changed`). The answer carries the whole
   roster chain, for the invitee's browser to verify and pin. The relay records
   the invitee's account key at that moment.
3. An admin reads the invitee's key with
   `GET /relay/orgs/{orgId}/invitations/{id}/recipient-account` and approves
   with `POST …/approve {safetyCode, roster?}`, the invitee's code, required in
   the same way. A key that changed since acceptance is refused
   (`account_key_changed`). The invitee becomes a member whose confirmed
   account key is that key; the answer has `role` (what they joined as) and
   `invitedRole`.

   An invitation with role `admin` said "join as admin", so the invitee's
   acceptance is their consent to become one. The approving admin's browser
   then sends `roster`: revision n+1, signed by that admin, listing the head's
   admins unchanged plus the invitee with the key they accepted with. The
   relay commits it in the same transaction as the approval (role `admin`,
   `rosterPin` in the answer, `relay.org-state` pushed); there is no second
   invitation. It is refused, and nothing is approved, when the invitation's
   role is `member` (`409 admin_invitation_required`), when the revision adds
   anyone else, drops or changes an admin, or closes the org
   (`roster_mismatch`), and when it does not directly follow the head
   (`409 roster_changed`; never recorded as a fork). The Web then reads the
   chain again and signs once more. Without `roster` an admin invitation
   joins as a member.

`POST …/decline` (invitee) and `DELETE /relay/orgs/{orgId}/invitations/{id}`
(admin) end an invitation. `POST /relay/orgs/{orgId}/members/{userId}/confirm
{safetyCode}` lets an admin confirm a member's current key again, for example
after the member started their account over. Waiting invitations appear in the
invitee's Site Inbox (`kind: "org_invite"`, with `payload.role`), and accepted
invitations waiting for approval appear in org admins' Site Inbox
(`kind: "org_invite_approve"`).

Promoting an existing member to admin uses an explicit admin invitation instead
of committing a roster revision unilaterally:

1. An admin pre-signs `revision n+1` adding the target member to the admin list
   and posts `{targetUserId, roster}` to
   `POST /relay/orgs/{orgId}/admin-invitations`. The relay verifies the
   pre-signed roster validly extends the current head and adds only that
   confirmed member, storing it as `status = 'pending'` in
   `relay_org_admin_invitations` without advancing `relay_org_rosters`.
2. The target member sees `kind: "org_admin_invite"` in `GET /relay/inbox` and
   confirms via `POST /relay/orgs/{orgId}/admin-invitations/{id}/accept`. The
   relay re-verifies the pre-signed roster still chains cleanly to the current
   head (returning `409 roster_changed` if the roster moved in the meantime),
   commits it to `relay_org_rosters`, updates the member's role to `admin`,
   pushes `relay.org-state`, and records audit; the member's browser verifies
   the returned roster chain and pins the new head.
3. The target member may decline via
   `POST /relay/orgs/{orgId}/admin-invitations/{id}/decline`, and any admin
   may cancel a pending invitation via
   `DELETE /relay/orgs/{orgId}/admin-invitations/{id}`.
4. A revision sent to `POST /relay/orgs/{orgId}/rosters` that adds an admin is
   refused with 409 `admin_invitation_required`; removing admins and changing
   nothing else still go there. Approving an accepted invitation to join as
   admin (step 3 above) is the only other way an admin is added. An invitation whose revision no longer follows
   the head (another revision was committed first) or that expired moves to
   the member's inbox history as `expired`; an admin issues a new one.

Removing a member (`DELETE /relay/orgs/{orgId}/members/{userId}`
`{roster, revocations}`, admin) needs a signed membership revocation for every
certified project membership they have (`revocation_required`), and for an
admin also the roster revision that lists every other admin and nobody new
(`roster_required`, `roster_mismatch`); all of it is applied together or not at
all. A member leaves with `POST /relay/orgs/{orgId}/leave` (an admin includes
the roster revision without themselves; the last admin cannot leave,
`last_admin`). A member who left keeps valid certificates on devices until an
admin signs their revocations; admins see such rows as `revocationPending` in
the project's member list.

### Projects and membership certificates

Admins create (`POST /relay/orgs/{orgId}/projects {name}`) and rename
(`PATCH /relay/projects/{id}`) projects; names are unique in an org, at most 80
characters, and an org has at most 256 open projects. Closing one
(`DELETE /relay/projects/{id} {revocation}`) needs the admin's signed `project`
revocation.

`GET /relay/orgs/{orgId}/projects` lists them. Each open project carries
`deviceCount` for admins and for the project's own members: the number of
distinct devices with a live attachment (not detached or expired, owner still
in the org) that the project's device list shows the reader. A device counts
once however many of its workspaces are attached, so a workspace attachment
counts as its device; a member who is not an admin does not count attachments
still waiting for the owner's approval of them. The Projects tab shows it as
"3 devices" next to the member count.

`PUT /relay/projects/{id}/members/{userId} {role, certificate, revocation?}`
adds a member or changes their role. The certificate must:

- be signed by the caller's own account key, as an admin of the stored chain's
  head and of the `rosterRevision` it names (an admin removed from the roster
  cannot grant any more, and a stale revision is refused);
- name this org and project, this member's user ID and confirmed account key
  (`member_unconfirmed`, `account_key_changed` when the member's key changed
  since it was confirmed), and the role in the request (`certificate_mismatch`);
- be newer than the member's stored certificate (`stale_certificate`), at most
  five minutes ahead of the relay's clock, and not ended by a stored membership
  revocation.

Lowering a role from `contributor` to `viewer` also needs a membership
revocation dated after the old certificate and no later than the new one
(`revocation_required`, `revocation_mismatch`), so the old certificate cannot
be replayed. `DELETE /relay/projects/{id}/members/{userId} {revocation}` removes
a member with a revocation that ends their certificate. Admins may add
themselves; every change is in the audit.

`POST /relay/orgs/{orgId}/revocations {revocations}` stores up to 64 signed
revocations at once, after verifying all of them. Membership revocations end
the matching relay memberships, project revocations close the project, and
attachment revocations detach the attachment (as below), and channel
revocations are kept for devices. Per subject the newest
`revokedAt` is kept; an org holds at most 4096.

A new revocation, on any route, must be signed by an admin of the roster head,
as on devices. Stored revocations stay valid after their signer is removed
and are still sent to devices. When an admin is removed, the removing admin
re-signs the revocations the removed admin signed that devices may not hold
yet: a re-signed revocation for the same subject with a later `revokedAt`
replaces the stored one and is pushed like any other.

### Attachments

The owner's browser signs the attachment record, sends it to the relay with
`POST /relay/projects/{projectId}/attachments {attachment, workspaceLabel?}`
and installs the same record on the device with an owner-signed
`PUT /api/transport/project-attachments/{attachmentId}` through the owner's
usual device route. The relay accepts it only:

- from the device's owner, who is a member of the project's org, for an open
  project of an enabled, open org with a genesis (`404` otherwise,
  `project_closed`, `org_disabled`, …);
- signed by the owner's current account key for this device, naming this org
  and project, with a `rosterPin` the stored chain holds
  (`attachment_wrong_owner`, `roster_pin_mismatch`, `org_mismatch`, and the
  other codes of the protocol checks);
- when the device reported the `projects` capability in the first heartbeat
  of its latest connection (`409 device_update_required`). An older
  Supervisor cannot verify project records, protected or not, so it has to be
  updated first;
- when the device's other live attachments are of the same org
  (`409 device_in_other_org`). Detached, revoked or expired attachments and
  those of closed projects or orgs give way;
- under a new ID (`attachment_exists`; a detached ID is never reused), not
  repeating a live attachment of the same device or workspace to the same
  project (`already_attached`), and up to 64 live attachments per device.

Its answer, like that of the `PATCH` below, carries `deviceInstall`
`{attachment, rosters, revocations}`: the device's attach body with the org's
roster chain and the revocations the device should hold (those of the
attached project and those naming no member), so the browser can forward it
as is.

`PATCH /relay/attachments/{id} {attachment, workspaceLabel?}` replaces the
record under the same ID, device, org and project (another ceiling, scope or
approval setting), as the device does. Like the device, it drops the
attachment's owner approvals when the record is signed by another owner key
or widens anything (scope, workspace or any ceiling field); a narrower record
under the same key keeps them. Extending or removing `expiresAt` does not
count as widening, so it keeps approvals on both sides. `DELETE /relay/attachments/{id}`
detaches: the owner with no body, an org admin with `{revocation}`, their
signed `attachment` revocation, which is stored and reaches devices. A
revocation in `POST /relay/orgs/{orgId}/revocations` detaches the same way.
The relay stops forwarding for a detached attachment at once; the owner's
browser removes it from the device with an owner-signed `DELETE`.

When the owner declines a member's approval in their Site Inbox
(`POST /relay/inbox/project-approvals/{attachmentId}/{certificateHash}/decline`),
the member gets an informational inbox item (`kind: "project_approval"`,
`status: "declined"`, `payload.direction: "incoming"`, ID
`project_approval_declined:{attachmentId}:{certificateHash}`): "alice did not
approve you using laptop through project Web". It holds the owner, project,
device and role (names as they were when declined, in
`relay_project_approval_declines`), never the certificate, is unread until read
and goes away if the owner approves that certificate later.

For an attachment with `requireApproval`, the owner sends their signed
approvals with `PUT /relay/attachments/{id}/approvals {approvals}` (1 to 64,
at most 1024 per attachment). Each must verify under the owner's key for this
attachment and name the member's current certificate on the relay
(`certificate_unknown`, `owner_approval_mismatch`); a role change is a new
certificate and needs a new approval.

`GET /relay/devices/{deviceId}/attachments` (the device's owner only) lists
the device's attachments with their status (`live`, `revoked`, `expired`,
`closed`, `disabled`), project and org names, signed records and members: each
member's role, the access the ceiling leaves them, their current certificate
and its hash (what an approval signs), whether it is approved and whether they
get in now. It also says whether the device reported the capability and which
org it serves. `GET /relay/projects/{projectId}/attachments` lists a project's
live attachments with device name, owner and whether the device is online, for
the project's members and the org's admins (`project_member_required` for other
members); admins also get the records. Members do not see an attachment that
waits for the owner's approval of them, nor the attachments of an owner who is
no longer in the org.

### Project access

A member's project access on a device comes from each live attachment of a
project they are in. Live means: not detached, revoked or expired; signed by
the owner's current account key on a device they still own; the project open;
the org with a genesis and neither closed nor disabled by the relay operator;
the owner and the member still in the org; the member's certificate naming
their current account key, no stored membership, attachment or project
revocation ending it, and its signer still counting; and, for an attachment
with `requireApproval`, an owner approval of that certificate.

A certificate's signer counts by the device's rule: an admin of the revision
the certificate names and of the head. A demoted admin's certificates, and
those an admin's old account key signed before a roster revision replaced
it, therefore stop granting at once; an admin keeps such a member by signing
a new certificate, which replaces the old one. While the org is frozen, the
signer must also be an admin of the revision before the fork and of both
revisions at it, so nothing only one branch's admins signed grants. A
certificate dated more than five minutes ahead never counts. Admins see
`signerCurrent` per member in `GET /relay/projects/{id}/members`.
The member's role is clamped to the ceiling (the table in
[Effective access](#effective-access)), as a device row with
`workspaceScope: "all"` or one workspace row.

A sandbox's projects are org-managed attachments: rows the relay makes from
the sandbox record an admin signed, owned by the assignee, that count while
that record's signer does and the sandbox is not deleted
([sandboxes](sandboxes.md#org-managed-attachments)). A sandbox device's
assignee has owner access only while they are in the org.

These rows join the grant rows in the relay's access derivation, so access is
the union of shares, grants and projects and none narrows another; the route
rules apply unchanged (no terminal; owner-only routes stay the owner's, among
them `/api/transport/project-attachments`). Every request, WebSocket message
and preview is checked again, so a removed member, a detach, a closed project
or a disabled org stops forwarding at once; the device also enforces it when
the org state arrives. Being an org admin gives nothing by itself, and the
device's owner keeps owner access.

- `GET /relay/access` also answers `source` (`owner`, `share`, `grant`,
  `project`, or `sandbox` on an org's provisioner), `projectId` and `via {orgId, orgName, projectId, projectName,
  attachmentId}` when a project row matched. A member waiting for the owner's
  approval gets `403 owner_approval_pending`.
- `GET /relay/devices` and `GET /relay/portal` add `projectDevices`: each
  attachment the caller reaches, with the device, owner, scope, the member's
  role and clamped access, `approvalPending`, `deviceConnected` and `via`.
  Devices reached only through a project are listed there, not as shared.
  While the owner's approval is pending, an entry names only the project and
  role, not the device, its owner or the workspace.
- Browser registration (`POST /api/transport/browser`, which may carry
  `memberships`), revocation pushes and the encrypted
  `PUT /api/transport/org-state` are forwarded for a member with live project
  access, like for share recipients (`access::grantee_registration_allowed`).
  An admin of an org with a live attachment on the device may also send
  `PUT /api/transport/org-state`, and nothing else there.
- A device is shared for control (it cannot reach its owner's other devices,
  [cross-device peer](cross-device-peer.zh.md) §3) also when a live
  attachment with a `control` ceiling to an open project of an org that is not
  closed has a contributor other than the owner. Members waiting for approval
  and disabled orgs count, to stay on the safe side. The refusal lists each
  such member with `projectId` and `projectName`.

### Org state for devices

The relay sends a device `{"type": "relay.org-state", "orgs": [state, …]}`
when its tunnel connects (after `relay.revocations`), whenever the org
state of an org it is attached to changes (roster revisions and forks,
certificates added or changed, members removed, projects closed, revocations
stored, attachments replaced or detached and approvals stored) and when the
device asks for it. Creating an attachment pushes nothing: the device holds it
only once the owner's browser has installed it, after the relay's answer, and
would refuse the org (`org_unknown`). Instead the device sends
`{"type": "relay.org-state.request", "orgId"}` after every install or
replacement it accepted, and the relay answers with `relay.org-state` for that
org alone, if the device has a live attachment in it (not detached or expired,
its project and org open and enabled); any other request is ignored. A device
may send 30 requests a minute; past that they are ignored too. Older relays
ignore the frame, and nothing on the device waits for an answer. Each
`state` is the `GET /relay/orgs/{orgId}/state` object for the device: the
roster chain, fork evidence, the membership revocations of the projects it is
attached to and every other revocation, the certificates of those projects
and the approvals of its attachments, in full every time (devices drop what
they do not hold, so a push never relies on an earlier one). Each state also
has `provisioner`, `provisionerRevocations`, `sandboxRecords` and
`sandboxRevocations`, filled for the org's provisioner, its sandbox devices
and in `GET …/state` ([sandboxes](sandboxes.md#frames)); other devices get
them empty. The provisioner and sandbox devices are sent their org without an
attachment and may ask for it. Every record was
verified when it was submitted; certificates whose signer no longer counts
are left out. When the device's owner is no longer in the org, the device gets
only the rosters, fork evidence and revocations, to process detaches, and no
certificates or approvals. An org
whose attachments on the device were all detached by the owner is no longer
sent; one an admin detached still is, so the revocation arrives. Orgs the
device has no attachment of are never sent.

### Notifying device owners

When an admin adds someone to a project, or raises them to contributor,
including an admin adding themselves, the owner (still in the org) of every
device attached to
the project is told through the relay's notification outbox: a push to their
subscribed browsers and apps and an entry in their notifications
(`GET /relay/account/workbench`), for example "alice (admin) joined project
Web as a contributor. The project can use mac." The entry links to
`/desktop/projects/{projectId}`, says when new members need the owner's
approval, and is not muted by turn preferences. Besides its English `title` it
carries its parts (`projectId`, `projectName`, `actorUsername`,
`memberUsername`, `role`, `approvalRequired`, `deviceNames`), so the Web words
it in the reader's language. The person who made the change
and the person added are not told about their own devices.

### What each person sees

| Who | Sees |
| --- | --- |
| Org member | The org, its member list (username and role), every open project's name and their own role in it, the roster chain, fork evidence, their own certificates and the revocations that name no member or are about their own projects or key (`GET /relay/orgs/{orgId}/state`). The members of projects they are in (username and role), and those projects' attached devices (and their number, `deviceCount`), and the live channels of those projects |
| Org admin | Also each open project's `deviceCount` (below) and members' confirmed account keys and the key each member's vault holds now with its public key (`GET /relay/orgs/{orgId}/members`: `accountKeyId`, `currentAccountKeyId`, `accountPublicKey`), which admins' browsers sign into certificates and roster revisions after checking it hashes to the confirmed key; invitations, closed projects and member counts, every certificate and owner approval, attachment records, and the audit |
| Owner of an attached device | As a member, also every certificate and membership revocation of the projects their devices are attached to and the approvals of their attachments; their devices' attachments and members. An owner who left the org gets only their live attachments (in the org state's `attachments`, everything else empty, and without members in the device's attachment list) to detach them; their attachments give nobody access any more |
| Anyone else | Nothing: org and project routes answer `404` |

Every org route needs a full session of an account with an account key. Admin
writes need an enabled, open org with a genesis (`org_disabled`, `org_closed`,
`org_awaiting_genesis`).

### Audit

`GET /relay/orgs/{orgId}/audit?before=&limit=` (admins; newest first, at most
500) lists who did what: org creation, rename and setting changes, disable and
enable; genesis, roster revisions, forks and closing; invitations sent,
accepted (and whether the invitee checked a code), declined, cancelled and
approved (and whether the admin checked a code); members added, removed, leaving
and confirmed; projects created, renamed and closed; project members added,
changed and removed (and whether an admin added themselves); revocations
stored; attachments created, changed, detached (and whether by an admin),
approvals stored and channels opened; and the sandbox and provisioner events
of [sandboxes](sandboxes.md#audit-and-tables). Entries hold IDs, roles, revisions and booleans only, never safety
codes, signatures, keys or email addresses. Each also goes to the relay's
security audit as an `org.*` event that names only the org's ID.

### Tables

| Table | Holds |
| --- | --- |
| `relay_orgs` | Name, the named first admin, the operator who created it, the head revision (0 before the genesis), the fork revision, `require_safety_code`, `disabled_at`, `closed_at` |
| `relay_org_rosters` | Every accepted roster revision, verbatim, with its hash |
| `relay_org_roster_forks` | Validly signed alternative revisions that froze the org |
| `relay_org_members` | Members, their role (following the roster head) and confirmed account key; removed members keep a row with `removed_at` |
| `relay_org_invitations` | Invitations with the login as typed, the account (none for an unknown login), status and the times of each step |
| `relay_projects` | Projects and when they were closed |
| `relay_project_members` | Members' roles and their certificates, verbatim |
| `relay_org_revocations` | Admin-signed revocations, verbatim, newest per subject |
| `relay_org_audit` | The org's audit |
| `relay_project_attachments` | Owner-signed attachments, verbatim, with their scope, ceiling, approval setting, expiry and when and by whom they were detached |
| `relay_project_approvals` | Owner approvals, verbatim, per attachment and certificate hash |
| `relay_project_approval_declines` | Approvals an owner declined, per attachment and certificate hash, with the member and the names they read |
| `relay_device_capabilities` | What each device reported in the first heartbeat of its latest connection |
| `relay_project_channels` | Admin-signed channels between projects, verbatim, with who opened them ([project messaging](#channels-on-the-relay)) |
| `relay_org_provisioners`, `relay_org_sandboxes`, `relay_org_sandbox_attachments`, `relay_org_sandbox_revocations`, `relay_org_provisioner_revocations` | Org sandboxes and the provisioner ([sandboxes](sandboxes.md#audit-and-tables)) |

They are created when missing and change no existing table. User and device
references cascade or are set to null, so deleting an account or a device
never fails because of an org.

## On a device

A device bound to an account key ([account key trust](account-key-trust.md))
honours project access only from records it verified itself. The relay, an
admin's browser and a member's browser only deliver them. An unbound device
stores nothing here: the relay alone decides who gets in, as for shares, and
the device's trust view says it is not protected.

Code: `crates/supervisor/src/projects.rs` (storage, endpoints, ingestion and
access; tests in `projects_tests.rs`), the project and org-device rows in
`grants::effective_access` and `grants::live_account`, and the
`relay.org-state` frame in `tunnel.rs`. Tables:
`crates/runtime/src/device_org_trust.sql` (runtime migration 33) and
`crates/runtime/src/device_org_devices.sql` (runtime migration 35: `org_devices`,
`org_device_policies`, `org_confirmed_members`). Bound devices expose
`GET/PUT/DELETE /api/transport/org-devices/{orgDeviceId}` (owner-only) and
enforce owner ceilings, visibility policies, per-member overrides and
`allowTerminal` locally.

### Tables

| Table | Holds |
| --- | --- |
| `org_rosters` | Every verified roster revision of an attached org, from revision 1, verbatim with its hash |
| `org_trust_state` | Per org: the fork revision and the other revision that proves it (frozen), and the highest roster pin the owner signed |
| `project_attachments` | Owner-signed attachments, verbatim, with when and by which owner browser they were installed |
| `project_memberships` | Admin-signed membership certificates, verbatim, keyed by certificate hash |
| `project_approvals` | Owner approvals, verbatim, per attachment and certificate hash |
| `org_revocations` | Admin-signed revocations, verbatim, newest `revokedAt` per subject |
| `project_channels` | Admin-signed channels, verbatim |
| `org_trust_generation` | A counter that triggers move on every change to the tables above; cached access is computed again when it moves |

Limits: 64 attachments; per org 1024 certificates and 256 channels; 1024
approvals per attachment. A record that would go over one is refused alone
(`org_state_limit` in `refused`); the rest of the push still applies.
Revocations of something the device holds are never refused for space or
evicted. Others ("unheld": no attached project or attachment, stored
certificate or channel they end) are capped at 4096 per org. Each current admin
has an equal share, counting only their unheld tombstones; past it, their own
oldest unheld tombstone gives way. When the org's table is full, unheld
tombstones of signers who are no longer admins go first, oldest first, then the
signer's own. A record is refused (`org_state_limit`) only if none of these can
give way. A push
with more than 4096 records of one kind is refused as a whole
(`429 org_state_limit`).

The tables are only added, so a device's existing binding, grants and browser
registrations are untouched by the migration. `pockymoe bind --reset` deletes
everything here except `org_revocations`, which stay like account revocations;
the owner's last detach from an org deletes that org's records except its
revocations.

### Attaching

The owner's browser signs the attachment and sends it in an owner-signed
`PUT /api/transport/project-attachments/{attachmentId}`:

```json
{"attachment": {…}, "rosters": [revision 1, …], "resolveFork": false, "revocations": […]}
```

`rosters` is the org's chain from revision 1 at least up to the attachment's
`rosterPin`; the relay's `GET /relay/orgs/{orgId}/state` `rosters` list fits as
is. `revocations` (optional, the same list from that state) is applied in the
same step, so a project closed or a member removed before the device knew the
org is never honoured, not even until the next org-state push. Each one is
checked like pushed revocations before anything is stored; one that fails
refuses the whole request with its code (for example `org_bad_signature`,
`org_revocation_future`, `org_mismatch`), and more than 4096 answer
`429 org_state_limit`; a refused request leaves the device unchanged. A revocation from a signer
who is no longer an admin is skipped (not stored), not refused, since an org's
history may hold them. The device checks, in this order:

1. The request comes from a registered owner browser (`owner_required` for a
   recipient, `browser_registration_required` without one).
2. One org per device: a live attachment of another org refuses the new one
   (`409 device_in_other_org`). Attachments of another org that are revoked,
   expired or closed give way: that org's records go, its revocations stay.
3. The roster chain. Without a stored chain for the org, `rosters` must verify
   from revision 1 and contain the pin. With one, each revision is offered to
   the stored chain as below, and the stored chain must contain the pin
   (`roster_pin_mismatch`, `roster_below_pin`). A pin on another branch
   answers `409 org_fork` and stores nothing; the same proof pushed as org state
   freezes the org.
4. The attachment: signed by the pinned account key for this device's relay
   device ID, not expired, the org not closed and the attachment not ended by
   a stored revocation (`attachment_wrong_owner`, `attachment_wrong_device`,
   `attachment_expired`, `org_closed`, `org_revoked`; a detached attachment needs
   a new ID).

The answer is `{attachment, createdAt, createdBy, status: "live"}`, and the
device then asks the relay for the org's state (`relay.org-state.request`,
[org state for devices](#org-state-for-devices)), so its members'
certificates arrive without a later org change. Sending the
same attachment again is harmless and keeps `createdAt`; a new record with the
same ID (another ceiling, scope or approval setting) replaces it, and members
who lose all access lose their registration and previews at once. Owner
approvals name the attachment ID, not its ceiling, so a record that widens
anything (a higher ceiling, another scope or workspace) deletes the
attachment's approvals: the owner approves its members again. Extending or
removing `expiresAt` is not widening and keeps them, as on the relay. A refused
request stores nothing. An owner-signed
`DELETE /api/transport/project-attachments/{attachmentId}` removes it.
`GET /api/transport/project-attachments` (owner) answers what the device will
honour:

```json
{"attachments": [{"attachment", "createdAt", "createdBy",
                  "status": "live" | "revoked" | "expired" | "closed" | "invalid"}],
 "orgs": [{"orgId", "verified", "revision", "rosterHash", "admins": [{"userId", "label", "accountKeyId"}],
           "closed", "frozen", "forkedAt", "fork", "ownerPin": {"revision", "rosterHash"}}],
 "memberships": [{"orgId", "projectId", "userId", "label", "accountKeyId", "role", "issuedAt", "live"}],
 "revocations": 0, "channels": 0}
```

The same object is `projects` in `GET /api/transport/trust`, and
`pockymoe bind --status` prints the orgs (revision, closed, frozen) and the
attachments (scope, ceiling, approval setting, status).

### Org state delivery

Org state reaches the device in two ways, with one body:

- the relay's frame `{"type": "relay.org-state", "orgs": [state, …]}`, pushed
  for the orgs of the device's attachments when the tunnel connects and
  whenever their state changes, and for one org after the device installed or
  replaced an attachment of it and asked with `relay.org-state.request`;
- an encrypted `PUT /api/transport/org-state` with `state` or
  `{"orgs": [state, …]}`, from anyone (it needs no browser signature, like
  `PUT /api/transport/revocations`). Admin and member browsers use it, and the
  owner's browser after attaching. The relay forwards it like a browser
  registration (`access::grantee_registration_allowed`), for callers with
  access to the device.

A sandbox provisioner and a sandbox device also take the state of their org
without an attachment, including its `sandboxRecords`, `sandboxRevocations` and
`provisionerRevocations` ([sandboxes](sandboxes.md#on-a-device)); other
devices ignore those keys.

`state` is exactly the relay's `GET /relay/orgs/{orgId}/state` object
`{orgId, state, frozenAtRevision, rosters, forks, revocations, memberships}`,
optionally with `approvals` (owner approvals) and `channels`. The device ignores
`orgId`, `state` and `frozenAtRevision` and verifies every record on its own:

- **Rosters and forks**, in revision order. The next revision extends the chain;
  a held one is unchanged; a different, validly signed revision above the
  owner's pin freezes the org (the other revision is kept as `fork`). One at or
  below the owner's pin is refused (`roster_not_owner_branch`) without
  freezing, since the owner already signed which revision holds there. Gaps,
  broken links and forgeries are refused.
- **Revocations**, committed with the rosters before anything else in the
  push, so nothing later in it (a full table, a bad record) keeps them from
  taking effect. Any current admin's revocation for an attached org is stored,
  held subject or not, so a member removed or a project closed before this
  device saw them stays ended when the certificate or the attachment arrives
  later (registration, push or attach). Only a current admin adds one: an
  admin of the head, or of the other revision while the org is frozen; any
  other signer is refused (`org_signer_not_admin`), whatever the revocation's
  date says. Stored revocations stay valid after their signer leaves, and the
  removing admin re-signs those still pending
  ([verification rules](#verification-rules)); per subject the device keeps
  the newest `revokedAt`, so a re-signed revocation with a later `revokedAt`
  replaces the stored one. These are the relay's rules too. A revocation may be dated at most five minutes
  after the device's clock (`org_revocation_future`), since a membership
  revocation ends every certificate issued before it. A membership revocation
  also deletes the certificates it ends.
- **Membership certificates** only for projects attached here
  (`project_not_attached`). They need an admin of the stored head and of the
  revision they name, and may be dated at most five minutes after the device's
  clock (`org_record_future`), so a revocation dated now ends them; a frozen
  or closed org takes none, and one already ended by a revocation is not
  stored. Per member and project only the newest is
  kept: an older one is ignored (`unchanged`) and a newer one replaces it and
  the approvals of the one it replaces. A certificate naming a revision the
  device does not hold yet is refused and accepted when it comes again with
  that revision.
- **Owner approvals** need the pinned key's signature and a stored attachment
  with the same org and project. The certificate they name may arrive later.
- **Channels** like certificates (`createdAt` bounded the same way), and only
  if one of their projects is attached here; a different record under a stored channel ID is refused
  (`channel_conflict`).

Cost is bounded before any signature is checked: exact duplicates in a push are
dropped, and records of unknown orgs, unattached projects, signers who are not
admins and records already held are sorted out by lookups. After 32 failed
signature checks the rest of the push is refused unverified
(`org_state_budget`); a legitimate push has none. A revocation of something the
device holds does not count toward that budget; instead at most four
revocations per subject are checked in one push, newest first, and only the
newest valid one counts. Forgeries can therefore hold back a revocation only in
the push that carries them, which is no more than a deliverer withholding it. The stored roster chain is
verified once per content and then reused.

Records of orgs the device has no attachment for are refused (`org_unknown`).
The answer is `{accepted, unchanged, refused: [{kind, orgId, code}],
refusedCount, frozen: [orgId]}` (at most 64 refusals listed; all are logged);
on an unbound device `{ignored: true, …}`. The device announces support with
`capabilities: ["projects"]` in its first `relay.heartbeat` after connecting and
in the key descriptor's `trust.capabilities`; older devices ignore the frame
and have no attachment route, so a browser or relay must not attach them.

### Members

A member's browser registers with `POST /api/transport/browser`, its browser
certificate signed by the member's account key, optionally with
`memberships: [certificate, …]`, which are ingested first. The registration is
accepted, with the existing `grantee` role and the member's `userId`, when the
account key is a grant recipient or the `member.accountKeyId` of a certificate
that gives project access here now: an attachment that verifies and is live,
the newest certificate for that project and key that verifies and is not
revoked, and for an attachment with `requireApproval` an owner approval of that
exact certificate. The user ID is the one the certificate names. Being an admin
gives nothing. A member whose browser certificate verifies under the key of a
certificate the device holds or the registration brought, but whose
certificate gives no access now (revoked, its signer no longer counting,
waiting for approval, no live attachment), is refused with
`403 membership_not_valid`; any other unknown key gets `403 account_mismatch`.

For each request the member's rows (`org::project_access`, one per live
attachment of a project they belong to, their role clamped to the ceiling,
carrying `projectId`) join the grant rows in `effective_access_from_rows_in`.
Access is the union of shares, grants and projects; `access_allows`,
`owner_only` and the terminal rule apply unchanged, so the project and trust
endpoints stay the owner's. A request's access names the project it came from
(`EffectiveAccess.project_id`, kept by `merge_access`). The member's label in
the certificate names the sender of their prompts when no grant names them.

The registration, every request, every WebSocket message and every secure
channel recheck this. When pushed state, a detach or a new attachment record
takes a member's last access away, the device deletes their browser
registrations in the same transaction, invalidates their secure channels, and
the tunnel closes their relay clients at once (the `relay.org-state` frame,
like `relay.revocations`) or at the next heartbeat (the endpoint).

### Command line

The account key lives only in browsers, so the command line cannot sign
anything and has no write commands for orgs or projects. Three read-only
commands show what this device verified itself (`summary` above), never what
the relay lists, as JSON:

| Command | Answers |
| --- | --- |
| `pockymoe device projects` | `{attachments: [{orgId, projectId, scope, workspaceId, workspaceName, ceiling, requireApproval, expiresAt, status, frozen}]}`; with the machine credential also each row's `attachmentId` and `createdAt`, and `orgs: [{orgId, verified, closed, frozen, revision, forkedAt, admins: [{userId, label}]}]` |
| `pockymoe project list` | `{projects: [{projectId, orgId, status, frozen, attachments, members}]}`: `status` is `live` when any attachment here is live, `attachments` and `members` are counts (members with access now); the machine credential also gets `membersWithoutAccess` (for example waiting for approval) |
| `pockymoe project show ID` | One project's row from the list, with `org`, its `attachments` and `members` |

Who sees what:

- The **machine credential** (the owner) sees every attachment, whatever its
  status, every org's admins, and every stored member as `{userId, label, role,
  issuedAt, live}`.
- A **thread credential** sees only live attachments that cover its own
  workspace (the whole device, or that workspace): the people in them can read
  or work in its conversations. Of the members it sees `{label, role}` of those
  with access now, as a project member sees the member list; of the org only
  `verified`, `closed` and `frozen`. Projects of other workspaces answer like
  unknown ones (`project not found on this device`).
- Neither sees account keys, signatures or records, and a peer device's
  request is refused.

Names of projects and orgs are relay metadata the device does not hold, so
the commands show IDs; the Web shows names. On an unbound device the commands
answer `not_bound: …`, since it keeps no records (the relay alone decides there),
and an older Supervisor without the `projects` capability is reported as such.
Code: `crates/supervisor/src/projects_cli.rs`, `crates/cli/src/projects.rs`.

### Pending revocations of removed admins

Only current admins add revocations on a device, so a revocation signed by an
admin who has since been removed would be lost on devices that had not stored
it yet, and under heavy revocation volume a former admin's unheld tombstones go
first. The Web closes both: when an admin is removed (or steps down, or leaves
and another admin follows up), the removing admin's browser signs again every
stored revocation whose signer is no longer an admin, with a later `revokedAt`
([removing an admin](#removing-an-admin)). Each re-signed revocation replaces
the stored one, comes from a current admin and is pushed to devices like any
other. Admins also see such revocations in the org page ("signed by former
admins") and can sign them again at any time.

### Forks

A frozen org fails closed. It accepts no roster extension, certificate or
channel, and of what it holds it honours only certificates (and channels)
whose signer is an admin of the last revision both branches share and of both
revisions at the fork; members certified only by one branch's admins lose
their access, registrations and channels as soon as the fork is known, which
branch the device saw first. Revocations still apply. (The protocol rule keeps
earlier grants; a device is stricter, because the branch it saw first may be
the one a removed admin signed.) The owner
sees `frozen`, `forkedAt` and the other revision in the trust view. Nothing the
relay or an admin sends unfreezes it.

The owner ends a fork by attaching again with `resolveFork: true` and a
`rosterPin` at or above the fork revision on the branch they choose, with that
branch's chain in `rosters`. The device then replaces the stored chain with the
one sent, clears the fork and makes that pin the owner's pin, so the other
branch's revisions are refused from then on and do not freeze it again. A pin
below the fork answers `409 org_fork`, and without `resolveFork` a pin on the
other branch does too: the browser must show both revisions and their admins
and ask the owner. Afterwards, attachments pinned on the other branch and
certificates from admins who are not admins of the chosen head give nothing
until they are signed again. Detaching every attachment of the org also
forgets the fork.

## The Web

The org pages, the operator's Organizations section and every record an admin
or member signs are in the browser; the relay only stores and forwards them.
Code: `apps/supervisor-web/src/lib/orgActions.ts` (verification against the
pin, signing and sending, the admin-removal plan; tests in
`orgActions.test.ts`), `lib/orgApi.ts` (the relay calls) and `pages/orgs/`
(the pages; tests in `OrgsPage.test.tsx`), with the E2E run in
`e2e/orgs-web.spec.ts`. Devices in projects: `lib/projectActions.ts`
(attachments, approvals, detaching and fork resolution; tests in
`projectActions.test.ts`), `lib/projectApi.ts`, `components/projects/` (the
attach window and review, the Access tab, project marks; tests in
`projects.test.tsx`) and `pages/projects/` (the project page; tests in
`ProjectPage.test.tsx`), with the E2E run in `e2e/projects-web.spec.ts`.
Project messaging: `pages/orgs/ChannelsSection.tsx` (channels; tests in
`OrgsPage.test.tsx`), the channel actions in `lib/orgActions.ts` and
`components/projects/ThreadProjectMail.tsx` (project mail in a thread; tests in
`ThreadProjectMail.test.tsx`), with the E2E run in `e2e/project-peer-web.spec.ts`.
Org sandboxes (the Sandboxes tab, the sandbox panel and Finish setup) are in
[sandboxes](sandboxes.md#web).

### Where it appears

The account menu and the Devices top navigation both include **Organizations**
(`/desktop/orgs`) for every signed-in Relay account. A number on the entry and
the avatar's dot count what waits for the reader: invitations to answer and a
first admin list to sign. Invitations are listed there, not in the notification
bell: a relay notification belongs to a device, and an invitation has none.

`/desktop/orgs/{orgId}` has a centered header with KPI summary strip and the
tabs **Devices & Sandboxes** (default, unifying org-level devices and org
sandboxes with visibility/permission dialogs), **Members** (with search/filter
and a modal invite dialog), **Projects** (card grid + cross-project channels),
**Activity** (admins only, filterable timeline), and **Settings** (profile,
safety-code policy, Dokploy provisioner, and Danger Zone for leaving or closing
the organization), in the URL as `?tab=`. Admin controls appear only when the
reader's account key is an admin of the roster head the browser verified, not
because the relay says so.

### Pins in the vault

Every page verifies the org state from revision 1 (`VerifiedChain`), offers the
fork evidence to it and compares it with the pin in the reader's vault body
(`orgPins`, [vault format](account-key-trust.md#vault-format)), which the relay
cannot change or roll back. The pin is set when the first admin signs the
genesis, when an invitee accepts, whenever the reader signs a roster
revision and when a device owner signs an attachment over a newer head; it
only moves forward. A chain that ends below the pin, holds another
revision at it or does not verify shows a warning ("Do not sign anything for
this organization") and the browser signs nothing for that org.

### Genesis and invitations

The first admin the operator named sees "Acme is waiting for its first admin
list" and **Sign as first admin**: the browser signs revision 1 listing only
them with their account key, checks that the relay's answer names that
revision, and pins it.

An admin invites by username or email and a role (Member or Admin). The invitee
sees the invitation with one admin's safety code (a choice when there are
several), computed in their browser from the key the relay sent, and compares
it with that admin through a channel they trust (the sharing check, with the
same "They match, confirm" and "They do not match" choices). Confirming accepts
with that admin's key, the code and the roster pin shown; the browser verifies
the chain the answer carries, checks that it ends at that pin and lists that
admin, and pins it. The invitee then shows their own code. The admin sees the
accepted invitation with the invitee's code, compares it, and approves.

An invitation as Admin says so wherever the invitee sees it ("carol invited
you to join Acme as an admin", in the inbox card and on the organizations
page) with "Accepting means you agree to become an admin", and the admin's
approval card says "Approve dave joining Acme as an admin". Approving it signs
the roster revision that adds them, which the relay commits with the approval:
the invitee is an admin at once, with nothing more to accept. If another admin
changed the admin list meanwhile, the browser reads the chain again and signs
once more; a second change shows the error. Making an existing member an admin
still sends them an admin invitation to accept.

### Admin actions

All of these are signed in the admin's browser with their account key, after
the chain verified against their pin; the unlock prompt says "sign a change to
an organization".

- Projects: create, rename (relay metadata) and close (a signed `project`
  revocation, after a confirmation).
- Project members: add a member as viewer or contributor and change the role
  (a membership certificate naming the member's confirmed key; lowering a role
  also signs a revocation dated at the new certificate), and remove them (a
  revocation). The member's public key comes from the admin's member list and is
  used only if it hashes to the confirmed key.
- Admins: **Make admin** signs the next revision with the member added.
- Members whose account key changed are marked, with their new safety code to
  compare before they can be added to projects.
- A member who left the org keeps a certificate devices still count
  (`revocationPending`): the row says so and offers **Revoke**. A certificate
  whose signer no longer counts (`signerCurrent: false`, for example signed by
  a removed admin) offers **Sign again**, which signs the same membership with
  the reader's key.

### Removing an admin

**Remove as admin…** (and **Remove from organization…** for an admin) asks what
happens to the project memberships the admin signed, as the owner decided:
**Keep them** (the default) or **Also revoke what they added**. The browser then,
in this order, with one time `T` later than every record it follows:

1. with "keep", signs again each live certificate the removed admin signed, at
   `T`, naming the current revision; with "revoke", signs a membership
   revocation at `T` for each, including those of members who left;
2. signs again, at `T`, every stored revocation whose signer will not be an
   admin of the new revision (the removed admin's, and any earlier former
   admin's), and signs again at `T` any live certificate such a re-signed
   membership revocation would otherwise end;
3. signs the next roster revision without the admin (for a removal from the
   org, sent with the revocations of the admin's own memberships).

Channels between projects follow the same choice: a channel stops counting when
its signer is no longer an admin of the head, so with "keep" the browser revokes
each live channel the removed admin signed and opens the same channel (projects
and direction) again under a new ID signed by the reader at `T`; with "revoke"
it only revokes them. A channel cannot be signed again under its own ID, and the
relay refuses a second live channel with the same projects and direction, so
for a moment between the two requests that channel is closed. This happens
after step 1 and before step 2.

Certificates and revocations go first, so nothing kept is ever without a
counting signer; if a step fails, nothing after it is sent. An admin cannot
remove the last admin, and the last admin cannot leave or step down.

### A frozen org

A frozen org shows a banner: two admin lists were signed for revision n; nobody
can be added to a project, promoted or demoted; removals, closing projects and
other revocations still work; devices keep only memberships both lists' admins
signed; and each device owner chooses which list to follow when they attach the
device again (`resolveFork`, on the device's Access tab, below), with a link to
[forks](#forks). Controls that would need a new grant or roster revision are
greyed with that reason.

### Attaching a device

A device's menu (its card, its page's ⋯, the map) has **Add to project…** after
**Share…**, only for an account in an org; the device page's **Access** tab has
the same button above its shares. The window asks for:

- the project, among the open projects of the orgs the reader is in, grouped by
  org. When the device already serves another org (the relay's
  `GET /relay/devices/{id}/attachments` `orgId`), that org's projects are greyed
  and a line says so (`device_in_other_org`); a frozen org's projects are greyed
  too. When the device did not report the `projects` capability, a line says to
  update it first, with a link to its settings (`device_update_required`), and
  nothing can be reviewed;
- the scope: the whole device, or workspaces of it (one attachment each);
- the ceiling: conversations **Read** or **Work** (`threadAccess`), files
  **None**, **Read** or **Write**, and **Members may start threads** (only with
  Work);
- **New members need my approval** (`requireApproval`, off by default) and an
  optional end (in 1, 7, 30 or 90 days).

**Review** then says, before anything is signed: everyone the org's admins add
to the project (and how many people that is now, when the reader may see the
members) can read, or read and work in, the conversations of that scope on the
device, and what files they get; that attaching means trusting the org's
admins, named from the head this browser verified, who can add anyone,
themselves included, and those people then get this access; whether new
members wait for the owner's approval; that previews and terminals follow the
existing rules; that a device with a control ceiling can no longer reach the
owner's other devices; that a device serves one org; when it ends; and, for an
unbound device, that the relay alone decides who gets in. **Sign and attach**
is the only button that signs.

Signing loads the org state, verifies it from revision 1 against the vault's
pin and signs nothing on a chain that does not verify, ends below the pin,
holds another revision at it, is frozen or is closed. The attachment pins the
verified head; the owner's account key (the same one the relay and the device
know) signs it under a new random ID. The browser then sends it with
`POST /relay/projects/{id}/attachments` and, on a bound device, sends the
relay's `deviceInstall` with the record it signed itself to
`PUT /api/transport/project-attachments/{id}`, then the org state with
`PUT /api/transport/org-state` (the device also asks the relay). If the device
refuses, the browser detaches on the relay again (`DELETE`) and says so with the
device's reason. An unbound device holds no records, so nothing is installed
on it. A pin the vault held lower moves forward to the head just signed over.

### The device's Access tab

The Access tab lists the device's attachments above its shares: project and
org, scope, ceiling, whether new members need approval, when it ends, and the
members the relay lists for it, each with their role, the access the ceiling
leaves them and whether they get in: has access, waiting for your approval,
signed by a former admin, or no access now. **Approve** (and **Approve all**
for several) signs an owner approval for the member's exact certificate: the
browser verifies the certificate against the verified chain, checks that its
signer still counts, that it names this project, member and role, and that its
hash is the `certificateHash` the relay lists, and approves nothing else. The
attachment's ⋯ has **Open project**, **Change access…** and **Detach…**.

**Change access…** opens the same window for the same project: another scope
(the whole device or one workspace), ceiling, approval setting or end. The
review says when the change widens anything, since members approved before
then need approving again. It signs a new record under the same ID, sends it
with `PATCH /relay/attachments/{id}` and installs the relay's `deviceInstall`.
**Detach…** (after a confirmation) detaches on the relay, which stops
forwarding at once, then removes the record from the device.

On a bound, online device the tab also reads what the device holds
(`GET /api/transport/project-attachments`): a live attachment the device lacks
or holds in another version offers **Install on the device**; one the relay
detached that the device still holds offers **Remove from the device**.

When the device or the relay reports the org frozen, the tab shows both admin
lists signed at the fork revision, each verified from revision 1 in this
browser and named by its admins, with **Follow this list**. Following one
signs every live attachment of the org on the device again, pinned on that
list, and installs them with that list's chain, the first with
`resolveFork: true`; the relay gets the new records too when the list is the
relay's.

### Using projects

- The device switcher lists the devices the reader reaches through projects
  (`projectDevices`), one group per project, after those shared with them,
  each marked with project, org and owner; one waiting for its owner's
  approval is not listed. A workspace attachment opens that workspace. Past
  three projects the group is one **Projects…** entry.
- The Devices page lists them under **Through projects**, each "via Web ·
  Acme" with its owner and the reader's access, and **Open**; one waiting for
  approval says only that a device waits for its owner.
- `/desktop/projects/{projectId}` shows the project, its org, the reader's
  role, its attached devices (device, owner, scope, ceiling, the reader's own
  access and **Open**; for the reader's own devices a link to their Access tab)
  and its members, as the visibility rules allow: an org member outside the
  project sees only its name. Admins also get **Detach…** on others' devices
  (their signed `attachment` revocation) and a link to manage members. The
  relay's member-added notifications link here; the notification bell shows
  them with a project icon instead of a thread status mark, worded in the
  reader's language from the entry's parts.
- A thread header shows the project: a member sees the project they reach the
  device through (`via` in `GET /relay/access`), and the device's owner sees
  each project whose live attachment covers the thread's workspace, so the
  owner always knows others can read it.

### Channels and project mail

The org's **Projects** tab has **Messaging between projects** below the
projects. Admins see every channel (live first, then revoked and closed ones)
and **Open channel…**, greyed with the reason when the org is frozen or has
fewer than two open projects. The window asks for two projects and a direction:
**Both ways**, or **Only A → B**, which says that B cannot answer because a
one-way channel carries no replies. The same project twice, or a live channel
with the same projects and direction, cannot be signed (the relay's
`channel_exists`); `channel_limit` and other refusals show on the error mark.
**Sign and open** signs the [project channel](#records) with the reader's
account key as an admin of the verified head, naming that revision; `both`
names the projects in ascending ID order and `aToB` keeps the order chosen.
Each row's ⋯ has **Revoke channel…**, which signs a `channel` revocation after
a confirmation. A channel whose signer no longer counts (checked against the
verified chain, from the org state's `channels`) says so and offers **Sign
again**, which revokes it and opens the same channel under the reader's key.
Members see only the live channels of their projects, without controls.

The project page has **Messaging**: which projects this project's threads can
write to and in which direction ("Both ways with API", "Writes to Docs" or
"Receives from Ops", one-way ones marked as carrying no replies), from the
relay's channel list. The threads a thread can reach are not listed in the
browser: the directory and each target's thread list come from the devices,
end to end encrypted to the sending device, and `pockymoe project threads` on
that device shows them. Listing them here would need a new owner route that
puts other accounts' thread titles in front of the browser for a choice the
agent makes on the device anyway.

A thread's owner sees **Project mail** in its header when another account's
thread has written to it: a mail icon with the unread count (only the icon on
a phone), which opens a window with each message, newest first, from the
device's owner-only `GET /api/threads/{id}/project-mail` (read-only, at most
50, the same exposure as `pockymoe inbox` on the device; reading it there
marks nothing read). Each message is framed apart from everything else in the
thread and names its kind, subject, time, the sender's label, the device's
name and the project; `verified: false` (an unbound receiving device, where the
relay named the sender) shows **Not verified** with what that means. The text
is plain React text: no Markdown, no links, nothing that navigates. The reply
address (`project:DEVICE/THREAD`) has a copy button. A project member who
reaches the thread does not see it (the route is `owner_only`). A mail wake
names project mail by its sender only ("project mail from DEVICE/THREAD"),
never quoting it.

### The relay operator

The admin console's Organizations section lists orgs, creates one naming its
first admin and disables or enables one ([relay admin](relay-admin.md#organizations)).

## Project messaging

Threads on devices attached to the same project can put **passive inbox
messages** in each other's inboxes, across devices and accounts. Between two
projects of one org this is off until an admin opens a channel; between orgs it
never works. Nothing else crosses: no task, queue, direct or steer delivery, no
completion notifications, no reads of another person's threads, no files. A
message lands in the target thread's inbox, which its agent reads at its next
checkpoint ([thread interaction](thread-interaction.md#peer-communication-policy-and-inbox-snapshots)).

It is a separate path from the same-owner [cross-device peer](cross-device-peer.zh.md):
its own tunnel frames, its own route prefix `/api/project-peer/`, its own
caller identity (`projectPeer`, never `peer`), and none of the same-owner
rules or exemptions (peer access, `peer_source_shared`'s handshake and export
exemptions, the reply contact) apply to it. On the device such a request never
reaches the HTTP router; the tunnel hands it to the project messaging handler,
which knows only the three routes below. The attachment is the owner's opt-in;
the same-owner peer access switch does not apply.

Code: `pockymoe_protocol::org::{verify_project_sender, project_route}` (the
records half of the check; tests in `org_tests.rs`), `crates/relay/src/project_peer.rs`
(channels, directory and routing; tests in `project_peer_tests.rs`),
`crates/supervisor/src/project_peer.rs` (receiving, the target check and
sending; tests in `project_peer_tests.rs`), `projects::messaging_view` (the
device's verified records), `secure_transport::client::Route` (the encrypted
transport on either path) and `crates/cli/src/{threads,projects}.rs`.

### Who takes part

A device takes part in a project when it has a live attachment to it and its
owner is a live member of that project (viewer or contributor). A thread
**sends as** project P when its workspace is covered by the sending device's
live attachment to P; it **receives as** project Q when its workspace is covered
by the receiving device's live attachment to Q. P may reach Q when P = Q, or a
live channel lets P reach Q: `both` either way, `aToB` only from `projectA` to
`projectB`. A one-way channel carries no answers back; admins open `both` for
conversations. Isolated devices and workspaces ([agent isolation](agent-isolation.md))
receive nothing; an isolated device does not even answer the key handshake.

**Owner approval.** "New members need my approval" (`requireApproval`) is the
receiving owner's control over who reaches their device, so it applies to the
attachment that would receive: such an attachment takes mail only from a
member of its own project whose exact current certificate the owner approved
for it (an [owner approval](#records)), and nothing over a channel, since an
approval names a certificate of the attachment's own project. The sending
attachment's setting does not apply to what it sends (it governs who reaches
that device); an answer coming back is checked against it as the receiving
attachment. The relay leaves such routes out of the directory and does not
route them; a bound device checks the approval itself
(`project_peer_approval_required`).

### Channels on the relay

- `POST /relay/orgs/{orgId}/channels {channel}` (an admin): the admin-signed
  [project channel](#records), signed by the caller's own key as an admin of the
  roster head and of the revision it names, joining two open projects of this
  org, in an enabled, open org that is not frozen, under a new `channelId`,
  dated at most five minutes ahead. An exact repeat of a live channel (same
  projects and direction) is refused (`channel_exists`); an org holds at most 256.
- `GET /relay/orgs/{orgId}/channels`: admins get every channel with its record
  and status (`live`, `revoked`, `closed`); a member gets the live channels of
  the projects they are in (IDs, project names, direction), nothing more.
- `DELETE /relay/orgs/{orgId}/channels/{channelId} {revocation}` (an admin) stores
  their signed `channel` revocation, as `POST /relay/orgs/{orgId}/revocations`
  does. The relay stops routing over the channel at once.
- Every change is in the audit (`channel.opened`, `revocation.stored`) and pushes
  the org state. The org state carries `channels`: to a device, those with one
  of its attached projects; to a member, those of their projects; to an admin,
  all. A device's org state also carries the membership revocations of the
  projects a channel links to its own, so a member removed from a sending
  project is refused by the receiving device too.

### Directory

The sending device asks its relay with the tunnel frame
`{"type": "project-peer.directory", "requestId"}` and gets
`project-peer.directory.result`:

```json
{"projects": [{"projectId", "projectName", "orgId", "attachmentId", "scope", "workspaceId"}],
 "routes": [{"deviceId", "deviceName", "ownerUsername", "online",
             "projectId", "projectName", "fromProjectId", "fromProjectName", "channelId"}],
 "sourceShared": false}
```

Within one project a route names the device's owner and whether it is online,
as the project's members already see. Across a channel it names only the
device and the project (no `ownerUsername`, no `online`): the people of a
linked project are not members of the sender's.

`projects` are its own live attachments it may send as; `routes` are the other
devices it may reach, one per (sending project, receiving project). The thread
list itself comes from each online target, end to end encrypted: an encrypted
`POST /api/project-peer/threads {fromProjectId}` answers
`{"threads": [{"threadId", "title", "workspaceId", "workspaceLabel", "projectId"}]}`,
the target's open top-level threads (no delegates; at most 200, newest first) in workspaces its
attachments to the reachable projects cover. Nothing else about them is
exposed: no status, history, paths or files.

### Sending

`POST /api/project-peer/send` (encrypted to the target):

```json
{"fromProjectId", "threadId", "fromThreadId", "text", "kind": "status" | "result" | "question",
 "subject", "inReplyTo", "clientRequestId", "proof"}
```

Text is at most 16 KiB and the subject 120 characters; delivery is always
`inbox`. The receipt is the inbox receipt (`delivery: "inbox"`, `messageId`).
There is no outbox: an offline target or relay fails the send, and the sender
retries with the same `clientRequestId`.

Relay frames: `{"type": "project-peer.request", "requestId", "targetDeviceId",
"fromProjectId", "payload"}`, answered by `project-peer.response` like
`peer.response`; the target receives a `relay.request` with the relay's
`projectPeer` object instead of `peer`:

```json
{"deviceId", "deviceName", "userId", "ownerUsername", "orgId", "fromProjectId",
 "targets": [{"projectId", "attachmentId", "scope", "workspaceId"}]}
```

`payload.path` must be one of `GET /api/project-peer/transport/key`,
`POST /api/project-peer/threads` and `POST /api/project-peer/send`, literal,
encrypted except the key handshake, with the same header filter as peer
requests.

### What the relay checks

It routes only; for a bound device it can withhold, never widen. For each
request and directory entry: the source device is the tunnel's own, its owner
enabled; the source has a live attachment to P and its owner a live membership
of P (a counting certificate naming their current key, not revoked); the target
has a live attachment to some Q and its owner a live membership of Q; same org,
with a genesis, enabled, open and not frozen; P = Q or a live channel lets P
reach Q; and the source is not shared for control through shares or access
grants (`project_peer_source_shared`; project contributors do not count, they
are the project). Limits per source device: 60 requests a minute
(`429 rate_limited`), 20 directory frames a minute, 32 in flight, bodies of at
most 256 KiB (`413 payload_too_large`). Refusals: `404 project_peer_unreachable`
(no such route, including other orgs, other owners' unattached devices and
missing or revoked channels), `503 device_offline`, `504 timeout`,
`403 project_peer_forbidden` (path, method, plaintext, a disabled owner) and
`403 project_peer_source_shared`. The directory reports `sourceShared` so a
sender can tell why it may list but not send.

### How the sender proves who it is

Every encrypted request of a bound sender carries `proof`
`{certificate, attachment, membership}`: its device certificate, its
attachment to P and its owner's membership certificate in P, all signed records
it already holds, and the headers `x-rcd-peer-device` and
`x-rcd-peer-signature`, its identity key's signature of
`pockymoe-project-peer-request-v1\n{deviceId}\n{aad}\n{B64(SHA256(ciphertext))}`.

### What the receiving device checks

A strict (bound) receiving device trusts none of the relay's claims and checks,
itself, §5.6 of the design:

1. the relay's `projectPeer.deviceId`, the signature header, the device
   certificate and the attachment name the same device;
2. it holds a verified roster chain for the attachment's org, the org of its
   own live attachments, neither closed nor frozen;
3. the membership certificate verifies against that chain as a new grant (its
   signer an admin of the head and of the revision it names), names P and the
   attachment's owner key, and no revocation it holds ends it;
4. the attachment verifies under that key (the key's ID matches its public
   key), contains a pin the chain holds, is not expired, and no attachment or
   project revocation ends it;
5. the device certificate verifies under the same key and its identity key
   verifies the request signature;
6. P = Q, or a channel it holds verifies, is not revoked and lets P reach Q;
7. its own attachment to Q is live, covers the target thread's workspace and,
   with `requireApproval`, approves the sender (above); the thread is one the
   directory would list: open, top-level, its workspace not isolated;
8. for `send`: inbox only, the kinds above, no notification or attachments,
   a sending thread ID of letters, digits, `-` and `_` (at most 128), the size
   limits, at most 30 messages a minute and 300 an hour from one sending device
   (`429 rate_limited`), and at most 200 unread project messages in the thread
   and 50 from one sender there (`429 project_peer_mailbox_full`). A sender is
   the sending device and, on a bound device, also the verified member: mail
   counts against both, so neither new sending thread IDs nor the member's
   other devices get past it. The limits are counted from the stored mail, so
   a restart does not reset them, and counting and storing happen under one
   lock, so concurrent requests cannot overshoot them.

Refusals, all `403` unless noted: `project_peer_proof_required` (no proof),
`project_peer_refused` (conditions 1 to 5; the message carries the protocol
code, such as `project_peer_member_mismatch`, `org_signer_not_admin`,
`org_revoked`, `org_mismatch` or `org_frozen`), `project_peer_not_attached`
(this device has no live attachment), `project_peer_no_channel` (6),
`project_peer_approval_required` (7), `404 thread_not_found` for every thread
the directory would not list (unknown, closed, a delegate, an unattached or
isolated workspace: one answer, so a sender learns nothing more),
`peer_access_disabled` (an isolated device), `project_peer_operation_forbidden`
(8: another delivery, a task, notifications, attachments or any other field),
`400 project_peer_invalid` (sizes, missing or malformed fields),
`429 rate_limited` and `429 project_peer_mailbox_full`. A
refusal stores nothing. An unbound sender has no proof, so a strict device refuses it; a bound
sender verifies the target the same way (the descriptor of
`GET /api/project-peer/transport/key` carries `certificate` and `projectProof`
`{attachments, memberships}` for the projects in `targets`) and refuses an
unverifiable or unbound target (`project_peer_target_unverified`). Revocations
of another account's devices do not reach this device; the relay stops routing
a removed device, and admins end an attachment everywhere with a revocation.

An **unbound** receiving device holds no records, so the relay decides: it
accepts the `projectPeer` object as is and only checks that the thread's
workspace is one of `targets`, that nothing is isolated, and the send rules.

### Attribution and replies

The message is stored with `fromDeviceId`, `fromDeviceName` (the relay's name
for the device, without control characters, quotes or brackets, at most 64
characters), `fromThreadId: "project:{deviceId}/{threadId}"`, the same
`replyTo`, and `fromProject` `{orgId, projectId, userId, label, verified}`. On
a strict device `label` and `userId` come from the verified membership
certificate (`verified: true`); on an unbound one from the relay
(`verified: false`). A sender line reads
`DEVICE/THREAD (device "NAME", LABEL in project PROJECT_ID)`, with
`, unverified: named by the relay` for `verified: false`. The receiver replies
the same way, to the message's `replyTo`, which works when its own project may
reach the sender's (`both` channels, or the same project).

### In the inbox

Mail from another account is read when the receiving agent reads its inbox,
and only then. The inbox was built for one owner's threads, so project mail is
kept apart:

- **No turn by itself.** It is never enrolled in inbox reminders and never
  queues a continuation. A reminder that runs for the owner's own mail neither
  counts nor quotes it.
- **No text in prompts.** The unread notice added to a turn and mail-wake
  previews show its kind and where to read it, never its subject or text.
- **Its own sender ID.** `fromThreadId` is the namespaced
  `project:DEVICE/THREAD`, which never equals a thread of this device, and the
  retry keys are `cli:request:{targetThread}:project:{device}:{senderThread}:{key}`. So it
  never satisfies a wait, wake, ask, supersede, filter or retry keyed on a
  local thread.
- **Waits and wakes see it only by name.** `inbox wait` and `--wake` match it
  only when their filter names its sender (`--from-thread project:DEVICE/THREAD`,
  the message's `replyTo`) or `--in-reply-to` a message that is in no local
  mailbox (the question this thread sent to a project thread). Unfiltered or
  kind-only waits ignore it, and it never answers a local question.
- **Bounded.** The caps above, and unread project mail is deleted after 14
  days (acknowledged mail follows the usual 30-day retention).
- **Its owner sees it.** The thread's owner reads it in the Web, read-only,
  through the owner-only `GET /api/threads/{id}/project-mail`
  `{threadId, messages: [{id, kind, subject, text, createdAt, readAt, acknowledgedAt, inReplyTo, replyTo, fromThreadId, fromDeviceId, fromDeviceName, fromProject}]}`
  (newest first, at most 50; [the Web](#channels-and-project-mail)).

### Known limits

- **Device revocations of the sending account are not in the org state.** A
  device its owner removed ("Remove device") keeps its device certificate, and
  bound receiving devices accept it until an admin revokes its attachment
  (an `attachment` revocation) or the relay stops routing it. The relay does
  stop at once for a device it deleted. (Follow-up issue.)
- **The device ID is the relay's word.** The signature binds a request to the
  device certificate the proof carries, and the membership names the account,
  but the device ID in that certificate is whatever its owner signed: a relay
  colluding with a project member can deliver that member's mail with any
  device ID and name. `fromProject.label` and
  `userId` (on a bound device) are verified; `fromDeviceId` and
  `fromDeviceName` are not more than the relay's claim.
- **An answer to a question stored elsewhere is anyone's.** A project reply
  whose `inReplyTo` names a message in no local mailbox (the question this
  thread sent to a project thread) satisfies `inbox wait --in-reply-to` from
  any project sender, not only the thread that was asked. The ID is a random
  UUID that only the asked device and the asker hold, so it has to leak first;
  name the sender too (`--from-thread project:DEVICE/THREAD`) to rule it out.

### Command line

| Command | Does |
| --- | --- |
| `pockymoe project threads [--project ID]` | The reachable threads: `{threads: [{target, deviceId, deviceName, owner, projectId, projectName, fromProjectId, threadId, title, workspaceLabel}], unreachable: [{deviceId, deviceName, reason}]}`; `target` is what `thread send` takes |
| `pockymoe thread send project:DEVICE/THREAD --text T [--kind status\|result\|question] [--subject S] [--in-reply-to ID]` | One passive inbox message, from the calling thread (or `--from THREAD` with the machine credential); `--delivery` other than `inbox`, `--attach` and `--notify-on-complete` are refused |

`DEVICE` is the relay device ID or its name in the directory. The sending
project is the one whose attachment covers the calling thread's workspace and
reaches the target; `--project ID` on `project threads` limits the listing.
