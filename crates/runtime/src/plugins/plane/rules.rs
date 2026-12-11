//! Rule validation and matching (docs/plane.md#rules). A port of the
//! `matterlab.plane-issues` plugin's `rules.py`: the same keys, values, error
//! texts and matching semantics, so imported rules behave the same.
use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::message;

pub const EVENT_TYPES: [(&str, &str); 5] = [
    ("created", "work_item.created"),
    ("updated", "work_item.updated"),
    ("commented", "comment.created"),
    ("commentEdited", "comment.updated"),
    (SLACK_REPORT, SLACK_REPORT),
];
/// A report or follow-up the bridge saw in a Slack channel (FEED.md revisions
/// 4 and 5). Its rules name it as is and use only the Slack conditions.
pub const SLACK_REPORT: &str = "slack.report";
/// How a Slack message became a report. Revision 5: a tagged mention (`bug`,
/// `feature`) or a mention in a report's thread (`followup`); revision 4
/// bridges send `bug_tag` and `mention`. An open set like origins:
/// `match.triggers` takes any [`valid_origin`]-shaped token.
pub const KNOWN_TRIGGERS: [&str; 5] = ["bug", "feature", "followup", "bug_tag", "mention"];
/// The trigger of a follow-up in a report's Slack thread (FEED.md revision 5).
pub const FOLLOWUP: &str = "followup";
/// Conditions about a work item, which a `slack.report` rule cannot use.
const WORK_ITEM_MATCH_KEYS: [&str; 11] = [
    "projects",
    "labels",
    "priorities",
    "stateGroups",
    "assignees",
    "creators",
    "excludeActors",
    "origins",
    "title",
    "description",
    "comment",
];
const SLACK_MATCH_KEYS: [&str; 3] = ["slackChannels", "triggers", "slackPrivate"];
pub const PRIORITIES: [&str; 5] = ["urgent", "high", "medium", "low", "none"];
pub const STATE_GROUPS: [&str; 6] = [
    "backlog",
    "unstarted",
    "started",
    "completed",
    "cancelled",
    "triage",
];
/// The origins FEED.md documents. `origin` is an open set since revision 3:
/// `match.origins` takes any [`valid_origin`] token, and an event with an origin
/// not listed here is handled like `slack` (caused by an automation).
pub const KNOWN_ORIGINS: [&str; 3] = ["plane", "slack", "github"];
pub const ORIGIN_MAX: usize = 32;
pub const KINDS: [&str; 4] = ["status", "result", "question", "task"];
pub const MODES: [&str; 2] = ["inbox", "task"];
pub const MAX_PATTERN: usize = 500;
pub const MAX_RULES: usize = 50;

const RULE_KEYS: [&str; 6] = ["name", "enabled", "events", "updated", "match", "deliver"];
const UPDATED_KEYS: [&str; 3] = ["fields", "labelsAdded", "assigneesAdded"];
const MATCH_KEYS: [&str; 14] = [
    "slackChannels",
    "triggers",
    "slackPrivate",
    "projects",
    "labels",
    "priorities",
    "stateGroups",
    "assignees",
    "creators",
    "excludeActors",
    "origins",
    "title",
    "description",
    "comment",
];
const LABEL_KEYS: [&str; 3] = ["any", "all", "none"];
const DELIVER_KEYS: [&str; 6] = ["thread", "mode", "kind", "subject", "body", "once"];

/// `^[A-Za-z0-9][A-Za-z0-9 _.:-]{0,63}$`
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && name.chars().count() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || " _.:-".contains(c))
}

/// An origin token: `^[a-z][a-z0-9_-]{0,31}$`.
pub fn valid_origin(origin: &str) -> bool {
    let mut chars = origin.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && origin.len() <= ORIGIN_MAX
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c))
}

/// The event's origin, lowercased: `plane` when it has none (FEED.md revision 1
/// and every Plane API event), `None` when it is not a valid token.
pub fn event_origin(event: &Value) -> Option<String> {
    let origin = text(event.get("origin")).trim().to_lowercase();
    if origin.is_empty() {
        Some("plane".into())
    } else if valid_origin(&origin) {
        Some(origin)
    } else {
        None
    }
}

