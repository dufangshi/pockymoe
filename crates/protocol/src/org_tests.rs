use super::*;
use p256::{
    ecdsa::{signature::Signer, SigningKey},
    pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey},
};
use serde_json::{json, Value};

const ORG: &str = "0b6f3a52-6c1e-4d7a-9b1f-2c3d4e5f6a70";
const OTHER_ORG: &str = "5d4c3b2a-1f0e-4d9c-8b7a-6f5e4d3c2b1a";
const PROJECT: &str = "3c9d2e14-8a7b-4c6d-a5e4-f30112233445";
const PROJECT_B: &str = "7e1f0a2b-3c4d-4e5f-8a9b-0c1d2e3f4a5b";
const CHANNEL: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
const DEVICE: &str = "device-1";
const WORKSPACE: &str = "workspace-api";
const PROVISIONER_DEVICE: &str = "device-provisioner";
const SANDBOX_DEVICE: &str = "device-sandbox";
const SANDBOX_PROJECT_ATTACHMENT: [u8; 16] = [11u8; 16];
const T0: i64 = 1_760_000_000_000;

const FIXTURES: [&str; 3] = [
    include_str!("../../supervisor/tests/fixtures/account-key-v2.json"),
    include_str!("../../relay/test-fixtures/account-key-v2.json"),
    include_str!("../../../apps/supervisor-web/src/lib/fixtures/accountKeyVectors.json"),
];

fn vectors() -> Value {
    serde_json::from_str(FIXTURES[0]).unwrap()
}

/// Deterministic test keys; the device owner is the fixture account.
fn key(name: &str) -> SigningKey {
    if name == "owner" {
        let pkcs8 = vectors()["account"]["accountPrivateKeyPkcs8"]
            .as_str()
            .unwrap()
            .to_string();
        return SigningKey::from_pkcs8_der(&B64.decode(pkcs8).unwrap()).unwrap();
    }
    let seed = Sha256::digest(format!("pockymoe-org-test-key\n{name}").as_bytes());
    SigningKey::from_bytes(&seed).unwrap()
}

fn public(k: &SigningKey) -> String {
    B64.encode(k.verifying_key().to_public_key_der().unwrap().as_bytes())
}

fn account(name: &str) -> OrgAccount {
    let public = public(&key(name));
    OrgAccount {
        user_id: format!("user-{name}"),
        label: name.to_string(),
        account_key_id: account_key_id(&public).unwrap(),
        account_public_key: public,
    }
}

fn owner() -> AccountKey {
    let public = public(&key("owner"));
    AccountKey {
        account_key_id: account_key_id(&public).unwrap(),
        account_public_key: public,
    }
}

fn kid(name: &str) -> String {
    account(name).account_key_id
}

fn sign(name: &str, input: &str) -> String {
    let signature: Signature = key(name).sign(input.as_bytes());
    B64.encode(signature.to_bytes())
}

fn roster(
    revision: u64,
    prev: Option<&Roster>,
    admins: &[&str],
    signer: &str,
    created_at: i64,
) -> Roster {
    let mut admins: Vec<_> = admins.iter().map(|a| account(a)).collect();
    admins.sort_by(|a, b| a.account_key_id.cmp(&b.account_key_id));
    let mut r = Roster {
        version: 1,
        org_id: ORG.into(),
        revision,
        prev_hash: prev.map(roster_hash),
        admins,
        closed: false,
        created_at,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &roster_signing_input(&r));
    r
}

fn resign_roster(mut r: Roster, signer: &str) -> Roster {
    r.signer_account_key_id = kid(signer);
    r.signature = sign(signer, &roster_signing_input(&r));
    r
}

/// r1 founder; r2 founder adds admin2; r3 admin2 removes founder.
fn chain_records() -> Vec<Roster> {
    let r1 = roster(1, None, &["founder"], "founder", T0);
    let r2 = roster(2, Some(&r1), &["founder", "admin2"], "founder", T0 + 1000);
    let r3 = roster(3, Some(&r2), &["admin2"], "admin2", T0 + 2000);
    vec![r1, r2, r3]
}

/// The founder, removed in r3, signs a different r3 from r2.
fn fork_record() -> Roster {
    let records = chain_records();
    roster(
        3,
        Some(&records[1]),
        &["founder", "outsider"],
        "founder",
        T0 + 2500,
    )
}

fn chain() -> VerifiedChain {
    VerifiedChain::verify(&chain_records(), None).unwrap()
}

fn membership(
    member: &str,
    role: ProjectRole,
    signer: &str,
    revision: u64,
    issued_at: i64,
) -> MembershipCertificate {
    let mut c = MembershipCertificate {
        version: 1,
        org_id: ORG.into(),
        project_id: PROJECT.into(),
        member: account(member),
        role,
        issued_at,
        roster_revision: revision,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    c.signature = sign(signer, &membership_signing_input(&c));
    c
}

fn resign_membership(mut c: MembershipCertificate, signer: &str) -> MembershipCertificate {
    c.signer_account_key_id = kid(signer);
    c.signature = sign(signer, &membership_signing_input(&c));
    c
}

fn member_cert() -> MembershipCertificate {
    membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000)
}

fn attachment_with(edit: impl FnOnce(&mut Attachment)) -> Attachment {
    let pin = chain().head_pin();
    let mut a = Attachment {
        version: 1,
        attachment_id: B64.encode([7u8; 16]),
        device_id: DEVICE.into(),
        owner_account_key_id: owner().account_key_id,
        org_id: ORG.into(),
        project_id: PROJECT.into(),
        roster_pin: pin,
        scope: AttachmentScope::Workspace,
        workspace_id: Some(WORKSPACE.into()),
        ceiling: Ceiling {
            thread_access: ThreadAccess::Control,
            workspace_access: WorkspaceAccess::Read,
            can_create_threads: true,
        },
        require_approval: true,
        created_at: T0 + 4000,
        expires_at: None,
        signature: String::new(),
    };
    edit(&mut a);
    a.signature = sign("owner", &attachment_signing_input(&a));
    a
}

fn attachment() -> Attachment {
    attachment_with(|_| {})
}

fn approval(a: &Attachment, c: &MembershipCertificate) -> OwnerApproval {
    let mut p = OwnerApproval {
        version: 1,
        attachment_id: a.attachment_id.clone(),
        org_id: a.org_id.clone(),
        project_id: a.project_id.clone(),
        member_account_key_id: c.member.account_key_id.clone(),
        certificate_hash: membership_hash(c),
        approved_at: T0 + 5000,
        owner_account_key_id: owner().account_key_id,
        signature: String::new(),
    };
    p.signature = sign("owner", &approval_signing_input(&p));
    p
}

fn revocation(
    kind: RevocationKind,
    subject: &str,
    revoked_at: i64,
    signer: &str,
    revision: u64,
) -> OrgRevocation {
    let mut r = OrgRevocation {
        version: 1,
        org_id: ORG.into(),
        kind,
        subject_id: subject.into(),
        revoked_at,
        roster_revision: revision,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &revocation_signing_input(&r));
    r
}

fn channel(signer: &str, revision: u64) -> ProjectChannel {
    let mut c = ProjectChannel {
        version: 1,
        channel_id: CHANNEL.into(),
        org_id: ORG.into(),
        project_a: PROJECT.into(),
        project_b: PROJECT_B.into(),
        direction: ChannelDirection::Both,
        created_at: T0 + 7000,
        roster_revision: revision,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    c.signature = sign(signer, &channel_signing_input(&c));
    c
}

fn delegation(signer: &str, revision: u64, created_at: i64) -> ProvisionerDelegation {
    let mut d = ProvisionerDelegation {
        version: 1,
        org_id: ORG.into(),
        device_id: PROVISIONER_DEVICE.into(),
        owner_account_key_id: kid(signer),
        roster_pin: RosterPin {
            revision,
            roster_hash: roster_hash(&chain_records()[revision as usize - 1]),
        },
        connection_label: "dokploy-main".into(),
        created_at,
        signature: String::new(),
    };
    d.signature = sign(signer, &provisioner_signing_input(&d));
    d
}

fn test_uuid(i: u8) -> String {
    format!("{i:08x}-0000-4000-8000-{i:012x}")
}

fn sandbox_id() -> String {
    B64.encode([9u8; 16])
}

fn sign_sandbox(mut r: SandboxRecord, signer: &str) -> SandboxRecord {
    r.signer_account_key_id = kid(signer);
    r.signature = sign(signer, &sandbox_signing_input(&r));
    r
}

/// Revision 1: admin2 assigns the sandbox to the member, attached to PROJECT.
fn sandbox_with(edit: impl FnOnce(&mut SandboxRecord)) -> SandboxRecord {
    let mut r = SandboxRecord {
        version: 1,
        org_id: ORG.into(),
        sandbox_id: sandbox_id(),
        device_id: SANDBOX_DEVICE.into(),
        provisioner_device_id: Some(PROVISIONER_DEVICE.into()),
        revision: 1,
        roster_pin: chain().head_pin(),
        assignee: account("member"),
        projects: vec![SandboxProject {
            attachment_id: B64.encode(SANDBOX_PROJECT_ATTACHMENT),
            project_id: PROJECT.into(),
            ceiling: Ceiling {
                thread_access: ThreadAccess::Control,
                workspace_access: WorkspaceAccess::Write,
                can_create_threads: true,
            },
            require_approval: false,
        }],
        spec: Some(SandboxSpec {
            preset: SandboxPreset::Small,
            cpu: 1.5,
            memory_bytes: 4 << 30,
            pids: 4096,
            nofile: 65536,
            image: "ghcr.io/dufangshi/pockymoe-sandbox:0.14.10".into(),
        }),
        issued_at: T0 + 9000,
        signer_account_key_id: String::new(),
        signature: String::new(),
    };
    edit(&mut r);
    sign_sandbox(r, "admin2")
}

fn sandbox() -> SandboxRecord {
    sandbox_with(|_| {})
}

/// The next revision with another assignee, signed by `signer`.
fn hand_off(held: &SandboxRecord, to: &str, signer: &str) -> SandboxRecord {
    let mut r = held.clone();
    r.revision += 1;
    r.assignee = account(to);
    r.issued_at += 1000;
    sign_sandbox(r, signer)
}

fn member() -> Member<'static> {
    // Leaked once per test: the user ID and key ID are fixed strings.
    let a = Box::leak(Box::new(account("member")));
    Member {
        user_id: &a.user_id,
        account_key_id: &a.account_key_id,
    }
}

