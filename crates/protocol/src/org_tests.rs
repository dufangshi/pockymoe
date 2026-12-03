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

/// The verifiers' clock in the sandbox tests.
const NOW: i64 = T0 + 100_000;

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
        prev_hash: None,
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
            cpu_millis: 1500,
            memory_bytes: 4 << 30,
            pids: 4096,
            nofile: 65536,
            image: "ghcr.io/dufangshi/pockymoe-sandbox:0.14.10".into(),
            profile: None,
            allow_tun: None,
        }),
        keep_workspace: false,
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

/// The revision after `prev`, edited, unsigned.
fn next_of(prev: &SandboxRecord, edit: impl FnOnce(&mut SandboxRecord)) -> SandboxRecord {
    let mut r = prev.clone();
    r.revision += 1;
    r.prev_hash = Some(sandbox_record_hash(prev));
    r.issued_at += 1000;
    edit(&mut r);
    r
}

/// The next revision with another assignee, signed by `signer`.
fn hand_off(prev: &SandboxRecord, to: &str, signer: &str) -> SandboxRecord {
    sign_sandbox(next_of(prev, |r| r.assignee = account(to)), signer)
}

/// The next revision, edited and signed by admin2.
fn admin_next(prev: &SandboxRecord, edit: impl FnOnce(&mut SandboxRecord)) -> SandboxRecord {
    sign_sandbox(next_of(prev, edit), "admin2")
}

