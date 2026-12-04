//! Writing to Plane for agents: `pockymoe plane create` and `pockymoe plane
//! comment` (docs/plane.md#creating-work-items). The plugin's own Plane API
//! connection makes the requests, so the key never reaches the caller.
//!
//! Names are resolved before anything is written: the project by identifier,
//! assignees by name, email, id or `me`, labels and the state by name, the
//! parent by identifier. Any name that does not resolve stops the request.
//! A Slack reference becomes `external_source: "slack"` and `external_id`,
//! which the Plane-Slack bridge uses to link the work item back to the message.
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde_json::{json, Value};

use super::index::Person;
use super::message::{clean_str, SLACK_REF};
use super::source::{client, read_body, transport_error};

/// Work items one device may create an hour, whoever asks.
pub const CREATES_PER_HOUR: usize = 20;
/// Comments one device may add an hour.
pub const COMMENTS_PER_HOUR: usize = 60;
/// Plane's limit for a work item's name.
pub const TITLE_MAX: usize = 255;
/// Characters of a description or comment as given.
pub const TEXT_MAX: usize = 50_000;
/// A description or comment, in UTF-8 bytes: leaves room in the action input.
pub const TEXT_MAX_BYTES: usize = 48 * 1024;
/// The whole `create`/`comment` input as JSON, in bytes.
pub const INPUT_MAX_BYTES: usize = 64 * 1024;

/// Refuses an action input over [`INPUT_MAX_BYTES`].
pub fn check_input_size(input: &Value) -> Result<()> {
    let size = serde_json::to_vec(input)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    ensure!(
        size <= INPUT_MAX_BYTES,
        "the request is {size} bytes; at most {INPUT_MAX_BYTES} (64 KiB) fit: shorten the description or comment"
    );
    Ok(())
}
pub const LIST_MAX: usize = 20;
const PRIORITIES: [&str; 5] = ["urgent", "high", "medium", "low", "none"];
const TIMEOUT: Duration = Duration::from_secs(30);
/// Pages of projects, members, labels or states read to resolve names.
const MAX_PAGES: usize = 10;

static PROJECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9]{1,12}$").unwrap());
static IDENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9]{1,12}-[0-9]{1,9}$").unwrap());

/// Who asked, written under the description so readers in Plane can find the
/// thread. Set by the Supervisor from the caller's credential, never by the
/// caller's input.
#[derive(Clone, Debug, Default)]
pub struct Footer {
    pub thread_title: Option<String>,
    pub thread_url: Option<String>,
    pub owner: Option<String>,
    pub device: Option<String>,
}

impl Footer {
    pub fn from_value(value: &Value) -> Self {
        let text = |key: &str| {
            value[key]
                .as_str()
                .map(|s| clean_str(s, 100, false))
                .filter(|s| !s.is_empty())
        };
        Self {
            thread_title: text("threadTitle"),
            thread_url: value["threadUrl"]
                .as_str()
                .filter(|u| {
                    u.len() <= 500
                        && url::Url::parse(u).is_ok_and(|p| matches!(p.scheme(), "https" | "http"))
                })
                .map(str::to_string),
            owner: text("owner"),
            device: text("device"),
        }
    }

    /// One paragraph of HTML; every value escaped.
    pub fn html(&self, verb: &str) -> String {
        let mut out = format!("{verb} by ");
        match &self.thread_title {
            Some(title) => {
                let title = escape(title);
                match &self.thread_url {
                    Some(url) => out.push_str(&format!(
                        "the Pockymoe thread <a href=\"{}\">{title}</a>",
                        escape(url)
                    )),
                    None => out.push_str(&format!("the Pockymoe thread “{title}”")),
                }
            }
            None => out.push_str("Pockymoe"),
        }
        let mut whose = Vec::new();
        if let Some(owner) = &self.owner {
            whose.push(format!("owner: {}", escape(owner)));
        }
        if let Some(device) = &self.device {
            whose.push(format!("device: {}", escape(device)));
        }
        if !whose.is_empty() {
            out.push_str(&format!(" ({})", whose.join(", ")));
        }
        format!("<p><em>{out}.</em></p>")
    }
}

