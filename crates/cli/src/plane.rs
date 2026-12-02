use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};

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
        };
        let mut answer = self.request(input).await?;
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