/// `^[A-Za-z0-9][A-Za-z0-9_./:-]{0,199}$`
fn valid_thread(thread: &str) -> bool {
    let mut chars = thread.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && thread.chars().count() <= 200
        && chars.all(|c| c.is_ascii_alphanumeric() || "_./:-".contains(c))
}

pub struct Rule {
    pub name: String,
    pub enabled: bool,
    pub events: BTreeSet<String>,
    pub fields: BTreeSet<String>,
    pub labels_added: BTreeSet<String>,
    pub assignees_added: BTreeSet<String>,
    pub projects: BTreeSet<String>,
    pub labels_any: BTreeSet<String>,
    pub labels_all: BTreeSet<String>,
    pub labels_none: BTreeSet<String>,
    pub priorities: BTreeSet<String>,
    pub state_groups: BTreeSet<String>,
    pub assignees: BTreeSet<String>,
    pub creators: BTreeSet<String>,
    pub exclude_actors: BTreeSet<String>,
    pub origins: BTreeSet<String>,
    /// A `slack.report` rule (its only event).
    pub slack: bool,
    /// Channel ids or names, lowercased, without a leading `#`.
    pub slack_channels: BTreeSet<String>,
    pub triggers: BTreeSet<String>,
    /// Only reports from private (`true`) or public (`false`) channels.
    pub slack_private: Option<bool>,
    pub title: Option<fancy_regex::Regex>,
    pub description: Option<fancy_regex::Regex>,
    pub comment: Option<fancy_regex::Regex>,
    pub thread: String,
    pub mode: String,
    pub kind: String,
    pub subject: String,
    pub body: String,
    pub once: bool,
}

pub struct RuleSet {
    /// Valid rules, enabled or not.
    pub rules: Vec<Rule>,
    /// `{"index", "name", "errors": [...]}` for each invalid rule.
    pub invalid: Vec<Value>,
}

/// Python's `sorted(set)` repr: `['a', 'b']`.
fn list(values: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let items: Vec<String> = values
        .into_iter()
        .map(|v| format!("'{}'", v.as_ref()))
        .collect();
    format!("[{}]", items.join(", "))
}

fn strings(
    value: Option<&Value>,
    place: &str,
    errors: &mut Vec<String>,
    lower: bool,
    allowed: Option<&[&str]>,
) -> BTreeSet<String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return BTreeSet::new();
    };
    let Some(items) = value.as_array().filter(|items| {
        items
            .iter()
            .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
    }) else {
        errors.push(format!("{place} must be a list of non-empty strings"));
        return BTreeSet::new();
    };
    let out: BTreeSet<String> = items
        .iter()
        .filter_map(Value::as_str)
        .map(|s| {
            if lower {
                s.trim().to_lowercase()
            } else {
                s.trim().to_string()
            }
        })
        .collect();
    if let Some(allowed) = allowed {
        let bad: Vec<&String> = out
            .iter()
            .filter(|v| !allowed.contains(&v.as_str()))
            .collect();
        if !bad.is_empty() {
            let mut sorted = allowed.to_vec();
            sorted.sort();
            errors.push(format!(
                "{place} has unknown values {}; allowed: {}",
                list(bad),
                list(sorted)
            ));
        }
    }
    out
}

/// `match.origins`: any origin token, not only the [`KNOWN_ORIGINS`].
fn origins(value: Option<&Value>, errors: &mut Vec<String>) -> BTreeSet<String> {
    let out = strings(value, "match.origins", errors, true, None);
    let bad: Vec<&String> = out.iter().filter(|o| !valid_origin(o)).collect();
    if !bad.is_empty() {
        errors.push(format!(
            "match.origins has invalid values {}; an origin is a lowercase word of letters, digits, '_' or '-', at most {ORIGIN_MAX} characters, such as {}",
            list(bad),
            list(KNOWN_ORIGINS)
        ));
    }
    out
}

/// `match.triggers`: any trigger token, not only the [`KNOWN_TRIGGERS`], so a
/// rule can name a trigger a later bridge adds.
fn triggers(value: Option<&Value>, errors: &mut Vec<String>) -> BTreeSet<String> {
    let out = strings(value, "match.triggers", errors, true, None);
    let bad: Vec<&String> = out.iter().filter(|t| !valid_origin(t)).collect();
    if !bad.is_empty() {
        errors.push(format!(
            "match.triggers has invalid values {}; a trigger is a lowercase word of letters, digits, '_' or '-', at most {ORIGIN_MAX} characters, such as {}",
            list(bad),
            list(&KNOWN_TRIGGERS[..3])
        ));
    }
    out
}

