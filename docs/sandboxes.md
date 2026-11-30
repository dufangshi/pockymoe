# Org sandboxes

An org sandbox is a device that an org owns and assigns to one member, the
assignee. When it runs on Dokploy, an org admin's always-on device, the
provisioner, holds the Dokploy connection and manages its container. The
assignee signs in to harnesses with their own accounts. The org attaches the
sandbox to its projects.

**Partly available.** The signed records, the provisioner's Dokploy provider,
the sandbox image and the Supervisor's side ([on a device](#on-a-device)) exist.
No Web page creates sandboxes yet. A relay without the sandbox routes refuses
`sandbox` and `provisioner` revocations (`400 bad_request`).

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

## On a device

Code: `crates/supervisor/src/sandboxes.rs` (tests in `sandboxes_tests.rs`),
tables in `crates/runtime/src/device_sandboxes.sql`. A device verifies every
record, revocation and role itself, against its own roster chain, with the
protocol functions above; the relay only routes and delivers.

### Tables

| Table | Holds |
| --- | --- |
| `sandbox_provisioner` | The delegation this device accepted from its owner, the Dokploy connection it deploys through, and whether it stood down (`superseded`). One org per provisioner |
| `provisioned_sandboxes` | P's sandboxes: the held history (oldest first, from the newest admin-signed revision), the freeze flag, `closed_at`, a pending `close` or `delete`, whether the volumes are gone, the relay URL, Web origin and name it deploys with, and whether it waits for a device token (`create` or `reassign`, with `keepWork`). Device tokens are not stored here. The Dokploy resource ID is the hex of the sandbox ID's 16 bytes, since resource names allow only lowercase letters, digits and `-` |
| `sandbox_org_members` | The org's live members with confirmed keys, as the relay's own frame last delivered them (`members`); they only narrow hand-off targets |
| `sandbox_identity` | Sandbox mode: the device's sandbox, org and device ID, the held history, its head and the freeze flag |

Tombstones are `sandbox` and `provisioner` rows of `org_revocations`, like the
other org revocations; they outlive `pockymoe bind --reset` and are never
evicted for space. A reset drops the delegation (its owner key is gone) and
keeps the rest.

### The provisioner

**Designating it.** The owner's browser signs a delegation and sends
`PUT /api/transport/sandbox-provisioner` `{delegation, rosters, connectionId}`
(owner only). The device checks that the owner signed it for this device
(`attachment_wrong_owner`, `attachment_wrong_device`), that the connection has
the `sandboxes` purpose (`404 connection_not_found`, `409
connection_not_for_sandboxes`), takes the chain as for an attachment (the
stored one extended by `rosters`, or `rosters` from revision 1, which must
contain the pin) and verifies it with `verify_provisioner` (`Admission::New`)
and against the stored `provisioner` tombstones. It refuses on a sandbox
(`409 sandbox_device`) and while another org's sandboxes still have volumes
(`409 provisioner_in_use`). `DELETE` removes the delegation; the sandboxes and
their resources stay, and designating this device again resumes them. The
device then asks the relay for the org's state (`relay.org-state.request`).

The delegation counts while it verifies against the stored chain
(`Admission::Stored`): its owner is the bound account and an admin of the head,
it names this device, and no admitted `provisioner` revocation ends it. A
`provisioner` revocation arrives in `provisionerRevocations`; only one that
names this device's delegation and verifies with `Admission::New` is kept.
Then no sandbox principal is left, and only the owner reaches the routes. P
does not learn from org state that another device was designated: it cannot
verify that device's certificate, so it ignores the `provisioner` key; the
relay stops forwarding to it.

**Sandbox principals.** A browser registers on P (`POST
/api/transport/browser`) as a grantee when its account key is an admin of the
head of P's org, or the assignee of the verified head of a sandbox P holds
that is not closed (`grants::live_account`). Such a principal reaches only
`/api/transport/sandboxes` and below (`403 sandbox_forbidden` there without
the role, `owner_required` on owner paths, `grant_denied` elsewhere). It loses
its registration as soon as it no longer qualifies: an admin removed from the
roster, an assignee replaced or a sandbox closed.