fn sandbox_revocation(revision: u64, signer: &str, at: i64) -> OrgRevocation {
    revocation(
        RevocationKind::Sandbox,
        &sandbox_subject(&sandbox_id(), revision),
        at,
        signer,
        3,
    )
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
    let od = org_device_record();
    let odp = org_device_policy_record(&od.org_device_id);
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
        revocation(
            RevocationKind::OrgDevice,
            &od.org_device_id,
            T0 + 6000,
            "admin2",
            3,
        ),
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
    let mut d_entry = entry(&d, provisioner_signing_input(&d));
    d_entry["provisionerHash"] = json!(provisioner_hash(&d));
    let d_revocation = revocation(
        RevocationKind::Provisioner,
        &provisioner_hash(&d),
        T0 + 9500,
        "admin2",
        3,
    );
    let sb1 = sandbox();
    let sb2 = hand_off(&sb1, "outsider", "member");
    let sb3 = admin_next(&sb2, |r| {
        r.projects[0].ceiling = Ceiling {
            thread_access: ThreadAccess::Read,
            workspace_access: WorkspaceAccess::Read,
            can_create_threads: false,
        };
        r.projects[0].require_approval = true;
        r.spec = None;
        r.provisioner_device_id = None;
    });
    // An admin's reassignment at revision 2, competing with the hand-off.
    let competing = admin_next(&sb1, |r| r.assignee = account("admin2"));
    // A second hand-off of revision 1 by its assignee: a fork, never a replacement.
    let rival = hand_off(&sb1, "admin2", "member");
    // A hand-off that keeps the repositories (`keepWorkspace: true`).
    let keeping = sign_sandbox(
        next_of(&sb1, |r| {
            r.assignee = account("outsider");
            r.keep_workspace = true;
        }),
        "member",
    );
    let sandbox_entry = |r: &SandboxRecord| {
        let mut e = entry(r, sandbox_signing_input(r));
        e["recordHash"] = json!(sandbox_record_hash(r));
        e
    };
    let assignee_revocation = sandbox_revocation(3, "outsider", T0 + 12_000);
    let admin_sandbox_revocation = sandbox_revocation(3, "admin2", T0 + 12_000);
    let widening_hand_off = sign_sandbox(
        next_of(&sb1, |r| {
            r.assignee = account("outsider");
            r.projects.clear();
        }),
        "member",
    );
    let row = attachment_access(&a, cert.role);
    let mut membership_entry = entry(&cert, membership_signing_input(&cert));
    membership_entry["certificateHash"] = json!(membership_hash(&cert));
    let mut fork_entry = entry(&fork, roster_signing_input(&fork));
    fork_entry["rosterHash"] = json!(roster_hash(&fork));
    let mut odp_entry = entry(&odp, org_device_policy_signing_input(&odp));
    odp_entry["policyHash"] = json!(org_device_policy_hash(&odp));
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
            "orgDevice": entry(&revocations[4], revocation_signing_input(&revocations[4])),
        },
        "orgDevice": entry(&od, org_device_signing_input(&od)),
        "orgDevicePolicy": odp_entry,
        "provisioner": d_entry,
        "provisionerRevocation": entry(&d_revocation, revocation_signing_input(&d_revocation)),
        "sandbox": {
            "now": NOW,
            "records": [sandbox_entry(&sb1), sandbox_entry(&sb2), sandbox_entry(&sb3)],
            "competing": sandbox_entry(&competing),
            "rivalHandOff": sandbox_entry(&rival),
            "keepingHandOff": sandbox_entry(&keeping),
            "assigneeRevocation": entry(&assignee_revocation, revocation_signing_input(&assignee_revocation)),
            "adminRevocation": entry(&admin_sandbox_revocation, revocation_signing_input(&admin_sandbox_revocation)),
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
            "sandboxRevocationByFormerAssignee": sandbox_revocation(1, "member", T0 + 12_000),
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
        verify_provisioner(&chain, &d, Admission::New, NOW)
            .unwrap()
            .user_id,
        "user-admin2"
    );
    let ended: OrgRevocation =
        parse(&fixture["provisionerRevocation"]["record"].to_string()).unwrap();
    verify_provisioner_revocation(&chain, &ended, Admission::New, NOW).unwrap();
    assert_eq!(ended.subject_id, fixture["provisioner"]["provisionerHash"]);
    let sandboxes: Vec<SandboxRecord> = fixture["sandbox"]["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| parse(&e["record"].to_string()).unwrap())
        .collect();
    let head = verify_sandbox_history(&chain, &sandboxes, &[], Admission::New, NOW).unwrap();
    assert_eq!(head.revision, 3);
    // The admin's reassignment beats the hand-off at revision 2.
    let competing: SandboxRecord =
        parse(&fixture["sandbox"]["competing"]["record"].to_string()).unwrap();
    assert_eq!(
        verify_sandbox_update(
            &chain,
            &sandboxes[..2],
            &competing,
            &[],
            false,
            Admission::New,
            NOW
        ),
        Ok(SandboxUpdate::Advanced {
            history: vec![competing.clone()],
            hand_offs_frozen: false
        })
    );
    assert_eq!(
        verify_sandbox_update(
            &chain,
            std::slice::from_ref(&competing),
            &sandboxes[1],
            &[],
            false,
            Admission::New,
            NOW
        ),
        Err(OrgError::SandboxConflict {
            hand_off_fork: false
        })
    );
    let keeping: SandboxRecord =
        parse(&fixture["sandbox"]["keepingHandOff"]["record"].to_string()).unwrap();
    assert!(keeping.keep_workspace);
    assert!(matches!(
        verify_sandbox_update(
            &chain,
            &sandboxes[..1],
            &keeping,
            &[],
            false,
            Admission::New,
            NOW
        ),
        Ok(SandboxUpdate::Advanced { .. })
    ));
    let rival: SandboxRecord =
        parse(&fixture["sandbox"]["rivalHandOff"]["record"].to_string()).unwrap();
    assert_eq!(
        verify_sandbox_update(
            &chain,
            &sandboxes[..2],
            &rival,
            &[],
            false,
            Admission::New,
            NOW
        ),
        Err(OrgError::SandboxConflict {
            hand_off_fork: true
        })
    );
    for name in ["assigneeRevocation", "adminRevocation"] {
        let r: OrgRevocation = parse(&fixture["sandbox"][name]["record"].to_string()).unwrap();
        verify_sandbox_revocation(&chain, &sandbox_id(), &sandboxes, &r, Admission::New, NOW)
            .unwrap();
    }
    let former: OrgRevocation =
        parse(&fixture["negative"]["sandboxRevocationByFormerAssignee"].to_string()).unwrap();
    assert_eq!(
        verify_sandbox_revocation(
            &chain,
            &sandbox_id(),
            &sandboxes,
            &former,
            Admission::New,
            NOW
        ),
        Err(OrgError::SignerNotAdmin)
    );
    verify_sandbox_revocation(
        &chain,
        &sandbox_id(),
        &sandboxes[..1],
        &former,
        Admission::New,
        NOW,
    )
    .unwrap();
    let negative: SandboxRecord =
        parse(&fixture["negative"]["sandboxHandOffChangingProjects"].to_string()).unwrap();
    assert_eq!(
        verify_sandbox_update(
            &chain,
            &sandboxes[..1],
            &negative,
            &[],
            false,
            Admission::New,
            NOW
        ),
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
    assert_eq!(
        OrgError::SandboxConflict {
            hand_off_fork: true
        }
        .code(),
        "sandbox_record_conflict"
    );
    assert_eq!(OrgError::HandOffsFrozen.code(), "sandbox_handoffs_frozen");
    assert_eq!(OrgError::HandOff.code(), "sandbox_handoff_invalid");
    assert_eq!(RevocationKind::Sandbox.as_str(), "sandbox");
    assert_eq!(RevocationKind::Provisioner.as_str(), "provisioner");
    assert_eq!(OrgError::SandboxHistoryFull.code(), "sandbox_history_full");
    assert_eq!(OrgError::NotMember.code(), "sandbox_assignee_not_member");
    assert_eq!(OrgError::FutureTime.code(), "org_record_future");
}

// ---------------------------------------------------------------------------
// Provisioner delegations and sandbox records

fn update(
    chain: &VerifiedChain,
    history: &[SandboxRecord],
    next: &SandboxRecord,
) -> OrgResult<SandboxUpdate> {
    verify_sandbox_update(chain, history, next, &[], false, Admission::New, NOW)
}

fn advanced(records: &[&SandboxRecord]) -> OrgResult<SandboxUpdate> {
    Ok(SandboxUpdate::Advanced {
        history: records.iter().map(|r| (*r).clone()).collect(),
        hand_offs_frozen: false,
    })
}

/// r4: admin2 hands the org to the outsider, so admin2's records lapse.
fn chain_without_admin2() -> VerifiedChain {
    let mut records = chain_records();
    records.push(roster(
        4,
        Some(&records[2]),
        &["outsider"],
        "admin2",
        T0 + 50_000,
    ));
    VerifiedChain::verify(&records, None).unwrap()
}

#[test]
fn provisioner_delegation_needs_a_current_admin_owner_and_the_pin() {
    let chain = chain();
    let d = delegation("admin2", 3, T0 + 8500);
    let verify =
        |d: &ProvisionerDelegation, admission| verify_provisioner(&chain, d, admission, NOW);
    assert_eq!(
        verify(&d, Admission::New).unwrap().account_key_id,
        kid("admin2")
    );
    assert_eq!(
        verify(&delegation("member", 3, T0), Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    // An admin removed since the pinned revision.
    assert_eq!(
        verify(&delegation("founder", 2, T0), Admission::Stored),
        Err(OrgError::SignerNotAdmin)
    );
    let mut wrong_pin = d.clone();
    wrong_pin.roster_pin.roster_hash = chain.hash_at(2).unwrap().to_string();
    wrong_pin.signature = sign("admin2", &provisioner_signing_input(&wrong_pin));
    assert_eq!(
        verify(&wrong_pin, Admission::New),
        Err(OrgError::PinMismatch)
    );
    let mut forged = d.clone();
    forged.signature = sign("member", &provisioner_signing_input(&forged));
    assert_eq!(verify(&forged, Admission::New), Err(OrgError::BadSignature));
    let mut blank = d.clone();
    blank.connection_label = String::new();
    assert_eq!(
        verify(&blank, Admission::New),
        Err(OrgError::InvalidField("connectionLabel"))
    );
    // `createdAt` is bounded by the verifier's clock.
    let ahead = delegation("admin2", 3, NOW + MAX_CLOCK_SKEW_MS);
    verify(&ahead, Admission::New).unwrap();
    let future = delegation("admin2", 3, NOW + MAX_CLOCK_SKEW_MS + 1);
    assert_eq!(verify(&future, Admission::New), Err(OrgError::FutureTime));
    let mut frozen = chain.clone();
    frozen.mark_forked(3);
    assert_eq!(
        verify_provisioner(&frozen, &d, Admission::New, NOW),
        Err(OrgError::OrgFrozen)
    );
    assert!(verify_provisioner(&frozen, &d, Admission::Stored, NOW).is_ok());
}

#[test]
fn the_newest_live_certified_delegation_is_the_provisioner() {
    let chain = chain();
    let any = |_: &ProvisionerDelegation, _: &OrgAccount| true;
    let old = delegation("admin2", 3, T0 + 8500);
    let mut newer = delegation("admin2", 3, T0 + 9500);
    newer.device_id = "device-provisioner-2".into();
    newer.signature = sign("admin2", &provisioner_signing_input(&newer));
    let removed = delegation("founder", 2, T0 + 99_000);
    let all = [old.clone(), removed, newer.clone()];
    // Delegations from elsewhere get the clock bound with `Admission::New`.
    let future = delegation("admin2", 3, NOW + MAX_CLOCK_SKEW_MS + 1);
    let from_relay = [old.clone(), future.clone()];
    assert_eq!(
        current_provisioner(&chain, &from_relay, &[], Admission::New, NOW, any),
        Some(&old)
    );
    assert_eq!(
        current_provisioner(&chain, &from_relay, &[], Admission::Stored, NOW, any),
        Some(&future)
    );
    assert_eq!(
        current_provisioner(&chain, &all, &[], Admission::Stored, NOW, any),
        Some(&newer)
    );
    assert_eq!(
        current_provisioner(&chain, &all[..2], &[], Admission::Stored, NOW, any),
        Some(&old)
    );
    assert_eq!(
        current_provisioner(&chain, &all[1..2], &[], Admission::Stored, NOW, any),
        None
    );
    // A delegation whose device certificate does not verify is skipped.
    let only_old = |d: &ProvisionerDelegation, owner: &OrgAccount| {
        d.device_id == PROVISIONER_DEVICE && owner.account_key_id == kid("admin2")
    };
    assert_eq!(
        current_provisioner(&chain, &all, &[], Admission::Stored, NOW, only_old),
        Some(&old)
    );
    // A provisioner revocation ends one delegation.
    let end = revocation(
        RevocationKind::Provisioner,
        &provisioner_hash(&newer),
        T0 + 9600,
        "admin2",
        3,
    );
    verify_provisioner_revocation(&chain, &end, Admission::New, NOW).unwrap();
    assert_eq!(
        current_provisioner(
            &chain,
            &all,
            std::slice::from_ref(&end),
            Admission::Stored,
            NOW,
            any
        ),
        Some(&old)
    );
    // Tombstones are keyed by org and delegation hash.
    let mut elsewhere = end.clone();
    elsewhere.org_id = OTHER_ORG.into();
    assert_eq!(
        current_provisioner(&chain, &all, &[elsewhere], Admission::Stored, NOW, any),
        Some(&newer)
    );
    assert!(provisioner_revoked(
        std::slice::from_ref(&end),
        ORG,
        &provisioner_hash(&newer)
    ));
    // A removed admin's revocation is not admitted, so it never becomes one.
    let by_removed = revocation(
        RevocationKind::Provisioner,
        &provisioner_hash(&newer),
        T0 + 9600,
        "founder",
        2,
    );
    assert_eq!(
        verify_provisioner_revocation(&chain, &by_removed, Admission::New, NOW),
        Err(OrgError::SignerNotAdmin)
    );
    // Equal times pick the same one whatever the order.
    let mut tie = newer.clone();
    tie.device_id = "device-provisioner-3".into();
    tie.signature = sign("admin2", &provisioner_signing_input(&tie));
    assert_eq!(
        current_provisioner(
            &chain,
            &[newer.clone(), tie.clone()],
            &[],
            Admission::Stored,
            NOW,
            any
        ),
        current_provisioner(&chain, &[tie, newer], &[], Admission::Stored, NOW, any),
    );
}

#[test]
fn provisioner_revocations_need_an_admin_of_the_head_when_new() {
    let chain = chain();
    let d = delegation("admin2", 3, T0);
    let by_removed = revocation(
        RevocationKind::Provisioner,
        &provisioner_hash(&d),
        T0,
        "founder",
        2,
    );
    assert_eq!(
        verify_provisioner_revocation(&chain, &by_removed, Admission::New, NOW),
        Err(OrgError::SignerNotAdmin)
    );
    verify_provisioner_revocation(&chain, &by_removed, Admission::Stored, NOW).unwrap();
    let bad_subject = revocation(RevocationKind::Provisioner, PROJECT, T0, "admin2", 3);
    assert_eq!(
        verify_provisioner_revocation(&chain, &bad_subject, Admission::New, NOW),
        Err(OrgError::InvalidField("subjectId"))
    );
    let future = revocation(
        RevocationKind::Provisioner,
        &provisioner_hash(&d),
        NOW + MAX_CLOCK_SKEW_MS + 1,
        "admin2",
        3,
    );
    assert_eq!(
        verify_provisioner_revocation(&chain, &future, Admission::New, NOW),
        Err(OrgError::FutureTime)
    );
    // The generic path refuses both new kinds.
    for kind in [RevocationKind::Provisioner, RevocationKind::Sandbox] {
        let r = revocation(kind, &provisioner_hash(&d), T0, "admin2", 3);
        assert_eq!(
            verify_revocation(&chain, &r),
            Err(OrgError::InvalidField("kind"))
        );
    }
}

#[test]
fn sandbox_revision_one_is_signed_by_a_current_admin_of_its_pin() {
    let chain = chain();
    let verify = |r: &SandboxRecord, admission| verify_sandbox_record(&chain, r, admission, NOW);
    let r = sandbox();
    verify(&r, Admission::New).unwrap();
    assert_eq!(
        verify(&sign_sandbox(r.clone(), "member"), Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    let pinned_r2 = sandbox_with(|r| {
        r.roster_pin = RosterPin {
            revision: 2,
            roster_hash: chain.hash_at(2).unwrap().into(),
        }
    });
    verify(&pinned_r2, Admission::New).unwrap();
    // The founder was an admin at r2 but not of the head.
    assert_eq!(
        verify(&sign_sandbox(pinned_r2, "founder"), Admission::Stored),
        Err(OrgError::SignerNotAdmin)
    );
    let bad_pin = sandbox_with(|r| r.roster_pin.roster_hash = B64.encode([0u8; 32]));
    assert_eq!(verify(&bad_pin, Admission::New), Err(OrgError::PinMismatch));
    let mut tampered = r.clone();
    tampered.projects[0].ceiling.workspace_access = WorkspaceAccess::Read;
    assert_eq!(
        verify(&tampered, Admission::New),
        Err(OrgError::BadSignature)
    );
    let mut other = r.clone();
    other.org_id = OTHER_ORG.into();
    assert_eq!(verify(&other, Admission::New), Err(OrgError::OrgMismatch));
    let future = sandbox_with(|r| r.issued_at = NOW + MAX_CLOCK_SKEW_MS + 1);
    assert_eq!(verify(&future, Admission::New), Err(OrgError::FutureTime));
    let mut frozen = chain.clone();
    frozen.mark_forked(3);
    assert_eq!(
        verify_sandbox_record(&frozen, &r, Admission::New, NOW),
        Err(OrgError::OrgFrozen)
    );
    verify_sandbox_record(&frozen, &r, Admission::Stored, NOW).unwrap();
}

#[test]
fn sandbox_record_shapes_are_checked() {
    let chain = chain();
    let manual = sandbox_with(|r| {
        r.provisioner_device_id = None;
        r.spec = None;
    });
    verify_sandbox_record(&chain, &manual, Admission::New, NOW).unwrap();
    let input = sandbox_signing_input(&manual);
    assert!(input.contains(&format!("\n{SANDBOX_DEVICE}\n-\n1\n-\n3\n")));
    assert!(input.ends_with(&format!(
        "\n-\nfalse\n{}\n{}",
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
    let spec = |edit: fn(&mut SandboxSpec)| sandbox_with(|r| edit(r.spec.as_mut().unwrap()));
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
            sandbox_with(|r| r.prev_hash = Some(B64.encode([1u8; 32]))),
            "prevHash",
        ),
        (sandbox_with(|r| r.revision = 2), "prevHash"),
        (
            sandbox_with(|r| {
                r.revision = 2;
                r.prev_hash = Some("short".into());
            }),
            "prevHash",
        ),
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
        (spec(|s| s.cpu_millis = 99), "cpuMillis"),
        (spec(|s| s.cpu_millis = 1_024_001), "cpuMillis"),
        (spec(|s| s.memory_bytes = 1 << 20), "memoryBytes"),
        (spec(|s| s.pids = 1), "pids"),
        (spec(|s| s.nofile = 2_000_000), "nofile"),
        (spec(|s| s.image = "a\nb".into()), "image"),
        (sandbox_with(|r| r.assignee.label = String::new()), "label"),
        (sandbox_with(|r| r.issued_at = -1), "issuedAt"),
    ];
    for (r, name) in cases {
        assert_eq!(
            verify_sandbox_record(&chain, &r, Admission::New, NOW),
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
        r.revision = MAX_SAFE_INTEGER as u64;
        r.prev_hash = Some(B64.encode([1u8; 32]));
    });
    let json = serde_json::to_string(&full).unwrap();
    assert!(json.len() <= MAX_RECORD_BYTES, "{}", json.len());
    assert_eq!(parse::<SandboxRecord>(&json).unwrap(), full);
    verify_sandbox_record(&chain, &full, Admission::New, NOW).unwrap();
}

#[test]
fn sandbox_json_needs_every_key_and_integer_cpu() {
    let value = serde_json::to_value(sandbox()).unwrap();
    for name in ["provisionerDeviceId", "prevHash", "spec"] {
        assert!(value.get(name).is_some(), "{name}");
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(name);
        assert!(
            matches!(
                parse::<SandboxRecord>(&missing.to_string()),
                Err(OrgError::Malformed(_))
            ),
            "{name}"
        );
    }
    assert_eq!(value["prevHash"], Value::Null);
    assert_eq!(value["spec"]["cpuMillis"], 1500);
    let mut float = value.clone();
    float["spec"]["cpuMillis"] = json!(1.5);
    assert!(matches!(
        parse::<SandboxRecord>(&float.to_string()),
        Err(OrgError::Malformed(_))
    ));
    let mut old = value.clone();
    old["spec"]["cpu"] = json!(1.5);
    assert!(matches!(
        parse::<SandboxRecord>(&old.to_string()),
        Err(OrgError::Malformed(_))
    ));
    let lone = value.to_string().replace("\"member\"", "\"\\ud800\"");
    assert!(matches!(
        parse::<SandboxRecord>(&lone),
        Err(OrgError::Malformed(_))
    ));
}

#[test]
fn the_assignee_hands_off_only_the_assignee_to_the_next_revision() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    assert_eq!(
        update(&chain, std::slice::from_ref(&r1), &r2),
        advanced(&[&r1, &r2])
    );
    // A hand-off verifies only after its predecessor.
    assert_eq!(
        verify_sandbox_record(&chain, &r2, Admission::New, NOW),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        verify_sandbox_history(&chain, std::slice::from_ref(&r2), &[], Admission::New, NOW),
        Err(OrgError::SignerNotAdmin)
    );
    // Anything else changed, a skipped revision, a wrong prevHash, or a
    // hand-off to oneself.
    let changed: Vec<SandboxRecord> = vec![
        next_of(&r1, |r| {
            r.assignee = account("outsider");
            r.projects[0].require_approval = true;
        }),
        next_of(&r1, |r| {
            r.assignee = account("outsider");
            r.spec.as_mut().unwrap().preset = SandboxPreset::Large;
        }),
        next_of(&r1, |r| {
            r.assignee = account("outsider");
            r.roster_pin = RosterPin {
                revision: 2,
                roster_hash: chain.hash_at(2).unwrap().into(),
            };
        }),
        next_of(&r1, |r| {
            r.assignee = account("outsider");
            r.revision = 3;
        }),
        next_of(&r1, |r| {
            r.assignee = account("outsider");
            r.prev_hash = Some(B64.encode([1u8; 32]));
        }),
        next_of(&r1, |_| {}),
    ];
    for r in changed {
        assert_eq!(
            update(
                &chain,
                std::slice::from_ref(&r1),
                &sign_sandbox(r, "member")
            ),
            Err(OrgError::HandOff)
        );
    }
    // Only the held revision's assignee: not someone else, not the next one.
    assert_eq!(
        update(
            &chain,
            std::slice::from_ref(&r1),
            &hand_off(&r1, "outsider", "outsider")
        ),
        Err(OrgError::SignerNotAdmin)
    );
    let history = [r1.clone(), r2.clone()];
    assert_eq!(
        update(&chain, &history, &hand_off(&r2, "member", "member")),
        Err(OrgError::SignerNotAdmin)
    );
    let back = hand_off(&r2, "member", "outsider");
    assert_eq!(
        update(&chain, &history, &back),
        advanced(&[&r1, &r2, &back])
    );
    let mut forged = r2.clone();
    forged.signature = sign("outsider", &sandbox_signing_input(&forged));
    assert_eq!(
        update(&chain, std::slice::from_ref(&r1), &forged),
        Err(OrgError::BadSignature)
    );
    let mut frozen = chain.clone();
    frozen.mark_forked(3);
    assert_eq!(
        verify_sandbox_update(
            &frozen,
            std::slice::from_ref(&r1),
            &r2,
            &[],
            false,
            Admission::New,
            NOW
        ),
        Err(OrgError::OrgFrozen)
    );
    // A hand-off dated ahead of the verifier's clock.
    let future = sign_sandbox(
        next_of(&r1, |r| {
            r.assignee = account("outsider");
            r.issued_at = MAX_SAFE_INTEGER;
        }),
        "member",
    );
    assert_eq!(
        update(&chain, std::slice::from_ref(&r1), &future),
        Err(OrgError::FutureTime)
    );
}

#[test]
fn a_history_whose_admin_left_takes_no_hand_off() {
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    assert_eq!(
        update(&chain(), std::slice::from_ref(&r1), &r2),
        advanced(&[&r1, &r2])
    );
    let later = chain_without_admin2();
    assert_eq!(
        update(&later, std::slice::from_ref(&r1), &r2),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        verify_sandbox_history(
            &later,
            &[r1.clone(), r2.clone()],
            &[],
            Admission::Stored,
            NOW
        ),
        Err(OrgError::SignerNotAdmin)
    );
}

#[test]
fn at_one_revision_only_an_admin_record_replaces_a_held_one() {
    let chain = chain();
    let r1 = sandbox();
    let h2 = hand_off(&r1, "outsider", "member");
    let h3 = hand_off(&h2, "member", "outsider");
    let a2 = admin_next(&r1, |r| r.assignee = account("admin2"));
    // Hand-off held first: the admin record replaces it and what followed it.
    assert_eq!(
        update(&chain, &[r1.clone(), h2.clone(), h3.clone()], &a2),
        advanced(&[&a2])
    );
    assert_eq!(
        update(&chain, &[r1.clone(), h2.clone()], &a2),
        advanced(&[&a2])
    );
    // Admin record held first: the hand-off and anything built on it lose.
    assert_eq!(
        update(&chain, std::slice::from_ref(&a2), &h2),
        Err(OrgError::SandboxConflict {
            hand_off_fork: false
        })
    );
    assert_eq!(
        update(&chain, &[r1.clone(), a2.clone()], &h2),
        Err(OrgError::SandboxConflict {
            hand_off_fork: false
        })
    );
    assert_eq!(
        update(&chain, &[r1.clone(), a2.clone()], &h3),
        Err(OrgError::HandOff)
    );
    // Two hand-offs at one revision: neither replaces the other; the second
    // valid one is a fork that freezes hand-offs.
    let other = hand_off(&r1, "admin2", "member");
    for (held, offered) in [(&h2, &other), (&other, &h2)] {
        assert_eq!(
            update(&chain, &[r1.clone(), held.clone()], offered),
            Err(OrgError::SandboxConflict {
                hand_off_fork: true
            })
        );
    }
    // A forged second hand-off is only refused.
    let mut forged = other.clone();
    forged.signature = sign("admin2", &sandbox_signing_input(&forged));
    assert_eq!(
        update(&chain, &[r1.clone(), h2.clone()], &forged),
        Err(OrgError::BadSignature)
    );
    // Two admin records: the lower hash wins either way.
    let b2 = admin_next(&r1, |r| r.assignee = account("founder"));
    let (low, high) = if sandbox_record_hash(&a2) < sandbox_record_hash(&b2) {
        (&a2, &b2)
    } else {
        (&b2, &a2)
    };
    assert_eq!(
        update(&chain, std::slice::from_ref(high), low),
        advanced(&[low])
    );
    assert_eq!(
        update(&chain, std::slice::from_ref(low), high),
        Err(OrgError::SandboxConflict {
            hand_off_fork: false
        })
    );
}

#[test]
fn sandbox_verifiers_keep_the_highest_revision() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    let history = [r1.clone(), r2.clone()];
    assert_eq!(update(&chain, &history, &r2), Ok(SandboxUpdate::Unchanged));
    // Re-signing the same content is the same record.
    assert_eq!(
        update(
            &chain,
            std::slice::from_ref(&r1),
            &sign_sandbox(r1.clone(), "admin2")
        ),
        Ok(SandboxUpdate::Unchanged)
    );
    let a3 = admin_next(&r2, |_| {});
    assert_eq!(
        update(&chain, std::slice::from_ref(&a3), &r2),
        Err(OrgError::SandboxStale)
    );
    // An admin may change anything but the identity, and skip revisions.
    let a5 = sandbox_with(|r| {
        r.revision = 5;
        r.prev_hash = Some(B64.encode([1u8; 32]));
        r.issued_at += 5000;
        r.assignee = account("outsider");
        r.projects.clear();
        r.spec.as_mut().unwrap().preset = SandboxPreset::Medium;
    });
    assert_eq!(update(&chain, &history, &a5), advanced(&[&a5]));
    // A hand-off cannot skip.
    let skip = sign_sandbox(
        next_of(&r2, |r| {
            r.revision = 4;
            r.assignee = account("member");
        }),
        "outsider",
    );
    assert_eq!(update(&chain, &history, &skip), Err(OrgError::HandOff));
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
    ] {
        assert_eq!(
            update(&chain, &history, &admin_next(&r2, |r| edit(r))),
            Err(error)
        );
    }
    let backwards = sign_sandbox(
        next_of(&r1, |r| {
            r.assignee = account("outsider");
            r.issued_at = T0;
        }),
        "member",
    );
    assert_eq!(
        update(&chain, std::slice::from_ref(&r1), &backwards),
        Err(OrgError::InvalidField("issuedAt"))
    );
}

#[test]
fn hand_offs_since_the_last_admin_revision_are_capped() {
    let chain = chain();
    let mut history = vec![sandbox()];
    while history.len() < MAX_SANDBOX_HISTORY {
        let prev = history.last().unwrap();
        let (to, by) = if prev.assignee.label == "member" {
            ("outsider", "member")
        } else {
            ("member", "outsider")
        };
        let next = hand_off(prev, to, by);
        match update(&chain, &history, &next).unwrap() {
            SandboxUpdate::Advanced { history: h, .. } => history = h,
            SandboxUpdate::Unchanged => unreachable!(),
        }
    }
    let prev = history.last().unwrap();
    let by = prev.assignee.label.clone();
    let to = if by == "member" { "outsider" } else { "member" };
    let one_more = hand_off(prev, to, &by);
    assert_eq!(
        update(&chain, &history, &one_more),
        Err(OrgError::SandboxHistoryFull)
    );
    let mut long = history.clone();
    long.push(one_more);
    assert_eq!(
        verify_sandbox_history(&chain, &long, &[], Admission::New, NOW),
        Err(OrgError::SandboxHistoryFull)
    );
    // An admin revision starts a new history.
    let reset = admin_next(prev, |_| {});
    assert_eq!(update(&chain, &history, &reset), advanced(&[&reset]));
}

#[test]
fn assignee_revocations_name_the_held_head() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    let a3 = admin_next(&r2, |r| r.projects.clear());
    let history = [r1.clone(), r2.clone(), a3.clone()];
    let id = sandbox_id();
    let check = |history: &[SandboxRecord], r: &OrgRevocation, admission| {
        verify_sandbox_revocation(&chain, &id, history, r, admission, NOW)
    };
    // An admin of the head; a removed admin only for a stored revocation.
    check(
        &history,
        &sandbox_revocation(3, "admin2", T0),
        Admission::New,
    )
    .unwrap();
    check(&[], &sandbox_revocation(7, "admin2", T0), Admission::New).unwrap();
    let mut by_removed = sandbox_revocation(1, "founder", T0);
    by_removed.roster_revision = 2;
    by_removed.signature = sign("founder", &revocation_signing_input(&by_removed));
    assert_eq!(
        check(&history, &by_removed, Admission::New),
        Err(OrgError::SignerNotAdmin)
    );
    check(&history, &by_removed, Admission::Stored).unwrap();
    // The assignee of the held head, naming the head's revision.
    check(
        &history,
        &sandbox_revocation(3, "outsider", T0),
        Admission::New,
    )
    .unwrap();
    // An earlier revision, even one the signer held, does not count.
    assert_eq!(
        check(
            &history,
            &sandbox_revocation(2, "outsider", T0),
            Admission::New
        ),
        Err(OrgError::SignerNotAdmin)
    );
    // Whoever lost the sandbox cannot revoke it: by their own hand-off...
    assert_eq!(
        check(
            &history,
            &sandbox_revocation(1, "member", T0),
            Admission::New
        ),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        check(
            &history,
            &sandbox_revocation(3, "member", T0),
            Admission::New
        ),
        Err(OrgError::SignerNotAdmin)
    );
    // ...or by an admin's reassignment.
    let reassigned = admin_next(&a3, |r| r.assignee = account("member"));
    let after = [a3.clone(), reassigned.clone()];
    assert_eq!(
        check(
            &after,
            &sandbox_revocation(3, "outsider", T0),
            Admission::New
        ),
        Err(OrgError::SignerNotAdmin)
    );
    assert_eq!(
        check(
            &after,
            &sandbox_revocation(4, "outsider", T0),
            Admission::New
        ),
        Err(OrgError::SignerNotAdmin)
    );
    check(&after, &sandbox_revocation(4, "member", T0), Admission::New).unwrap();
    // Before the hand-off the member held the head and could revoke it.
    check(
        std::slice::from_ref(&r1),
        &sandbox_revocation(1, "member", T0),
        Admission::New,
    )
    .unwrap();
    // The history must verify.
    let later = chain_without_admin2();
    assert_eq!(
        verify_sandbox_revocation(
            &later,
            &id,
            &history,
            &sandbox_revocation(3, "outsider", T0),
            Admission::New,
            NOW
        ),
        Err(OrgError::SignerNotAdmin)
    );
    let mut forged = sandbox_revocation(3, "outsider", T0);
    forged.revoked_at += 1;
    assert_eq!(
        check(&history, &forged, Admission::New),
        Err(OrgError::BadSignature)
    );
    let future = sandbox_revocation(3, "outsider", NOW + MAX_CLOCK_SKEW_MS + 1);
    assert_eq!(
        check(&history, &future, Admission::New),
        Err(OrgError::FutureTime)
    );
    for subject in [
        id.clone(),
        format!("{id}/0"),
        format!("{id}/03"),
        format!("{id}/x"),
        sandbox_subject(&B64.encode([8u8; 16]), 3),
    ] {
        let r = revocation(RevocationKind::Sandbox, &subject, T0, "admin2", 3);
        assert_eq!(
            check(&history, &r, Admission::New),
            Err(OrgError::InvalidField("subjectId")),
            "{subject}"
        );
    }
    let wrong_kind = revocation(
        RevocationKind::Attachment,
        &sandbox_subject(&id, 3),
        T0,
        "admin2",
        3,
    );
    assert_eq!(
        check(&history, &wrong_kind, Admission::New),
        Err(OrgError::InvalidField("kind"))
    );
}

#[test]
fn an_accepted_sandbox_revocation_is_a_tombstone() {
    let chain = chain();
    let r1 = sandbox();
    let r2 = hand_off(&r1, "outsider", "member");
    let tomb = [sandbox_revocation(1, "member", T0)];
    assert!(sandbox_revoked(&tomb, ORG, &sandbox_id()));
    assert!(!sandbox_revoked(&tomb, ORG, &B64.encode([8u8; 16])));
    // Even though the member's revocation would no longer verify against a
    // history with their hand-off, the tombstone holds.
    assert_eq!(
        verify_sandbox_update(
            &chain,
            std::slice::from_ref(&r1),
            &r2,
            &tomb,
            false,
            Admission::New,
            NOW
        ),
        Err(OrgError::Revoked)
    );
    assert_eq!(
        verify_sandbox_history(
            &chain,
            &[r1.clone(), r2.clone()],
            &tomb,
            Admission::Stored,
            NOW
        ),
        Err(OrgError::Revoked)
    );
    let other_kind = [revocation(
        RevocationKind::Attachment,
        &sandbox_subject(&sandbox_id(), 1),
        T0,
        "admin2",
        3,
    )];
    assert!(!sandbox_revoked(&other_kind, ORG, &sandbox_id()));
    // Tombstones are keyed by org too.
    let mut elsewhere = tomb[0].clone();
    elsewhere.org_id = OTHER_ORG.into();
    assert!(!sandbox_revoked(&[elsewhere], ORG, &sandbox_id()));
}

#[test]
fn hand_off_targets_must_be_current_members() {
    let r2 = hand_off(&sandbox(), "outsider", "member");
    let members = [account("member"), account("outsider")];
    check_hand_off_target(&r2, &members).unwrap();
    assert_eq!(
        check_hand_off_target(&r2, &members[..1]),
        Err(OrgError::NotMember)
    );
    let mut other_key = account("outsider");
    other_key.account_public_key = account("admin2").account_public_key;
    assert_eq!(
        check_hand_off_target(&r2, &[other_key]),
        Err(OrgError::NotMember)
    );
}

#[test]
fn sandbox_records_round_trip_as_camel_case_json() {
    let r = admin_next(&sandbox(), |_| {});
    let value = serde_json::to_value(&r).unwrap();
    for name in [
        "orgId",
        "sandboxId",
        "deviceId",
        "provisionerDeviceId",
        "prevHash",
        "rosterPin",
        "issuedAt",
        "signerAccountKeyId",
    ] {
        assert!(value.get(name).is_some(), "{name}");
    }
    assert_eq!(value["prevHash"], json!(sandbox_record_hash(&sandbox())));
    assert_eq!(value["assignee"]["accountKeyId"], json!(kid("member")));
    assert_eq!(
        value["projects"][0]["attachmentId"],
        json!(B64.encode(SANDBOX_PROJECT_ATTACHMENT))
    );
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
    assert!(sandbox_signing_input(&r).contains("\nsmall\n1500\n4294967296\n4096\n65536\n"));
}

#[test]
fn a_former_assignee_cannot_grind_a_rival_hand_off() {
    // The member hands off to the outsider, who hands back; the member then
    // re-signs revision 2 to a key of their own, ground for a low hash.
    let chain = chain();
    let r1 = sandbox();
    let h2 = hand_off(&r1, "outsider", "member");
    let h3 = hand_off(&h2, "member", "outsider");
    let history = [r1.clone(), h2.clone(), h3.clone()];
    let ground = (0..32)
        .map(|i| {
            sign_sandbox(
                next_of(&r1, |r| {
                    r.assignee = account("admin2");
                    r.assignee.label = format!("grind-{i}");
                }),
                "member",
            )
        })
        .min_by_key(sandbox_record_hash)
        .unwrap();
    assert_eq!(
        update(&chain, &history, &ground),
        Err(OrgError::SandboxConflict {
            hand_off_fork: true
        })
    );
    // The holder froze hand-offs: the next one waits for an admin.
    let h4 = hand_off(&h3, "outsider", "member");
    assert_eq!(
        verify_sandbox_update(&chain, &history, &h4, &[], true, Admission::New, NOW),
        Err(OrgError::HandOffsFrozen)
    );
    // The head's assignee can still revoke.
    verify_sandbox_revocation(
        &chain,
        &sandbox_id(),
        &history,
        &sandbox_revocation(3, "member", T0),
        Admission::New,
        NOW,
    )
    .unwrap();
    // An admin's newer revision lifts the freeze.
    let a4 = admin_next(&h3, |_| {});
    assert_eq!(
        verify_sandbox_update(&chain, &history, &a4, &[], true, Admission::New, NOW),
        advanced(&[&a4])
    );
    // A hand-off that changes only the label or user ID is not a hand-off.
    for edit in [
        (|r: &mut SandboxRecord| r.assignee.label = "renamed".into()) as fn(&mut SandboxRecord),
        |r: &mut SandboxRecord| r.assignee.user_id = "user-renamed".into(),
    ] {
        let same_key = sign_sandbox(next_of(&h3, edit), "member");
        assert_eq!(update(&chain, &history, &same_key), Err(OrgError::HandOff));
    }
}

#[test]
fn stored_records_are_not_checked_against_the_clock() {
    let chain = chain();
    let ahead = NOW + MAX_CLOCK_SKEW_MS + 1;
    let r1 = sandbox_with(|r| r.issued_at = ahead);
    assert_eq!(
        verify_sandbox_record(&chain, &r1, Admission::New, NOW),
        Err(OrgError::FutureTime)
    );
    verify_sandbox_record(&chain, &r1, Admission::Stored, NOW).unwrap();
    let h2 = hand_off(&r1, "outsider", "member");
    verify_sandbox_history(&chain, &[r1.clone(), h2], &[], Admission::Stored, NOW).unwrap();
    let d = delegation("admin2", 3, ahead);
    assert_eq!(
        verify_provisioner(&chain, &d, Admission::New, NOW),
        Err(OrgError::FutureTime)
    );
    verify_provisioner(&chain, &d, Admission::Stored, NOW).unwrap();
    let r = sandbox_revocation(1, "admin2", ahead);
    assert_eq!(
        verify_sandbox_revocation(&chain, &sandbox_id(), &[], &r, Admission::New, NOW),
        Err(OrgError::FutureTime)
    );
    verify_sandbox_revocation(&chain, &sandbox_id(), &[], &r, Admission::Stored, NOW).unwrap();
}

#[test]
fn an_assignee_revokes_in_a_frozen_org() {
    let mut frozen = chain();
    frozen.mark_forked(3);
    let r1 = sandbox();
    let by_assignee = sandbox_revocation(1, "member", T0);
    verify_sandbox_revocation(
        &frozen,
        &sandbox_id(),
        std::slice::from_ref(&r1),
        &by_assignee,
        Admission::New,
        NOW,
    )
    .unwrap();
    // The history itself takes nothing new while frozen.
    assert_eq!(
        verify_sandbox_history(&frozen, std::slice::from_ref(&r1), &[], Admission::New, NOW),
        Err(OrgError::OrgFrozen)
    );
}

#[test]
fn a_hand_off_may_choose_to_keep_the_workspace_but_nothing_else() {
    let chain = chain();
    let history = vec![sandbox()];
    let keeping = sign_sandbox(
        next_of(&history[0], |r| {
            r.assignee = account("outsider");
            r.keep_workspace = true;
        }),
        "member",
    );
    assert!(sandbox_signing_input(&keeping).contains(&format!("\ntrue\n{}\n", keeping.issued_at)));
    assert!(matches!(
        update(&chain, &history, &keeping),
        Ok(SandboxUpdate::Advanced { .. })
    ));
    // The flag is signed: changing it breaks the signature.
    let mut tampered = keeping.clone();
    tampered.keep_workspace = false;
    assert!(update(&chain, &history, &tampered).is_err());
    // A key that is absent is refused.
    let mut value = serde_json::to_value(&keeping).unwrap();
    value.as_object_mut().unwrap().remove("keepWorkspace");
    assert!(parse::<SandboxRecord>(&value.to_string()).is_err());
}

#[test]
fn sandbox_spec_profile_and_tun_are_signed_validated_and_preserved_across_handoffs() {
    use crate::SandboxPrivilegeProfile;

    let chain = chain();
    let standard_tun = sandbox_with(|r| {
        let s = r.spec.as_mut().unwrap();
        s.profile = Some(SandboxPrivilegeProfile::Standard);
        s.allow_tun = Some(true);
    });
    assert!(sandbox_signing_input(&standard_tun).contains("\nstandard\ntrue\nfalse\n"));
    verify_sandbox_record(&chain, &standard_tun, Admission::New, NOW).unwrap();
    assert_eq!(
        standard_tun.spec.as_ref().unwrap().effective_profile(),
        SandboxPrivilegeProfile::Standard
    );
    assert!(standard_tun.spec.as_ref().unwrap().effective_allow_tun());

    let locked = sandbox_with(|r| {
        let s = r.spec.as_mut().unwrap();
        s.profile = Some(SandboxPrivilegeProfile::Locked);
        s.allow_tun = Some(false);
    });
    assert!(sandbox_signing_input(&locked).contains("\nlocked\nfalse\nfalse\n"));
    verify_sandbox_record(&chain, &locked, Admission::New, NOW).unwrap();

    // Locked profile cannot enable TUN.
    let locked_tun = sandbox_with(|r| {
        let s = r.spec.as_mut().unwrap();
        s.profile = Some(SandboxPrivilegeProfile::Locked);
        s.allow_tun = Some(true);
    });
    assert_eq!(
        verify_sandbox_record(&chain, &locked_tun, Admission::New, NOW),
        Err(OrgError::InvalidField("allowTun"))
    );

    // Partial extension (only profile or only allowTun) is refused.
    let partial_profile = sandbox_with(|r| {
        r.spec.as_mut().unwrap().profile = Some(SandboxPrivilegeProfile::Standard);
    });
    assert_eq!(
        verify_sandbox_record(&chain, &partial_profile, Admission::New, NOW),
        Err(OrgError::InvalidField("allowTun"))
    );
    let partial_tun = sandbox_with(|r| {
        r.spec.as_mut().unwrap().allow_tun = Some(false);
    });
    assert_eq!(
        verify_sandbox_record(&chain, &partial_tun, Admission::New, NOW),
        Err(OrgError::InvalidField("profile"))
    );

    // A hand-off cannot escalate privilege profile or enable TUN.
    let history = vec![locked.clone()];
    let escalated = sign_sandbox(
        next_of(&locked, |r| {
            r.assignee = account("outsider");
            let s = r.spec.as_mut().unwrap();
            s.profile = Some(SandboxPrivilegeProfile::Standard);
            s.allow_tun = Some(true);
        }),
        "member",
    );
    assert_eq!(update(&chain, &history, &escalated), Err(OrgError::HandOff));

    // Legacy v1 record without profile/allowTun still defaults to standard / no TUN.
    let legacy = sandbox();
    assert_eq!(
        legacy.spec.as_ref().unwrap().effective_profile(),
        SandboxPrivilegeProfile::Standard
    );
    assert!(!legacy.spec.as_ref().unwrap().effective_allow_tun());
}

fn org_device_record() -> OrgDeviceRecord {
    let chain = chain();
    let device_id = vectors()["deviceCertificate"]["certificate"]["deviceId"]
        .as_str()
        .unwrap()
        .to_string();
    let mut d = OrgDeviceRecord {
        version: 1,
        org_device_id: B64.encode([22u8; 16]),
        device_id,
        owner_account_key_id: owner().account_key_id,
        org_id: ORG.into(),
        roster_pin: chain.head_pin(),
        scope: AttachmentScope::Device,
        workspace_id: None,
        ceiling: OrgDeviceAccess {
            thread_access: ThreadAccess::Control,
            workspace_access: WorkspaceAccess::Write,
            can_create_threads: true,
            allow_terminal: true,
        },
        created_at: T0 + 7000,
        expires_at: Some(T0 + 86_400_000),
        signature: String::new(),
    };
    d.signature = sign("owner", &org_device_signing_input(&d));
    d
}

fn org_device_policy_record(org_device_id: &str) -> OrgDevicePolicyRecord {
    let mut p = OrgDevicePolicyRecord {
        version: 1,
        org_id: ORG.into(),
        org_device_id: org_device_id.into(),
        visibility: OrgDeviceVisibility::Projects,
        project_ids: vec![PROJECT.into(), PROJECT_B.into()],
        member_user_ids: vec![],
        default_access: OrgDeviceAccess {
            thread_access: ThreadAccess::Control,
            workspace_access: WorkspaceAccess::Read,
            can_create_threads: true,
            allow_terminal: false,
        },
        overrides: vec![
            OrgDeviceMemberOverride {
                user_id: "user-member".into(),
                deny: false,
                thread_access: Some(ThreadAccess::Control),
                workspace_access: Some(WorkspaceAccess::Write),
                can_create_threads: Some(true),
                allow_terminal: Some(true),
            },
            OrgDeviceMemberOverride {
                user_id: "user-outsider".into(),
                deny: true,
                thread_access: None,
                workspace_access: None,
                can_create_threads: None,
                allow_terminal: None,
            },
        ],
        issued_at: T0 + 7500,
        roster_revision: 3,
        signer_account_key_id: kid("admin2"),
        signature: String::new(),
    };
    p.signature = sign("admin2", &org_device_policy_signing_input(&p));
    p
}

#[test]
fn org_device_and_policy_verify_clamp_and_enforce_terminal_gate() {
    let chain = chain();
    let owner = owner();
    let od = org_device_record();
    let odp = org_device_policy_record(&od.org_device_id);
    let device_id = od.device_id.clone();
    let ctx = AttachmentContext {
        owner: &owner,
        device_id: &device_id,
        device_org: None,
        now: T0 + 8000,
    };
    verify_org_device(&chain, &od, &ctx).unwrap();
    verify_org_device_policy(&chain, &odp, Admission::New).unwrap();

    // Terminal requires BOTH ceiling.allow_terminal AND policy allow_terminal.
    let member_eff =
        org_device_member_effective_access(&od, Some(&odp), "user-member", true, &[PROJECT.into()])
            .unwrap();
    assert!(member_eff.allow_terminal);
    assert_eq!(member_eff.workspace_access, WorkspaceAccess::Write);

    // Without override, default policy has allow_terminal: false even though ceiling allows it.
    let admin_eff =
        org_device_member_effective_access(&od, Some(&odp), "user-admin2", true, &[PROJECT.into()])
            .unwrap();
    assert!(!admin_eff.allow_terminal);
    assert_eq!(admin_eff.workspace_access, WorkspaceAccess::Read);

    // Owner ceiling allow_terminal: false clamps policy override allow_terminal: true to false!
    let mut no_term = od.clone();
    no_term.ceiling.allow_terminal = false;
    no_term.signature = sign("owner", &org_device_signing_input(&no_term));
    let clamped = org_device_member_effective_access(
        &no_term,
        Some(&odp),
        "user-member",
        true,
        &[PROJECT.into()],
    )
    .unwrap();
    assert!(!clamped.allow_terminal);

    // Explicit deny override blocks access even if member belongs to project.
    assert!(org_device_member_effective_access(
        &od,
        Some(&odp),
        "user-outsider",
        true,
        &[PROJECT.into()],
    )
    .is_none());

    // Member outside projectIds gets no access under Projects visibility.
    assert!(
        org_device_member_effective_access(&od, Some(&odp), "user-member", true, &[],).is_none()
    );

    // Without policy, fallback is allMembers read-only and NEVER terminal.
    let unconfigured =
        org_device_member_effective_access(&od, None, "user-member", true, &[]).unwrap();
    assert_eq!(unconfigured.thread_access, ThreadAccess::Read);
    assert!(!unconfigured.can_create_threads);
    assert!(!unconfigured.allow_terminal);

    // org_device_access integrates verification, revocation, and project memberships.
    let cert = member_cert();
    let rows = org_device_access(
        &chain,
        std::slice::from_ref(&od),
        std::slice::from_ref(&odp),
        std::slice::from_ref(&cert),
        &[],
        &owner,
        &device_id,
        Member {
            user_id: "user-member",
            account_key_id: &kid("member"),
        },
        true,
        T0 + 8000,
    )
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].access.allow_terminal);

    // Revoking the orgDevice ends access immediately.
    let rev = revocation(
        RevocationKind::OrgDevice,
        &od.org_device_id,
        T0 + 8500,
        "admin2",
        3,
    );
    verify_revocation(&chain, &rev).unwrap();
    let rows_after = org_device_access(
        &chain,
        std::slice::from_ref(&od),
        std::slice::from_ref(&odp),
        std::slice::from_ref(&cert),
        std::slice::from_ref(&rev),
        &owner,
        &device_id,
        Member {
            user_id: "user-member",
            account_key_id: &kid("member"),
        },
        true,
        T0 + 9000,
    )
    .unwrap();
    assert!(rows_after.is_empty());
}