/// A Slack channel id as written: `C` or `G`, then upper-case letters and digits.
pub fn channel_id_shaped(entry: &str) -> bool {
    let mut chars = entry.chars();
    matches!(chars.next(), Some('C' | 'G'))
        && entry.len() > 1
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// `match.slackChannels`: an id-shaped entry (`C034`, original case) matches
/// only the channel id; anything else (`bugs`, `#bugs`) only the channel
/// name, case-insensitively, so a name can never pass for an id. Names are
/// kept lowercased without the `#`.
fn slack_channels(value: Option<&Value>, errors: &mut Vec<String>) -> BTreeSet<String> {
    let out: BTreeSet<String> = strings(value, "match.slackChannels", errors, false, None)
        .into_iter()
        .map(|c| c.trim().to_string())
        .map(|c| {
            if channel_id_shaped(&c) {
                c
            } else {
                c.trim_start_matches('#').to_lowercase()
            }
        })
        .collect();
    let bad: Vec<&String> = out.iter().filter(|c| !valid_channel(c)).collect();
    if !bad.is_empty() {
        errors.push(format!(
            "match.slackChannels has invalid values {}; use a channel id such as C0123ABCD or a name such as bugs",
            list(bad)
        ));
    }
    out
}

/// A Slack channel id or name: letters, digits, `_` or `-`, at most 80.
pub fn valid_channel(channel: &str) -> bool {
    let mut chars = channel.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && channel.len() <= 80
        && chars.all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
}

/// Case-insensitive search semantics, like Python's `re.search(..., re.I)`.
/// fancy-regex keeps lookaround and backreferences; its backtracking is bounded.
pub fn compile_pattern(pattern: &str) -> Result<fancy_regex::Regex, String> {
    fancy_regex::RegexBuilder::new(&format!("(?i){pattern}"))
        .backtrack_limit(200_000)
        .build()
        .map_err(|e| e.to_string())
}

fn regex(
    value: Option<&Value>,
    place: &str,
    errors: &mut Vec<String>,
) -> Option<fancy_regex::Regex> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) if s.chars().count() <= MAX_PATTERN => match compile_pattern(s) {
            Ok(re) => Some(re),
            Err(e) => {
                errors.push(format!("{place} is not a valid regular expression: {e}"));
                None
            }
        },
        _ => {
            errors.push(format!(
                "{place} must be a regular expression of at most {MAX_PATTERN} characters"
            ));
            None
        }
    }
}

fn object(
    value: Option<&Value>,
    place: &str,
    keys: &[&str],
    errors: &mut Vec<String>,
) -> serde_json::Map<String, Value> {
    match value {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(map)) => {
            let unknown: BTreeSet<&String> =
                map.keys().filter(|k| !keys.contains(&k.as_str())).collect();
            if !unknown.is_empty() {
                let mut sorted = keys.to_vec();
                sorted.sort();
                errors.push(format!(
                    "{place} has unknown keys {}; allowed: {}",
                    list(unknown),
                    list(sorted)
                ));
            }
            map.clone()
        }
        Some(_) => {
            errors.push(format!("{place} must be an object"));
            serde_json::Map::new()
        }
    }
}

fn event_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = EVENT_TYPES.iter().map(|(k, _)| *k).collect();
    names.sort();
    names
}