**Endpoints.** All are encrypted and signed browser requests. Operations on
Dokploy run after the answer and are reported with `relay.sandbox-state`.

| Endpoint | Who | Body → answer |
| --- | --- | --- |
| `GET /api/transport/sandboxes` | owner: all; admin: the org's; assignee: theirs | → `{provisioner, sandboxes: [{sandboxId, orgId, resourceId, record, verified, history, handOffsFrozen, closed, closedAt, pendingAction, volumesDeleted, resource}]}`; `resource` is the `SandboxResourceDto` (no token, no secret) |
| `POST /api/transport/sandboxes` | admin | `{record, history?, rosters?, relayUrl, webOrigin?, name?}` → `{sandbox: null, awaitingToken: true}`; deployed (or, for an existing sandbox, adopted by its resource names) and started when the relay delivers the device token. `history`, ending with `record`, lets a new provisioner take over a sandbox whose head is a hand-off; without it the record must verify on its own. The history must verify (`verify_sandbox_history`, `Admission::New`), the record name this device as its provisioner and have a spec (`409 provisioner_mismatch`); a tombstoned sandbox is refused (`org_revoked`), an image the owner did not allow too (`409 sandbox_image_not_allowed`); the same record again answers the existing one, another one `409 sandbox_exists` |
| `POST /api/transport/sandboxes/{id}/start` · `/stop` · `/rebuild` | admin, assignee | `{}` → `{sandbox}`. An admin may stop at any time, also a closed sandbox or one whose head no longer verifies. While a create or reassignment waits for its token, start and rebuild (and the enrolment endpoints) answer `409 sandbox_awaiting_token`. Start and rebuild deploy the head record's limits and image (`SandboxManager::respec` first); a rebuild names no other image (`400 sandbox_image_not_in_record`): a newer one needs an admin's new record |
| `PUT /api/transport/sandboxes/{id}/record` | admin for an admin revision; the head's assignee for a hand-off | `{record, rosters?, keepWorkspace?, memberships?}` → `{sandbox, update: "advanced" \| "unchanged", reassigning}`. See below |
| `DELETE /api/transport/sandboxes/{id}` | admin, assignee | `{revocation?, deleteVolumes?}` → the sandbox. See below |
| `GET /api/transport/sandboxes/{id}/enrollment` | the head's assignee | → `{deviceId, enrollSecret}`; `404 enrollment_missing` once enrolled |
| `POST /api/transport/sandboxes/{id}/enrolled` | the head's assignee | → `{sandbox}` |

A sandbox P does not hold answers `404 sandbox_not_found`; a delegation that no
longer counts, `409 provisioner_inactive`; start, stop or rebuild before the
first token, `409 sandbox_awaiting_token`; a Dokploy failure,
`502 sandbox_provider_error` with its (redacted) message. Record errors answer
the protocol's codes.

**Records.** P offers a record to its held history with
`verify_sandbox_update` (`Admission::New`) and its stored freeze flag. A held
history that no longer verifies because its admin was removed takes a newer
admin-signed revision that verifies on its own as a new history. An admin
revision must name this device as its provisioner and an image the owner
allowed (below; otherwise `409 sandbox_image_not_allowed`, and the held record
and its image stay). A hand-off must give the sandbox to an account P can
vouch for with signed evidence (`check_hand_off_target`,
`sandbox_assignee_not_member`): an admin of the head, or a member named by a
membership certificate of the org that verifies and is not revoked, stored or
brought in `memberships`. The relay's `members` list (live members with the
key an admin confirmed) only narrows this: once one arrived, the target must
be on it too. P takes `members` only from the relay's own `relay.org-state`
frame over its tunnel, never from `PUT /api/transport/org-state`; entries
whose key ID is not their key's hash are dropped.
A validly signed
rival hand-off at a held revision sets the freeze flag (`409
sandbox_record_conflict`) and keeps the held record; the flag is stored with
the history and cleared only by an admin revision that advances it.

