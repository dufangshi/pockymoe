//! Read-only `pockymoe device projects` and `pockymoe project list|show`
//! (docs/orgs-and-projects.md, "Command line"). Everything comes from the
//! records this device verified itself (`summary`), never from the relay, so
//! the answer is what the device honours.
//!
//! The machine credential (the owner) sees what the trust view shows, without
//! keys, signatures or certificates. A thread sees only the live attachments
//! that cover its own workspace (the whole device, or that workspace): those
//! are the people who can read or work in its conversations. Of their members
//! it sees labels and roles of those with access now, as a project member sees
//! the member list; no user IDs, keys, admins, pending members or other
//! workspaces' projects.
use super::{owner_key, summary};
use crate::owner_trust;
use anyhow::{Context, Result};
use pockymoe_runtime::Supervisor;
use serde_json::{json, Value};
use std::collections::HashMap;

pub(crate) const OPERATIONS: &[&str] = &["deviceProjects", "projectList", "projectShow"];

const NOT_BOUND: &str = "not_bound: this device is not bound to an account key, so it keeps no verified project records; the relay alone decides project access here. `pockymoe bind --status` shows the binding";

struct View {
    owner: bool,
    /// Attachment rows the caller may see.
    attachments: Vec<Value>,
    /// The verified state's orgs, by ID.
    orgs: HashMap<String, Value>,
    memberships: Vec<Value>,
}