/// `(rule, errors)`: the rule only when there are no errors.
pub fn parse_rule(raw: &Value) -> (Option<Rule>, Vec<String>) {
    let mut errors = Vec::new();
    let Some(_) = raw.as_object() else {
        return (None, vec!["rule must be an object".into()]);
    };
    object(Some(raw), "rule", &RULE_KEYS, &mut errors);
    let name = match raw.get("name").and_then(Value::as_str) {
        Some(name) if valid_name(name) => name.to_string(),
        other => {
            errors.push("name must be 1-64 letters, digits, spaces or _ . : - and start with a letter or digit".into());
            other.unwrap_or("").to_string()
        }
    };
    let enabled = match raw.get("enabled") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            errors.push("enabled must be true or false".into());
            false
        }
    };
    let mut events = BTreeSet::new();
    match raw.get("events").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => {
            let bad: Vec<String> = items
                .iter()
                .filter(|e| {
                    !e.as_str()
                        .is_some_and(|e| EVENT_TYPES.iter().any(|(k, _)| *k == e))
                })
                .map(|e| match e.as_str() {
                    Some(s) => format!("'{s}'"),
                    None => e.to_string(),
                })
                .collect();
            if !bad.is_empty() {
                errors.push(format!(
                    "events has unknown values [{}]; allowed: {}",
                    bad.join(", "),
                    list(event_names())
                ));
            }
            for e in items.iter().filter_map(Value::as_str) {
                if let Some((_, t)) = EVENT_TYPES.iter().find(|(k, _)| *k == e) {
                    events.insert(t.to_string());
                }
            }
        }
        _ => errors.push(format!(
            "events must be a non-empty list of {}",
            list(event_names())
        )),
    }

    let slack = events.contains(SLACK_REPORT);
    if slack && events.len() > 1 {
        errors.push(format!(
            "\"{SLACK_REPORT}\" cannot be combined with work item events; use a separate rule"
        ));
    }

    let upd = object(raw.get("updated"), "updated", &UPDATED_KEYS, &mut errors);
    if !upd.is_empty() && !events.contains("work_item.updated") {
        errors.push("\"updated\" filters need \"updated\" in events".into());
    }
    let fields = strings(upd.get("fields"), "updated.fields", &mut errors, true, None);
    let labels_added = strings(
        upd.get("labelsAdded"),
        "updated.labelsAdded",
        &mut errors,
        true,
        None,
    );
    let assignees_added = strings(
        upd.get("assigneesAdded"),
        "updated.assigneesAdded",
        &mut errors,
        true,
        None,
    );

    let m = object(raw.get("match"), "match", &MATCH_KEYS, &mut errors);
    let present = |key: &str| m.get(key).is_some_and(|v| !v.is_null());
    if slack {
        for key in WORK_ITEM_MATCH_KEYS.iter().filter(|k| present(k)) {
            errors.push(format!(
                "match.{key} is about work items; a \"{SLACK_REPORT}\" rule uses only match.slackChannels, match.triggers and match.slackPrivate"
            ));
        }
    } else {
        for key in SLACK_MATCH_KEYS.iter().filter(|k| present(k)) {
            errors.push(format!("match.{key} needs \"{SLACK_REPORT}\" in events"));
        }
    }
    let labels_value = match m.get("labels") {
        // Shorthand: a list means "any of".
        Some(Value::Array(items)) => json!({ "any": items }),
        other => other.cloned().unwrap_or(Value::Null),
    };
    let labels = object(
        Some(&labels_value),
        "match.labels",
        &LABEL_KEYS,
        &mut errors,
    );

    let d = object(raw.get("deliver"), "deliver", &DELIVER_KEYS, &mut errors);
    if d.is_empty() {
        errors.push("deliver is required".into());
    }
    let thread = match d.get("thread").and_then(Value::as_str) {
        Some(t) if valid_thread(t.trim()) => t.trim().to_string(),
        _ => {
            errors.push("deliver.thread must be a thread id (or thread name)".into());
            String::new()
        }
    };
    let mode_raw = d.get("mode").cloned().unwrap_or_else(|| json!("inbox"));
    let mode = mode_raw.as_str().filter(|m| MODES.contains(m));
    if mode.is_none() {
        errors.push("deliver.mode must be one of ['inbox', 'task']".into());
    }
    let default_kind = if mode == Some("task") {
        "task"
    } else {
        "status"
    };
    let kind_raw = d
        .get("kind")
        .cloned()
        .unwrap_or_else(|| json!(default_kind));
    let kind = kind_raw.as_str().filter(|k| KINDS.contains(k));
    if kind.is_none() {
        errors.push("deliver.kind must be one of ['question', 'result', 'status', 'task']".into());
    }
    if mode == Some("task") && kind_raw.as_str() != Some("task") {
        errors.push("deliver.kind must be \"task\" (or omitted) when mode is \"task\"".into());
    }
    let once = match d.get("once") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            errors.push("deliver.once must be true or false".into());
            false
        }
    };
    let (default_subject, default_body) = if slack {
        (message::DEFAULT_SLACK_SUBJECT, message::DEFAULT_SLACK_BODY)
    } else {
        (message::DEFAULT_SUBJECT, message::DEFAULT_BODY)
    };
    let mut templates = [
        ("subject", default_subject.to_string(), true),
        ("body", default_body.to_string(), false),
    ];
    for (key, template, subject) in &mut templates {
        match d.get(*key) {
            None => {}
            Some(Value::String(s)) => *template = s.clone(),
            Some(_) => {
                errors.push(format!("deliver.{key} must be a string"));
                template.clear();
                continue;
            }
        }
        errors.extend(
            message::check_template(template, *subject, slack)
                .into_iter()
                .map(|e| format!("deliver.{key}: {e}")),
        );
    }
    let [(_, subject, _), (_, body, _)] = templates;

    let rule = Rule {
        name,
        enabled,
        events,
        fields,
        labels_added,
        assignees_added,
        projects: strings(m.get("projects"), "match.projects", &mut errors, true, None),
        labels_any: strings(
            labels.get("any"),
            "match.labels.any",
            &mut errors,
            true,
            None,
        ),
        labels_all: strings(
            labels.get("all"),
            "match.labels.all",
            &mut errors,
            true,
            None,
        ),
        labels_none: strings(
            labels.get("none"),
            "match.labels.none",
            &mut errors,
            true,
            None,
        ),
        priorities: strings(
            m.get("priorities"),
            "match.priorities",
            &mut errors,
            true,
            Some(&PRIORITIES),
        ),
        state_groups: strings(
            m.get("stateGroups"),
            "match.stateGroups",
            &mut errors,
            true,
            Some(&STATE_GROUPS),
        ),
        assignees: strings(
            m.get("assignees"),
            "match.assignees",
            &mut errors,
            true,
            None,
        ),
        creators: strings(m.get("creators"), "match.creators", &mut errors, true, None),
        exclude_actors: strings(
            m.get("excludeActors"),
            "match.excludeActors",
            &mut errors,
            true,
            None,
        ),
        origins: origins(m.get("origins"), &mut errors),
        slack,
        slack_channels: slack_channels(m.get("slackChannels"), &mut errors),
        triggers: triggers(m.get("triggers"), &mut errors),
        slack_private: match m.get("slackPrivate") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => {
                errors.push("match.slackPrivate must be true or false".into());
                None
            }
        },
        title: regex(m.get("title"), "match.title", &mut errors),
        description: regex(m.get("description"), "match.description", &mut errors),
        comment: regex(m.get("comment"), "match.comment", &mut errors),
        thread,
        mode: mode.unwrap_or("inbox").to_string(),
        kind: kind.unwrap_or("status").to_string(),
        subject,
        body,
        once,
    };
    if errors.is_empty() {
        (Some(rule), errors)
    } else {
        (None, errors)
    }
}