/// A checked `create` request.
#[derive(Clone, Debug)]
pub struct CreateRequest {
    pub project: String,
    pub title: String,
    pub description_html: Option<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    pub priority: Option<String>,
    pub state: Option<String>,
    pub parent: Option<String>,
    /// `T:C:ts`: the reference without its `slack:` prefix.
    pub external_id: Option<String>,
    pub slack_ref: Option<String>,
    pub allow_duplicate: bool,
    pub footer: Footer,
}

fn strings(input: &Value, key: &str) -> Result<Vec<String>> {
    let Some(value) = input.get(key).filter(|v| !v.is_null()) else {
        return Ok(vec![]);
    };
    let items = value
        .as_array()
        .with_context(|| format!("{key} must be a list"))?;
    ensure!(items.len() <= LIST_MAX, "at most {LIST_MAX} {key}");
    items
        .iter()
        .map(|v| {
            v.as_str()
                .map(|s| clean_str(s, 200, false))
                .filter(|s| !s.is_empty())
                .with_context(|| format!("{key} must be non-empty names"))
        })
        .collect()
}

fn optional(input: &Value, key: &str) -> Option<String> {
    input[key]
        .as_str()
        .map(|s| clean_str(s, 200, false))
        .filter(|s| !s.is_empty())
}

/// A `slack:TEAM:CHANNEL:TS` reference, strictly; returns `TEAM:CHANNEL:TS`.
pub fn parse_slack_ref(value: &str) -> Result<String> {
    let caps = SLACK_REF.captures(value).with_context(|| {
        "--slack-ref must look like slack:T012AB:C034CD:1764800000.123456 (the report's ref)"
    })?;
    Ok(format!("{}:{}:{}", &caps[1], &caps[2], &caps[3]))
}

/// The description or comment body as HTML: `markdown` (default) or `plain`.
pub fn body_html(text: &str, format: Option<&str>) -> Result<String> {
    ensure!(
        text.len() <= TEXT_MAX_BYTES,
        "the text is {} bytes; at most {TEXT_MAX_BYTES} bytes (48 KiB): shorten it",
        text.len()
    );
    ensure!(
        text.chars().count() <= TEXT_MAX,
        "the text is longer than {TEXT_MAX} characters"
    );
    let text = clean_str(text, TEXT_MAX, true);
    Ok(match format.unwrap_or("markdown") {
        "markdown" => markdown_html(&text),
        "plain" => plain_html(&text),
        other => bail!("format must be \"markdown\" or \"plain\", not {other:?}"),
    })
}

impl CreateRequest {
    pub fn parse(input: &Value) -> Result<Self> {
        let project = input["project"]
            .as_str()
            .map(str::trim)
            .filter(|p| PROJECT.is_match(p))
            .context("project must be a Plane project identifier such as CLOUD")?
            .to_uppercase();
        let title = input["title"]
            .as_str()
            .map(|t| clean_str(t, TITLE_MAX, false))
            .filter(|t| !t.is_empty())
            .context("title is required")?;
        let description_html = match input["description"].as_str() {
            Some(text) if !text.trim().is_empty() => {
                Some(body_html(text, input["descriptionFormat"].as_str())?)
            }
            _ => None,
        };
        let priority = optional(input, "priority").map(|p| p.to_lowercase());
        if let Some(p) = &priority {
            ensure!(
                PRIORITIES.contains(&p.as_str()),
                "priority must be one of {}",
                PRIORITIES.join(", ")
            );
        }
        let parent = optional(input, "parent").map(|p| p.to_uppercase());
        if let Some(p) = &parent {
            ensure!(
                IDENT.is_match(p),
                "parent must be a work item identifier such as CLOUD-12"
            );
        }
        let slack_ref = input["slackRef"].as_str().filter(|s| !s.is_empty());
        let external_id = slack_ref.map(parse_slack_ref).transpose()?;
        Ok(Self {
            project,
            title,
            description_html,
            assignees: strings(input, "assignees")?,
            labels: strings(input, "labels")?,
            priority,
            state: optional(input, "state"),
            parent,
            external_id,
            slack_ref: slack_ref.map(str::to_string),
            allow_duplicate: input["allowDuplicate"] == true,
            footer: Footer::from_value(&input["footer"]),
        })
    }
}

/// What `create` made: the item as Plane returned it (with names expanded
/// when the follow-up read worked).
pub struct Created {
    pub identifier: String,
    pub url: String,
    pub id: String,
    pub project_id: String,
    pub expanded: Option<Value>,
}