#[test]
fn a_policy_whose_signer_left_the_admins_fails_closed_instead_of_widening() {
    let chain = chain();
    let owner = owner();
    let od = org_device_record();
    // The founder signed a members-only policy at revision 2, then left at revision 3.
    let mut stale = org_device_policy_record(&od.org_device_id);
    stale.visibility = OrgDeviceVisibility::Members;
    stale.project_ids = vec![];
    stale.member_user_ids = vec!["user-admin2".into()];
    stale.roster_revision = 2;
    stale.signer_account_key_id = kid("founder");
    stale.signature = sign("founder", &org_device_policy_signing_input(&stale));
    assert_eq!(
        verify_org_device_policy(&chain, &stale, Admission::Stored),
        Err(OrgError::SignerNotAdmin)
    );
    assert!(current_org_device_policy(&chain, &od, std::slice::from_ref(&stale)).is_err());
    // An older, wider policy from a current admin does not take over either.
    let mut older = org_device_policy_record(&od.org_device_id);
    older.visibility = OrgDeviceVisibility::AllMembers;
    older.project_ids = vec![];
    older.issued_at = stale.issued_at - 100;
    older.signature = sign("admin2", &org_device_policy_signing_input(&older));
    let both = [older.clone(), stale.clone()];
    assert!(current_org_device_policy(&chain, &od, &both).is_err());
    assert_eq!(
        current_org_device_policy(&chain, &od, std::slice::from_ref(&older)).unwrap(),
        Some(&older)
    );
    assert_eq!(current_org_device_policy(&chain, &od, &[]).unwrap(), None);
    let rows = org_device_access(
        &chain,
        std::slice::from_ref(&od),
        &both,
        &[],
        &[],
        &owner,
        &od.device_id,
        Member {
            user_id: "user-member",
            account_key_id: &kid("member"),
        },
        true,
        T0 + 8000,
    )
    .unwrap();
    assert!(rows.is_empty());
}