/// Valid rules and a report of the invalid ones. Invalid rules are skipped; the
/// others keep running.
pub fn parse_rules(settings: &Value) -> RuleSet {
    let raw = match settings.get("rules") {
        None | Some(Value::Null) => {
            return RuleSet {
                rules: vec![],
                invalid: vec![],
            }
        }
        Some(Value::Array(items)) => items,
        Some(_) => {
            return RuleSet {
                rules: vec![],
                invalid: vec![
                    json!({"index": null, "name": null, "errors": ["settings.rules must be a list"]}),
                ],
            }
        }
    };
    let mut rules = Vec::new();
    let mut invalid = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, item) in raw.iter().take(MAX_RULES).enumerate() {
        let (mut rule, mut errors) = parse_rule(item);
        if let Some(r) = &rule {
            if seen.contains(&r.name.to_lowercase()) {
                errors = vec![format!("duplicate rule name '{}'", r.name)];
                rule = None;
            }
        }
        match rule {
            Some(rule) => {
                seen.insert(rule.name.to_lowercase());
                rules.push(rule);
            }
            None => invalid.push(json!({
                "index": index,
                "name": item.get("name").and_then(Value::as_str),
                "errors": errors,
            })),
        }
    }
    if raw.len() > MAX_RULES {
        invalid.push(json!({"index": MAX_RULES, "name": null, "errors": [format!("only the first {MAX_RULES} rules are used")]}));
    }
    RuleSet { rules, invalid }
}

