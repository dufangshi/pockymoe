# Sandboxes

A sandbox is a device that an org owns and assigns to one member, the
assignee. A provisioner device, which an org admin owns and which holds a
Dokploy connection, deploys it as a container. The assignee signs in to
harnesses with their own accounts. The org attaches the sandbox to its
projects.

**Not available yet.** Only the signed records below exist, in the protocol
crate and the browser. No relay route, device endpoint or Web page creates,
stores or acts on them. The relay refuses `sandbox` revocations
(`400 bad_request`). A device stores them as tombstones that end nothing it
holds.

Code: `crates/protocol/src/org.rs` (records, signing inputs and rules; tests in
`org_tests.rs`) and `apps/supervisor-web/src/lib/orgProtocol.ts` (the same
inputs and rules for the browser; tests in `orgProtocol.test.ts`). Interop
vectors are the `org.provisioner`, `org.sandbox`, `org.revocations.sandbox` and
`org.negative.sandboxHandOffChangingProjects` entries of the three shared
fixture files listed in [account key trust](account-key-trust.md).

## Records

The records follow the conventions of the other org records
([orgs and projects](orgs-and-projects.md#conventions)): `version: 1`, camelCase
JSON with unknown fields refused, `null` for absent values, at most 8 KiB of
JSON, and a signing input made of the domain line and the fields joined with
`\n`, with `-` for an absent value.

| Record | Signed by | Shape |
| --- | --- | --- |
| Provisioner delegation | The provisioner's owner, an admin | `{version, orgId, deviceId, ownerAccountKeyId, rosterPin: {revision, rosterHash}, connectionLabel, createdAt, signature}` |
| Sandbox record | An admin, or the previous revision's assignee for a hand-off | `{version, orgId, sandboxId, deviceId, provisionerDeviceId, revision, rosterPin, assignee, projects: [{attachmentId, projectId, ceiling, requireApproval}], spec: {preset: "small" \| "medium" \| "large", cpu, memoryBytes, pids, nofile, image}, issuedAt, signerAccountKeyId, signature}` |
| Org revocation, `kind: "sandbox"` | An admin, or the current assignee | The org revocation shape; `subjectId` is the `sandboxId` |

Field shapes beyond the shared ones:

| Field | Shape |
| --- | --- |
| `sandboxId`, `projects[].attachmentId` | B64 of 16 bytes |
| `deviceId`, `provisionerDeviceId`, `connectionLabel`, `spec.image` | 1 to 256 bytes, no control characters, not `-` |
| `revision` (sandbox) | 1 to 2^53 − 1 |
| `assignee` | An account, `{userId, label, accountKeyId, accountPublicKey}` |
| `projects` | At most 16, no repeated `projectId` or `attachmentId`; `canCreateThreads` needs `threadAccess: "control"` |
| `spec.cpu` | 0.1 to 1024 |
| `spec.memoryBytes` | 64 MiB to 1 TiB |
| `spec.pids` | 16 to 65536 |
| `spec.nofile` | 64 to 1048576 |

`provisionerDeviceId` and `spec` are both set, or both `null` for a sandbox that
no provisioner deploys. The `spec` limits are those of
[Dokploy environments](environments.md). `spec.preset` names the size the admin
chose. The limits may be lower than the preset, because the Dokploy connection
caps them.

Each project entry is an org-managed, whole-device attachment.
Its `attachmentId` is what `attachment` revocations and owner approvals name,
as for an attachment the device owner signs.

### Signing inputs

| Record | Input |
| --- | --- |
| Provisioner delegation | `pockymoe-org-provisioner-v1\n{orgId}\n{deviceId}\n{ownerAccountKeyId}\n{rosterPin.revision}\n{rosterPin.rosterHash}\n{connectionLabel}\n{createdAt}` |
| Sandbox record | `pockymoe-org-sandbox-v1\n{orgId}\n{sandboxId}\n{deviceId}\n{provisionerDeviceId\|-}\n{revision}\n{rosterPin.revision}\n{rosterPin.rosterHash}\n{assignee.userId}\n{assignee.label}\n{assignee.accountKeyId}\n{assignee.accountPublicKey}\n{projectCount}`, then `\n{attachmentId}\n{projectId}\n{threadAccess}\n{workspaceAccess}\n{canCreateThreads}\n{requireApproval}` for each project in record order, then `\n{preset}\n{cpu}\n{memoryBytes}\n{pids}\n{nofile}\n{image}` or `\n-` without a spec, then `\n{issuedAt}\n{signerAccountKeyId}` |

`cpu` is written as the shortest decimal that reads back as the same number,
without an exponent (`1.5`, `2`). Rust and JavaScript print it the same way in
its range. `recordHash = B64(SHA256(sandbox signing input))`.

## Verification rules

**Provisioner delegation.** The owner must be an admin of the pinned roster
revision and of the chain's head, and the chain must contain the pin. A
provisioner therefore acts for the org only while its owner is an admin. The
check returns the owner's roster entry, under whose key the verifier checks the
provisioner's device certificate. An org has one provisioner: the newest
delegation that verifies (highest `createdAt`; on a tie, the lower hash of the
signing input). Designating another device replaces the previous one.

**Sandbox revision on its own.** An admin-signed revision verifies by itself.
Its signer must be an admin of the pinned revision and of the head, and the
chain must contain the pin. Like other grants, it is refused once the org is
closed, and newly refused while the org is frozen. Revision 1 must verify this
way. When an admin is removed, the sandbox records they signed stop verifying
until another admin signs a new revision, as their membership certificates do.

**Next revision.** A verifier holds one accepted revision and keeps the highest:

- Every revision keeps the `orgId`, `sandboxId` and `deviceId`
  (`sandbox_record_mismatch`), and `issuedAt` never goes back.
- A lower revision is stale (`sandbox_record_stale`). A different record with
  the held revision is refused (`sandbox_record_conflict`) rather than forked,
  because records are not chained. The same content, even re-signed, is the
  held record.
- A higher revision signed by an admin, as above, may change anything else and
  may skip revisions.
- Otherwise it is a **hand-off**: exactly the next revision, signed by the held
  revision's assignee, changing only `assignee` (`sandbox_handoff_invalid`).
  The pin, projects, spec and provisioner stay as they are. An earlier
  assignee cannot sign once the sandbox has been handed off.

A hand-off verifies only after the revision before it. Whoever passes the
latest record on also keeps the revisions back to the newest admin-signed one.
A verifier checks that list oldest first (`verify_sandbox_history`, at most 64
revisions).

The protocol does not check that the new assignee is a member whose key the
signer confirmed. The signer's browser checks that against the key the member
confirmed with a safety code.

**Sandbox revocation.** A `sandbox` revocation ends the sandbox's records, and
its ID is never reused. An admin's revocation verifies like every other
revocation: the signer is an admin of the named roster revision and may have
left since. The assignee of the held revision may also sign one. It names a
roster revision the chain holds and is verified under the assignee's key, so
only a verifier that holds the record can check it.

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
