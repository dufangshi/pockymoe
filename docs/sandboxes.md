# Org sandboxes

An org sandbox is a device that an org owns and assigns to one member, the
assignee. When it runs on Dokploy, an org admin's always-on device, the
provisioner, holds the Dokploy connection and manages its container. The
assignee signs in to harnesses with their own accounts. The org attaches the
sandbox to its projects.

**Not available yet.** Only the signed records and the provisioner's Dokploy
provider below exist. No Relay route, device endpoint, HTTP API or Web page
creates, stores or acts on them. The relay refuses `sandbox` and `provisioner`
revocations (`400 bad_request`), and a device refuses them
(`org_record_invalid`).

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
