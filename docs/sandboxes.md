# Org sandboxes

An org sandbox is a device that an org owns and assigns to one member, the
assignee. When it runs on Dokploy, an org admin's always-on device, the
provisioner, holds the Dokploy connection and manages its container. The
assignee signs in to harnesses with their own accounts. The org attaches the
sandbox to its projects.

**Partly available.** The signed records, the provisioner's Dokploy
provider, the sandbox image and the relay's side
([wire contract](#relay-and-device-wire-contract)) exist. No device endpoint,
Supervisor sandbox mode or Web page acts on them yet, and a device refuses
`sandbox` and `provisioner` revocations (`org_record_invalid`).

## Records

Code: `crates/protocol/src/org.rs` (records, signing inputs and rules; tests in
`org_tests.rs`) and `apps/supervisor-web/src/lib/orgProtocol.ts` (the same
inputs and rules for the browser; tests in `orgProtocol.test.ts`). Interop
vectors are the `org.provisioner`, `org.provisionerRevocation`, `org.sandbox`
and `org.negative.sandboxHandOffChangingProjects` entries of the three shared
fixture files listed in [account key trust](account-key-trust.md).

The records follow the conventions of the other org records
([orgs and projects](orgs-and-projects.md#conventions)): `version: 1`, camelCase
JSON, at most 8 KiB, and a signing input made of the domain line and the fields
joined with `\n`, with `-` for an absent value. For these records every key
must be present, absent values included (as `null`), and no other key is
allowed; text with a lone UTF-16 surrogate is refused. Rust and the browser
refuse the same JSON.

| Record | Signed by | Shape |
| --- | --- | --- |
| Provisioner delegation | The provisioner's owner, an admin | `{version, orgId, deviceId, ownerAccountKeyId, rosterPin: {revision, rosterHash}, connectionLabel, createdAt, signature}` |
| Sandbox record | An admin, or the previous revision's assignee for a hand-off | `{version, orgId, sandboxId, deviceId, provisionerDeviceId, revision, prevHash, rosterPin, assignee, projects: [{attachmentId, projectId, ceiling, requireApproval}], spec: {preset: "small" \| "medium" \| "large", cpuMillis, memoryBytes, pids, nofile, image}, issuedAt, signerAccountKeyId, signature}` |
| Org revocation, `kind: "sandbox"` | An admin, or the assignee of the named revision | The org revocation shape; `subjectId` is `{sandboxId}/{revision}` |
| Org revocation, `kind: "provisioner"` | An admin | The org revocation shape; `subjectId` is the delegation's `provisionerHash` |

Field shapes beyond the shared ones:

| Field | Shape |
| --- | --- |
| `sandboxId`, `projects[].attachmentId` | B64 of 16 bytes |
| `deviceId`, `provisionerDeviceId`, `connectionLabel`, `spec.image` | 1 to 256 bytes, no control characters, not `-` |
| `revision` (sandbox) | 1 to 2^53 − 1; in a revocation subject, decimal without leading zeros |
| `prevHash` | `null` for revision 1, otherwise B64 of 32 bytes |
| `assignee` | An account, `{userId, label, accountKeyId, accountPublicKey}` |
| `projects` | At most 16, no repeated `projectId` or `attachmentId`; `canCreateThreads` needs `threadAccess: "control"` |
| `spec.cpuMillis` | 100 to 1024000 (thousandths of a CPU) |
| `spec.memoryBytes` | 64 MiB to 1 TiB |
| `spec.pids` | 16 to 65536 |
| `spec.nofile` | 64 to 1048576 |
| `createdAt`, `issuedAt`, `revokedAt` | When a verifier first accepts the record, no later than its clock plus 5 minutes; stored records are not checked against the clock again |

`provisionerDeviceId` and `spec` are both set, or both `null` for a sandbox that
no provisioner deploys. The `spec` limits are those of
[Dokploy environments](environments.md), with CPU as an integer so that no
floating-point value is signed. `spec.preset` names the size the admin chose.
The limits may be lower than the preset, because the Dokploy connection caps
them.

Each project entry is an org-managed, whole-device attachment.
Its `attachmentId` is what `attachment` revocations and owner approvals name,
as for an attachment the device owner signs.

### Signing inputs

| Record | Input |
| --- | --- |
| Provisioner delegation | `pockymoe-org-provisioner-v1\n{orgId}\n{deviceId}\n{ownerAccountKeyId}\n{rosterPin.revision}\n{rosterPin.rosterHash}\n{connectionLabel}\n{createdAt}` |
| Sandbox record | `pockymoe-org-sandbox-v1\n{orgId}\n{sandboxId}\n{deviceId}\n{provisionerDeviceId\|-}\n{revision}\n{prevHash\|-}\n{rosterPin.revision}\n{rosterPin.rosterHash}\n{assignee.userId}\n{assignee.label}\n{assignee.accountKeyId}\n{assignee.accountPublicKey}\n{projectCount}`, then `\n{attachmentId}\n{projectId}\n{threadAccess}\n{workspaceAccess}\n{canCreateThreads}\n{requireApproval}` for each project in record order, then `\n{preset}\n{cpuMillis}\n{memoryBytes}\n{pids}\n{nofile}\n{image}` or `\n-` without a spec, then `\n{issuedAt}\n{signerAccountKeyId}` |

`recordHash = B64(SHA256(sandbox signing input))` and
`provisionerHash = B64(SHA256(provisioner signing input))`.

## Verification rules

**Provisioner delegation.** The owner must be an admin of the pinned roster
revision and of the chain's head, and the chain must contain the pin. A
provisioner therefore acts for the org only while its owner is an admin. The
check returns the owner's roster entry. An org has one provisioner: among the
delegations that verify (with the clock bound for delegations from elsewhere,
such as the relay; without it for ones the verifier stored), that no admitted
`provisioner` revocation ends and whose device certificate verifies under the
owner's key (the verifier supplies that check), the one with the highest
`createdAt`, and on a tie the lower `provisionerHash`. Designating another
device replaces the previous one.

A `provisioner` revocation is admitted only from an admin of the head, so a
removed admin cannot end the current provisioner. Once admitted it is a
tombstone keyed by `(orgId, provisionerHash)`; the selection takes only
tombstones, never unverified revocations.

**Sandbox revision on its own.** An admin-signed revision verifies by itself.
Its signer must be an admin of the pinned revision and of the head, and the
chain must contain the pin. Like other grants, it is refused once the org is
closed, and newly refused while the org is frozen. Revision 1 must verify this
way. When an admin is removed, the sandbox records they signed stop verifying
until another admin signs a new revision, as their membership certificates do.

**History.** Each revision names the one before it in `prevHash`. A verifier
holds a history: the revisions from the newest admin-signed one, oldest first.
The first must verify on its own. Each later one must be the next revision,
name the one before it, keep the `orgId`, `sandboxId` and `deviceId`
(`sandbox_record_mismatch`), and not go back in `issuedAt`. It is either
admin-signed or a **hand-off**: signed by the previous revision's assignee,
giving the sandbox to another account key (`assignee.accountKeyId` must
change) and changing nothing else (`sandbox_handoff_invalid`); the pin,
projects, spec and provisioner stay as they are. A history holds at most 64 revisions, so at
most 63 hand-offs follow an admin-signed revision (`sandbox_history_full`).
The whole history is verified again against the current chain every time a
revision is offered, so a history whose admin was removed takes no hand-off.

**Next revision.** Offered a record, a verifier:

- refuses a revision below its history (`sandbox_record_stale`);
- at a held revision, keeps the same record (re-signed content included).
  Only an admin-signed record replaces a held one, dropping what followed it:
  it always replaces a hand-off, and replaces a held admin record only if its
  `recordHash` is lower. Anything else is refused (`sandbox_record_conflict`);
- treats a validly signed second hand-off at a revision it holds as a hand-off
  as a **hand-off fork**: the previous assignee signed two. It keeps the held
  record and freezes hand-offs for that sandbox (`sandbox_handoffs_frozen`)
  until an admin signs a newer revision. The head's assignee can still revoke.
  A forged alternative is only refused and freezes nothing;
- takes a higher admin-signed revision on its own, even if it skips revisions
  or names another branch, starts a new history with it and lifts a freeze;
- otherwise takes a hand-off that directly follows the head.

The provisioner and the device store the freeze flag with the history and
clear it only when an update returns `Advanced` with `handOffsFrozen: false`
for an admin revision. A residual, low risk remains: a former assignee who
sends rival hand-offs to different verifiers can leave them holding different
heads until an admin signs a newer revision.

Admin tooling always signs the head's revision plus one and never re-signs a
revision it already signed. Two admin records with one revision then come only
from two admins acting at once, and every verifier keeps the lower hash.

**Sandbox revocation.** `subjectId` is `{sandboxId}/{revision}`. It verifies
when it is signed:

- by an admin of `rosterRevision`, who must also be an admin of the head when
  the revocation is new, so a removed admin cannot close a sandbox; or
- by the assignee of the verifier's held head, naming that head's revision
  (the history is verified against the chain, without the org gate, so this
  also works while the org is frozen). Whoever lost the sandbox, by their own
  hand-off or by an admin's reassignment, cannot revoke it. A closed org has
  ended every sandbox record already, so there is nothing left to revoke.

A verifier that accepts one keeps it as a tombstone keyed by
`(orgId, sandboxId)`, even if a newer revision arrives later: it is not checked
again, and every later revision and history of that sandbox is refused
(`org_revoked`).

A relay that reorders an assignee's revocation and a concurrent admin
reassignment can make verifiers disagree: those that saw the revocation first
keep the tombstone, the others refuse it because its signer no longer holds the
head. Admins see the tombstone, and can create a new sandbox if they need one.

## What the relay and the provisioner must also check

The records cannot prove these, so whoever takes a record checks them:

- **Hand-off targets.** Before taking a hand-off, the provisioner and the
  relay check that the new assignee is a current member of the org, with the
  key the member confirmed (`check_hand_off_target`, given the members they
  hold).
- **Device IDs.** The relay accepts a record's `deviceId` only for a device it
  allocated to that sandbox and org, so a record cannot claim another device.
- **What a revocation does.** The provisioner checks a `sandbox` revocation
  as above, against its own history, before it acts. A tombstone from the
  assignee makes it stop the container and mark the sandbox closed; it keeps
  the volumes. It deletes the volumes only for an admin's `sandbox`
  revocation, or when an admin confirms the deletion. So an assignee's
  "Delete" stops and closes the sandbox, and removing its data needs an admin.

## Relay and device wire contract

This is what the relay serves for sandboxes and what a provisioner (P) and a
sandbox device exchange with it. Code: `crates/relay/src/sandboxes.rs` (tests
in `sandboxes_tests.rs`). JSON is camelCase. Errors have the relay's usual
shape `{code, message}`; a record the protocol refuses answers its
`OrgError` code (for example `sandbox_record_stale`, `sandbox_record_conflict`,
`sandbox_handoffs_frozen`, `sandbox_handoff_invalid`, `sandbox_history_full`,
`sandbox_record_mismatch`, `sandbox_assignee_not_member`, `org_revoked`,
`org_signer_not_admin`, `org_record_future`). `sandbox_record_stale`,
`sandbox_record_conflict`, `sandbox_handoffs_frozen`, `sandbox_history_full`
and `org_revoked` answer `409`, a bad signature or a signer who is no admin
`403`, the other record errors `400`.

Every route needs a full session of an account with an account key, like the
other org routes. "Admin" is a live admin member of the org; "assignee" is the
live org member a sandbox row is assigned to. Writes that create or change a
signed record also need an enabled, open org with a genesis (`org_disabled`,
`org_closed`, `org_awaiting_genesis`); revocations do not.

### Sandbox view

Routes below answer a sandbox as:

```json
{
  "id": "<sandboxId>", "orgId": "…", "name": "api-bob",
  "provider": "dokploy",
  "deviceId": "<relay device ID>", "deviceName": "api-bob", "online": true,
  "provisionerDeviceId": "<P's device ID>|null", "provisionerOnline": false,
  "assignee": {"userId": "…", "username": "bob"} | null,
  "assigneeAccountKeyId": "…|null",
  "recordRevision": 0,
  "record": "<head SandboxRecord>|null",
  "history": ["<SandboxRecord>", "…"],
  "handOffsFrozen": false,
  "revocation": "<sandbox OrgRevocation>|null",
  "providerState": "creating", "providerError": null, "operation": null,
  "status": "<sandboxStatus from the sandbox heartbeat>|null",
  "enrolled": false, "tokenPending": true,
  "createdByUserId": "…", "createdAt": "…", "updatedAt": "…", "deletedAt": null
}
```

`deviceId` is the device the relay allocated to the sandbox; it stays the same
for the sandbox's life, even while the device row is gone (`online: false`).
`record` and `history` are empty until an admin stores revision 1. `history`
is the revisions from the newest admin-signed one, oldest first, verbatim.
`providerState` is `creating` until P reports a state, then the last
`relay.sandbox-state` value. `enrolled` is true once a device certificate for
the sandbox's device is stored on the relay. `tokenPending` is true while
the provisioner has not acknowledged the latest delivery of the device token.

### Routes

| Route | Who | Body and answer |
| --- | --- | --- |
| `GET /relay/orgs/{orgId}/sandboxes` | admin: all, deleted included; member: the live ones assigned to them | `{sandboxes: [view], provisioner: {deviceId, deviceName, ownerUserId, ownerUsername, connectionLabel, createdAt, online, delegation} \| null}` |
| `POST /relay/orgs/{orgId}/sandboxes` | admin, signed in within 10 minutes (`403 reauthentication_required`) | `{id, name, assigneeUserId, provider: "dokploy"}` → `201 {sandbox: view, deviceId}`. Bare-metal (`manual`) sandboxes come later (design PR 9); any other provider answers `400 bad_request`. `id` is B64 of 16 bytes chosen by the browser, `name` 1 to 80 characters, unique in the org (`409 name_taken`). The assignee must be a live member whose confirmed key is their current one (`409 assignee_unconfirmed`); `dokploy` needs a designated provisioner (`409 provisioner_required`). The relay creates the device row (owner = assignee, name = `name`) and its token, which it delivers only to the provisioner ([Device tokens](#device-tokens)) |
| `GET /relay/sandboxes/{id}` | admin, assignee | `{sandbox: view, audit: [entries naming this sandbox, newest first, at most 50]}` |
| `PUT /relay/sandboxes/{id}/record` | admin; the head's assignee for a hand-off | `{record}` → `{sandbox: view, update: "advanced" \| "unchanged", reassigned}`. See below |
| `POST /relay/sandboxes/{id}/device-token` | admin, assignee | `{}` → `{deliveryId, provisionerDeviceId}`: deliver the device's current token to the provisioner again, under a new delivery ID (`409 provisioner_required`, `409 sandbox_unassigned`). No token is answered |
| `DELETE /relay/sandboxes/{id}` | admin, assignee | `{revocation}` (a `sandbox` revocation) → `{id, deletedAt}` |
| `PUT /relay/orgs/{orgId}/provisioner` | admin, for a device they own | `{delegation}` → `{provisioner}` |
| `DELETE /relay/orgs/{orgId}/provisioner` | admin | `{revocation}` (a `provisioner` revocation of the stored delegation) → `{ok: true}` |
| `POST /relay/orgs/{orgId}/revocations` | admin | Also takes `sandbox` and `provisioner` revocations, with the same checks as the two routes above |

**Storing a record** (`PUT …/record`). The relay checks, in this order:

- the signer is the caller (`403 signer_not_caller`);
- `orgId`, `sandboxId` and `deviceId` are the sandbox's: the device the relay
  allocated to this sandbox and org (`409 sandbox_device_mismatch`);
- for an admin-signed record of a `dokploy` sandbox, `provisionerDeviceId` is
  the org's designated provisioner, and `spec` is set
  (`409 provisioner_mismatch`);
- every project is an open project of the org (`404`, `409 project_closed`)
  and no attachment ID is used by another attachment (`409 attachment_exists`);
- the assignee is a live member with the key an admin confirmed
  (`check_hand_off_target`; `400 sandbox_assignee_not_member`), for hand-offs
  and admin revisions alike;
- the protocol: revision 1 with `verify_sandbox_record`, later ones with
  `verify_sandbox_update` against the stored history, the stored tombstone and
  the stored freeze flag, all with `Admission::New`.

A validly signed second hand-off at a held revision answers
`409 sandbox_record_conflict` and sets the freeze flag; the rival record is
kept as fork evidence (at most 8). The relay takes hand-offs only from the
head's current assignee, so this happens when a sandbox comes back to someone
who handed it off and they sign another hand-off of an earlier revision. An
admin revision that the protocol takes clears the flag and the evidence.

When the record gives the sandbox to another account (another `userId` or
`accountKeyId` than the row's), the relay, in the same transaction, sets the
device row's owner to the new assignee (re-creating the row with the same ID
if the previous assignee's account was deleted), rotates the device token,
deletes its stored device certificate copy and the owner approvals of its
org-managed attachments, and closes the device's tunnel. The answer then has
`reassigned: true`; the new token goes to P only ([Device tokens](#device-tokens)),
and P uses it for the redeploy the browser asks for with
`PUT /api/transport/sandboxes/{id}/record`. A reassignment needs a sign-in
within 10 minutes, as creating does. From then on the previous assignee has no
access to the sandbox device or to P.

**Deleting.** The revocation must name this sandbox; the relay verifies it with
`verify_sandbox_revocation` against its stored history (`Admission::New`), so
an admin of the head or the assignee of the stored head revision can delete,
the signer being the caller. It stores the tombstone keyed by
`(orgId, sandboxId)`, deletes the device row (the token, the certificate copy
and the org-managed attachments go with it), keeps the sandbox row with
`deletedAt`, and pushes the org state. A second revocation of a tombstoned
sandbox answers `409 org_revoked`. The browser sends the same revocation to P
(`DELETE /api/transport/sandboxes/{id}`) so it stops the container.

**Hand-offs** are limited to 6 accepted per sandbox per hour
(`429 rate_limited`), so histories stay short; admin revisions are not.

**Designating P.** The delegation must be signed by the caller
(`ownerAccountKeyId`), name a device the caller owns that is not a sandbox and
reported the `sandbox-provisioner` capability (`409 device_update_required`),
and verify with `verify_provisioner` (`Admission::New`). A device provisions
for one org at most (`409 device_in_other_org`). The relay keeps one
delegation per org: the new one replaces the stored one only if
`current_provisioner` over both picks it (`409 provisioner_stale`).
Designating another device rotates every live sandbox's token (owners
unchanged), so the previous provisioner's copies stop working, and queues the
new ones for the new device; a first designation queues the current ones.

The relay honours a designation only while its owner is a live admin of the
org whose confirmed key is the delegation's `ownerAccountKeyId` and still owns
the device. Once that stops (the owner is demoted, removed or changes key, or
gives up the device), P loses the `sandbox` source, its state frames and token
acknowledgements are ignored and it is no longer sent the org's sandboxes at
once; the next org-state push retires the designation (`provisioner.lapsed`
in the audit, no actor), rotates every sandbox token and tells the former
device. An admin designates a new provisioner. A
`provisioner` revocation must name the stored delegation's `provisionerHash`
(`409 revocation_mismatch`) and verify with `verify_provisioner_revocation`
(`Admission::New`); removing P also rotates every sandbox token. The relay
keeps it as a tombstone keyed by
`(orgId, provisionerHash)` and refuses that delegation again (`409 org_revoked`).

### Forwarding to P

Lifecycle requests go to P through the ordinary device API,
`/relay/devices/{P}/api/transport/sandboxes…`, encrypted and signed by the
browser like any device request; the relay sees only the method and path. For
P's device, admins of the org P is designated for and assignees of its live
sandboxes get the access source `sandbox`, which allows exactly:

| Method and path | Admin | Assignee |
| --- | --- | --- |
| `GET /api/transport/key` (P's signed recipient key) | yes | yes |
| `POST /api/transport/browser`, encrypted (registration) | yes | yes |
| any method, `/api/transport/sandboxes` and `/api/transport/sandboxes/{id}[/…]` | yes | `GET /api/transport/sandboxes`, and `/api/transport/sandboxes/{id}[/…]` only for their own sandboxes |
| anything else | `403 forbidden` | `403 forbidden` |

Paths must be literal: no `%`, `\`, empty, `.` or `..` segments. P's owner
keeps owner access. The relay also lets these callers read P's device
certificate (`GET /relay/devices/{P}/certificate`). `GET /relay/access` for P
answers `source: "sandbox"` with `kind: "sandbox"`. The org must not be
disabled by the operator. P checks every request itself; the relay's rule is
only the outer fence. After P answers a lifecycle request with a 2xx, the
relay records `sandbox.start`, `sandbox.stop`, `sandbox.rebuild`,
`sandbox.update` or `sandbox.delete` in the org audit with the caller as the
actor (`POST …/{id}/start|stop|rebuild`, `PUT …/{id}/record`,
`DELETE …/{id}`).

The sandbox device itself is reached as today: its assignee is its relay owner
and gets owner access while they are a live member of the org, the org is not
disabled and the sandbox is not deleted; project members reach it through its
org-managed attachments.

Every owner-only route checks the same thing (`owns_device`): renaming,
writing the device certificate, public links and previews. Shares and access
grants do not apply to sandbox devices: creating one answers
`409 sandbox_device`, and any that exist give nothing; project membership is
how others reach a sandbox. The device's own setup-token, setup-code and
token-rotation routes (`POST /relay/devices/{id}/setup-token`, `/bootstrap`,
`/token`) answer `409 sandbox_device`, a setup code never redeems a sandbox's
token, and every token mint deletes the device's setup codes. An owner-signed
attachment of a sandbox device answers `409 sandbox_device`: a sandbox is in
projects only through its record.

### Frames

**`relay.sandbox-state`** (P → relay):

```json
{"type": "relay.sandbox-state", "sandboxId": "…", "state": "running",
 "error": null, "operation": "start"}
```

`state` is one of `stopped`, `starting`, `running`, `stopping`, `error`,
`closed`, `deleted` (`SandboxResourceState`, plus `closed`: an assignee's
close, the container stopped and its volumes kept, distinct from `stopped`
and `deleted`); `operation`, optional, one of `create`,
`start`, `stop`, `rebuild`, `reassign`, `delete`; `error`, optional, at most
500 characters without control characters. The relay accepts it only from the
org's currently designated (and honoured) provisioner, for a live (not
deleted) sandbox of that org, at most 60 frames a minute per device, and ignores anything else
without answering. It stores `providerState`, `providerError` and `operation`
and writes `sandbox.state` (or `sandbox.failed` for `error`) to the org audit
when the state changes.

### Device tokens

No route answers a sandbox's device token, to anyone: not the admin who
creates it, not the assignee, not someone handing it off. The relay delivers
it to the org's designated provisioner over P's own tunnel:

```json
{"type": "relay.sandbox-token", "deliveryId": "<uuid>", "orgId": "…",
 "sandboxId": "…", "deviceId": "<the sandbox's device ID>",
 "token": "rcd_…", "recordHash": "<sandbox_record_hash of the head>|null"}
```

and P answers

```json
{"type": "relay.sandbox-token.ack", "deliveryId": "<uuid>"}
```

once it stored the token. Each mint (creating; every reassignment,
including a hand-off; designating another provisioner device, removing the
provisioner and retiring a lapsed one, which rotate every live sandbox's
token) and each re-delivery (`POST …/device-token`, at most 10 per sandbox
per hour, `429 rate_limited`; a first designation) replaces the sandbox's delivery with a new `deliveryId`; a newer one
supersedes the older, whose late acknowledgement is ignored. `recordHash` is
`null` at creation (no record yet) and otherwise names the head the token was
minted or re-delivered for, so P can match it with the record a browser sends
(`POST /api/transport/sandboxes` or `PUT …/{id}/record`, which carry no token
any more). The relay sends a delivery when it is made, if P is connected, and
again each time P's tunnel connects, until P acknowledges it; an
acknowledgement counts only from the org's designated provisioner, for the
current delivery. P keeps only the token of the newest delivery per sandbox.
A deleted sandbox's delivery is never sent. The org audit gets
`sandbox.token_delivered` (P acknowledged, no actor) and
`sandbox.token_redelivered`.

**`relay.heartbeat`** from a sandbox device may carry `sandboxStatus`
(§7.3 of the design): `{enrolled: bool, harnesses: [{id, signIn:
"signedIn" | "needed" | "unknown"}], git: {identity: bool, credentials:
["githubCli" | "ssh" | "credentialHelper" | "savedToken"],
repositories: number}}`, the credential kinds being those of
`GitStateSummary` (`crates/runtime/src/source_control/git_state.rs`). The
relay keeps only these keys and kinds (at most 32 harnesses, IDs up to 64
characters; credential kinds in that order, each once) as the view's `status`; it ignores the
field from any other device.

**`relay.org-state`** (relay → device) and `GET /relay/orgs/{orgId}/state`
gain five keys in each org's state:

```json
{
  "provisioner": {"delegation": {…}} | null,
  "provisionerRevocations": [OrgRevocation, …],
  "sandboxRecords": [{"sandboxId": "…", "history": [SandboxRecord, …],
                      "handOffsFrozen": false, "handOffForks": [SandboxRecord, …]}],
  "sandboxRevocations": [OrgRevocation, …],
  "members": [{"userId": "…", "accountKeyId": "…", "accountPublicKey": "…"}, …]
}
```

At most 4 MiB of histories and fork evidence go into one state; past that
the remaining sandboxes' records are left out and `sandboxRecordsTruncated` is
`true` (`false` otherwise).

Sandbox and provisioner revocations are never in `revocations`, so devices
that predate sandboxes are unaffected. `handOffForks` holds the rival
hand-offs that froze the sandbox; a verifier offers them like any record and
freezes too. `members` are the org's live members whose current account key
is the one an admin confirmed, exactly the list the relay gives
`check_hand_off_target`, so P can run the same check before it takes a
hand-off; the public key is there because the check compares it. No names or
email addresses. Who gets what:

| Receiver | `sandboxRecords` and `sandboxRevocations` | `provisioner`, `provisionerRevocations` | `members` |
| --- | --- | --- | --- |
| An admin (`GET …/state`) | every sandbox of the org | yes | yes |
| A member (`GET …/state`) | the sandboxes assigned to them | yes | empty |
| P, the designated provisioner's device | every sandbox of the org | yes | yes |
| A sandbox device | its own sandbox | yes | yes |
| Other devices | none | no | empty |

The relay pushes the frame to P and to the org's sandbox devices whenever the
org state changes, including after every stored sandbox record, revocation and
designation, and sends it when their tunnel connects. P and sandbox devices
are sent their org even without a project attachment, and may ask with
`relay.org-state.request` for that org. A device takes from it only what
verifies; the relay's copy is never trusted by itself.

### Org-managed attachments

Each project of the stored head's newest admin-signed revision is an attachment
row on the relay (`relay_project_attachments`, linked to the sandbox in
`relay_org_sandbox_attachments`) with the record's `attachmentId`, device,
ceiling and `requireApproval`, the assignee as its owner and the record as its
`record`. A ceiling above read (`threadAccess: "control"`,
`workspaceAccess: "write"` or `canCreateThreads`) needs the assignee's
approval of each member whatever the record's `requireApproval` says, as on
the sandbox device: the row is stored with `requireApproval: true`, so project
access, previews and project messaging through it wait for an owner approval
(`PUT /relay/attachments/{id}/approvals`, `403 owner_approval_pending` until
then). A read ceiling needs none unless the record asks for it. Project access and project messaging use it like any attachment,
while the record's signer still counts (an admin of the pinned revision and of
the head), the sandbox is not deleted and its assignee's key is the one the
record names. The assignee may detach it, an admin revokes it with an
`attachment` revocation, and owner approvals for it are signed by the
assignee (`PUT /relay/attachments/{id}/approvals`, verified against the row as
an attachment of the assignee). It cannot be replaced with an owner-signed
record (`409 sandbox_attachment`); an admin signs a new revision instead, which
adds and removes rows to match. The sandbox device belongs to its org for the
one-org rule even without a project.

### Audit and tables

The org audit (`GET /relay/orgs/{orgId}/audit`, and the 50 newest entries
naming a sandbox in `GET /relay/sandboxes/{id}`) gets `sandbox.created`,
`sandbox.record` (revision, `handOff`, `changed`: `created`, `assignee`,
`projects`, `spec`, `provisioner`, `rosterPin`), `sandbox.reassigned`
(`fromUserId`, `toUserId`), `sandbox.handoff_fork`, `sandbox.token_delivered`, `sandbox.token_redelivered`,
`sandbox.deleted` (`byAdmin`), `sandbox.enrolled` (the first device
certificate stored for the sandbox's device), the lifecycle requests above,
`sandbox.state` and `sandbox.failed` (from `relay.sandbox-state`, no actor),
`provisioner.designated` (`replaced`) and `provisioner.removed`. Entries hold
IDs, revisions, states and booleans only. The relay's security audit gets
`org.sandbox` and `org.provisioner` with the org's ID.

| Table | Holds |
| --- | --- |
| `relay_org_provisioners` | One delegation per org, verbatim, with its device, owner and `provisionerHash`; it goes with the device |
| `relay_org_sandboxes` | Sandboxes: the allocated device ID and the live device row (set to null when it goes), name, provider, provisioner, assignee and key, the history and head, the freeze flag and fork evidence, the provider state, `sandboxStatus`, and when and by whom it was deleted |
| `relay_org_sandbox_attachments` | Which attachment rows a sandbox's record made |
| `relay_org_sandbox_token_deliveries` | Per sandbox, the latest token delivery to the provisioner: its ID, record hash, when it was sent and acknowledged. The token itself is the relay's stored device credential |
| `relay_org_sandbox_revocations` | Tombstones keyed by `(orgId, sandboxId)`, verbatim |
| `relay_org_provisioner_revocations` | Tombstones keyed by `(orgId, provisionerHash)`, verbatim |

User and device references cascade or are set to null. Deleting an
assignee's account deletes the sandbox's device row (its token dies); the
sandbox stays, unassigned, and an admin's reassignment re-creates the device
row with the same ID.

### Peers and the device list

Sandbox devices are left out of their assignee's same-owner peer mesh: a
`peer.directory` does not list them, and a `peer.request` from or to one
answers `403 forbidden`. Project messaging is unchanged; it checks
attachments. In `GET /relay/devices`, a sandbox device has
`sandbox: {sandboxId, orgId, orgName}`. `DELETE /relay/devices/{id}` refuses a
sandbox device (`409 sandbox_device`); it is deleted through its sandbox. A
sandbox neither reads nor appears in its assignee's upstream connection
catalog (`upstream.directory`), and its `pricing.sync` is refused.

## Dokploy provider

`SandboxManager` (`crates/runtime/src/sandbox.rs`) manages sandbox resources on
Dokploy v0.30.6 for the provisioner. It is a library: callers authorize every
request. It shares the Dokploy client, the connection store and the limit
validators with [execution environments](environments.md), but none of their
fencing, same-storage checks or local Docker inspection, because the container
may run on a remote Dokploy server.

**Connection.** A sandbox needs a Dokploy connection with the `sandboxes`
purpose. Its optional `dokployServerId` selects a Dokploy remote server; without
it the sandbox runs on the Dokploy host. While a connection owns sandboxes, its
base URL, Dokploy environment and server cannot change, and the `sandboxes`
purpose cannot be removed.

**Records.** Sandbox records live in the environments sidecar
`<database>.environments/resources.json` under `sandboxes`, with the same
process lock and atomic replacement as environments. Each sandbox has its own
operation lock, so a long deploy blocks neither environments nor other
sandboxes; the budget, the connection purpose and the sandbox identity are
checked inside the atomic write that depends on them. They keep
the relay device token, the deployment settings and the escrowed enrolment
secret. Responses (`SandboxResourceDto`) contain none of them. Errors redact the
Dokploy key, the device token and the secret.

**Names.** Every resource name derives from the sandbox ID (lowercase letters,
digits and `-`, up to 36 characters):

| Resource | Name |
| --- | --- |
| Dokploy Compose (`name`; Dokploy suffixes `appName`) | `pmsbx-<id>` |
| Container | `pmsbx-<id>` |
| State volume, mounted at `/pockymoe/state` (`HOME`) | `pmsbx-<id>-state` |
| Work volume, mounted at `/pockymoe/workspace` | `pmsbx-<id>-work` |
| Bridge network | `pmsbx-<id>-net` |

Start finds an existing resource by exact name with `environment.one` and
verifies it with `compose.one`: name, Dokploy environment, server, raw Compose
type and the pinned `appName`. Another provisioner with a connection to the
same Dokploy environment therefore adopts the resources and volumes instead of
creating new ones. A create whose response was lost is recovered the same way.
While no resource is visible, it refuses to create a duplicate.

**Compose.** One `supervisor` service:

- user `1000:1000`, `init`, all capabilities dropped, `no-new-privileges`, a
  read-only root and a 1 GiB tmpfs `/tmp` (mode `1777`), the only writable
  path besides the volumes;
- `restart: unless-stopped`, so running sandboxes do not depend on the
  provisioner;
- mandatory CPU, memory (equal swap), PID and open-file limits;
- the two named volumes and its own bridge network with outbound access. The
  service is detached from the Dokploy network, so it cannot reach Traefik or
  other apps there;
- no published ports, Docker socket or host bind mounts. The Supervisor listens
  on `127.0.0.1:8787` inside the container.

Its environment follows the image's `pockymoe container-run` contract:
`POCKYMOE_RELAY_SERVER_URL`, `POCKYMOE_RELAY_AGENT_TOKEN`, `POCKYMOE_ACCOUNT_KEY`
(the assignee's public key) and, while escrowed, `POCKYMOE_ENROLL_SECRET`; the
optional `POCKYMOE_WEB_ORIGIN`; `POCKYMOE_WORKSPACE_ROOT`; and
`POCKYMOE_SANDBOX_RECORD` (base64url JSON). `HOME` and `POCKYMOE_HOST=127.0.0.1`
repeat the image's values. The relay URL and Web origin must be origins over
TLS, or plain HTTP to loopback. Values are written literally into the Compose file
(`$` is escaped); Dokploy's own env file is not used. Dokploy stores the file,
which is acceptable because Dokploy access is local authority over the sandbox.

**Image.** The default is `ghcr.io/dufangshi/pockymoe-sandbox:<runtime version>`.
A create or rebuild request can name another image, and
`SandboxManager::with_default_image` changes the default. An image needs an
explicit tag other than `latest`, or a digest.

**Limits and budget.** A sandbox has a size or explicit limits:

| Size | CPU | Memory | PIDs | Open files |
| --- | --- | --- | --- | --- |
| `small` (default) | 2 | 4 GiB | 4096 | 65536 |
| `medium` | 4 | 8 GiB | 4096 | 65536 |
| `large` | 8 | 16 GiB | 4096 | 65536 |

The connection's `cpuLimit` and `memoryLimitBytes` cap them. The provisioner
has its own budget (`maxRunning`, `maxCpu`, `maxMemoryBytes`; default 4, 16 and
32 GiB), separate from environments' host reserves. A running sandbox counts
against it, and so does one whose last operation failed while a Dokploy
resource exists. Named volumes have no disk quota (`diskQuotaSupported: false`).

**Lifecycle.** Each step waits until Dokploy's deployment queue for the
resource is empty and `composeStatus` is `done`; `error` fails the step.

| Operation | Dokploy |
| --- | --- |
| Create | Nothing; records a stopped sandbox and escrows a new 32-byte enrolment secret (base64url) |
| Start | Create or adopt, `compose.update` (spec, no command), `compose.deploy` |
| Stop | Clear queued jobs, re-apply the spec, fixed `compose -p <appName> -f docker-compose.yml stop` |
| Rebuild | Fixed `down --remove-orphans`, optionally a new image, then Start. Volumes stay |
| Reassign | `down`, fixed `volume rm -f pmsbx-<id>-state` (and `-work` unless `keepWork`), new token, key, record and secret, then Start |
| Delete | `down`, `volume rm -f` of both volumes, `compose.delete` with `deleteVolumes: true`. The record stays as `deleted` without secrets |

Fixed commands run through Dokploy's deployment runner on the resource's
server; no caller command is accepted. A Supervisor restart during an operation
turns the sandbox into `error`, keeps its capacity reserved and keeps the
escrowed secret; starting, stopping or deleting it again reconciles it.

**Enrolment escrow.** `enrollment_secret` returns the escrowed secret for the
caller to release to the assignee only. `mark_enrolled` drops it and removes
`POCKYMOE_ENROLL_SECRET` from the Dokploy spec with `compose.update`, without
redeploying the running container.

## Decisions

These product rules shape the records and the parts that later use them.

- The sandbox image is published with each runtime release. `spec.image` names
  it.
- Reassigning a sandbox starts it fresh. Its repositories are kept only when
  the person reassigning it chooses that.
- The org provides no harness credentials. The assignee signs in with their own
  accounts.
- Each org has one provisioner, and an admin can designate another device in
  its place.
- Admins get no access to a sandbox's content beyond their project
  memberships. Whoever controls the Dokploy connection has local authority over
  the container, which is outside this model
  ([account key trust](account-key-trust.md)).

## Sandbox image and `container-run`

`containers/sandbox/` builds the container a sandbox runs in. It extends the
[environment image](../containers/environment/README.md) (same pinned Ubuntu,
Node, git, gh and harnesses) with `openssh-client`, the runtime executable at
`/opt/pockymoe/bin/pockymoe` and its Web bundle at `/opt/pockymoe/web`. The
image tag is the runtime version. Its entrypoint is `pockymoe container-run`.

```sh
docker build --platform linux/amd64 -t pockymoe-environment-api:2026-11-07 containers/environment
containers/sandbox/build.sh --binary remote-codex-linux-x64-gnu \
  --web remote-codex-web.zip --tag pockymoe-sandbox:VERSION
```

`build.sh` takes a Linux x64 executable and the Web bundle (directory or the
release's `remote-codex-web.zip`). The release workflow can publish
`ghcr.io/dufangshi/pockymoe-sandbox:VERSION`; see
[GitHub runtime releases](github-runtime.md#sandbox-image).

**Running it.** The container runs as user 1000 with an init (`init: true`,
or `docker run --init`), all capabilities dropped, `no-new-privileges`, a
read-only root with a writable tmpfs `/tmp` (an extra `/run` tmpfs is
harmless but not needed), no published ports, no Docker
socket and no host bind mounts. It needs two named volumes:

| Volume | Path | Holds |
| --- | --- | --- |
| `state` | `/pockymoe/state` (`HOME`) | device configuration and database, identity key, harness logins, gh config, `~/.ssh`, and releases installed by updates |
| `work` | `/pockymoe/workspace` (`POCKYMOE_WORKSPACE_ROOT`) | repositories |

Nothing else is writable, and nothing else needs to be.
The image sets `HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `XDG_CONFIG_HOME` and
`XDG_CACHE_HOME` under `/pockymoe/state`, and `NPM_CONFIG_PREFIX` to
`/pockymoe/state/.local`, so `npm install -g`, gh logins, managed harness
installs and updated releases all land on the state volume;
`~/.local/bin` is last on `PATH`, after the system directories. The image has no pip, and no setuid or setgid programs. The Supervisor listens on
`127.0.0.1:8787` inside the container and reaches users only through the
relay.

**First boot.** When the state volume has no device configuration,
`container-run` reads these environment variables:

| Variable | |
| --- | --- |
| `POCKYMOE_RELAY_SERVER_URL` | required; the relay origin (`https://` or `wss://`; plain HTTP only on loopback) |
| `POCKYMOE_RELAY_AGENT_TOKEN` | required; the device token |
| `POCKYMOE_ACCOUNT_KEY` | required; the assignee's account public key |
| `POCKYMOE_ENROLL_SECRET` | required; the enrolment secret (32 bytes, base64url) |
| `POCKYMOE_WEB_ORIGIN` | optional; the trusted Web origin for enrolment |
| `POCKYMOE_WORKSPACE_ROOT` | optional; defaults to `/pockymoe/workspace` |
| `POCKYMOE_SANDBOX_RECORD` | optional; base64url JSON of the admin-signed sandbox record |

It binds the database to the account key with the secret, as `pockymoe bind
--account-key` does, so strict mode is on before the first relay connection.
The device then refuses all work until the assignee's browser enrols it with
the same secret ([account key trust](account-key-trust.md)). Only after the
binding does it write the device configuration
(`~/.remote-codex/relay-supervisor.json`, with a random local login). An
interrupted first boot therefore runs again, and binding the same key again
changes nothing. The secret is removed from the process environment before
anything starts and is never passed to a child, so the Supervisor, its
harnesses and the update worker do not have it. The original process
environment of the keeper and of the container's init (`/proc/<pid>/environ`)
still holds it, readable by every process of the sandbox user, until the
provisioner removes it from the Compose spec after enrolment and the container
is recreated. The sandbox
record is kept, unverified and without effect, in
`~/.remote-codex/sandbox-record.pending.json`; the Supervisor's sandbox mode
will verify and install it.

**Every start.** Before each start of the Supervisor, the keeper resolves the
database exactly as `device-run --config` will and requires it to be bound
and in strict mode, and, when `POCKYMOE_ACCOUNT_KEY` is set, bound to that
key. Otherwise it exits with an error and starts nothing: later boots never
bind from the environment, and a new assignee needs a new state volume. A
changed relay address or device token in the environment is written to the
configuration.

**Keeping the Supervisor running.** `container-run` stays the container's main
process and runs `device-run` with `POCKYMOE_MANAGED_SERVICE=container`. Each
start chooses the executable:

- the release that `native/current.json` on the state volume names, when it is
  complete and not older than the image's own executable;
- otherwise the image's executable and `/opt/pockymoe/web`.

So an image with a newer runtime wins over an older update, and an older image
never starts an older runtime on a state volume that a newer one has migrated.
The version check only prevents downgrades: `current.json` is on the state
volume, which the sandbox's own processes can write, so it is not a security
boundary. `POCKYMOE_SANDBOX_FORCE_IMAGE_RUNTIME=1` in the container
environment makes the keeper ignore it and always run the image's executable;
Update is then off, and a rebuild with a newer image is the way to update. If
an installed release cannot be started, the keeper starts the image's
executable for that start.
If the Supervisor exits, the keeper starts it again after a backoff of 1 to
30 seconds, reset after a minute of running. When the container stops, it
stops the Supervisor and exits. Without an init the keeper is PID 1 and reaps
orphaned processes itself.

**Updates.** The assignee updates the runtime through Settings, the same
management Check/Update API as on any device. The `container` service kind
changes four things in the update worker:

- a container Supervisor can update even while it runs the image's baked
  executable, which is outside `native/releases`;
- the worker stops it by its process ID. While the update lock exists the
  keeper does not restart it;
- instead of starting a service, the worker writes
  `~/.remote-codex/container-supervisor.start`. The keeper starts the newly
  activated release at once and removes the request;
- Restart restarts whatever the keeper runs, including the image's
  executable, without activating a release.

The worker then verifies health and the relay connection as usual. A
rollback asks for a start the same way. If no request comes within three
minutes of the stop, the keeper assumes the worker is gone and starts the
Supervisor itself. A container restart in the middle of an update starts at
once: no worker survives it. The update stays on the state volume, so
restarting or recreating the container keeps it. A new image changes only the
OS, the tools and the baked fallback.

**Test.** `containers/sandbox/test/run.sh` builds the image from a local
build (default `target/debug/pockymoe` and `apps/supervisor-web/dist`) and runs
it beside a stand-in relay that only accepts the device tunnel. It runs the container
as the Compose does (user 1000, init, read-only root, tmpfs `/tmp`, all
capabilities dropped) and checks the first-boot binding and strict mode, that
the secret is not in the Supervisor's environment, the writable paths, a
management Restart of the image's executable and one into a release on the
state volume (the container keeps running), that a recreated container keeps
the identity, binding, update and workspace, that an older or unstartable
release is not used, the override, and that state bound to another account
key stops the container. It needs Docker and the environment image.
It creates only `pockymoe-sbx-test-*` containers, volumes and an image, and
removes them at the end (`--keep` leaves them for inspection).