When the head gives the sandbox to another key than the one its state volume
is bound to, whether the record came through the browser or through org state,
P marks the sandbox as waiting for a token, stops the previous assignee's
container at once, and reassigns it (a fresh state volume) when the relay
delivers the rotated token. The work volume is kept, except when an admin
reassigns with an admin-signed record and explicitly asks `keepWorkspace:
false` in that request; a hand-off always keeps it, and a later request never
lowers the choice. Otherwise P respecs the resource to the head, which a later
start or rebuild deploys.

**Images.** P deploys only `ghcr.io/dufangshi/pockymoe-sandbox` (any tag or
digest) or a repository the device owner listed on the Dokploy connection
(`sandboxImageRepositories`, set in the owner's connection settings). Admins
choose the image in the record; without this, any admin could run another image
over the assignee's volumes. P checks it when it accepts a record and again
before each deploy.

**Operations.** Every start, rebuild, create, reassignment, close and delete of
one sandbox runs under P's operation lock for it, which re-reads inside it
whether the sandbox is closed, has a close or delete pending, or waits for a
token, so an operation queued before a close never starts it again.

**Device tokens.** A browser never carries a sandbox's device token. The relay
sends it to P over P's tunnel (`relay.sandbox-token` `{deliveryId, orgId,
sandboxId, deviceId, token, recordHash}`, see the relay contract) and P answers
`{"type": "relay.sandbox-token.ack", deliveryId}` once `SandboxManager` holds
the token in the private sidecar: after the create, or after a successful
reassignment. Until then P keeps the newest delivery per sandbox in memory
only (a newer one replaces an older one, which is never acknowledged), at most
256 for sandboxes it does not hold yet; the relay sends unacknowledged
deliveries again on every reconnect. P takes a delivery only for the org it
provisions, and uses it only when its `deviceId` is the head's and its
`recordHash` is `null` (creation) or the hash of the head P holds; a token
minted for a newer head waits until that record arrives. So the token and the
browser's create or record request may come in either order. A delivery for a
sandbox that waits for no create or reassignment is a rotation (a new or
re-designated provisioner, a re-delivery): P redeploys the running container
with it (`SandboxManager::rotate_token`; volumes and state stay, a stopped one
uses it at its next start) and then acknowledges it; one for a closed sandbox
is acknowledged and dropped. `accept_token` is the only intake; the token is
never logged or answered.

**Standing down.** When the relay's own `relay.org-state` frame says the org's
provisioner is `null` or a delegation other than this device's, P stands down:
no sandbox principal is left, requests for the org answer
`409 provisioner_inactive`, held tokens are dropped and no new ones are taken,
and the containers keep running for the next provisioner, which adopts them by
their resource names (`POST /api/transport/sandboxes` with the history, then
the rotated token). A frame naming this delegation again, or the owner
designating the device again, resumes it. `PUT /api/transport/org-state`
cannot do either. With `sandboxRecordsTruncated: true` the relay left
histories out; P treats a sandbox missing from `sandboxRecords` as unchanged,
never as deleted.

**A closed org** ends every sandbox record: P closes its sandboxes and stops
their containers, keeping the volumes.

**Deleting.** A `sandbox` revocation is checked with
`verify_sandbox_revocation` (`Admission::New`) against P's held history and
kept as a tombstone keyed by `(orgId, sandboxId)`. From then on the sandbox is
closed: its assignee is no longer a principal, and start, stop, rebuild and
new records answer `409 org_revoked`. The assignee's revocation stops the
container and keeps both volumes; an admin's deletes them
(`SandboxManager::delete`). An admin confirms deleting the volumes of a sandbox
the assignee closed with `{deleteVolumes: true}` (only an admin may). Without
a revocation, an open sandbox answers `400 sandbox_revocation_required`. The
same applies to a revocation in `sandboxRevocations`. A close or delete that
fails stays pending and is tried again at the next org state or relay
connection.

**Enrolment escrow.** The secret goes only to a browser whose account key is
the head record's assignee key, the key it registered under (not to the owner
or an admin). `enrolled` drops it and removes `POCKYMOE_ENROLL_SECRET` from the
Dokploy spec without redeploying.

**Frames.** P sends `relay.sandbox-state` `{sandboxId, state, error, operation}`
after create (`stopped`), each start, stop, rebuild and reassignment (the
outcome, or `error` with the message), and after an assignee's close
(`closed`: stopped, volumes kept) or a volume deletion (`deleted`), both with
`operation: "delete"`. A relay that is
not connected misses them; the state is in the next answer to
`GET /api/transport/sandboxes`.

### Sandbox mode

**Installing the record.** At start, a Supervisor running under
`pockymoe container-run` (`POCKYMOE_MANAGED_SERVICE=container`), and only there,
installs the record in `~/.remote-codex/sandbox-record.pending.json` (beside
its database, written by `container-run` at first boot) into
`sandbox_identity` and removes the file. The record came through the container
environment, which only local authority sets, so it names the sandbox, its org
and its device without a chain, but its assignee must be the account the
database is bound to (`sandbox_assignee_mismatch`) and, once the relay device
ID is known, its `deviceId` this device (`sandbox_device_mismatch`); a refused
file is kept and the error logged. A device that already is another sandbox
ignores it. On a device that is not a sandbox container, the owner removes a
sandbox identity with `DELETE /api/sandbox` (`409 sandbox_container` inside
one), and `pockymoe bind --reset` clears it.

**Org state.** The device takes the org state of its sandbox's org without an
attachment. The first rosters must verify from revision 1 and contain the pin
of the installed record; they become the chain, and that pin the owner pin.
Later revisions of its own sandbox in `sandboxRecords` are offered with
`verify_sandbox_update` like on P (no hand-off target check), and a tombstone
in `sandboxRevocations` is checked against the held history.

**Org-managed attachments.** Each project of the head record is a whole-device
attachment of the org, with the record's `attachmentId`, ceiling and
`requireApproval`, while the history verifies against the stored chain
(`Admission::Stored`: the signer still an admin of the head), no tombstone ends
it, the record names this device and its assignee is the bound account.
Project members get access from them as from an owner-signed attachment: the
newest valid certificate, the owner's (assignee's) approval when asked, and no
`attachment` or `project` revocation. Conversations there run on the
assignee's own harness subscriptions, so a ceiling above read (control of
conversations, file writes or starting conversations) always needs the
assignee's approval of each member, whatever `requireApproval` says; a read
ceiling needs none. The device belongs to the sandbox's org:
owner attachments of another org are refused (`device_in_other_org`) and
those stored before give nothing; one with an org-managed attachment's ID is
refused (`409 sandbox_attachment`). The owner cannot detach an org-managed
attachment on the device; an admin revokes it. Project messaging does not use
them yet: it needs an owner-signed attachment.

**Peers.** A sandbox answers same-owner peer requests with
`403 sandbox_peer_refused` and makes none (directory, requests, upstream
catalog). Project messaging is separate.

**Heartbeat.** The device reports `capabilities: ["projects", "sandbox"]`
(other devices `["projects", "sandbox-provisioner"]`) and `sandboxStatus`
`{enrolled, harnesses: [{id, signIn}], git: {identity, credentials,
repositories}}`. `signIn` is `signedIn` or `needed` from the last sign-in check
(or a harness's sign-in error), otherwise `unknown`; `git` is the cheap summary
of [source control](source-control.md) (`GitStateSummary`). It is computed at
most once a minute.

**`GET /api/sandbox`** (owner only) answers `{sandboxId, orgId, record,
history, handOffsFrozen, revoked, chainHeld, enrolled, orgManagedAttachments}`.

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
purpose cannot be removed. `sandboxImageRepositories` lists the image
repositories (without tag or digest, at most 32) the provisioner may deploy
besides the published sandbox image; only the device owner edits connections.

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
| Rotate token | Replaces the relay device token; a running sandbox (or one whose last operation failed) is redeployed with it like Start, adopting its resource by name, with the same volumes |
| Respec | Nothing; replaces the limits, image and boot record that the next start, rebuild or reassignment deploys, within the connection's caps and, for a sandbox that holds capacity, the budget |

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