/// Requests with the plugin's Plane API key.
pub struct Writer {
    base: String,
    workspace: String,
    key: String,
    http: reqwest::Client,
}

fn detail(body: &[u8]) -> String {
    let text = serde_json::from_slice::<Value>(body)
        .map(|v| match v {
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| format!("{k}: {}", v.to_string().trim_matches('"')))
                .collect::<Vec<_>>()
                .join("; "),
            other => other.to_string(),
        })
        .unwrap_or_default();
    let text = clean_str(&text, 200, false);
    if text.is_empty() {
        String::new()
    } else {
        format!(": {text}")
    }
}

impl Writer {
    pub fn new(base_url: &str, workspace: &str, key: &str) -> Result<Self> {
        let base = super::source::validate_origin(base_url, true)?;
        ensure!(
            !workspace.is_empty()
                && workspace.len() <= 100
                && workspace
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "enter the Plane workspace slug in Settings > Plugins > Plane"
        );
        Ok(Self {
            base,
            workspace: workspace.into(),
            key: key.into(),
            http: client(),
        })
    }

    pub fn browse_url(&self, identifier: &str) -> String {
        format!("{}/{}/browse/{identifier}/", self.base, self.workspace)
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let url = if path.starts_with("/api/") {
            format!("{}{path}", self.base)
        } else {
            format!("{}/api/v1/workspaces/{}{path}", self.base, self.workspace)
        };
        let mut request = self
            .http
            .request(method, url)
            .query(query)
            .header("X-API-Key", &self.key)
            .header(reqwest::header::ACCEPT, "application/json")
            .timeout(TIMEOUT);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("Plane: {}", transport_error(&e, TIMEOUT)))?;
        let status = response.status().as_u16();
        let raw = read_body(response)
            .await
            .map_err(|e| anyhow::anyhow!("Plane: {e}"))?;
        match status {
            200 | 201 => {
                serde_json::from_slice(&raw).context("Plane returned malformed JSON")
            }
            401 | 403 => bail!(
                "Plane refused the plugin's API key ({status}): the owner checks the connection and the key's project membership"
            ),
            404 => bail!("not_found: not found in Plane (404)"),
            409 => {
                let body: Value = serde_json::from_slice(&raw).unwrap_or_default();
                let id = body["id"]
                    .as_str()
                    .map(|id| format!(" (work item {})", clean_str(id, 40, false)))
                    .unwrap_or_default();
                bail!("conflict: Plane already has a work item for this Slack message{id}")
            }
            429 => bail!("Plane's rate limit for the plugin's key was reached (429); try again in a minute"),
            s if s >= 500 => bail!("Plane answered HTTP {s}; try again later"),
            s => bail!("Plane answered HTTP {s}{}", detail(&raw)),
        }
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        self.call(reqwest::Method::GET, path, query, None).await
    }

    /// Every row of a listing (results or a plain array), page by page.
    async fn list(&self, path: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![("per_page", "100".to_string())];
            if let Some(c) = &cursor {
                query.push(("cursor", c.clone()));
            }
            let body = self.get(path, &query).await?;
            match &body {
                Value::Array(rows) => {
                    out.extend(rows.iter().cloned());
                    break;
                }
                other => out.extend(other["results"].as_array().cloned().unwrap_or_default()),
            }
            if body["next_page_results"] != json!(true) {
                break;
            }
            cursor = body["next_cursor"].as_str().map(str::to_string);
        }
        Ok(out)
    }

    /// The project's id; only a project of `allowed` when that is not empty.
    async fn project(&self, identifier: &str, allowed: &[String]) -> Result<String> {
        let projects = self.list("/projects/").await?;
        let found = projects
            .iter()
            .find(|p| {
                p["identifier"]
                    .as_str()
                    .is_some_and(|i| i.eq_ignore_ascii_case(identifier))
            })
            .and_then(|p| p["id"].as_str())
            .with_context(|| {
                format!("not_found: no Plane project {identifier} that the plugin's key can read")
            })?;
        ensure!(
            allowed.is_empty() || allowed.iter().any(|a| a == found),
            "forbidden: {identifier} is not one of the projects the Plane plugin reads (Settings > Plugins > Plane)"
        );
        Ok(found.to_string())
    }

    async fn me(&self) -> Result<String> {
        let me = self.get("/api/v1/users/me/", &[]).await?;
        me["id"]
            .as_str()
            .map(str::to_string)
            .context("Plane did not say who the plugin's key belongs to")
    }

    /// Member ids for names, emails, ids or `me`.
    async fn assignees(&self, wanted: &[String]) -> Result<Vec<String>> {
        if wanted.is_empty() {
            return Ok(vec![]);
        }
        let members: Vec<(Person, String)> = self
            .list("/members/")
            .await?
            .iter()
            .filter_map(|m| {
                // A workspace member row may wrap the user (`member`).
                let user = if m["member"].is_object() {
                    &m["member"]
                } else {
                    m
                };
                let person = Person::from_value(user)?;
                let full = format!(
                    "{} {}",
                    user["first_name"].as_str().unwrap_or(""),
                    user["last_name"].as_str().unwrap_or("")
                )
                .trim()
                .to_string();
                Some((person, full))
            })
            .collect();
        let mut out = Vec::new();
        for name in wanted {
            let id = if name.eq_ignore_ascii_case("me") {
                self.me().await?
            } else {
                let hits: Vec<&Person> = members
                    .iter()
                    .filter(|(p, full)| {
                        p.is(name) || (!full.is_empty() && full.eq_ignore_ascii_case(name))
                    })
                    .map(|(p, _)| p)
                    .collect();
                match hits.as_slice() {
                    [one] => one.id.clone().context("a Plane member without an id")?,
                    [] => bail!("not_found: no member of the Plane workspace is named {name:?} (use a name, an email or me)"),
                    _ => bail!("conflict: several Plane members match {name:?}; use the email"),
                }
            };
            if !out.contains(&id) {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// Ids of rows named `wanted` (case-insensitive) in a project listing.
    async fn named(&self, path: &str, what: &str, wanted: &[String]) -> Result<Vec<String>> {
        if wanted.is_empty() {
            return Ok(vec![]);
        }
        let rows = self.list(path).await?;
        let mut out = Vec::new();
        for name in wanted {
            let hits: Vec<&str> = rows
                .iter()
                .filter(|r| {
                    r["name"]
                        .as_str()
                        .is_some_and(|n| n.trim().eq_ignore_ascii_case(name))
                })
                .filter_map(|r| r["id"].as_str())
                .collect();
            let id = match hits.as_slice() {
                [one] => one.to_string(),
                [] => {
                    let mut known: Vec<String> = rows
                        .iter()
                        .filter_map(|r| r["name"].as_str())
                        .take(30)
                        .map(|n| clean_str(n, 40, false))
                        .collect();
                    known.sort();
                    bail!(
                        "not_found: the project has no {what} named {name:?}; it has: {}",
                        known.join(", ")
                    )
                }
                _ => bail!("conflict: several {what}s are named {name:?}"),
            };
            if !out.contains(&id) {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// The work item `PROJ-12` as Plane returns it, with names expanded.
    pub async fn item(&self, identifier: &str) -> Result<Value> {
        self.get(
            &format!("/work-items/{identifier}/"),
            &[(
                "expand",
                "state,labels,assignees,project,created_by".to_string(),
            )],
        )
        .await
    }

    pub async fn create(&self, request: &CreateRequest, allowed: &[String]) -> Result<Created> {
        let project = self.project(&request.project, allowed).await?;
        let assignees = self.assignees(&request.assignees).await?;
        let labels = self
            .named(
                &format!("/projects/{project}/labels/"),
                "label",
                &request.labels,
            )
            .await?;
        let state = match &request.state {
            Some(state) => self
                .named(
                    &format!("/projects/{project}/states/"),
                    "state",
                    std::slice::from_ref(state),
                )
                .await?
                .pop(),
            None => None,
        };
        let parent = match &request.parent {
            Some(parent) => {
                let item = self
                    .get(&format!("/work-items/{parent}/"), &[])
                    .await
                    .map_err(|e| {
                        if e.to_string().starts_with("not_found") {
                            anyhow::anyhow!("not_found: no work item {parent} in Plane")
                        } else {
                            e
                        }
                    })?;
                Some(
                    item["id"]
                        .as_str()
                        .context("Plane returned a work item without an id")?
                        .to_string(),
                )
            }
            None => None,
        };
        let mut html = request.description_html.clone().unwrap_or_default();
        html.push_str(&request.footer.html("Created"));
        let mut body = json!({"name": request.title, "description_html": html});
        if !assignees.is_empty() {
            body["assignees"] = json!(assignees);
        }
        if !labels.is_empty() {
            body["labels"] = json!(labels);
        }
        if let Some(p) = &request.priority {
            body["priority"] = json!(p);
        }
        if let Some(s) = state {
            body["state"] = json!(s);
        }
        if let Some(p) = parent {
            body["parent"] = json!(p);
        }
        if let Some(id) = &request.external_id {
            body["external_source"] = json!("slack");
            body["external_id"] = json!(id);
        }
        let made = self
            .call(
                reqwest::Method::POST,
                &format!("/projects/{project}/work-items/"),
                &[],
                Some(&body),
            )
            .await?;
        let id = made["id"]
            .as_str()
            .context("Plane created the work item but returned no id")?
            .to_string();
        let sequence = made["sequence_id"]
            .as_i64()
            .context("Plane created the work item but returned no sequence number")?;
        let identifier = format!("{}-{sequence}", request.project);
        let expanded = self.item(&identifier).await.ok();
        Ok(Created {
            url: self.browse_url(&identifier),
            identifier,
            id,
            project_id: project,
            expanded,
        })
    }

    /// Add a comment to `identifier`; returns the comment's id.
    pub async fn comment(
        &self,
        identifier: &str,
        html: &str,
        allowed: &[String],
    ) -> Result<String> {
        let item = self
            .get(&format!("/work-items/{identifier}/"), &[])
            .await
            .map_err(|e| {
                if e.to_string().starts_with("not_found") {
                    anyhow::anyhow!("not_found: no work item {identifier} in Plane")
                } else {
                    e
                }
            })?;
        let id = item["id"].as_str().context("a work item without an id")?;
        let project = item["project"]
            .as_str()
            .or(item["project"]["id"].as_str())
            .context("a work item without a project")?;
        ensure!(
            allowed.is_empty() || allowed.iter().any(|a| a == project),
            "forbidden: {identifier} is not in a project the Plane plugin reads"
        );
        let made = self
            .call(
                reqwest::Method::POST,
                &format!("/projects/{project}/work-items/{id}/comments/"),
                &[],
                Some(&json!({"comment_html": html})),
            )
            .await?;
        Ok(made["id"].as_str().unwrap_or("").to_string())
    }
}

/// `& < > " '` escaped.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Paragraphs and line breaks; everything escaped.
pub fn plain_html(text: &str) -> String {
    text.split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!("<p>{}</p>", escape(p).replace('\n', "<br />")))
        .collect()
}

/// Inline Markdown: `code`, **bold**, *emphasis* and [text](http(s) link).
/// The text is escaped first, so nothing the writer typed becomes markup
/// except these.
fn inline(text: &str) -> String {
    static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`]+)`").unwrap());
    static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*([^*]+)\*\*").unwrap());
    static EM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*([^*\s][^*]*)\*").unwrap());
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\((https?://[^\s)]+)\)").unwrap());
    // Code spans first, kept out of the other rules.
    let mut spans = Vec::new();
    let held = CODE.replace_all(text, |c: &regex::Captures| {
        spans.push(format!("<code>{}</code>", escape(&c[1])));
        format!("\u{0}{}\u{0}", spans.len() - 1)
    });
    let emphasis = |text: &str| {
        let out = BOLD.replace_all(text, "<strong>$1</strong>");
        EM.replace_all(&out, "<em>$1</em>").into_owned()
    };
    // Links are held out too, so emphasis never reaches into an href; their
    // text gets emphasis on its own.
    let mut links = Vec::new();
    let out = LINK
        .replace_all(&escape(&held), |c: &regex::Captures| {
            links.push(format!("<a href=\"{}\">{}</a>", &c[2], emphasis(&c[1])));
            format!("\u{1}{}\u{1}", links.len() - 1)
        })
        .into_owned();
    let mut out = emphasis(&out);
    for (i, link) in links.iter().enumerate() {
        out = out.replace(&format!("\u{1}{i}\u{1}"), link);
    }
    for (i, span) in spans.iter().enumerate() {
        out = out.replace(&format!("\u{0}{i}\u{0}"), span);
    }
    out
}

/// A small, safe Markdown: headings, lists, fenced code, quotes, paragraphs.
pub fn markdown_html(text: &str) -> String {
    let mut out = String::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut list: Option<(&str, Vec<String>)> = None;
    let mut fence: Option<Vec<String>> = None;
    let flush_paragraph = |out: &mut String, paragraph: &mut Vec<String>| {
        if !paragraph.is_empty() {
            let lines: Vec<String> = paragraph.iter().map(|l| inline(l)).collect();
            out.push_str(&format!("<p>{}</p>", lines.join("<br />")));
            paragraph.clear();
        }
    };
    let flush_list = |out: &mut String, list: &mut Option<(&str, Vec<String>)>| {
        if let Some((tag, items)) = list.take() {
            out.push_str(&format!("<{tag}>"));
            for item in items {
                out.push_str(&format!("<li><p>{}</p></li>", inline(&item)));
            }
            out.push_str(&format!("</{tag}>"));
        }
    };
    static ORDERED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{1,4}[.)]\s+(.*)$").unwrap());
    for line in text.split('\n') {
        if let Some(code) = fence.as_mut() {
            if line.trim_start().starts_with("```") {
                out.push_str(&format!(
                    "<pre><code>{}</code></pre>",
                    escape(&code.join("\n"))
                ));
                fence = None;
            } else {
                code.push(line.to_string());
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            flush_paragraph(&mut out, &mut paragraph);
            flush_list(&mut out, &mut list);
            fence = Some(Vec::new());
            continue;
        }
        if trimmed.is_empty() {
            flush_paragraph(&mut out, &mut paragraph);
            flush_list(&mut out, &mut list);
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush_paragraph(&mut out, &mut paragraph);
            flush_list(&mut out, &mut list);
            let level = (hashes + 1).min(6);
            out.push_str(&format!(
                "<h{level}>{}</h{level}>",
                inline(trimmed[hashes..].trim())
            ));
            continue;
        }
        let item = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .map(|i| ("ul", i.to_string()))
            .or_else(|| ORDERED.captures(trimmed).map(|c| ("ol", c[1].to_string())));
        if let Some((tag, item)) = item {
            flush_paragraph(&mut out, &mut paragraph);
            match list.as_mut() {
                Some((current, items)) if *current == tag => items.push(item),
                _ => {
                    flush_list(&mut out, &mut list);
                    list = Some((tag, vec![item]));
                }
            }
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix('>') {
            flush_paragraph(&mut out, &mut paragraph);
            flush_list(&mut out, &mut list);
            out.push_str(&format!(
                "<blockquote><p>{}</p></blockquote>",
                inline(quote.trim())
            ));
            continue;
        }
        flush_list(&mut out, &mut list);
        paragraph.push(trimmed.to_string());
    }
    if let Some(code) = fence {
        out.push_str(&format!(
            "<pre><code>{}</code></pre>",
            escape(&code.join("\n"))
        ));
    }
    flush_paragraph(&mut out, &mut paragraph);
    flush_list(&mut out, &mut list);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_refs_are_strict() {
        assert_eq!(
            parse_slack_ref("slack:T012:C034:1764800000.123456").unwrap(),
            "T012:C034:1764800000.123456"
        );
        assert_eq!(
            parse_slack_ref("slack:T0AB12:G9ZZ:764800000.000001").unwrap(),
            "T0AB12:G9ZZ:764800000.000001"
        );
        for bad in [
            "T012:C034:1764800000.123456",
            "slack:T012:C034:1764800000",
            "slack:T012:C034:1764800000.12345",
            "slack:t012:C034:1764800000.123456",
            "slack:T012:D034:1764800000.123456",
            "slack:T012:C034:1764800000.123456:x",
            "slack:T012:C0<34:1764800000.123456",
            "slack:T012:C034:1764800000.123456\n",
            " slack:T012:C034:1764800000.123456",
            "slack::C034:1764800000.123456",
        ] {
            assert!(parse_slack_ref(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn requests_are_checked_before_anything_is_sent() {
        let ok = json!({"project": "cloud", "title": "  Login\u{202e} fails  ", "priority": "High",
            "parent": "cloud-12", "slackRef": "slack:T1:C2:1764800000.123456", "assignees": ["me"], "labels": ["Bug"]});
        let r = CreateRequest::parse(&ok).unwrap();
        assert_eq!(r.project, "CLOUD");
        assert_eq!(r.title, "Login fails", "bidi controls are removed");
        assert_eq!(r.priority.as_deref(), Some("high"));
        assert_eq!(r.parent.as_deref(), Some("CLOUD-12"));
        assert_eq!(r.external_id.as_deref(), Some("T1:C2:1764800000.123456"));
        for (patch, why) in [
            (json!({"project": "CLOUD-1"}), "project"),
            (json!({"title": "  "}), "title"),
            (json!({"priority": "p1"}), "priority"),
            (json!({"parent": "12"}), "parent"),
            (json!({"slackRef": "slack:T1:C2:1"}), "slack-ref"),
            (
                json!({"descriptionFormat": "html", "description": "x"}),
                "format",
            ),
            (json!({"labels": vec!["a"; 21]}), "at most"),
        ] {
            let mut input = ok.clone();
            for (k, v) in patch.as_object().unwrap() {
                input[k] = v.clone();
            }
            let error = CreateRequest::parse(&input).unwrap_err().to_string();
            assert!(error.contains(why), "{why}: {error}");
        }
    }

    #[test]
    fn emphasis_never_reaches_into_a_link() {
        assert_eq!(
            inline("[a](https://x.com/*) b*"),
            "<a href=\"https://x.com/*\">a</a> b*"
        );
        assert_eq!(
            inline("*see [**docs**](https://x.com/a_b) now*"),
            "<em>see <a href=\"https://x.com/a_b\"><strong>docs</strong></a> now</em>"
        );
        assert_eq!(
            inline("[x](https://a.b/**y**)"),
            "<a href=\"https://a.b/**y**\">x</a>"
        );
    }

    #[test]
    fn text_and_requests_are_capped_in_bytes() {
        let big = "é".repeat(TEXT_MAX_BYTES / 2 + 1);
        let error = body_html(&big, None).unwrap_err().to_string();
        assert!(error.contains("at most 49152 bytes"), "{error}");
        assert!(body_html(&"é".repeat(TEXT_MAX_BYTES / 2), None).is_ok());
        let error = check_input_size(&serde_json::json!({"description": "\n".repeat(40_000)}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("at most 65536 (64 KiB)"), "{error}");
        assert!(check_input_size(&serde_json::json!({"description": "x".repeat(40_000)})).is_ok());
    }

    #[test]
    fn markdown_is_escaped_and_only_safe_markup_is_made() {
        let html = markdown_html(
            "# Steps\n1. open <b>it</b>\n2. **click** `<x>`\n\n- a [link](https://e.com/x) [js](javascript:alert(1))\n\n```\n<script>\n```\n> quoted *bit*",
        );
        assert_eq!(
            html,
            "<h2>Steps</h2><ol><li><p>open &lt;b&gt;it&lt;/b&gt;</p></li><li><p><strong>click</strong> <code>&lt;x&gt;</code></p></li></ol>\
             <ul><li><p>a <a href=\"https://e.com/x\">link</a> [js](javascript:alert(1))</p></li></ul>\
             <pre><code>&lt;script&gt;</code></pre><blockquote><p>quoted <em>bit</em></p></blockquote>"
        );
        assert_eq!(
            plain_html("a <b>\nb\n\nc"),
            "<p>a &lt;b&gt;<br />b</p><p>c</p>"
        );
        assert!(markdown_html("[x](https://e.com/\"onmouseover=1)").contains("&quot;"));
    }

    #[test]
    fn the_footer_names_the_thread_and_its_owner_escaped() {
        let footer = Footer::from_value(
            &json!({"threadTitle": "Triage <b>", "threadUrl": "https://web.example/threads/1",
            "owner": "Ada\u{200b} \"L\"", "device": "mac"}),
        );
        assert_eq!(
            footer.html("Created"),
            "<p><em>Created by the Pockymoe thread <a href=\"https://web.example/threads/1\">Triage &lt;b&gt;</a> (owner: Ada &quot;L&quot;, device: mac).</em></p>"
        );
        let bare =
            Footer::from_value(&json!({"threadUrl": "javascript:alert(1)", "threadTitle": "T"}));
        assert_eq!(
            bare.html("Created"),
            "<p><em>Created by the Pockymoe thread “T”.</em></p>"
        );
        assert_eq!(
            Footer::default().html("Commented"),
            "<p><em>Commented by Pockymoe.</em></p>"
        );
    }
}
