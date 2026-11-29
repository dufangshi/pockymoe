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
`apps/supervisor-web/src/lib/orgProtocol.ts` (signing inputs, hashes and
signature checks). Interop vectors are the `org` section of the three shared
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
| Org revocation | An admin | `{version, orgId, kind: "membership" \| "attachment" \| "project" \| "channel", subjectId, revokedAt, rosterRevision, signerAccountKeyId, signature}` |
| Project channel | An admin | `{version, channelId, orgId, projectA, projectB, direction: "both" \| "aToB", createdAt, rosterRevision, signerAccountKeyId, signature}` |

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
all of its attachments, memberships and channels end); `channel`: `channelId`.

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
grant rows, so access from projects and from shares is a union, and
`access_allows` applies its fixed rules unchanged (no terminal, owner-only
routes stay owner-only). Being an org admin gives no access by itself. A closed
org gives nothing.

## The relay

The relay keeps orgs, members, invitations and projects, and stores every
signed record verbatim after verifying it with the same rules
(`pockymoe_protocol::org`), so browsers and devices can verify it again.
Membership gives no access to any device yet: attachments and the access they
give are not part of the relay so far.

Code: `crates/relay/src/orgs.rs` (tables and routes; tests in `orgs_tests.rs`)
and `crates/relay/src/admin/orgs.rs` (the operator's routes).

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
   otherwise). They become the org's first member, an admin.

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
org. `role` and `projects` are what the admin intends: an invitee always joins
as a member, and admins then sign a roster revision or membership
certificates.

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
   with `POST …/approve {safetyCode}`, the invitee's code, required in the same
   way. A key that changed since acceptance is refused (`account_key_changed`).
   The invitee becomes a member whose confirmed account key is that key.

`POST …/decline` (invitee) and `DELETE /relay/orgs/{orgId}/invitations/{id}`
(admin) end an invitation. `POST /relay/orgs/{orgId}/members/{userId}/confirm
{safetyCode}` lets an admin confirm a member's current key again, for example
after the member started their account over.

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
attachment and channel revocations are kept for devices. Per subject the newest
`revokedAt` is kept; an org holds at most 4096.

### What each person sees

| Who | Sees |
| --- | --- |
| Org member | The org, its member list (username and role), every open project's name and their own role in it, the roster chain, fork evidence, revocations and their own certificates (`GET /relay/orgs/{orgId}/state`). The members of projects they are in (username and role) |
| Org admin | Also members' confirmed account keys, invitations, closed projects and member counts, every certificate, and the audit |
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
stored. Entries hold IDs, roles, revisions and booleans only, never safety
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

They are created when missing and change no existing table. User references
cascade or are set to null, so deleting an account never fails because of an
org.