fn access_for(
    chain: &VerifiedChain,
    attachments: &[Attachment],
    memberships: &[MembershipCertificate],
    approvals: &[OwnerApproval],
    revocations: &[OrgRevocation],
) -> OrgResult<Vec<ProjectAccess>> {
    project_access(
        &OrgState {
            chain,
            attachments,
            memberships,
            approvals,
            revocations,
        },
        &owner(),
        DEVICE,
        member(),
        T0 + 10_000,
    )
}

fn ctx(owner: &AccountKey) -> AttachmentContext<'_> {
    AttachmentContext {
        owner,
        device_id: DEVICE,
        device_org: None,
        now: T0 + 10_000,
    }
}

// ---------------------------------------------------------------------------
// Interop vectors

fn entry<T: Serialize>(record: &T, input: String) -> Value {
    json!({ "record": record, "signingInput": input })
}

fn key_entry(name: &str) -> Value {
    let a = account(name);
    let pkcs8 = key(name).to_pkcs8_der().unwrap();
    json!({
        "userId": a.user_id, "label": a.label,
        "accountKeyId": a.account_key_id, "accountPublicKey": a.account_public_key,
        "privateKeyPkcs8": B64.encode(pkcs8.as_bytes()),
    })
}

fn org_vectors() -> Value {
    let records = chain_records();
    let rosters: Vec<_> = records
        .iter()
        .map(|r| {
            let mut e = entry(r, roster_signing_input(r));
            e["rosterHash"] = json!(roster_hash(r));
            e
        })
        .collect();
    let fork = fork_record();
    let cert = member_cert();
    let a = attachment();
    let p = approval(&a, &cert);
    let ch = channel("admin2", 3);
    let revocations = [
        revocation(
            RevocationKind::Membership,
            &membership_subject(PROJECT, &kid("member")),
            T0 + 6000,
            "admin2",
            3,
        ),
        revocation(
            RevocationKind::Attachment,
            &a.attachment_id,
            T0 + 6000,
            "admin2",
            3,
        ),
        revocation(RevocationKind::Project, PROJECT_B, T0 + 6000, "admin2", 3),
        revocation(RevocationKind::Channel, CHANNEL, T0 + 6000, "admin2", 3),
    ];
    let removed_admin_revision = roster(
        4,
        Some(&records[2]),
        &["founder", "admin2"],
        "founder",
        T0 + 8000,
    );
    let outsider_cert = membership("member", ProjectRole::Contributor, "outsider", 3, T0 + 3000);
    let d = delegation("admin2", 3, T0 + 8500);
    let sb1 = sandbox();
    let sb2 = hand_off(&sb1, "outsider", "member");
    let mut sb3 = sb2.clone();
    sb3.revision = 3;
    sb3.issued_at += 1000;
    sb3.projects[0].ceiling = Ceiling {
        thread_access: ThreadAccess::Read,
        workspace_access: WorkspaceAccess::Read,
        can_create_threads: false,
    };
    sb3.projects[0].require_approval = true;
    sb3.spec = None;
    sb3.provisioner_device_id = None;
    let sb3 = sign_sandbox(sb3, "admin2");
    let sandbox_entry = |r: &SandboxRecord| {
        let mut e = entry(r, sandbox_signing_input(r));
        e["recordHash"] = json!(sandbox_record_hash(r));
        e
    };
    let assignee_revocation = revocation(
        RevocationKind::Sandbox,
        &sb2.sandbox_id,
        T0 + 12_000,
        "outsider",
        3,
    );
    let admin_sandbox_revocation = revocation(
        RevocationKind::Sandbox,
        &sb1.sandbox_id,
        T0 + 6000,
        "admin2",
        3,
    );
    let mut widening_hand_off = hand_off(&sb1, "outsider", "member");
    widening_hand_off.projects.clear();
    let widening_hand_off = sign_sandbox(widening_hand_off, "member");
    let row = attachment_access(&a, cert.role);
    let mut membership_entry = entry(&cert, membership_signing_input(&cert));
    membership_entry["certificateHash"] = json!(membership_hash(&cert));
    let mut fork_entry = entry(&fork, roster_signing_input(&fork));
    fork_entry["rosterHash"] = json!(roster_hash(&fork));
    json!({
        "conventions": "See docs/orgs-and-projects.md. The device owner is `account`; the device is `deviceCertificate.certificate.deviceId`. Signatures are RFC 6979 deterministic (Rust p256), so Rust reproduces them byte for byte; WebCrypto signatures differ but verify.",
        "keys": {
            "founder": key_entry("founder"), "admin2": key_entry("admin2"),
            "member": key_entry("member"), "outsider": key_entry("outsider"),
        },
        "rosters": rosters,
        "fork": fork_entry,
        "membership": membership_entry,
        "attachment": entry(&a, attachment_signing_input(&a)),
        "approval": entry(&p, approval_signing_input(&p)),
        "revocations": {
            "membership": entry(&revocations[0], revocation_signing_input(&revocations[0])),
            "attachment": entry(&revocations[1], revocation_signing_input(&revocations[1])),
            "project": entry(&revocations[2], revocation_signing_input(&revocations[2])),
            "channel": entry(&revocations[3], revocation_signing_input(&revocations[3])),
            "sandbox": entry(&admin_sandbox_revocation, revocation_signing_input(&admin_sandbox_revocation)),
        },
        "provisioner": entry(&d, provisioner_signing_input(&d)),
        "sandbox": {
            "records": [sandbox_entry(&sb1), sandbox_entry(&sb2), sandbox_entry(&sb3)],
            "assigneeRevocation": entry(&assignee_revocation, revocation_signing_input(&assignee_revocation)),
        },
        "channel": entry(&ch, channel_signing_input(&ch)),
        "effectiveAccess": {
            "scope": row.scope, "workspaceId": row.workspace_id,
            "threadAccess": row.thread_access, "workspaceAccess": row.workspace_access,
            "canCreateThreads": row.can_create_threads,
        },
        "negative": {
            "rosterSignedByRemovedAdmin": removed_admin_revision,
            "membershipSignedByNonAdmin": outsider_cert,
            "sandboxHandOffChangingProjects": widening_hand_off,
        },
    })
}

/// Prints the `org` section of the shared fixtures:
/// `cargo test -p pockymoe-protocol org::tests::print_org_vectors -- --ignored --nocapture`.
#[test]
#[ignore]
fn print_org_vectors() {
    println!("{}", serde_json::to_string_pretty(&org_vectors()).unwrap());
}