impl View {
    fn load(state: &Supervisor, caller: Option<&str>) -> Result<Self> {
        let workspace = caller
            .map(|thread| state.get_thread(thread).map(|t| t.workspace_id))
            .transpose()?;
        let verified = state.db.with(|c| {
            anyhow::ensure!(owner_key(c)?.is_some(), NOT_BOUND);
            summary(c, owner_trust::now())
        })?;
        let names: HashMap<String, String> = state
            .list_workspaces()?
            .into_iter()
            .map(|w| (w.id, w.label))
            .collect();
        let orgs: HashMap<String, Value> = verified["orgs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| Some((o["orgId"].as_str()?.to_owned(), o.clone())))
            .collect();
        let owner = caller.is_none();
        let attachments = verified["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| match &workspace {
                None => true,
                Some(own) => {
                    let a = &item["attachment"];
                    item["status"] == "live"
                        && (a["scope"] == "device" || a["workspaceId"] == own.as_str())
                }
            })
            .map(|item| {
                let a = &item["attachment"];
                let frozen = orgs
                    .get(a["orgId"].as_str().unwrap_or_default())
                    .is_some_and(|o| o["frozen"] == true);
                let mut row = json!({
                    "orgId": a["orgId"],
                    "projectId": a["projectId"],
                    "scope": a["scope"],
                    "workspaceId": a["workspaceId"],
                    "workspaceName": a["workspaceId"].as_str().and_then(|w| names.get(w)),
                    "ceiling": a["ceiling"],
                    "requireApproval": a["requireApproval"],
                    "expiresAt": a["expiresAt"],
                    "status": item["status"],
                    "frozen": frozen,
                });
                if owner {
                    row["attachmentId"] = a["attachmentId"].clone();
                    row["createdAt"] = item["createdAt"].clone();
                }
                row
            })
            .collect();
        Ok(Self {
            owner,
            attachments,
            orgs,
            memberships: verified["memberships"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        })
    }

    /// Project IDs in the order their first attachment appears.
    fn projects(&self) -> Vec<(&str, &str)> {
        let mut seen = Vec::new();
        for a in &self.attachments {
            let key = (
                a["projectId"].as_str().unwrap_or_default(),
                a["orgId"].as_str().unwrap_or_default(),
            );
            if !seen.contains(&key) {
                seen.push(key);
            }
        }
        seen
    }

    /// Sorted by label, then user ID, so the listing is stable.
    fn members(&self, project: &str) -> Vec<Value> {
        let mut found: Vec<&Value> = self
            .memberships
            .iter()
            .filter(|m| m["projectId"] == project && (self.owner || m["live"] == true))
            .collect();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        found.sort_by_key(|m| (text(&m["label"]), text(&m["userId"])));
        found
            .into_iter()
            .map(|m| {
                if self.owner {
                    json!({"userId":m["userId"],"label":m["label"],"role":m["role"],"issuedAt":m["issuedAt"],"live":m["live"]})
                } else {
                    json!({"label":m["label"],"role":m["role"]})
                }
            })
            .collect()
    }

    fn rows_of(&self, project: &str) -> Vec<&Value> {
        self.attachments
            .iter()
            .filter(|a| a["projectId"] == project)
            .collect()
    }

    fn status_of(&self, project: &str) -> &str {
        let rows = self.rows_of(project);
        if rows.iter().any(|a| a["status"] == "live") {
            "live"
        } else {
            rows.first()
                .and_then(|a| a["status"].as_str())
                .unwrap_or("invalid")
        }
    }

    fn org(&self, org: &str) -> Value {
        let Some(o) = self.orgs.get(org) else {
            return json!({"orgId": org, "verified": false});
        };
        let mut view = json!({"orgId": org, "verified": o["verified"], "closed": o["closed"], "frozen": o["frozen"]});
        if self.owner {
            view["revision"] = o["revision"].clone();
            view["forkedAt"] = o["forkedAt"].clone();
            view["admins"] = json!(o["admins"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| json!({"userId":a["userId"],"label":a["label"]}))
                .collect::<Vec<_>>());
        }
        view
    }

    fn summary(&self, project: &str, org: &str) -> Value {
        let members = self.members(project);
        let live = members
            .iter()
            .filter(|m| !self.owner || m["live"] == true)
            .count();
        let mut row = json!({
            "projectId": project,
            "orgId": org,
            "status": self.status_of(project),
            "frozen": self.orgs.get(org).is_some_and(|o| o["frozen"] == true),
            "attachments": self.rows_of(project).len(),
            "members": live,
        });
        if self.owner {
            row["membersWithoutAccess"] = json!(members.len() - live);
        }
        row
    }
}

/// One of `OPERATIONS`; `caller` is the thread credential, `None` the machine's.
pub(crate) fn run(
    state: &Supervisor,
    input: &Value,
    caller: Option<&str>,
    peer: bool,
) -> Result<Value> {
    anyhow::ensure!(
        !peer,
        "forbidden: project listings need a local credential on this device"
    );
    let view = View::load(state, caller)?;
    match input["operation"].as_str().unwrap_or_default() {
        "deviceProjects" => {
            let mut answer = json!({"attachments": view.attachments});
            if view.owner {
                let mut orgs: Vec<&str> = view.orgs.keys().map(String::as_str).collect();
                orgs.sort_unstable();
                answer["orgs"] = json!(orgs.into_iter().map(|o| view.org(o)).collect::<Vec<_>>());
            }
            Ok(answer)
        }
        "projectList" => Ok(json!({"projects": view
            .projects()
            .into_iter()
            .map(|(project, org)| view.summary(project, org))
            .collect::<Vec<_>>()})),
        "projectShow" => {
            let id = input["projectId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .context("projectId is required")?;
            // One answer for a project elsewhere and one that does not exist.
            let (project, org) = view
                .projects()
                .into_iter()
                .find(|(project, _)| project.eq_ignore_ascii_case(id))
                .with_context(|| format!("project not found on this device: {id}"))?;
            let mut answer = view.summary(project, org);
            answer["org"] = view.org(org);
            answer["attachments"] = json!(view.rows_of(project));
            answer["members"] = json!(view.members(project));
            Ok(answer)
        }
        other => anyhow::bail!("unknown project operation: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        account, attach, attachment_with, chain_records, env, membership, push, ORG, PROJECT,
        WORKSPACE,
    };
    use pockymoe_protocol::org::{AttachmentScope, ProjectRole};
    use serde_json::{json, Value};

    const T0: i64 = 1_760_000_000_000;

    async fn cli(
        env: &super::super::tests::Env,
        caller: Option<&str>,
        input: Value,
    ) -> anyhow::Result<Value> {
        crate::interaction::run(&env.state, input, caller.map(str::to_owned)).await
    }

    /// The fixture's attachment of `WORKSPACE`, with a contributor and a viewer.
    async fn attached() -> super::super::tests::Env {
        let env = env().await;
        let a = attachment_with(|_| {});
        assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
        let live = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
        let viewer = membership("member2", ProjectRole::Viewer, "admin2", 3, T0 + 3100);
        let (status, report) = push(&env, json!({"memberships": [live, viewer]})).await;
        assert_eq!((status, &report["accepted"]), (200, &json!(2)), "{report}");
        env
    }

    #[tokio::test]
    async fn the_owner_sees_attachments_orgs_and_members_without_keys() {
        let env = attached().await;
        let device = cli(&env, None, json!({"operation":"deviceProjects"}))
            .await
            .unwrap();
        let row = &device["attachments"][0];
        assert_eq!(row["orgId"], ORG);
        assert_eq!(row["projectId"], PROJECT);
        assert_eq!(row["scope"], "workspace");
        assert_eq!(row["workspaceId"], WORKSPACE);
        assert_eq!(row["workspaceName"], WORKSPACE);
        assert_eq!(row["ceiling"]["threadAccess"], "control");
        assert_eq!(row["requireApproval"], false);
        assert_eq!(row["status"], "live");
        assert_eq!(row["frozen"], false);
        assert!(row["attachmentId"].is_string());
        let org = &device["orgs"][0];
        assert_eq!(
            (org["revision"].as_u64(), &org["frozen"]),
            (Some(3), &json!(false))
        );
        assert_eq!(
            org["admins"],
            json!([{"userId":"user-admin2","label":"admin2"}])
        );

        let list = cli(&env, None, json!({"operation":"projectList"}))
            .await
            .unwrap();
        assert_eq!(
            list["projects"],
            json!([{"projectId":PROJECT,"orgId":ORG,"status":"live","frozen":false,"attachments":1,"members":2,"membersWithoutAccess":0}])
        );
        let show = cli(
            &env,
            None,
            json!({"operation":"projectShow","projectId":PROJECT}),
        )
        .await
        .unwrap();
        assert_eq!(show["members"][0]["userId"], "user-member");
        assert_eq!(show["members"][0]["role"], "contributor");
        assert_eq!(show["members"][1]["label"], "member2");
        assert_eq!(show["org"]["admins"][0]["label"], "admin2");
        // Never a key, a signature or a certificate.
        let text = [device, list, show].map(|v| v.to_string()).concat();
        for secret in [
            account("member").account_key_id,
            account("member").account_public_key,
            account("owner").account_key_id,
        ] {
            assert!(!text.contains(&secret));
        }
        assert!(!text.contains("signature") && !text.contains("accountKeyId"));
    }

    #[tokio::test]
    async fn a_thread_sees_only_live_projects_of_its_own_workspace_and_member_labels() {
        let env = attached().await;
        let device = cli(
            &env,
            Some("in-project"),
            json!({"operation":"deviceProjects"}),
        )
        .await
        .unwrap();
        let row = &device["attachments"][0];
        assert_eq!(
            (&row["projectId"], &row["status"]),
            (&json!(PROJECT), &json!("live"))
        );
        assert!(row.get("attachmentId").is_none() && device.get("orgs").is_none());
        let show = cli(
            &env,
            Some("in-project"),
            json!({"operation":"projectShow","projectId":PROJECT}),
        )
        .await
        .unwrap();
        assert_eq!(
            show["members"],
            json!([{"label":"member","role":"contributor"},{"label":"member2","role":"viewer"}])
        );
        assert!(show["org"].get("admins").is_none());
        assert!(show.get("membersWithoutAccess").is_none());
        let text = show.to_string();
        assert!(!text.contains("user-member") && !text.contains(&account("member").account_key_id));

        // A thread in another workspace learns nothing about this project.
        let outside = cli(&env, Some("outside"), json!({"operation":"deviceProjects"}))
            .await
            .unwrap();
        assert_eq!(outside["attachments"], json!([]));
        let list = cli(&env, Some("outside"), json!({"operation":"projectList"}))
            .await
            .unwrap();
        assert_eq!(list["projects"], json!([]));
        let error = cli(
            &env,
            Some("outside"),
            json!({"operation":"projectShow","projectId":PROJECT}),
        )
        .await
        .unwrap_err()
        .to_string();
        assert_eq!(
            error,
            format!("project not found on this device: {PROJECT}")
        );

        // A whole-device attachment covers every workspace.
        let whole = attachment_with(|a| {
            a.attachment_id = "CAgICAgICAgICAgICAgICA".into();
            a.scope = AttachmentScope::Device;
            a.workspace_id = None;
        });
        assert_eq!(attach(&env, &whole, &chain_records(), false).await.0, 200);
        let outside = cli(&env, Some("outside"), json!({"operation":"projectList"}))
            .await
            .unwrap();
        assert_eq!(outside["projects"][0]["attachments"], 1);
        assert_eq!(outside["projects"][0]["members"], 2);
    }

    #[tokio::test]
    async fn members_without_access_are_the_owners_to_see_and_peers_get_nothing() {
        let env = env().await;
        let a = attachment_with(|a| a.require_approval = true);
        assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
        let waiting = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
        assert_eq!(push(&env, json!({"memberships":[waiting]})).await.0, 200);
        let owner = cli(
            &env,
            None,
            json!({"operation":"projectShow","projectId":PROJECT}),
        )
        .await
        .unwrap();
        assert_eq!(owner["members"][0]["live"], false);
        assert_eq!(
            (
                owner["members"].as_array().unwrap().len(),
                &owner["membersWithoutAccess"]
            ),
            (1, &json!(1))
        );
        assert_eq!(owner["attachments"][0]["requireApproval"], true);
        let thread = cli(
            &env,
            Some("in-project"),
            json!({"operation":"projectShow","projectId":PROJECT}),
        )
        .await
        .unwrap();
        assert_eq!(
            (&thread["members"], &thread["status"]),
            (&json!([]), &json!("live"))
        );
        let error = super::run(&env.state, &json!({"operation":"projectList"}), None, true)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("forbidden: "), "{error}");
    }

    #[tokio::test]
    async fn an_unbound_device_says_so() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        for operation in super::OPERATIONS {
            let error = crate::interaction::run(
                &state,
                json!({"operation":operation,"projectId":PROJECT}),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
            assert!(error.starts_with("not_bound: "), "{operation}: {error}");
        }
    }
}
