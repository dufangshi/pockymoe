use serde_json::{json, Value};

/// Product-level session policy. ACP only exposes a single `currentModeId`,
/// so these axes are resolved into one advertised mode id per harness.
#[derive(Debug, Clone, Default)]
pub struct ProductSessionPolicy {
    pub collaboration_mode: Option<String>,
    pub sandbox_mode: Option<String>,
    pub approval_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMode {
    pub id: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionChoice {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

impl ProductSessionPolicy {
    pub fn auto_approve(&self) -> bool {
        matches!(self.approval_mode.as_deref(), Some("yolo"))
            || matches!(self.sandbox_mode.as_deref(), Some("danger-full-access"))
    }

    /// The harness's own reviewer answers approvals instead of the owner. Plan
    /// Mode and read-only refuse what a reviewer would be asked about, and full
    /// access asks nobody.
    pub fn auto_review(&self) -> bool {
        self.approval_mode.as_deref() == Some(crate::auto_review::MODE)
            && !self.allows_writes_outside_workspace()
            && !self.rejects_writes()
    }

    pub fn allows_writes_outside_workspace(&self) -> bool {
        matches!(self.sandbox_mode.as_deref(), Some("danger-full-access"))
            || self.sandbox_mode.is_none() && self.approval_mode.as_deref() == Some("yolo")
    }

    pub fn rejects_writes(&self) -> bool {
        matches!(self.sandbox_mode.as_deref(), Some("read-only"))
            || matches!(self.collaboration_mode.as_deref(), Some("plan"))
                && !self.allows_writes_outside_workspace()
    }
}

/// Preferred ACP mode ids for the product controls.
///
/// ACP `session/new` returns `modes.availableModes` and the client switches
/// with `session/set_mode`. IDs are harness-defined:
/// - Codex ACP: `read-only`, `workspace-write`, `agent` / `auto`, `agent-full-access` /
///   `full-access`. codex-acp 2.7's `agent` is "Auto review": Codex's Guardian
///   model answers escalations instead of the user, so guarded selects
///   `workspace-write` (user reviewer). Plan is its separate
///   `collaboration_mode` config option, not a mode.
/// - Claude ACP: `default`, `acceptEdits`, `plan`, optional `auto` and
///   `bypassPermissions`. Its own default is `auto`, so full access must name
///   `bypassPermissions`, and guarded must name `default`, or the session
///   keeps Claude's classifier on.
/// - Claude-like: `plan` / `architect` / `ask` vs `code` / `build`
/// - Grok and others may omit modes entirely
///
/// Full access wins over Plan: Plan is a collaboration hint, Full is an
/// explicit permission grant. Plan still wins over workspace-write/read-only.
pub fn preferred_mode_ids(policy: &ProductSessionPolicy) -> Vec<&'static str> {
    if policy.allows_writes_outside_workspace() {
        vec![
            "agent-full-access",
            "full-access",
            "danger-full-access",
            "bypassPermissions",
            "yolo",
        ]
    } else if matches!(policy.collaboration_mode.as_deref(), Some("plan")) {
        vec!["plan", "architect", "ask"]
    } else if matches!(policy.sandbox_mode.as_deref(), Some("read-only")) {
        vec!["read-only", "readonly", "ask"]
    } else {
        // Guarded asks the owner. Claude's `auto` lets its classifier answer
        // instead and refuses a call outright when the classifier has no
        // verdict, so Claude's `default` (ask) wins over `auto`. So does any
        // mode named for asking: `auto` is only for a harness with no other.
        vec![
            "workspace-write",
            "agent",
            "code",
            "build",
            "default",
            "manual",
            "ask",
            "approve",
            "confirm",
            "auto",
        ]
    }
}

/// A harness that keeps plan/default collaboration as its own config option
/// (codex-acp's `collaboration_mode`): the value the product wants, when it
/// differs from the current one.
pub fn resolve_collaboration_config_value(
    config_options: &Value,
    policy: &ProductSessionPolicy,
) -> Option<(String, String)> {
    let option = collaboration_option(config_options)?;
    let wanted = if matches!(policy.collaboration_mode.as_deref(), Some("plan"))
        && !policy.allows_writes_outside_workspace()
    {
        "plan"
    } else {
        "default"
    };
    let offered = collect_select_options(option)
        .iter()
        .any(|entry| entry.get("value").and_then(Value::as_str) == Some(wanted));
    (offered && option.get("currentValue").and_then(Value::as_str) != Some(wanted)).then(|| {
        (
            option["id"]
                .as_str()
                .unwrap_or("collaboration_mode")
                .to_string(),
            wanted.to_string(),
        )
    })
}

/// Whether a harness's collaboration option currently selects Plan.
pub fn collaboration_is_plan(config_options: &Value) -> bool {
    collaboration_option(config_options)
        .and_then(|option| option.get("currentValue"))
        .and_then(Value::as_str)
        == Some("plan")
}

pub fn has_collaboration_option(config_options: &Value) -> bool {
    collaboration_option(config_options).is_some()
}

fn collaboration_option(config_options: &Value) -> Option<&Value> {
    config_options.as_array()?.iter().find(|entry| {
        let id = entry.get("id").and_then(Value::as_str).unwrap_or("");
        let category = entry.get("category").and_then(Value::as_str).unwrap_or("");
        ids_match(id, "collaboration_mode") || ids_match(category, "collaboration_mode")
    })
}

pub fn resolve_mode(available: &[SessionMode], policy: &ProductSessionPolicy) -> Option<String> {
    if available.is_empty() {
        return None;
    }
    for preferred in preferred_mode_ids(policy) {
        if let Some(found) = available.iter().find(|mode| ids_match(&mode.id, preferred)) {
            return Some(found.id.clone());
        }
    }
    available.iter().find_map(|mode| {
        let name = mode.name.as_deref().unwrap_or("");
        preferred_mode_ids(policy)
            .iter()
            .any(|preferred| ids_match(name, preferred) || name_matches_preferred(name, preferred))
            .then(|| mode.id.clone())
    })
}

pub fn parse_available_modes(session: &Value) -> (Option<String>, Vec<SessionMode>) {
    let modes = match session.get("modes") {
        Some(modes) => modes,
        None => return (None, Vec::new()),
    };
    let current = modes
        .get("currentModeId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let available = modes
        .get("availableModes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(SessionMode {
                id: entry.get("id").and_then(Value::as_str)?.to_string(),
                name: entry
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect();
    (current, available)
}

pub fn parse_permission_choices(params: &Value) -> Vec<PermissionChoice> {
    params
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(PermissionChoice {
                option_id: entry
                    .get("optionId")
                    .or_else(|| entry.get("id"))
                    .and_then(Value::as_str)?
                    .to_string(),
                name: entry
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                kind: entry
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            })
        })
        .collect()
}

pub fn permission_title(params: &Value) -> String {
    params
        .pointer("/toolCall/title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
        .unwrap_or("Permission required")
        .to_string()
}

/// How much of a plan an approval carries: it is read there before answering.
pub(crate) const PLAN_CHARS: usize = 20_000;

/// The plan an agent asks to leave planning with.
fn plan_text(tool_call: &Value) -> Option<String> {
    let text = match tool_call.pointer("/rawInput/plan").and_then(Value::as_str) {
        Some(plan) => plan.to_owned(),
        None => tool_call["content"]
            .as_array()?
            .iter()
            .filter_map(|block| block.pointer("/content/text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n\n"),
    };
    Some(text.chars().take(PLAN_CHARS).collect())
}

/// What the tool call does, for a request's `operation`.
pub fn permission_operation(params: &Value) -> &'static str {
    match params.pointer("/toolCall/kind").and_then(Value::as_str) {
        Some("execute") => "command",
        Some("edit" | "delete" | "move") => "edit",
        Some("read") => "read",
        Some("fetch" | "search") => "network",
        Some("switch_mode") => "plan",
        _ => "tool",
    }
}

pub fn permission_description(params: &Value) -> Option<String> {
    let tool_call = params.get("toolCall")?;
    let kind = tool_call
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("operation");
    let raw_input = tool_call.get("rawInput");
    let detail = raw_input
        .and_then(|input| input.get("command"))
        .or_else(|| raw_input.and_then(|input| input.get("path")))
        .or_else(|| raw_input.and_then(|input| input.get("url")))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            (kind == "switch_mode")
                .then(|| plan_text(tool_call))
                .flatten()
        });
    let detail = detail
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    Some(match detail {
        Some(detail) => format!("{}: {detail}", kind.replace('_', " ")),
        None => format!(
            "Review this {} operation before continuing.",
            kind.replace('_', " ")
        ),
    })
}

pub fn permission_questions(title: &str, choices: &[PermissionChoice]) -> Vec<Value> {
    vec![json!({
        "id": "permission",
        "header": "Permission",
        "question": title,
        "isOther": false,
        "isSecret": false,
        "options": choices.iter().map(|choice| json!({
            "label": if choice.name.is_empty() { choice.option_id.clone() } else { choice.name.clone() },
            "description": choice.kind.replace('_', " "),
        })).collect::<Vec<_>>(),
    })]
}

/// Pick the optionId advertised by the agent. Never invent `allow-once`.
///
/// `policy_allow` is the thread's own policy answering (full access): it may
/// take a standing approval. A person's answer never does more than it says:
/// a label that matches no option is a refusal, and a bare allow means once.
pub fn policy_permission_option(choices: &[PermissionChoice]) -> Option<String> {
    by_kind(choices, &["allow_always", "allow_once"])
        .or_else(|| choices.first().map(|choice| choice.option_id.clone()))
}

pub fn select_permission_option(
    choices: &[PermissionChoice],
    allow: bool,
    answer: Option<&str>,
) -> Option<String> {
    let refuse = || by_kind(choices, &["reject_once", "reject_always"]);
    if let Some(answer) = answer.map(str::trim).filter(|value| !value.is_empty()) {
        return choices
            .iter()
            .find(|choice| choice.option_id == answer || choice.name == answer)
            .or_else(|| {
                choices.iter().find(|choice| {
                    ids_match(&choice.option_id, answer) || ids_match(&choice.name, answer)
                })
            })
            .map(|choice| choice.option_id.clone())
            .or_else(refuse);
    }
    if allow {
        by_kind(choices, &["allow_once", "allow_always"])
    } else {
        refuse()
    }
}

fn by_kind(choices: &[PermissionChoice], kinds: &[&str]) -> Option<String> {
    kinds.iter().find_map(|kind| {
        choices
            .iter()
            .find(|choice| ids_match(&choice.kind, kind))
            .map(|choice| choice.option_id.clone())
    })
}

pub fn resolve_mode_config_value(
    config_options: &Value,
    policy: &ProductSessionPolicy,
) -> Option<(String, String)> {
    let collaboration = collaboration_option(config_options);
    let option = config_options.as_array()?.iter().find(|entry| {
        let id = entry.get("id").and_then(Value::as_str).unwrap_or("");
        let category = entry.get("category").and_then(Value::as_str).unwrap_or("");
        // Plan is not a permission mode, even if a harness files it as one.
        !collaboration.is_some_and(|option| std::ptr::eq(option, *entry))
            && (ids_match(id, "mode") || ids_match(category, "mode"))
    })?;
    let config_id = option.get("id").and_then(Value::as_str)?.to_string();
    let select_options = collect_select_options(option);
    let modes: Vec<SessionMode> = select_options
        .iter()
        .filter_map(|entry| {
            let value = entry.get("value").and_then(Value::as_str)?;
            Some(SessionMode {
                id: value.to_string(),
                name: entry
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect();
    resolve_mode(&modes, policy).map(|value| (config_id, value))
}

fn collect_select_options(option: &Value) -> Vec<Value> {
    option
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|entry| {
            if let Some(nested) = entry.get("options").and_then(Value::as_array) {
                nested.clone()
            } else {
                vec![entry.clone()]
            }
        })
        .collect()
}

fn ids_match(left: &str, right: &str) -> bool {
    normalize_id(left) == normalize_id(right)
}

fn name_matches_preferred(name: &str, preferred: &str) -> bool {
    normalize_id(name).contains(&normalize_id(preferred))
}

fn normalize_id(value: &str) -> String {
    value.trim().to_ascii_lowercase().replace([' ', '_'], "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// codex-acp 2.7's modes and collaboration option, as `session/new` lists them.
    fn codex_acp() -> (Vec<SessionMode>, Value) {
        let modes = [
            ("read-only", "Read-only"),
            ("workspace-write", "Workspace access"),
            ("agent", "Auto review"),
            ("agent-full-access", "Full access"),
        ]
        .into_iter()
        .map(|(id, name)| SessionMode {
            id: id.into(),
            name: Some(name.into()),
        })
        .collect();
        let config = serde_json::json!([{"id":"collaboration_mode","category":"collaboration_mode","type":"select","currentValue":"default",
            "options":[{"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]}]);
        (modes, config)
    }

    #[test]
    fn codex_acp_guarded_asks_the_user_and_plan_uses_its_collaboration_option() {
        let (modes, config) = codex_acp();
        // Guarded must never pick "Auto review" (Codex Guardian answers instead of the owner).
        assert_eq!(
            resolve_mode(&modes, &policy(Some("workspace-write"), "guarded")).as_deref(),
            Some("workspace-write")
        );
        assert_eq!(
            resolve_mode(&modes, &policy(None, "guarded")).as_deref(),
            Some("workspace-write")
        );
        assert_eq!(
            resolve_mode(&modes, &policy(Some("read-only"), "guarded")).as_deref(),
            Some("read-only")
        );
        assert_eq!(
            resolve_mode(&modes, &policy(None, "yolo")).as_deref(),
            Some("agent-full-access")
        );
        let mut plan = policy(Some("workspace-write"), "guarded");
        plan.collaboration_mode = Some("plan".into());
        assert!(has_collaboration_option(&config));
        assert_eq!(
            resolve_collaboration_config_value(&config, &plan),
            Some(("collaboration_mode".into(), "plan".into()))
        );
        // Back to default only when it is not already default; full access is never planned.
        assert_eq!(
            resolve_collaboration_config_value(&config, &policy(None, "guarded")),
            None
        );
        let mut planned = config.clone();
        planned[0]["currentValue"] = serde_json::json!("plan");
        assert_eq!(
            resolve_collaboration_config_value(&planned, &policy(None, "guarded")),
            Some(("collaboration_mode".into(), "default".into()))
        );
        let mut full = policy(None, "yolo");
        full.collaboration_mode = Some("plan".into());
        assert_eq!(
            resolve_collaboration_config_value(&planned, &full),
            Some(("collaboration_mode".into(), "default".into()))
        );
        assert!(!has_collaboration_option(&serde_json::json!([])));
        assert!(collaboration_is_plan(&planned) && !collaboration_is_plan(&config));
        // Filed under "mode", Plan still never stands in for the permission mode.
        let filed = serde_json::json!([{"id":"collaboration_mode","category":"mode","currentValue":"plan",
            "options":[{"value":"default"},{"value":"plan"}]}]);
        assert_eq!(
            resolve_mode_config_value(&filed, &policy(Some("workspace-write"), "guarded")),
            None
        );
    }

    fn claude_modes() -> Vec<SessionMode> {
        [
            ("default", "Manual"),
            ("acceptEdits", "Accept edits"),
            ("plan", "Plan"),
            ("auto", "Auto"),
            ("bypassPermissions", "Bypass permissions"),
        ]
        .into_iter()
        .map(|(id, name)| SessionMode {
            id: id.into(),
            name: Some(name.into()),
        })
        .collect()
    }

    fn policy(sandbox: Option<&str>, approval: &str) -> ProductSessionPolicy {
        ProductSessionPolicy {
            collaboration_mode: None,
            sandbox_mode: sandbox.map(str::to_string),
            approval_mode: Some(approval.into()),
        }
    }

    #[test]
    fn an_answer_never_allows_more_than_it_says() {
        let choices: Vec<_> = [
            ("always", "Always allow", "allow_always"),
            ("once", "Allow", "allow_once"),
            ("no", "Reject", "reject_once"),
        ]
        .into_iter()
        .map(|(id, name, kind)| PermissionChoice {
            option_id: id.into(),
            name: name.into(),
            kind: kind.into(),
        })
        .collect();
        let pick = |allow, answer| select_permission_option(&choices, allow, answer);
        assert_eq!(pick(true, None).as_deref(), Some("once"));
        assert_eq!(pick(false, None).as_deref(), Some("no"));
        assert_eq!(pick(true, Some("Always allow")).as_deref(), Some("always"));
        assert_eq!(pick(true, Some("once")).as_deref(), Some("once"));
        // The HTTP API reads a body without `allow` as an approval, so a label
        // that matches nothing must refuse instead of falling back to one.
        assert_eq!(pick(true, Some("Approve it")).as_deref(), Some("no"));
        assert_eq!(pick(true, Some("Reject")).as_deref(), Some("no"));
        assert_eq!(
            select_permission_option(&choices[..2], true, Some("Approve it")),
            None
        );
        // Full access is the thread's own policy: it may take the standing one.
        assert_eq!(
            policy_permission_option(&choices).as_deref(),
            Some("always")
        );
    }

    #[test]
    fn claude_full_access_selects_bypass_permissions() {
        for full in [
            policy(None, "yolo"),
            policy(Some("danger-full-access"), "guarded"),
        ] {
            assert_eq!(
                resolve_mode(&claude_modes(), &full).as_deref(),
                Some("bypassPermissions")
            );
        }
        // Without bypass (root, or disabled in settings) Claude's own mode stays.
        let without: Vec<_> = claude_modes()
            .into_iter()
            .filter(|mode| mode.id != "bypassPermissions")
            .collect();
        assert_eq!(resolve_mode(&without, &policy(None, "yolo")), None);
        assert_eq!(
            resolve_mode(&claude_modes(), &policy(Some("workspace-write"), "guarded")).as_deref(),
            Some("default")
        );
        // A mode that asks is never passed over for one that decides itself.
        let asking: Vec<_> = ["auto", "ask"]
            .into_iter()
            .map(|id| SessionMode {
                id: id.into(),
                name: None,
            })
            .collect();
        assert_eq!(
            resolve_mode(&asking, &policy(Some("workspace-write"), "guarded")).as_deref(),
            Some("ask")
        );
        // A harness whose only agent mode is `auto` keeps it.
        let auto_only = vec![SessionMode {
            id: "auto".into(),
            name: None,
        }];
        assert_eq!(
            resolve_mode(&auto_only, &policy(Some("workspace-write"), "guarded")).as_deref(),
            Some("auto")
        );
    }
}