#[test]
fn vectors_reproduce_in_all_three_fixture_files() {
    assert!(FIXTURES.iter().all(|f| *f == FIXTURES[0]));
    let fixture = vectors()["org"].clone();
    assert_eq!(fixture, org_vectors());
    // Records parse back from the fixture and verify.
    let records: Vec<Roster> = fixture["rosters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| parse(&e["record"].to_string()).unwrap())
        .collect();
    let chain = VerifiedChain::verify(&records, None).unwrap();
    let cert: MembershipCertificate = parse(&fixture["membership"]["record"].to_string()).unwrap();
    verify_membership(&chain, &cert, Admission::New).unwrap();
    let a: Attachment = parse(&fixture["attachment"]["record"].to_string()).unwrap();
    verify_attachment(&chain, &a, &ctx(&owner())).unwrap();
    assert_eq!(
        a.device_id,
        vectors()["deviceCertificate"]["certificate"]["deviceId"]
    );
    let p: OwnerApproval = parse(&fixture["approval"]["record"].to_string()).unwrap();
    verify_approval(&owner(), &a, &cert, &p).unwrap();
    for (_, r) in fixture["revocations"].as_object().unwrap() {
        verify_revocation(&chain, &parse(&r["record"].to_string()).unwrap()).unwrap();
    }
    let ch: ProjectChannel = parse(&fixture["channel"]["record"].to_string()).unwrap();
    verify_channel(&chain, &ch, Admission::New).unwrap();
    let d: ProvisionerDelegation = parse(&fixture["provisioner"]["record"].to_string()).unwrap();
    assert_eq!(
        verify_provisioner(&chain, &d, Admission::New)
            .unwrap()
            .user_id,
        "user-admin2"
    );
    let sandboxes: Vec<SandboxRecord> = fixture["sandbox"]["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| parse(&e["record"].to_string()).unwrap())
        .collect();
    let head = verify_sandbox_history(&chain, &sandboxes, Admission::New).unwrap();
    assert_eq!(head.revision, 3);
    let by_assignee: OrgRevocation =
        parse(&fixture["sandbox"]["assigneeRevocation"]["record"].to_string()).unwrap();
    verify_sandbox_revocation(&chain, head, &by_assignee).unwrap();
    let negative: SandboxRecord =
        parse(&fixture["negative"]["sandboxHandOffChangingProjects"].to_string()).unwrap();
    assert_eq!(
        verify_sandbox_update(&chain, &sandboxes[0], &negative, Admission::New),
        Err(OrgError::HandOff)
    );
}

// ---------------------------------------------------------------------------
// Roster chain

#[test]
fn valid_chain_verifies_from_genesis_and_from_a_pin() {
    let records = chain_records();
    let chain = chain();
    assert_eq!(chain.head().revision, 3);
    assert_eq!(chain.org_id(), ORG);
    assert!(chain.is_admin(&kid("admin2")) && !chain.is_admin(&kid("founder")));
    let pin = RosterPin {
        revision: 2,
        roster_hash: roster_hash(&records[1]),
    };
    VerifiedChain::verify(&records, Some(&pin)).unwrap();
    // A chain that stops before the pin is a rollback.
    let head = chain.head_pin();
    assert_eq!(
        VerifiedChain::verify(&records[..2], Some(&head)).unwrap_err(),
        OrgError::RosterBelowPin
    );
    // Extending one revision at a time gives the same chain.
    let mut grown = VerifiedChain::verify(&records[..1], None).unwrap();
    assert_eq!(grown.accept(&records[1]), Ok(ChainUpdate::Extended));
    assert_eq!(grown.accept(&records[2]), Ok(ChainUpdate::Extended));
    assert_eq!(grown.accept(&records[2]), Ok(ChainUpdate::Unchanged));
    assert_eq!(grown.head_pin(), head);
}

#[test]
fn forged_or_unsigned_revisions_are_refused_without_freezing() {
    let records = chain_records();
    let mut chain = VerifiedChain::verify(&records[..2], None).unwrap();
    let mut forged = records[2].clone();
    forged.admins = vec![account("outsider")];
    assert_eq!(chain.accept(&forged), Err(OrgError::BadSignature));
    let mut unsigned = records[2].clone();
    unsigned.signature = String::new();
    assert_eq!(
        chain.accept(&unsigned),
        Err(OrgError::InvalidField("signature"))
    );
    // Signed, but by someone who is not an admin of revision 2.
    let outsider = resign_roster(records[2].clone(), "outsider");
    assert_eq!(chain.accept(&outsider), Err(OrgError::SignerNotAdmin));
    // A forged alternative to a held revision does not prove a fork either.
    let mut fake_fork = fork_record();
    fake_fork.signature = sign("outsider", &roster_signing_input(&fake_fork));
    let mut full = VerifiedChain::verify(&records, None).unwrap();
    assert_eq!(full.accept(&fake_fork), Err(OrgError::BadSignature));
    assert!(!chain.is_frozen() && !full.is_frozen());
    // Genesis must be signed by an admin it lists, and must chain to nothing.
    let genesis = resign_roster(records[0].clone(), "outsider");
    assert_eq!(
        VerifiedChain::verify(&[genesis], None).unwrap_err(),
        OrgError::SignerNotAdmin
    );
    let mut broken = records[2].clone();
    broken.prev_hash = Some(roster_hash(&records[0]));
    let broken = resign_roster(broken, "admin2");
    assert_eq!(chain.accept(&broken), Err(OrgError::RosterBroken));
    let gap = roster(4, Some(&records[2]), &["admin2"], "admin2", T0 + 9000);
    assert_eq!(chain.accept(&gap), Err(OrgError::RosterGap));
    assert_eq!(
        VerifiedChain::verify(&[records[0].clone(), records[2].clone()], None).unwrap_err(),
        OrgError::RosterGap
    );
}

#[test]
fn removed_admin_cannot_sign_revisions_or_grants() {
    let records = chain_records();
    let mut chain = chain();
    let next = roster(
        4,
        Some(&records[2]),
        &["founder", "admin2"],
        "founder",
        T0 + 8000,
    );
    assert_eq!(chain.accept(&next), Err(OrgError::SignerNotAdmin));
    assert_eq!(
        vectors()["org"]["negative"]["rosterSignedByRemovedAdmin"],
        serde_json::to_value(&next).unwrap()
    );
    // Naming the revision where they were still admin does not help.
    let late = membership("member", ProjectRole::Contributor, "founder", 2, T0 + 9000);
    assert_eq!(
        verify_membership(&chain, &late, Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        verify_channel(&chain, &channel("founder", 2), Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    // Its revocations stay valid: removal must not resurrect revoked access.
    let r = revocation(RevocationKind::Project, PROJECT, T0 + 1500, "founder", 2);
    verify_revocation(&chain, &r).unwrap();
    // The remaining admin signs a valid next revision.
    let ok = roster(
        4,
        Some(&records[2]),
        &["admin2", "member"],
        "admin2",
        T0 + 8000,
    );
    assert_eq!(chain.accept(&ok), Ok(ChainUpdate::Extended));
}

#[test]
fn fork_is_detected_and_freezes_the_org() {
    let records = chain_records();
    let fork = fork_record();
    let mut chain = chain();
    let stored = member_cert();
    assert_eq!(
        chain.accept(&fork),
        Err(OrgError::RosterFork { revision: 3 })
    );
    assert!(chain.is_frozen());
    assert_eq!(chain.forked_at(), Some(3));
    // Frozen: no new grants, no roster extensions; stored grants keep working.
    assert_eq!(
        verify_membership(&chain, &stored, Admission::New),
        Err(OrgError::OrgFrozen)
    );
    verify_membership(&chain, &stored, Admission::Stored).unwrap();
    let next = roster(4, Some(&records[2]), &["admin2"], "admin2", T0 + 8000);
    assert_eq!(chain.accept(&next), Err(OrgError::OrgFrozen));
    let rows = access_for(
        &chain,
        &[attachment()],
        std::slice::from_ref(&stored),
        &[approval(&attachment(), &stored)],
        &[],
    )
    .unwrap();
    assert_eq!(rows.len(), 1);
    // A chain that holds both alternatives is refused.
    let mut both = records.clone();
    both.push(fork.clone());
    assert_eq!(
        VerifiedChain::verify(&both, None).unwrap_err(),
        OrgError::RosterFork { revision: 3 }
    );
    // A verifier pinned to the honest r3 refuses the forked chain.
    let forked_chain = vec![records[0].clone(), records[1].clone(), fork];
    let pin = VerifiedChain::verify(&records, None).unwrap().head_pin();
    assert_eq!(
        VerifiedChain::verify(&forked_chain, Some(&pin)).unwrap_err(),
        OrgError::PinMismatch
    );
    let mut restored = VerifiedChain::verify(&records, None).unwrap();
    restored.mark_forked(3);
    assert!(restored.is_frozen());
}

#[test]
fn closed_org_ends_access_and_accepts_no_extension() {
    let records = chain_records();
    let mut chain = chain();
    let mut closed = roster(4, Some(&records[2]), &[], "admin2", T0 + 8000);
    closed.closed = true;
    let closed = resign_roster(closed, "admin2");
    assert_eq!(chain.accept(&closed), Ok(ChainUpdate::Extended));
    assert!(chain.is_closed());
    let after = roster(5, Some(&closed), &["admin2"], "admin2", T0 + 9000);
    assert_eq!(chain.accept(&after), Err(OrgError::OrgClosed));
    let cert = member_cert();
    assert_eq!(
        verify_membership(&chain, &cert, Admission::Stored),
        Err(OrgError::OrgClosed)
    );
    let a = attachment();
    assert!(access_for(
        &chain,
        std::slice::from_ref(&a),
        std::slice::from_ref(&cert),
        &[approval(&a, &cert)],
        &[]
    )
    .unwrap()
    .is_empty());
}

// ---------------------------------------------------------------------------
// Attachments, memberships, approvals

#[test]
fn attachment_checks_owner_device_expiry_org_and_pin() {
    let chain = chain();
    let a = attachment();
    let pinned = owner();
    verify_attachment(&chain, &a, &ctx(&pinned)).unwrap();
    // Signed by another key than the pinned owner's.
    let mut by_other = a.clone();
    by_other.signature = sign("outsider", &attachment_signing_input(&by_other));
    assert_eq!(
        verify_attachment(&chain, &by_other, &ctx(&owner())),
        Err(OrgError::WrongOwner)
    );
    let other = AccountKey {
        account_key_id: kid("outsider"),
        account_public_key: account("outsider").account_public_key,
    };
    assert_eq!(
        verify_attachment(&chain, &a, &ctx(&other)),
        Err(OrgError::WrongOwner)
    );
    let mut c = ctx(&pinned);
    c.device_id = "device-2";
    assert_eq!(
        verify_attachment(&chain, &a, &c),
        Err(OrgError::WrongDevice)
    );
    let mut c = ctx(&pinned);
    c.device_org = Some(OTHER_ORG);
    assert_eq!(verify_attachment(&chain, &a, &c), Err(OrgError::OtherOrg));
    c.device_org = Some(ORG);
    verify_attachment(&chain, &a, &c).unwrap();
    let expiring = attachment_with(|a| a.expires_at = Some(T0 + 5000));
    assert_eq!(
        verify_attachment(&chain, &expiring, &ctx(&owner())),
        Err(OrgError::Expired)
    );
    let ahead = attachment_with(|a| a.roster_pin.revision = 9);
    assert_eq!(
        verify_attachment(&chain, &ahead, &ctx(&owner())),
        Err(OrgError::RosterBelowPin)
    );
    let forked_pin = attachment_with(|a| a.roster_pin.roster_hash = roster_hash(&fork_record()));
    assert_eq!(
        verify_attachment(&chain, &forked_pin, &ctx(&owner())),
        Err(OrgError::PinMismatch)
    );
    let elsewhere = attachment_with(|a| a.org_id = OTHER_ORG.into());
    assert_eq!(
        verify_attachment(&chain, &elsewhere, &ctx(&owner())),
        Err(OrgError::OrgMismatch)
    );
}

#[test]
fn membership_needs_an_admin_and_a_revision_in_the_chain() {
    let chain = chain();
    verify_membership(&chain, &member_cert(), Admission::New).unwrap();
    let outsider = resign_membership(member_cert(), "outsider");
    assert_eq!(
        verify_membership(&chain, &outsider, Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        vectors()["org"]["negative"]["membershipSignedByNonAdmin"],
        serde_json::to_value(&outsider).unwrap()
    );
    // A member cannot certify themselves.
    let own = resign_membership(member_cert(), "member");
    assert_eq!(
        verify_membership(&chain, &own, Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    let future = membership("member", ProjectRole::Viewer, "admin2", 7, T0 + 3000);
    assert_eq!(
        verify_membership(&chain, &future, Admission::New),
        Err(OrgError::RevisionNotInChain)
    );
    // admin2 was not an admin of revision 1.
    let early = membership("member", ProjectRole::Viewer, "admin2", 1, T0 + 3000);
    assert_eq!(
        verify_membership(&chain, &early, Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    let mut tampered = member_cert();
    tampered.role = ProjectRole::Viewer;
    tampered.member.account_key_id = kid("outsider");
    tampered.member.account_public_key = account("outsider").account_public_key;
    assert_eq!(
        verify_membership(&chain, &tampered, Admission::New),
        Err(OrgError::BadSignature)
    );
    let mut elsewhere = member_cert();
    elsewhere.org_id = OTHER_ORG.into();
    let elsewhere = resign_membership(elsewhere, "admin2");
    assert_eq!(
        verify_membership(&chain, &elsewhere, Admission::New),
        Err(OrgError::OrgMismatch)
    );
}

#[test]
fn approval_required_attachments_need_the_owner_countersignature() {
    let chain = chain();
    let a = attachment();
    let cert = member_cert();
    assert!(access_for(
        &chain,
        std::slice::from_ref(&a),
        std::slice::from_ref(&cert),
        &[],
        &[]
    )
    .unwrap()
    .is_empty());
    let state = OrgState {
        chain: &chain,
        attachments: &[],
        memberships: &[],
        approvals: &[],
        revocations: &[],
    };
    assert_eq!(
        member_admission(&state, &owner(), &a, &cert, DEVICE, T0, Admission::New).unwrap_err(),
        OrgError::ApprovalRequired
    );
    let p = approval(&a, &cert);
    verify_approval(&owner(), &a, &cert, &p).unwrap();
    let rows = access_for(
        &chain,
        std::slice::from_ref(&a),
        std::slice::from_ref(&cert),
        std::slice::from_ref(&p),
        &[],
    )
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].attachment_id, a.attachment_id);
    assert_eq!(rows[0].project_id, PROJECT);
    // The approval names one certificate: a re-issued one needs a new approval.
    let reissued = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 4500);
    assert_eq!(
        verify_approval(&owner(), &a, &reissued, &p),
        Err(OrgError::ApprovalMismatch)
    );
    // An approval signed by someone else is refused.
    let mut forged = p.clone();
    forged.signature = sign("admin2", &approval_signing_input(&forged));
    assert_eq!(
        verify_approval(&owner(), &a, &cert, &forged),
        Err(OrgError::BadSignature)
    );
    // Without the flag no approval is needed.
    let open = attachment_with(|a| a.require_approval = false);
    assert_eq!(
        access_for(&chain, &[open], &[cert], &[], &[])
            .unwrap()
            .len(),
        1
    );
}

// ---------------------------------------------------------------------------
// Revocations

#[test]
fn revocations_end_memberships_attachments_projects_and_channels() {
    let chain = chain();
    let a = attachment_with(|a| a.require_approval = false);
    let cert = member_cert();
    let subject = membership_subject(PROJECT, &kid("member"));
    let removal = revocation(RevocationKind::Membership, &subject, T0 + 6000, "admin2", 3);
    assert!(access_for(
        &chain,
        std::slice::from_ref(&a),
        std::slice::from_ref(&cert),
        &[],
        std::slice::from_ref(&removal)
    )
    .unwrap()
    .is_empty());
    // Re-adding after the removal: a certificate issued later is valid.
    let readd = membership("member", ProjectRole::Viewer, "admin2", 3, T0 + 7000);
    let rows = access_for(
        &chain,
        std::slice::from_ref(&a),
        &[cert.clone(), readd.clone()],
        &[],
        std::slice::from_ref(&removal),
    )
    .unwrap();
    assert_eq!(rows[0].role, ProjectRole::Viewer);
    // Downgrade: the newest certificate wins, and replaying the old one fails.
    let downgrade = membership("member", ProjectRole::Viewer, "admin2", 3, T0 + 3500);
    let rows = access_for(
        &chain,
        std::slice::from_ref(&a),
        &[cert.clone(), downgrade.clone()],
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(rows[0].role, ProjectRole::Viewer);
    let cut_old = revocation(RevocationKind::Membership, &subject, T0 + 3500, "admin2", 3);
    let rows = access_for(
        &chain,
        std::slice::from_ref(&a),
        std::slice::from_ref(&cert),
        &[],
        &[cut_old],
    )
    .unwrap();
    assert!(rows.is_empty());
    for (kind, subject) in [
        (RevocationKind::Attachment, a.attachment_id.as_str()),
        (RevocationKind::Project, PROJECT),
    ] {
        let r = revocation(kind, subject, T0 + 6000, "admin2", 3);
        assert!(access_for(
            &chain,
            std::slice::from_ref(&a),
            std::slice::from_ref(&cert),
            &[],
            &[r]
        )
        .unwrap()
        .is_empty());
    }
    // A revocation that does not verify is ignored.
    let mut forged = removal.clone();
    forged.signature = sign("member", &revocation_signing_input(&forged));
    assert_eq!(
        verify_revocation(&chain, &forged),
        Err(OrgError::BadSignature)
    );
    assert_eq!(
        access_for(
            &chain,
            std::slice::from_ref(&a),
            std::slice::from_ref(&cert),
            &[],
            &[forged]
        )
        .unwrap()
        .len(),
        1
    );
    // Channels.
    let ch = channel("admin2", 3);
    let revs = Revocations::verified(
        &chain,
        &[revocation(
            RevocationKind::Channel,
            CHANNEL,
            T0 + 8000,
            "admin2",
            3,
        )],
    );
    assert!(revs.channel_revoked(&ch));
    let revs = Revocations::verified(
        &chain,
        &[revocation(
            RevocationKind::Project,
            PROJECT_B,
            T0 + 8000,
            "admin2",
            3,
        )],
    );
    assert!(revs.channel_revoked(&ch));
    assert!(!Revocations::default().channel_revoked(&ch));
}

#[test]
fn revocation_subjects_are_validated() {
    let chain = chain();
    for (kind, subject) in [
        (RevocationKind::Membership, PROJECT.to_string()),
        (RevocationKind::Attachment, PROJECT.to_string()),
        (RevocationKind::Project, "project-1".to_string()),
        (RevocationKind::Channel, B64.encode([1u8; 16])),
    ] {
        let r = revocation(kind, &subject, T0, "admin2", 3);
        assert_eq!(
            verify_revocation(&chain, &r),
            Err(OrgError::InvalidField("subjectId"))
        );
    }
}

// ---------------------------------------------------------------------------
// Effective access

#[test]
fn role_is_clamped_to_the_ceiling() {
    let full = Ceiling {
        thread_access: ThreadAccess::Control,
        workspace_access: WorkspaceAccess::Write,
        can_create_threads: true,
    };
    assert_eq!(clamp(ProjectRole::Contributor, &full), full);
    assert_eq!(
        clamp(ProjectRole::Viewer, &full),
        ProjectRole::Viewer.access()
    );
    let view = Ceiling {
        thread_access: ThreadAccess::Read,
        workspace_access: WorkspaceAccess::None,
        can_create_threads: false,
    };
    assert_eq!(clamp(ProjectRole::Contributor, &view), view);
    let a = attachment();
    let row = attachment_access(&a, ProjectRole::Contributor);
    let expected = &vectors()["org"]["effectiveAccess"];
    assert_eq!(row.thread_access, expected["threadAccess"]);
    assert_eq!(row.workspace_access, expected["workspaceAccess"]);
    assert_eq!(row.can_create_threads, expected["canCreateThreads"]);
    assert_eq!(
        (row.thread_access.as_str(), row.workspace_access.as_str()),
        ("control", "read")
    );
    let viewer = attachment_access(&a, ProjectRole::Viewer);
    assert!(!viewer.can_create_threads && viewer.thread_access == "read");
    // The row names its project, and a merge keeps the attribution.
    assert_eq!(row.project_id.as_deref(), Some(PROJECT));
    let merged = crate::access::merge_access(false, None, &[row], None, Some(WORKSPACE)).unwrap();
    assert_eq!(merged.project_id.as_deref(), Some(PROJECT));
}

#[test]
fn project_rows_compose_with_the_existing_access_rules() {
    let chain = chain();
    let a = attachment_with(|a| a.require_approval = false);
    let rows = access_for(&chain, &[a], &[member_cert()], &[], &[]).unwrap();
    let grants: Vec<_> = rows.into_iter().map(|r| r.access).collect();
    let hit = crate::access::effective_access_from_rows_in(
        false,
        &[],
        &grants,
        None,
        Some(WORKSPACE),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(hit.scope, "workspace");
    assert_eq!(hit.workspace_access, "read");
    assert!(crate::access::effective_access_from_rows_in(
        false,
        &[],
        &grants,
        None,
        Some("workspace-other"),
        &[],
        &[],
    )
    .is_none());
    // A thread in the attached workspace is reached through its workspace.
    let thread = crate::access::effective_access_from_rows_in(
        false,
        &[],
        &grants,
        Some("thread-1"),
        None,
        &[],
        &[WORKSPACE.to_string()],
    )
    .unwrap();
    assert_eq!(thread.thread_access, "control");
    // Whole-device attachments map to the only supported device shape.
    let device = attachment_access(
        &attachment_with(|a| {
            a.scope = AttachmentScope::Device;
            a.workspace_id = None;
        }),
        ProjectRole::Viewer,
    );
    assert_eq!(device.scope, "device");
    assert!(crate::access::supported_grant_shape(
        &device.scope,
        device.workspace_scope.as_deref().unwrap()
    ));
}

#[test]
fn other_members_admins_and_other_orgs_get_nothing() {
    let chain = chain();
    let a = attachment_with(|a| a.require_approval = false);
    // A certificate for someone else does not match this member.
    let other = membership("outsider", ProjectRole::Contributor, "admin2", 3, T0);
    assert!(
        access_for(&chain, std::slice::from_ref(&a), &[other], &[], &[])
            .unwrap()
            .is_empty()
    );
    // Being an admin gives nothing by itself.
    let admin2 = account("admin2");
    let rows = project_access(
        &OrgState {
            chain: &chain,
            attachments: std::slice::from_ref(&a),
            memberships: &[],
            approvals: &[],
            revocations: &[],
        },
        &owner(),
        DEVICE,
        Member {
            user_id: &admin2.user_id,
            account_key_id: &admin2.account_key_id,
        },
        T0,
    )
    .unwrap();
    assert!(rows.is_empty());
    // The owner signed attachments in two orgs for this device: refuse all.
    let elsewhere = attachment_with(|a| {
        a.org_id = OTHER_ORG.into();
        a.attachment_id = B64.encode([8u8; 16]);
    });
    assert_eq!(
        access_for(&chain, &[a.clone(), elsewhere], &[member_cert()], &[], &[]).unwrap_err(),
        OrgError::OtherOrg
    );
    // A forged attachment naming another org is only ignored.
    let mut forged = attachment_with(|a| a.org_id = OTHER_ORG.into());
    forged.signature = sign("outsider", &attachment_signing_input(&forged));
    assert_eq!(
        access_for(&chain, &[a, forged], &[member_cert()], &[], &[])
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn channels_open_both_ways_or_one_way() {
    let chain = chain();
    let ch = channel("admin2", 3);
    verify_channel(&chain, &ch, Admission::New).unwrap();
    assert!(channel_allows(&ch, PROJECT, PROJECT_B));
    assert!(channel_allows(&ch, PROJECT_B, PROJECT));
    assert!(!channel_allows(&ch, PROJECT, PROJECT));
    let mut one_way = ch.clone();
    one_way.direction = ChannelDirection::AToB;
    one_way.project_a = PROJECT_B.into();
    one_way.project_b = PROJECT.into();
    one_way.signature = sign("admin2", &channel_signing_input(&one_way));
    verify_channel(&chain, &one_way, Admission::New).unwrap();
    assert!(channel_allows(&one_way, PROJECT_B, PROJECT));
    assert!(!channel_allows(&one_way, PROJECT, PROJECT_B));
    // A two-way channel has one canonical order; a channel to itself is refused.
    let mut reversed = one_way.clone();
    reversed.direction = ChannelDirection::Both;
    reversed.signature = sign("admin2", &channel_signing_input(&reversed));
    assert_eq!(
        verify_channel(&chain, &reversed, Admission::New),
        Err(OrgError::InvalidField("projectA"))
    );
    let mut same = ch.clone();
    same.project_b = PROJECT.into();
    assert_eq!(
        verify_channel(&chain, &same, Admission::New),
        Err(OrgError::InvalidField("projectB"))
    );
}

// ---------------------------------------------------------------------------
// Project messaging (#195)

const SENDER_DEVICE: &str = "device-x";

/// The member's own device attached to PROJECT, signed by the member's key.
fn sender_attachment(edit: impl FnOnce(&mut Attachment)) -> Attachment {
    let mut a = attachment_with(|a| {
        a.device_id = SENDER_DEVICE.into();
        a.owner_account_key_id = kid("member");
        a.require_approval = false;
    });
    edit(&mut a);
    a.signature = sign("member", &attachment_signing_input(&a));
    a
}

fn route(
    channels: &[ProjectChannel],
    revocations: &[OrgRevocation],
    from: &str,
    to: &str,
) -> OrgResult<Option<String>> {
    let chain = chain();
    project_route(
        &chain,
        &Revocations::verified(&chain, revocations),
        channels,
        from,
        to,
    )
}

#[test]
fn project_sender_needs_its_own_attachment_and_a_live_membership() {
    let chain = chain();
    let none = Revocations::default();
    let a = sender_attachment(|_| {});
    let c = member_cert();
    let now = T0 + 10_000;
    let check =
        |a: &Attachment, c: &MembershipCertificate, revocations: &Revocations, device: &str| {
            verify_project_sender(
                &chain,
                revocations,
                &ProjectSender {
                    attachment: a,
                    membership: c,
                },
                device,
                now,
            )
        };
    let key = check(&a, &c, &none, SENDER_DEVICE).unwrap();
    assert_eq!(key.account_key_id, kid("member"));
    // Another device, or the relay naming a different one.
    assert_eq!(check(&a, &c, &none, DEVICE), Err(OrgError::WrongDevice));
    // A non-member: the certificate names someone else than the attachment's owner.
    let other = membership("other", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    assert_eq!(
        check(&a, &other, &none, SENDER_DEVICE),
        Err(OrgError::MemberMismatch)
    );
    // A membership of another project.
    let mut elsewhere = member_cert();
    elsewhere.project_id = PROJECT_B.into();
    let elsewhere = resign_membership(elsewhere, "admin2");
    assert_eq!(
        check(&a, &elsewhere, &none, SENDER_DEVICE),
        Err(OrgError::MemberMismatch)
    );
    // The attachment must be signed by the certified key.
    let mut forged = a.clone();
    forged.signature = sign("owner", &attachment_signing_input(&forged));
    assert_eq!(
        check(&forged, &c, &none, SENDER_DEVICE),
        Err(OrgError::WrongOwner)
    );
    // A certificate the removed founder signed no longer grants.
    let stale = membership("member", ProjectRole::Viewer, "founder", 2, T0 + 1500);
    assert_eq!(
        check(&a, &stale, &none, SENDER_DEVICE),
        Err(OrgError::SignerNotAdmin)
    );
    // Expired attachment.
    let expired = sender_attachment(|a| a.expires_at = Some(T0 + 9_000));
    assert_eq!(
        check(&expired, &c, &none, SENDER_DEVICE),
        Err(OrgError::Expired)
    );
    // Revocations: membership, attachment, project.
    for r in [
        revocation(
            RevocationKind::Membership,
            &membership_subject(PROJECT, &kid("member")),
            T0 + 9_000,
            "admin2",
            3,
        ),
        revocation(
            RevocationKind::Attachment,
            &a.attachment_id,
            T0 + 9_000,
            "admin2",
            3,
        ),
        revocation(RevocationKind::Project, PROJECT, T0 + 9_000, "admin2", 3),
    ] {
        let revoked = Revocations::verified(&chain, &[r.clone()]);
        assert_eq!(
            check(&a, &c, &revoked, SENDER_DEVICE),
            Err(OrgError::Revoked),
            "{:?}",
            r.kind
        );
    }
    // A revocation dated before the certificate does not end it.
    let older = Revocations::verified(
        &chain,
        &[revocation(
            RevocationKind::Membership,
            &membership_subject(PROJECT, &kid("member")),
            T0 + 2_500,
            "admin2",
            3,
        )],
    );
    assert!(check(&a, &c, &older, SENDER_DEVICE).is_ok());
    // Another org's chain: cross-org is never allowed.
    let r1 = {
        let mut r = roster(1, None, &["founder"], "founder", T0);
        r.org_id = OTHER_ORG.into();
        resign_roster(r, "founder")
    };
    let foreign_chain = VerifiedChain::verify(&[r1], None).unwrap();
    assert_eq!(
        verify_project_sender(
            &foreign_chain,
            &none,
            &ProjectSender {
                attachment: &a,
                membership: &c
            },
            SENDER_DEVICE,
            now
        ),
        Err(OrgError::OrgMismatch)
    );
    // A frozen org opens nothing new.
    let mut frozen = chain.clone();
    frozen.mark_forked(3);
    assert_eq!(
        verify_project_sender(
            &frozen,
            &none,
            &ProjectSender {
                attachment: &a,
                membership: &c
            },
            SENDER_DEVICE,
            now
        ),
        Err(OrgError::OrgFrozen)
    );
}

#[test]
fn project_routes_are_the_same_project_or_a_live_channel_in_its_direction() {
    // Same project: always, without any channel.
    assert_eq!(route(&[], &[], PROJECT, PROJECT), Ok(None));
    // Another project: only over a channel.
    assert_eq!(route(&[], &[], PROJECT, PROJECT_B), Err(OrgError::NoRoute));
    let both = channel("admin2", 3);
    assert_eq!(
        route(&[both.clone()], &[], PROJECT, PROJECT_B),
        Ok(Some(CHANNEL.into()))
    );
    assert_eq!(
        route(&[both.clone()], &[], PROJECT_B, PROJECT),
        Ok(Some(CHANNEL.into()))
    );
    // One way: B reaches A, A does not reach B.
    let mut one_way = both.clone();
    one_way.direction = ChannelDirection::AToB;
    one_way.project_a = PROJECT_B.into();
    one_way.project_b = PROJECT.into();
    one_way.signature = sign("admin2", &channel_signing_input(&one_way));
    assert!(route(&[one_way.clone()], &[], PROJECT_B, PROJECT).is_ok());
    assert_eq!(
        route(&[one_way.clone()], &[], PROJECT, PROJECT_B),
        Err(OrgError::NoRoute)
    );
    // A revoked channel, or one of its projects closed.
    let revoked = revocation(RevocationKind::Channel, CHANNEL, T0 + 9_000, "admin2", 3);
    assert_eq!(
        route(&[both.clone()], &[revoked], PROJECT, PROJECT_B),
        Err(OrgError::NoRoute)
    );
    let closed = revocation(RevocationKind::Project, PROJECT_B, T0 + 9_000, "admin2", 3);
    assert_eq!(
        route(&[both.clone()], &[closed.clone()], PROJECT, PROJECT_B),
        Err(OrgError::Revoked)
    );
    assert_eq!(
        route(&[], &[closed], PROJECT_B, PROJECT_B),
        Err(OrgError::Revoked)
    );
    // A channel the removed founder signed, or a forged one, opens nothing.
    let stale = channel("founder", 2);
    assert_eq!(
        route(&[stale], &[], PROJECT, PROJECT_B),
        Err(OrgError::NoRoute)
    );
    let mut forged = both.clone();
    forged.signature = sign("outsider", &channel_signing_input(&forged));
    assert_eq!(
        route(&[forged], &[], PROJECT, PROJECT_B),
        Err(OrgError::NoRoute)
    );
    // A frozen org routes nothing, not even within one project.
    let mut frozen = chain();
    frozen.mark_forked(3);
    assert_eq!(
        project_route(&frozen, &Revocations::default(), &[both], PROJECT, PROJECT),
        Err(OrgError::OrgFrozen)
    );
}

// ---------------------------------------------------------------------------
// Encoding and malformed input

#[test]
fn records_round_trip_as_camel_case_json() {
    let a = attachment();
    let value = serde_json::to_value(&a).unwrap();
    for name in [
        "attachmentId",
        "deviceId",
        "ownerAccountKeyId",
        "rosterPin",
        "workspaceId",
        "requireApproval",
        "createdAt",
        "expiresAt",
    ] {
        assert!(value.get(name).is_some(), "{name}");
    }
    assert_eq!(value["expiresAt"], Value::Null);
    assert_eq!(
        value["rosterPin"]["rosterHash"],
        json!(a.roster_pin.roster_hash)
    );
    assert_eq!(value["ceiling"]["threadAccess"], "control");
    assert_eq!(parse::<Attachment>(&value.to_string()).unwrap(), a);
    let r = &chain_records()[0];
    let rv = serde_json::to_value(r).unwrap();
    assert_eq!(rv["prevHash"], Value::Null);
    assert!(rv["admins"][0].get("accountPublicKey").is_some());
    assert_eq!(parse::<Roster>(&rv.to_string()).unwrap(), *r);
    let ch = serde_json::to_value(channel("admin2", 3)).unwrap();
    assert_eq!(ch["direction"], "both");
    assert_eq!(ch["projectA"], PROJECT);
    let c = serde_json::to_value(member_cert()).unwrap();
    assert_eq!(c["role"], "contributor");
    assert_eq!(c["member"]["userId"], "user-member");
}

#[test]
fn malformed_and_oversized_input_is_refused() {
    let big = format!(
        "{{\"version\":1,\"pad\":\"{}\"}}",
        "x".repeat(MAX_RECORD_BYTES)
    );
    assert_eq!(
        parse::<MembershipCertificate>(&big).unwrap_err(),
        OrgError::TooLarge
    );
    let mut extra = serde_json::to_value(member_cert()).unwrap();
    extra["admin"] = json!(true);
    assert!(matches!(
        parse::<MembershipCertificate>(&extra.to_string()),
        Err(OrgError::Malformed(_))
    ));
    let mut bad_role = serde_json::to_value(member_cert()).unwrap();
    bad_role["role"] = json!("owner");
    assert!(matches!(
        parse::<MembershipCertificate>(&bad_role.to_string()),
        Err(OrgError::Malformed(_))
    ));
    assert!(matches!(
        parse::<Roster>("not json"),
        Err(OrgError::Malformed(_))
    ));

    let chain = chain();
    let mut v2 = member_cert();
    v2.version = 2;
    assert_eq!(
        verify_membership(&chain, &v2, Admission::New),
        Err(OrgError::UnsupportedVersion)
    );
    let mut newline = member_cert();
    newline.member.label = "mallory\nadmin".into();
    assert_eq!(
        verify_membership(&chain, &newline, Admission::New),
        Err(OrgError::InvalidField("label"))
    );
    let mut upper = member_cert();
    upper.project_id = PROJECT.to_uppercase();
    assert_eq!(
        verify_membership(&chain, &upper, Admission::New),
        Err(OrgError::InvalidField("projectId"))
    );
    let mut padded = member_cert();
    padded.signature.push('=');
    assert_eq!(
        verify_membership(&chain, &padded, Admission::New),
        Err(OrgError::InvalidField("signature"))
    );
    let mut wrong_key_id = member_cert();
    wrong_key_id.member.account_key_id = kid("outsider");
    assert_eq!(
        verify_membership(&chain, &wrong_key_id, Admission::New),
        Err(OrgError::InvalidField("accountKeyId"))
    );
    let mut negative = member_cert();
    negative.issued_at = -1;
    assert_eq!(
        verify_membership(&chain, &negative, Admission::New),
        Err(OrgError::InvalidField("issuedAt"))
    );

    // Rosters: unsorted or duplicate admins, a closed or empty genesis.
    let mut unsorted = chain_records()[1].clone();
    unsorted.admins.reverse();
    let unsorted = resign_roster(unsorted, "founder");
    assert_eq!(
        VerifiedChain::verify(&[chain_records()[0].clone(), unsorted], None).unwrap_err(),
        OrgError::InvalidField("admins")
    );
    let mut dup = chain_records()[0].clone();
    dup.admins.push(dup.admins[0].clone());
    assert_eq!(
        VerifiedChain::verify(&[resign_roster(dup, "founder")], None).unwrap_err(),
        OrgError::InvalidField("admins")
    );
    let mut same_user = chain_records()[1].clone();
    let first = same_user.admins[0].user_id.clone();
    same_user.admins[1].user_id = first;
    assert_eq!(
        VerifiedChain::verify(&[chain_records()[0].clone(), same_user], None).unwrap_err(),
        OrgError::InvalidField("admins")
    );
    let mut closed_genesis = chain_records()[0].clone();
    closed_genesis.closed = true;
    assert_eq!(
        VerifiedChain::verify(&[resign_roster(closed_genesis, "founder")], None).unwrap_err(),
        OrgError::InvalidField("closed")
    );
    let mut empty = chain_records()[0].clone();
    empty.admins.clear();
    assert_eq!(
        VerifiedChain::verify(&[resign_roster(empty, "founder")], None).unwrap_err(),
        OrgError::InvalidField("admins")
    );
    let mut too_many = chain_records()[0].clone();
    too_many.admins = (0..=MAX_ADMINS)
        .map(|i| account(&format!("a{i}")))
        .collect();
    too_many
        .admins
        .sort_by(|a, b| a.account_key_id.cmp(&b.account_key_id));
    assert_eq!(
        VerifiedChain::verify(&[too_many], None).unwrap_err(),
        OrgError::InvalidField("admins")
    );
    let mut prev_on_genesis = chain_records()[0].clone();
    prev_on_genesis.prev_hash = Some(B64.encode([0u8; 32]));
    assert_eq!(
        VerifiedChain::verify(&[prev_on_genesis], None).unwrap_err(),
        OrgError::InvalidField("prevHash")
    );
    assert_eq!(
        VerifiedChain::verify(&[], None).unwrap_err(),
        OrgError::RosterGap
    );

    // Attachments: scope and workspace must agree, creating threads needs control.
    let owner = owner();
    for a in [
        attachment_with(|a| a.workspace_id = None),
        attachment_with(|a| a.scope = AttachmentScope::Device),
        attachment_with(|a| a.workspace_id = Some("-".into())),
    ] {
        assert_eq!(
            verify_attachment(&chain, &a, &ctx(&owner)),
            Err(OrgError::InvalidField("workspaceId"))
        );
    }
    let read_create = attachment_with(|a| a.ceiling.thread_access = ThreadAccess::Read);
    assert_eq!(
        verify_attachment(&chain, &read_create, &ctx(&owner)),
        Err(OrgError::InvalidField("ceiling"))
    );
    let backwards = attachment_with(|a| a.expires_at = Some(a.created_at));
    assert_eq!(
        verify_attachment(&chain, &backwards, &ctx(&owner)),
        Err(OrgError::InvalidField("expiresAt"))
    );
    let short_id = attachment_with(|a| a.attachment_id = B64.encode([7u8; 8]));
    assert_eq!(
        verify_attachment(&chain, &short_id, &ctx(&owner)),
        Err(OrgError::InvalidField("attachmentId"))
    );
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(OrgError::RosterFork { revision: 3 }.code(), "org_fork");
    assert_eq!(
        OrgError::RosterFork { revision: 3 }.to_string(),
        "org_fork at revision 3"
    );
    assert_eq!(
        OrgError::InvalidField("label").to_string(),
        "org_record_invalid: label"
    );
    assert_eq!(OrgError::SandboxMismatch.code(), "sandbox_record_mismatch");
    assert_eq!(OrgError::SandboxStale.code(), "sandbox_record_stale");
    assert_eq!(OrgError::SandboxConflict.code(), "sandbox_record_conflict");
    assert_eq!(OrgError::HandOff.code(), "sandbox_handoff_invalid");
    assert_eq!(RevocationKind::Sandbox.as_str(), "sandbox");
}

// ---------------------------------------------------------------------------
// Provisioner delegations and sandbox records

#[test]
fn provisioner_delegation_needs_a_current_admin_owner_and_the_pin() {
    let chain = chain();
    let d = delegation("admin2", 3, T0 + 8500);
    assert_eq!(
        verify_provisioner(&chain, &d, Admission::New)
            .unwrap()
            .account_key_id,
        kid("admin2")
    );
    // Not an admin, or an admin removed since the pinned revision.
    assert_eq!(
        verify_provisioner(&chain, &delegation("member", 3, T0), Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        verify_provisioner(&chain, &delegation("founder", 2, T0), Admission::Stored),
        Err(OrgError::SignerNotAdmin)
    );
    // The pin must be in the chain with its hash.
    let mut wrong_pin = d.clone();
    wrong_pin.roster_pin.roster_hash = chain.hash_at(2).unwrap().to_string();
    wrong_pin.signature = sign("admin2", &provisioner_signing_input(&wrong_pin));
    assert_eq!(
        verify_provisioner(&chain, &wrong_pin, Admission::New),
        Err(OrgError::PinMismatch)
    );
    // Signed by another key than the owner it names.
    let mut forged = d.clone();
    forged.signature = sign("member", &provisioner_signing_input(&forged));
    assert_eq!(
        verify_provisioner(&chain, &forged, Admission::New),
        Err(OrgError::BadSignature)
    );
    let mut blank = d.clone();
    blank.connection_label = String::new();
    assert_eq!(
        verify_provisioner(&chain, &blank, Admission::New),
        Err(OrgError::InvalidField("connectionLabel"))
    );
    // A frozen org keeps the stored delegation and takes no new one.
    let mut frozen = chain.clone();
    frozen.mark_forked(3);
    assert_eq!(
        verify_provisioner(&frozen, &d, Admission::New),
        Err(OrgError::OrgFrozen)
    );
    assert!(verify_provisioner(&frozen, &d, Admission::Stored).is_ok());
}

#[test]
fn the_newest_valid_delegation_is_the_provisioner() {
    let chain = chain();
    let old = delegation("admin2", 3, T0 + 8500);
    let mut newer = delegation("admin2", 3, T0 + 9500);
    newer.device_id = "device-provisioner-2".into();
    newer.signature = sign("admin2", &provisioner_signing_input(&newer));
    let removed = delegation("founder", 2, T0 + 99_000);
    let all = [old.clone(), removed, newer.clone()];
    assert_eq!(current_provisioner(&chain, &all), Some(&newer));
    assert_eq!(current_provisioner(&chain, &all[..2]), Some(&old));
    assert_eq!(current_provisioner(&chain, &all[1..2]), None);
    // Equal times pick the same one whatever the order.
    let mut tie = newer.clone();
    tie.device_id = "device-provisioner-3".into();
    tie.signature = sign("admin2", &provisioner_signing_input(&tie));
    assert_eq!(
        current_provisioner(&chain, &[newer.clone(), tie.clone()]),
        current_provisioner(&chain, &[tie, newer]),
    );
}

#[test]
fn sandbox_revision_one_is_signed_by_a_current_admin_of_its_pin() {
    let chain = chain();
    let r = sandbox();
    verify_sandbox_record(&chain, &r, Admission::New).unwrap();
    assert_eq!(
        verify_sandbox_record(&chain, &sign_sandbox(r.clone(), "member"), Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    // The founder was an admin at r2 but not of the head.
    let pinned_r2 = sandbox_with(|r| {
        r.roster_pin = RosterPin {
            revision: 2,
            roster_hash: chain.hash_at(2).unwrap().into(),
        }
    });
    verify_sandbox_record(&chain, &pinned_r2, Admission::New).unwrap();
    assert_eq!(
        verify_sandbox_record(
            &chain,
            &sign_sandbox(pinned_r2, "founder"),
            Admission::Stored
        ),
        Err(OrgError::SignerNotAdmin)
    );
    let bad_pin = sandbox_with(|r| r.roster_pin.roster_hash = B64.encode([0u8; 32]));
    assert_eq!(
        verify_sandbox_record(&chain, &bad_pin, Admission::New),
        Err(OrgError::PinMismatch)
    );
    let mut tampered = r.clone();
    tampered.projects[0].ceiling.workspace_access = WorkspaceAccess::Read;
    assert_eq!(
        verify_sandbox_record(&chain, &tampered, Admission::New),
        Err(OrgError::BadSignature)
    );
    let mut other = r.clone();
    other.org_id = OTHER_ORG.into();
    assert_eq!(
        verify_sandbox_record(&chain, &other, Admission::New),
        Err(OrgError::OrgMismatch)
    );
    let mut frozen = chain.clone();
    frozen.mark_forked(3);
    assert_eq!(
        verify_sandbox_record(&frozen, &r, Admission::New),
        Err(OrgError::OrgFrozen)
    );
    verify_sandbox_record(&frozen, &r, Admission::Stored).unwrap();
}

#[test]
fn sandbox_record_shapes_are_checked() {
    let chain = chain();
    let manual = sandbox_with(|r| {
        r.provisioner_device_id = None;
        r.spec = None;
    });
    verify_sandbox_record(&chain, &manual, Admission::New).unwrap();
    let input = sandbox_signing_input(&manual);
    assert!(input.contains(&format!("\n{SANDBOX_DEVICE}\n-\n1\n")));
    assert!(input.ends_with(&format!(
        "\n-\n{}\n{}",
        manual.issued_at, manual.signer_account_key_id
    )));
    let project = |id: &str, attachment: u8| SandboxProject {
        attachment_id: B64.encode([attachment; 16]),
        project_id: id.into(),
        ceiling: Ceiling {
            thread_access: ThreadAccess::Read,
            workspace_access: WorkspaceAccess::None,
            can_create_threads: false,
        },
        require_approval: true,
    };
    let cases: Vec<(SandboxRecord, &str)> = vec![
        (sandbox_with(|r| r.spec = None), "provisionerDeviceId"),
        (
            sandbox_with(|r| r.provisioner_device_id = None),
            "provisionerDeviceId",
        ),
        (
            sandbox_with(|r| r.provisioner_device_id = Some("-".into())),
            "provisionerDeviceId",
        ),
        (sandbox_with(|r| r.sandbox_id = PROJECT.into()), "sandboxId"),
        (sandbox_with(|r| r.revision = 0), "revision"),
        (
            sandbox_with(|r| r.projects[0].ceiling.thread_access = ThreadAccess::Read),
            "ceiling",
        ),
        (
            sandbox_with(|r| r.projects.push(project(PROJECT, 12))),
            "projects",
        ),
        (
            sandbox_with(|r| r.projects.push(project(PROJECT_B, 11))),
            "projects",
        ),
        (
            sandbox_with(|r| r.projects[0].project_id = "project".into()),
            "projectId",
        ),
        (
            sandbox_with(|r| {
                r.projects = (0..=MAX_SANDBOX_PROJECTS as u8)
                    .map(|i| project(&test_uuid(i), i))
                    .collect()
            }),
            "projects",
        ),
        (sandbox_with(|r| r.spec.as_mut().unwrap().cpu = 0.0), "cpu"),
        (
            sandbox_with(|r| r.spec.as_mut().unwrap().cpu = f64::NAN),
            "cpu",
        ),
        (
            sandbox_with(|r| r.spec.as_mut().unwrap().memory_bytes = 1 << 20),
            "memoryBytes",
        ),
        (sandbox_with(|r| r.spec.as_mut().unwrap().pids = 1), "pids"),
        (
            sandbox_with(|r| r.spec.as_mut().unwrap().nofile = 2_000_000),
            "nofile",
        ),
        (
            sandbox_with(|r| r.spec.as_mut().unwrap().image = "a\nb".into()),
            "image",
        ),
        (sandbox_with(|r| r.assignee.label = String::new()), "label"),
        (sandbox_with(|r| r.issued_at = -1), "issuedAt"),
    ];
    for (r, name) in cases {
        assert_eq!(
            verify_sandbox_record(&chain, &r, Admission::New),
            Err(OrgError::InvalidField(name)),
            "{name}"
        );
    }
    // The largest record fits in the record limit.
    let long = "x".repeat(MAX_TOKEN_BYTES);
    let full = sandbox_with(|r| {
        r.device_id = long.clone();
        r.provisioner_device_id = Some(long.clone());
        r.assignee.user_id = long.clone();
        r.assignee.label = long.clone();
        r.spec.as_mut().unwrap().image = long.clone();
        r.projects = (0..MAX_SANDBOX_PROJECTS as u8)
            .map(|i| SandboxProject {
                attachment_id: B64.encode([i; 16]),
                project_id: test_uuid(i),
                ceiling: Ceiling {
                    thread_access: ThreadAccess::Control,
                    workspace_access: WorkspaceAccess::Write,
                    can_create_threads: true,
                },
                require_approval: false,
            })
            .collect();
    });
    let json = serde_json::to_string(&full).unwrap();
    assert!(json.len() <= MAX_RECORD_BYTES, "{}", json.len());
    assert_eq!(parse::<SandboxRecord>(&json).unwrap(), full);
    verify_sandbox_record(&chain, &full, Admission::New).unwrap();
}

#[test]
fn the_assignee_hands_off_only_the_assignee_to_the_next_revision() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    assert_eq!(
        verify_sandbox_update(&chain, &r1, &r2, Admission::New),
        Ok(SandboxUpdate::Advanced)
    );
    // A hand-off verifies only after its predecessor.
    assert_eq!(
        verify_sandbox_record(&chain, &r2, Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    // Anything else changed, a skipped revision, or a hand-off to oneself.
    let mut wider = hand_off(&r1, "outsider", "member");
    wider.projects[0].require_approval = true;
    let mut resized = r2.clone();
    resized.spec.as_mut().unwrap().preset = SandboxPreset::Large;
    let mut repinned = r2.clone();
    repinned.roster_pin = RosterPin {
        revision: 2,
        roster_hash: chain.hash_at(2).unwrap().into(),
    };
    let mut skipped = r2.clone();
    skipped.revision = 3;
    let mut same = r2.clone();
    same.assignee = account("member");
    for r in [wider, resized, repinned, skipped, same] {
        assert_eq!(
            verify_sandbox_update(&chain, &r1, &sign_sandbox(r, "member"), Admission::New),
            Err(OrgError::HandOff)
        );
    }
    // Only the held revision's assignee: not someone else, not the next one.
    assert_eq!(
        verify_sandbox_update(
            &chain,
            &r1,
            &hand_off(&r1, "outsider", "outsider"),
            Admission::New
        ),
        Err(OrgError::SignerNotAdmin)
    );
    let r3 = hand_off(&r2, "member", "member");
    assert_eq!(
        verify_sandbox_update(&chain, &r2, &r3, Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        verify_sandbox_update(
            &chain,
            &r2,
            &hand_off(&r2, "member", "outsider"),
            Admission::New
        ),
        Ok(SandboxUpdate::Advanced)
    );
    // Forged under the assignee's name.
    let mut forged = r2.clone();
    forged.signature = sign("outsider", &sandbox_signing_input(&forged));
    assert_eq!(
        verify_sandbox_update(&chain, &r1, &forged, Admission::New),
        Err(OrgError::BadSignature)
    );
    // A closed or frozen org takes no hand-off.
    let mut frozen = chain.clone();
    frozen.mark_forked(3);
    assert_eq!(
        verify_sandbox_update(&frozen, &r1, &r2, Admission::New),
        Err(OrgError::OrgFrozen)
    );
}

#[test]
fn sandbox_verifiers_keep_the_highest_revision() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    assert_eq!(
        verify_sandbox_update(&chain, &r1, &r1, Admission::New),
        Ok(SandboxUpdate::Unchanged)
    );
    // Re-signing the same content is the same record.
    assert_eq!(
        verify_sandbox_update(
            &chain,
            &r1,
            &sign_sandbox(r1.clone(), "admin2"),
            Admission::New
        ),
        Ok(SandboxUpdate::Unchanged)
    );
    assert_eq!(
        verify_sandbox_update(&chain, &r2, &r1, Admission::New),
        Err(OrgError::SandboxStale)
    );
    let other = sandbox_with(|r| r.assignee = account("outsider"));
    assert_eq!(
        verify_sandbox_update(&chain, &r1, &other, Admission::New),
        Err(OrgError::SandboxConflict)
    );
    // An admin may change anything but the identity, and skip revisions.
    let admin_r5 = sandbox_with(|r| {
        r.revision = 5;
        r.issued_at += 5000;
        r.assignee = account("outsider");
        r.projects.clear();
        r.spec.as_mut().unwrap().preset = SandboxPreset::Medium;
    });
    assert_eq!(
        verify_sandbox_update(&chain, &r2, &admin_r5, Admission::New),
        Ok(SandboxUpdate::Advanced)
    );
    for (edit, error) in [
        (
            Box::new(|r: &mut SandboxRecord| r.device_id = "device-other".into())
                as Box<dyn Fn(&mut SandboxRecord)>,
            OrgError::SandboxMismatch,
        ),
        (
            Box::new(|r: &mut SandboxRecord| r.sandbox_id = B64.encode([8u8; 16])),
            OrgError::SandboxMismatch,
        ),
        (
            Box::new(|r: &mut SandboxRecord| r.issued_at = T0),
            OrgError::InvalidField("issuedAt"),
        ),
    ] {
        let next = sandbox_with(|r| {
            r.revision = 2;
            r.issued_at += 1000;
            edit(r);
        });
        assert_eq!(
            verify_sandbox_update(&chain, &r1, &next, Admission::New),
            Err(error)
        );
    }
}

#[test]
fn sandbox_history_starts_at_an_admin_signed_revision() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    let r3 = hand_off(&r2, "member", "outsider");
    let records = [r1.clone(), r2.clone(), r3.clone()];
    assert_eq!(
        verify_sandbox_history(&chain, &records, Admission::New),
        Ok(&r3)
    );
    assert_eq!(
        verify_sandbox_history(&chain, &records[1..], Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        verify_sandbox_history(&chain, &[r1.clone(), r3.clone()], Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        verify_sandbox_history(&chain, &[r1.clone(), r1.clone()], Admission::New),
        Err(OrgError::InvalidField("revision"))
    );
    assert_eq!(
        verify_sandbox_history(&chain, &[], Admission::New),
        Err(OrgError::InvalidField("revision"))
    );
}

#[test]
fn sandbox_revocations_come_from_an_admin_or_the_current_assignee() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    let id = r1.sandbox_id.clone();
    let by_admin = revocation(RevocationKind::Sandbox, &id, T0 + 12_000, "admin2", 3);
    verify_revocation(&chain, &by_admin).unwrap();
    verify_sandbox_revocation(&chain, &r2, &by_admin).unwrap();
    assert!(Revocations::verified(&chain, std::slice::from_ref(&by_admin)).sandbox_closed(&id));
    // The assignee of the held revision; the earlier one no longer.
    let by_assignee = revocation(RevocationKind::Sandbox, &id, T0 + 12_000, "outsider", 3);
    let by_former = revocation(RevocationKind::Sandbox, &id, T0 + 12_000, "member", 3);
    verify_sandbox_revocation(&chain, &r2, &by_assignee).unwrap();
    verify_sandbox_revocation(&chain, &r1, &by_former).unwrap();
    assert_eq!(
        verify_sandbox_revocation(&chain, &r2, &by_former),
        Err(OrgError::SignerNotAdmin)
    );
    // An assignee revocation is not an admin one: `Revocations` drops it.
    assert!(!Revocations::verified(&chain, std::slice::from_ref(&by_assignee)).sandbox_closed(&id));
    assert!(sandbox_revoked(
        &chain,
        &r2,
        &[by_former.clone(), by_assignee.clone()]
    ));
    assert!(!sandbox_revoked(
        &chain,
        &r2,
        std::slice::from_ref(&by_former)
    ));
    // It names this sandbox, a revision in the chain, and verifies.
    let other = revocation(
        RevocationKind::Sandbox,
        &B64.encode([8u8; 16]),
        T0 + 12_000,
        "outsider",
        3,
    );
    assert_eq!(
        verify_sandbox_revocation(&chain, &r2, &other),
        Err(OrgError::InvalidField("subjectId"))
    );
    let attachment_kind = revocation(RevocationKind::Attachment, &id, T0, "outsider", 3);
    assert_eq!(
        verify_sandbox_revocation(&chain, &r2, &attachment_kind),
        Err(OrgError::InvalidField("subjectId"))
    );
    let unknown_revision = revocation(RevocationKind::Sandbox, &id, T0, "outsider", 9);
    assert_eq!(
        verify_sandbox_revocation(&chain, &r2, &unknown_revision),
        Err(OrgError::RevisionNotInChain)
    );
    let mut forged = by_assignee.clone();
    forged.revoked_at += 1;
    assert_eq!(
        verify_sandbox_revocation(&chain, &r2, &forged),
        Err(OrgError::BadSignature)
    );
    // The subject is a sandbox ID.
    assert_eq!(
        verify_revocation(
            &chain,
            &revocation(RevocationKind::Sandbox, PROJECT, T0, "admin2", 3)
        ),
        Err(OrgError::InvalidField("subjectId"))
    );
}

#[test]
fn sandbox_records_round_trip_as_camel_case_json() {
    let r = sandbox();
    let value = serde_json::to_value(&r).unwrap();
    for name in [
        "orgId",
        "sandboxId",
        "deviceId",
        "provisionerDeviceId",
        "rosterPin",
        "issuedAt",
        "signerAccountKeyId",
    ] {
        assert!(value.get(name).is_some(), "{name}");
    }
    assert_eq!(value["assignee"]["accountKeyId"], json!(kid("member")));
    assert_eq!(
        value["projects"][0]["attachmentId"],
        json!(B64.encode(SANDBOX_PROJECT_ATTACHMENT))
    );
    assert_eq!(value["projects"][0]["requireApproval"], false);
    assert_eq!(value["spec"]["preset"], "small");
    assert_eq!(value["spec"]["memoryBytes"], json!(4u64 << 30));
    assert_eq!(parse::<SandboxRecord>(&value.to_string()).unwrap(), r);
    let mut extra = value.clone();
    extra["spec"]["gpu"] = json!(1);
    assert!(matches!(
        parse::<SandboxRecord>(&extra.to_string()),
        Err(OrgError::Malformed(_))
    ));
    let d = serde_json::to_value(delegation("admin2", 3, T0)).unwrap();
    assert_eq!(d["connectionLabel"], "dokploy-main");
    assert_eq!(d["ownerAccountKeyId"], json!(kid("admin2")));
    let rev = serde_json::to_value(revocation(
        RevocationKind::Sandbox,
        &r.sandbox_id,
        T0,
        "admin2",
        3,
    ))
    .unwrap();
    assert_eq!(rev["kind"], "sandbox");
    assert!(sandbox_signing_input(&r).contains("\nsmall\n1.5\n4294967296\n4096\n65536\n"));
}