// ---- matching ---------------------------------------------------------------

fn lower_names(items: Option<&Value>) -> BTreeSet<String> {
    items
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("name").and_then(Value::as_str))
        .map(|name| name.trim().to_lowercase())
        .collect()
}

fn email(person: Option<&Value>) -> String {
    person
        .and_then(|p| p.get("email"))
        .and_then(Value::as_str)
        .map(|e| e.trim().to_lowercase())
        .unwrap_or_default()
}

fn text(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).unwrap_or("")
}

fn repr(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => format!("'{s}'"),
        _ => "None".into(),
    }
}

fn searches(re: &fancy_regex::Regex, haystack: &str) -> bool {
    // A pattern that exceeds the backtracking limit does not match.
    re.is_match(haystack).unwrap_or(false)
}

/// `(matched, reason)`: the reason names the first failed condition.
pub fn explain(rule: &Rule, event: &Value) -> (bool, String) {
    if !event.is_object() {
        return (false, "event is not an object".into());
    }
    let etype = event.get("type").and_then(Value::as_str);
    if !etype.is_some_and(|t| rule.events.contains(t)) {
        return (
            false,
            format!("event type {} not in rule events", repr(event.get("type"))),
        );
    }
    if etype == Some(SLACK_REPORT) {
        return explain_slack(rule, event);
    }
    let empty = json!({});
    let wi = event
        .get("workItem")
        .filter(|v| v.is_object())
        .unwrap_or(&empty);
    let changes: Vec<&Value> = event
        .get("changes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|c| c.is_object())
        .collect();

    if etype == Some("work_item.updated") {
        if !rule.fields.is_empty()
            && !changes
                .iter()
                .any(|c| rule.fields.contains(&text(c.get("field")).to_lowercase()))
        {
            return (false, format!("no change to {}", list(&rule.fields)));
        }
        let added = |field: &str, key: &str| -> BTreeSet<String> {
            changes
                .iter()
                .filter(|c| c.get("field").and_then(Value::as_str) == Some(field))
                .flat_map(|c| {
                    c.get(key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                })
                .map(|x| match x {
                    Value::String(s) => s.trim().to_lowercase(),
                    other => other.to_string().trim().to_lowercase(),
                })
                .collect()
        };
        if !rule.labels_added.is_empty() && added("labels", "added").is_disjoint(&rule.labels_added)
        {
            return (
                false,
                format!("none of labels {} was added", list(&rule.labels_added)),
            );
        }
        if !rule.assignees_added.is_empty()
            && added("assignees", "addedEmails").is_disjoint(&rule.assignees_added)
        {
            return (
                false,
                format!("none of {} was assigned", list(&rule.assignees_added)),
            );
        }
    }

    let project = wi
        .get("project")
        .filter(|v| v.is_object())
        .unwrap_or(&empty);
    if !rule.projects.is_empty()
        && !rule
            .projects
            .contains(&text(project.get("identifier")).to_lowercase())
    {
        return (
            false,
            format!(
                "project {} not in {}",
                repr(project.get("identifier")),
                list(&rule.projects)
            ),
        );
    }
    let labels = lower_names(wi.get("labels"));
    if !rule.labels_any.is_empty() && labels.is_disjoint(&rule.labels_any) {
        return (
            false,
            format!("has none of labels {}", list(&rule.labels_any)),
        );
    }
    if !rule.labels_all.is_empty() && !rule.labels_all.is_subset(&labels) {
        return (
            false,
            format!("lacks labels {}", list(rule.labels_all.difference(&labels))),
        );
    }
    if !rule.labels_none.is_empty() && !labels.is_disjoint(&rule.labels_none) {
        return (
            false,
            format!(
                "has excluded labels {}",
                list(labels.intersection(&rule.labels_none))
            ),
        );
    }
    if !rule.priorities.is_empty()
        && !rule
            .priorities
            .contains(&text(wi.get("priority")).to_lowercase())
    {
        return (
            false,
            format!(
                "priority {} not in {}",
                repr(wi.get("priority")),
                list(&rule.priorities)
            ),
        );
    }
    let state = wi.get("state").filter(|v| v.is_object()).unwrap_or(&empty);
    if !rule.state_groups.is_empty()
        && !rule
            .state_groups
            .contains(&text(state.get("group")).to_lowercase())
    {
        return (
            false,
            format!(
                "state group {} not in {}",
                repr(state.get("group")),
                list(&rule.state_groups)
            ),
        );
    }
    if !rule.assignees.is_empty() {
        let emails: BTreeSet<String> = wi
            .get("assignees")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|a| email(Some(a)))
            .filter(|e| !e.is_empty())
            .collect();
        if emails.is_disjoint(&rule.assignees) {
            return (
                false,
                format!("assigned to none of {}", list(&rule.assignees)),
            );
        }
    }
    let creator = email(wi.get("createdBy"));
    if !rule.creators.is_empty() && !rule.creators.contains(&creator) {
        let shown = if creator.is_empty() {
            "None".to_string()
        } else {
            format!("'{creator}'")
        };
        return (
            false,
            format!("creator {shown} not in {}", list(&rule.creators)),
        );
    }
    let actor = email(event.get("actor"));
    if !rule.exclude_actors.is_empty() && rule.exclude_actors.contains(&actor) {
        return (false, format!("actor '{actor}' is excluded"));
    }
    // Without `match.origins` every origin matches, known or not (FEED.md
    // revision 3); with it, only the listed ones. An invalid origin matches none.
    if !rule.origins.is_empty() {
        match event_origin(event) {
            Some(origin) if rule.origins.contains(&origin) => {}
            Some(origin) => {
                return (
                    false,
                    format!("origin '{origin}' not in {}", list(&rule.origins)),
                )
            }
            None => return (false, "origin is invalid".into()),
        }
    }
    if let Some(re) = &rule.title {
        if !searches(re, text(wi.get("title"))) {
            return (false, "title does not match".into());
        }
    }
    if let Some(re) = &rule.description {
        if !searches(re, text(wi.get("description"))) {
            return (false, "description does not match".into());
        }
    }
    if let Some(re) = &rule.comment {
        let comment = event
            .get("comment")
            .filter(|v| v.is_object())
            .unwrap_or(&empty);
        if !searches(re, text(comment.get("text"))) {
            return (false, "comment does not match".into());
        }
    }
    (true, "matched".into())
}

/// A `slack.report` against a rule's Slack conditions.
fn explain_slack(rule: &Rule, event: &Value) -> (bool, String) {
    let slack = event.get("slack").unwrap_or(&Value::Null);
    if !rule.slack_channels.is_empty() {
        let id = text(slack.get("channelId")).trim().to_string();
        let name = text(slack.get("channelName"))
            .trim()
            .trim_start_matches('#')
            .to_lowercase();
        let hit = rule.slack_channels.iter().any(|entry| {
            if channel_id_shaped(entry) {
                *entry == id
            } else {
                !name.is_empty() && *entry == name
            }
        });
        if !hit {
            return (
                false,
                format!(
                    "channel {} ({}) not in {}",
                    repr(slack.get("channelId")),
                    repr(slack.get("channelName")),
                    list(&rule.slack_channels)
                ),
            );
        }
    }
    if !rule.triggers.is_empty()
        && !rule
            .triggers
            .contains(&text(slack.get("trigger")).trim().to_lowercase())
    {
        return (
            false,
            format!(
                "trigger {} not in {}",
                repr(slack.get("trigger")),
                list(&rule.triggers)
            ),
        );
    }
    // An older bridge does not say; such a report matches neither choice.
    if let Some(wanted) = rule.slack_private {
        let private = slack.get("isPrivate").and_then(Value::as_bool);
        if private != Some(wanted) {
            return (
                false,
                format!(
                    "channel is {}, the rule wants {}",
                    match private {
                        Some(true) => "private",
                        Some(false) => "public",
                        None => "of unknown visibility",
                    },
                    if wanted { "private" } else { "public" }
                ),
            );
        }
    }
    (true, "matched".into())
}

pub fn matches(rule: &Rule, event: &Value) -> bool {
    explain(rule, event).0
}
