use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};

/// Characters of a description or comment file.
/// Read at most this much; the device refuses more than 48 KiB of text.
const TEXT_LIMIT: u64 = 48 * 1024 + 1;

#[derive(Subcommand)]
pub enum PlaneCommand {
    /// Work items from the device's local Plane index that match every filter
    /// (values of one filter: any of them).
    Query(Box<PlaneQuery>),
    /// One work item: fields, description excerpt and its latest comments.
    Show {
        /// Work item identifier, such as CLOUD-46.
        identifier: String,
        /// Print the structured answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a work item with the plugin's Plane connection (the owner turns
    /// on "Let agents create Plane work items"). Prints its identifier and URL.
    Create(Box<PlaneCreate>),
    /// Comment on a work item with the plugin's Plane connection (same switch).
    Comment {
        /// Work item identifier, such as CLOUD-46.
        identifier: String,
        /// The comment, from a file (`-` reads standard input).
        #[arg(long)]
        body_file: PathBuf,
        /// How the file is written.
        #[arg(long, value_enum, default_value_t = TextFormat::Markdown)]
        format: TextFormat,
        /// Print the structured answer as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum TextFormat {
    #[default]
    Markdown,
    Plain,
}

impl TextFormat {
    fn name(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Plain => "plain",
        }
    }
}

#[derive(Args, Default)]
pub struct PlaneCreate {
    /// Project identifier, such as CLOUD.
    #[arg(long)]
    pub project: String,
    /// The work item's title.
    #[arg(long)]
    pub title: String,
    /// The description, from a file (`-` reads standard input). A footer
    /// naming this thread and its owner is added.
    #[arg(long)]
    pub description_file: Option<PathBuf>,
    /// How the description file is written.
    #[arg(long, value_enum, default_value_t = TextFormat::Markdown)]
    pub format: TextFormat,
    /// Assignee: a member's name or email, or `me` (the Plane user of the plugin's key).
    #[arg(long = "assignee")]
    pub assignees: Vec<String>,
    /// Label name in the project.
    #[arg(long = "label")]
    pub labels: Vec<String>,
    /// urgent, high, medium, low or none.
    #[arg(long)]
    pub priority: Option<String>,
    /// State name in the project, such as Todo.
    #[arg(long)]
    pub state: Option<String>,
    /// Parent work item identifier, such as CLOUD-12.
    #[arg(long)]
    pub parent: Option<String>,
    /// The Slack report this records: its `ref`, slack:TEAM:CHANNEL:TS. The
    /// Plane-Slack bridge then answers in Slack and links the two.
    #[arg(long)]
    pub slack_ref: Option<String>,
    /// Create one even when this device already made one for the --slack-ref.
    #[arg(long, requires = "slack_ref")]
    pub allow_duplicate: bool,
    /// Owner only: accept a --slack-ref this device has not received.
    #[arg(long, requires = "slack_ref")]
    pub allow_unknown_ref: bool,
    /// Print the structured answer as JSON.
    #[arg(long)]
    pub json: bool,
}

fn read_file(path: &Path) -> Result<String> {
    let mut text = String::new();
    if path.as_os_str() == "-" {
        std::io::stdin()
            .take(TEXT_LIMIT)
            .read_to_string(&mut text)?;
    } else {
        text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
    }
    anyhow::ensure!(
        text.len() < TEXT_LIMIT as usize,
        "{} is {} bytes or more; Plane descriptions and comments sent this way are at most 49152 bytes (48 KiB)",
        path.display(),
        text.len()
    );
    Ok(text)
}

impl PlaneCreate {
    pub fn input(&self) -> Result<Value> {
        let mut input = json!({
            "operation": "planeCreate",
            "project": self.project, "title": self.title,
            "assignees": self.assignees, "labels": self.labels,
        });
        if let Some(path) = &self.description_file {
            input["description"] = json!(read_file(path)?);
            input["descriptionFormat"] = json!(self.format.name());
        }
        for (key, value) in [
            ("priority", &self.priority),
            ("state", &self.state),
            ("parent", &self.parent),
            ("slackRef", &self.slack_ref),
        ] {
            if let Some(value) = value {
                input[key] = json!(value);
            }
        }
        if self.allow_duplicate {
            input["allowDuplicate"] = json!(true);
        }
        if self.allow_unknown_ref {
            input["allowUnknownRef"] = json!(true);
        }
        Ok(input)
    }
}

#[derive(Args, Default)]
pub struct PlaneQuery {
    /// Project identifier, such as CLOUD.
    #[arg(long = "project")]
    pub projects: Vec<String>,
    /// State name, such as "In Review".
    #[arg(long = "state")]
    pub states: Vec<String>,
    /// backlog, unstarted, started, completed, cancelled or triage.
    #[arg(long = "state-group")]
    pub state_groups: Vec<String>,
    /// Assignee name or email, `me` (the Plane user of the device's API key) or `none`.
    #[arg(long = "assignee")]
    pub assignees: Vec<String>,
    /// Has any of these labels.
    #[arg(long = "label")]
    pub labels: Vec<String>,
    /// Has all of these labels.
    #[arg(long = "label-all")]
    pub labels_all: Vec<String>,
    /// Has none of these labels.
    #[arg(long = "label-none")]
    pub labels_none: Vec<String>,
    /// Module name.
    #[arg(long = "module")]
    pub modules: Vec<String>,
    /// Direct parent identifier, or `none` (top level) / `any` (has a parent).
    #[arg(long)]
    pub parent: Option<String>,
    /// Every descendant of this work item.
    #[arg(long)]
    pub children_of: Option<String>,
    /// urgent, high, medium, low or none.
    #[arg(long = "priority")]
    pub priorities: Vec<String>,
    /// Text in the title (or the identifier).
    #[arg(long)]
    pub text: Option<String>,
    /// Also look for --text in the description excerpt.
    #[arg(long, requires = "text")]
    pub text_in_description: bool,
    /// Updated since: 30m, 12h, 2d, 1w or a date (2026-11-01).
    #[arg(long)]
    pub updated_since: Option<String>,
    /// Creator name or email, or `me`.
    #[arg(long = "created-by")]
    pub created_by: Vec<String>,
    /// At most this many lines (default 50, at most 200).
    #[arg(long)]
    pub limit: Option<u64>,
    /// Print the structured answer as JSON.
    #[arg(long)]
    pub json: bool,
}

impl PlaneQuery {
    pub fn input(&self) -> Value {
        let mut input = json!({
            "operation": "planeQuery",
            "projects": self.projects, "states": self.states, "stateGroups": self.state_groups,
            "assignees": self.assignees,
            "labels": {"any": self.labels, "all": self.labels_all, "none": self.labels_none},
            "modules": self.modules, "priorities": self.priorities, "createdBy": self.created_by,
            "textInDescription": self.text_in_description,
        });
        for (key, value) in [
            ("parent", &self.parent),
            ("childrenOf", &self.children_of),
            ("text", &self.text),
            ("updatedSince", &self.updated_since),
        ] {
            if let Some(value) = value {
                input[key] = json!(value);
            }
        }
        if let Some(limit) = self.limit {
            input["limit"] = json!(limit);
        }
        input
    }
}

impl crate::threads::Client {
    /// Prints the answer's text (Plane data under a one-line header), or the
    /// structured answer with `--json`.
    pub async fn plane(&self, command: PlaneCommand) -> Result<()> {
        let (input, as_json) = match &command {
            PlaneCommand::Query(query) => (query.input(), query.json),
            PlaneCommand::Show { identifier, json } => (
                json!({"operation": "planeShow", "identifier": identifier}),
                *json,
            ),
            PlaneCommand::Create(create) => (create.input()?, create.json),
            PlaneCommand::Comment {
                identifier,
                body_file,
                format,
                json,
            } => (
                json!({"operation": "planeComment", "identifier": identifier,
                    "body": read_file(body_file)?, "bodyFormat": format.name()}),
                *json,
            ),
        };
        let mut answer = self.request(input).await?;
        if let Some(warning) = answer["warning"].as_str() {
            eprintln!("{warning}");
        }
        if as_json {
            if let Some(object) = answer.as_object_mut() {
                object.remove("text");
            }
            println!("{}", serde_json::to_string_pretty(&answer)?);
        } else {
            println!("{}", answer["text"].as_str().context("no answer text")?);
        }
        Ok(())
    }
}
