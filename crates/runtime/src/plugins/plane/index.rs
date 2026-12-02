//! A local copy of the work items in the allowlisted projects, for agent
//! queries (docs/plane.md#querying-work-items). The Plane API source fills it
//! from the pages it already reads each poll, a full listing once per project,
//! and a periodic reconciliation (ids only) that drops deleted items and reads
//! module membership. Queries read only this file; they never reach Plane.
//!
//! One SQLite file, `index.sqlite`, in the plugin's data directory. Items are
//! kept as JSON documents (a few thousand at most) and filtered in Rust.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::api::html_to_text;

/// Characters of a description's plain text kept in the index.
pub const DESCRIPTION_KEPT: usize = 2000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

impl Person {
    /// A Plane user object (`display_name`, `first_name`/`last_name`, `email`),
    /// or the event model's `{id, name, email}`.
    pub fn from_value(user: &Value) -> Option<Self> {
        if let Some(id) = user.as_str() {
            return Some(Self {
                id: Some(id.to_string()),
                ..Self::default()
            });
        }
        let user = user.as_object()?;
        let text = |key: &str| {
            user.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(100).collect::<String>())
        };
        let full = format!(
            "{} {}",
            text("first_name").unwrap_or_default(),
            text("last_name").unwrap_or_default()
        );
        let name = text("display_name")
            .or_else(|| text("name"))
            .or_else(|| Some(full.trim().to_string()).filter(|s| !s.is_empty()));
        let person = Self {
            id: text("id"),
            name,
            email: text("email"),
        };
        (person != Self::default()).then_some(person)
    }

    /// Matches a name, an email or an id, case-insensitively.
    pub fn is(&self, wanted: &str) -> bool {
        let wanted = wanted.trim();
        [&self.id, &self.name, &self.email]
            .into_iter()
            .flatten()
            .any(|v| v.eq_ignore_ascii_case(wanted))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub project_identifier: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub sequence_id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state_name: Option<String>,
    #[serde(default)]
    pub state_group: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub assignees: Vec<Person>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub created_by: Option<Person>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub description_truncated: bool,
    /// Module names, filled when read (membership is kept separately).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<String>,
}

fn id_of(value: &Value) -> Option<String> {
    value
        .as_str()
        .or_else(|| value.get("id").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn text(value: &Value, limit: usize) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(limit).collect())
}

fn excerpt(text: &str) -> (String, bool) {
    if text.chars().count() <= DESCRIPTION_KEPT {
        (text.to_string(), false)
    } else {
        (text.chars().take(DESCRIPTION_KEPT).collect(), true)
    }
}

impl Item {
    /// A work item as Plane's API lists it with
    /// `expand=state,labels,assignees,project,created_by`.
    pub fn from_plane(raw: &Value) -> Option<Self> {
        let id = id_of(&raw["id"])?;
        let project = &raw["project"];
        let project_id = id_of(project)?;
        let (description, description_truncated) = excerpt(&html_to_text(
            raw["description_html"].as_str().unwrap_or(""),
        ));
        let list = |key: &str| raw[key].as_array().cloned().unwrap_or_default();
        Some(Self {
            id,
            project_id,
            project_identifier: text(&project["identifier"], 20),
            project_name: text(&project["name"], 200),
            sequence_id: raw["sequence_id"].as_i64(),
            name: text(&raw["name"], 500).unwrap_or_default(),
            state_name: text(&raw["state"]["name"], 100),
            state_group: text(&raw["state"]["group"], 20),
            priority: text(&raw["priority"], 20),
            assignees: list("assignees")
                .iter()
                .filter_map(Person::from_value)
                .take(50)
                .collect(),
            labels: list("labels")
                .iter()
                .filter_map(|l| text(&l["name"], 100))
                .take(50)
                .collect(),
            parent_id: id_of(&raw["parent"]),
            created_by: Person::from_value(&raw["created_by"]),
            created_at: text(&raw["created_at"], 40),
            updated_at: text(&raw["updated_at"], 40),
            description,
            description_truncated,
            modules: vec![],
        })
    }

    pub fn identifier(&self) -> Option<String> {
        Some(format!(
            "{}-{}",
            self.project_identifier.as_deref()?,
            self.sequence_id?
        ))
    }
}

/// A project row: id, identifier, synced, reconciled, error.
type ProjectRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// What a project's upkeep does next; one Plane request a step, kept in the
/// index so upkeep resumes where it stopped (docs/plane.md#the-index).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Ids only: deletions, and whether a full listing is needed.
    #[default]
    Ids,
    /// Every item with its fields.
    Full,
    /// The project's modules.
    Modules,
    /// The items of `modules[module]`.
    Members,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub phase: Phase,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub pages: usize,
    /// Items per page of the full listing (smaller after a too-large page).
    #[serde(default)]
    pub per_page: usize,
    #[serde(default)]
    pub modules: Vec<(String, String)>,
    #[serde(default)]
    pub module: usize,
}

pub struct Index {
    pub path: PathBuf,
    conn: Mutex<Connection>,
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

impl Index {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("index.sqlite");
        let conn = Connection::open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS items(id TEXT PRIMARY KEY, project_id TEXT NOT NULL,
                 identifier TEXT, updated_at TEXT, data TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS items_project ON items(project_id);
             CREATE INDEX IF NOT EXISTS items_identifier ON items(identifier);
             CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY, identifier TEXT, name TEXT,
                 synced_at TEXT, reconciled_at TEXT, error TEXT);
             CREATE TABLE IF NOT EXISTS modules(id TEXT PRIMARY KEY, project_id TEXT NOT NULL,
                 name TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS item_modules(item_id TEXT NOT NULL, module_id TEXT NOT NULL,
                 PRIMARY KEY(item_id, module_id));
             CREATE TABLE IF NOT EXISTS job_ids(project_id TEXT NOT NULL, id TEXT NOT NULL,
                 PRIMARY KEY(project_id, id));
             CREATE TABLE IF NOT EXISTS job_members(project_id TEXT NOT NULL, module_id TEXT NOT NULL,
                 item_id TEXT NOT NULL, PRIMARY KEY(project_id, module_id, item_id));",
        )?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Ok(f(&conn)?)
    }

    fn meta(&self, key: &str) -> Result<Option<String>> {
        self.with(|c| {
            c.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
                .optional()
        })
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            )
            .map(|_| ())
        })
    }

    /// The index belongs to one Plane instance and workspace: another one
    /// starts it again.
    pub fn bind(&self, source_key: &str) -> Result<()> {
        if self.meta("source")?.as_deref() == Some(source_key) {
            return Ok(());
        }
        self.with(|c| {
            c.execute_batch(
                "DELETE FROM items; DELETE FROM projects; DELETE FROM modules;
                 DELETE FROM item_modules; DELETE FROM meta; DELETE FROM job_ids;
                 DELETE FROM job_members;",
            )
        })?;
        self.set_meta("source", source_key)
    }

    /// The Plane instance and workspace the index belongs to.
    pub fn source(&self) -> Result<Option<String>> {
        self.meta("source")
    }

    /// The project's unfinished upkeep, if any.
    pub fn job(&self, project: &str) -> Result<Option<Job>> {
        Ok(self
            .meta(&format!("job:{project}"))?
            .and_then(|raw| serde_json::from_str(&raw).ok()))
    }

    pub fn set_job(&self, project: &str, job: &Job) -> Result<()> {
        self.set_meta(&format!("job:{project}"), &serde_json::to_string(job)?)
    }

    /// Projects with unfinished upkeep.
    pub fn jobs(&self) -> Result<Vec<String>> {
        self.with(|c| {
            c.prepare("SELECT substr(key, 5) FROM meta WHERE key LIKE 'job:%' ORDER BY key")?
                .query_map([], |r| r.get(0))?
                .collect()
        })
    }

    pub fn clear_job(&self, project: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM meta WHERE key=?1", [format!("job:{project}")])?;
            c.execute("DELETE FROM job_ids WHERE project_id=?1", [project])?;
            c.execute("DELETE FROM job_members WHERE project_id=?1", [project])
                .map(|_| ())
        })
    }

    /// Ids a listing in progress has seen.
    pub fn job_ids_add(&self, project: &str, ids: &[String]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        for id in ids {
            tx.execute(
                "INSERT OR IGNORE INTO job_ids(project_id,id) VALUES(?1,?2)",
                params![project, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn job_ids(&self, project: &str) -> Result<HashSet<String>> {
        self.with(|c| {
            c.prepare("SELECT id FROM job_ids WHERE project_id=?1")?
                .query_map([project], |r| r.get(0))?
                .collect()
        })
    }

    pub fn job_ids_clear(&self, project: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM job_ids WHERE project_id=?1", [project])
                .map(|_| ())
        })
    }

    pub fn job_members_add(&self, project: &str, module: &str, items: &[String]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        for item in items {
            tx.execute(
                "INSERT OR IGNORE INTO job_members(project_id,module_id,item_id) VALUES(?1,?2,?3)",
                params![project, module, item],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn job_members(&self, project: &str, module: &str) -> Result<Vec<String>> {
        self.with(|c| {
            c.prepare("SELECT item_id FROM job_members WHERE project_id=?1 AND module_id=?2")?
                .query_map([project, module], |r| r.get(0))?
                .collect()
        })
    }

    /// Insert or replace items; an item already stored with a later
    /// `updated_at` is kept.
    pub fn upsert(&self, items: &[Item]) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        let mut written = 0;
        for item in items {
            let stored: Option<Option<String>> = tx
                .query_row(
                    "SELECT updated_at FROM items WHERE id=?1",
                    [&item.id],
                    |r| r.get(0),
                )
                .optional()?;
            if let (Some(Some(old)), Some(new)) = (&stored, &item.updated_at) {
                if old.as_str() > new.as_str() {
                    continue;
                }
            }
            let mut item = item.clone();
            item.modules.clear();
            tx.execute(
                "INSERT INTO items(id,project_id,identifier,updated_at,data) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(id) DO UPDATE SET project_id=excluded.project_id,
                 identifier=excluded.identifier, updated_at=excluded.updated_at, data=excluded.data",
                params![
                    item.id,
                    item.project_id,
                    item.identifier().map(|i| i.to_uppercase()),
                    item.updated_at,
                    serde_json::to_string(&item)?
                ],
            )?;
            if item.project_identifier.is_some() {
                tx.execute(
                    "INSERT INTO projects(id,identifier,name) VALUES(?1,?2,?3)
                     ON CONFLICT(id) DO UPDATE SET identifier=excluded.identifier,
                     name=COALESCE(excluded.name, projects.name)",
                    params![item.project_id, item.project_identifier, item.project_name],
                )?;
            }
            written += 1;
        }
        tx.commit()?;
        Ok(written)
    }

    /// An event from the bridge feed: it updates an item already indexed with
    /// what the event carries (title, state, priority, labels, assignees,
    /// description). Items are never added this way: an event does not say
    /// which workspace it came from.
    pub fn apply_event(&self, event: &Value) -> Result<bool> {
        let wi = &event["workItem"];
        let Some(id) = id_of(&wi["id"]) else {
            return Ok(false);
        };
        let Some(mut item) = self.get(&id)? else {
            return Ok(false);
        };
        if let Some(name) = text(&wi["title"], 500) {
            item.name = name;
        }
        if wi["state"].is_object() {
            item.state_name = text(&wi["state"]["name"], 100).or(item.state_name);
            item.state_group = text(&wi["state"]["group"], 20).or(item.state_group);
        }
        if let Some(priority) = text(&wi["priority"], 20) {
            item.priority = Some(priority);
        }
        if let Some(labels) = wi["labels"].as_array() {
            item.labels = labels
                .iter()
                .filter_map(|l| text(&l["name"], 100).or_else(|| text(l, 100)))
                .take(50)
                .collect();
        }
        if let Some(people) = wi["assignees"].as_array() {
            item.assignees = people
                .iter()
                .filter_map(Person::from_value)
                .take(50)
                .collect();
        }
        if let Some(description) = wi["description"].as_str() {
            let (d, t) = excerpt(description);
            item.description = d;
            item.description_truncated = t || wi["descriptionTruncated"] == true;
        }
        item.updated_at = text(&wi["updatedAt"], 40)
            .or_else(|| text(&event["occurredAt"], 40))
            .or(item.updated_at);
        Ok(self.upsert(&[item])? > 0)
    }

    pub fn get(&self, id: &str) -> Result<Option<Item>> {
        let raw: Option<String> = self.with(|c| {
            c.query_row("SELECT data FROM items WHERE id=?1", [id], |r| r.get(0))
                .optional()
        })?;
        Ok(raw.and_then(|r| serde_json::from_str(&r).ok()))
    }

    pub fn ids(&self, project: &str) -> Result<HashSet<String>> {
        self.with(|c| {
            c.prepare("SELECT id FROM items WHERE project_id=?1")?
                .query_map([project], |r| r.get(0))?
                .collect()
        })
    }

    /// Drop the project's items that are not in `keep` (deleted in Plane).
    pub fn retain(&self, project: &str, keep: &HashSet<String>) -> Result<usize> {
        let gone: Vec<String> = self
            .ids(project)?
            .into_iter()
            .filter(|id| !keep.contains(id))
            .collect();
        self.remove(&gone)?;
        Ok(gone.len())
    }

    fn remove(&self, ids: &[String]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM items WHERE id=?1", [id])?;
            tx.execute("DELETE FROM item_modules WHERE item_id=?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Only the projects the plugin reads (the allowlist can shrink).
    pub fn retain_projects(&self, projects: &[String]) -> Result<()> {
        let keep: HashSet<&str> = projects.iter().map(String::as_str).collect();
        let stored: Vec<String> = self.with(|c| {
            c.prepare("SELECT DISTINCT project_id FROM items UNION SELECT id FROM projects UNION SELECT DISTINCT project_id FROM job_ids UNION SELECT substr(key, 5) FROM meta WHERE key LIKE 'job:%'")?
                .query_map([], |r| r.get(0))?
                .collect()
        })?;
        for project in stored.iter().filter(|p| !keep.contains(p.as_str())) {
            self.remove_project(project)?;
        }
        Ok(())
    }

    pub fn remove_project(&self, project: &str) -> Result<()> {
        let ids: Vec<String> = self.ids(project)?.into_iter().collect();
        self.remove(&ids)?;
        self.clear_job(project)?;
        self.with(|c| {
            c.execute("DELETE FROM projects WHERE id=?1", [project])?;
            c.execute("DELETE FROM modules WHERE project_id=?1", [project])
                .map(|_| ())
        })
    }

    pub fn set_project(
        &self,
        id: &str,
        identifier: Option<&str>,
        name: Option<&str>,
    ) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO projects(id,identifier,name) VALUES(?1,?2,?3)
                 ON CONFLICT(id) DO UPDATE SET identifier=COALESCE(excluded.identifier, projects.identifier),
                 name=COALESCE(excluded.name, projects.name)",
                params![id, identifier, name],
            )
            .map(|_| ())
        })
    }

    /// Whether every item of the project was listed once.
    pub fn synced(&self, project: &str) -> Result<bool> {
        Ok(self
            .with(|c| {
                c.query_row(
                    "SELECT synced_at FROM projects WHERE id=?1",
                    [project],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
            })?
            .flatten()
            .is_some())
    }

    pub fn mark_synced(&self, project: &str) -> Result<()> {
        self.set_project(project, None, None)?;
        self.with(|c| {
            c.execute(
                "UPDATE projects SET synced_at=?2 WHERE id=?1",
                params![project, now_iso()],
            )
            .map(|_| ())
        })
    }

    /// The end of a reconciliation (`error` when it failed).
    pub fn mark_reconciled(&self, project: &str, error: Option<&str>) -> Result<()> {
        self.set_project(project, None, None)?;
        self.with(|c| match error {
            None => c
                .execute(
                    "UPDATE projects SET reconciled_at=?2, error=NULL WHERE id=?1",
                    params![project, now_iso()],
                )
                .map(|_| ()),
            Some(e) => c
                .execute(
                    "UPDATE projects SET error=?2 WHERE id=?1",
                    params![project, e],
                )
                .map(|_| ()),
        })
    }

    /// A poll cycle read every project: the index is current as of now.
    pub fn mark_polled(&self) -> Result<()> {
        self.set_meta("lastSyncAt", &now_iso())
    }

    /// The project's modules and their items, replacing what was known.
    pub fn set_modules(
        &self,
        project: &str,
        modules: &[(String, String, Vec<String>)],
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM item_modules WHERE module_id IN (SELECT id FROM modules WHERE project_id=?1)",
            [project],
        )?;
        tx.execute("DELETE FROM modules WHERE project_id=?1", [project])?;
        for (id, name, items) in modules {
            tx.execute(
                "INSERT OR REPLACE INTO modules(id,project_id,name) VALUES(?1,?2,?3)",
                params![id, project, name],
            )?;
            for item in items {
                tx.execute(
                    "INSERT OR IGNORE INTO item_modules(item_id,module_id) VALUES(?1,?2)",
                    params![item, id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The Plane user the API key belongs to: `me` in queries.
    pub fn set_me(&self, me: &Person) -> Result<()> {
        self.set_meta("me", &serde_json::to_string(me)?)
    }

    pub fn me(&self) -> Result<Option<Person>> {
        Ok(self
            .meta("me")?
            .and_then(|raw| serde_json::from_str(&raw).ok()))
    }

    /// Every item, with its module names.
    pub fn all(&self) -> Result<Vec<Item>> {
        let (rows, modules): (Vec<String>, Vec<(String, String)>) = self.with(|c| {
            let rows = c
                .prepare("SELECT data FROM items")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            let modules = c
                .prepare("SELECT m.item_id, n.name FROM item_modules m JOIN modules n ON n.id=m.module_id ORDER BY n.name")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((rows, modules))
        })?;
        let mut by_item: HashMap<String, Vec<String>> = HashMap::new();
        for (item, name) in modules {
            by_item.entry(item).or_default().push(name);
        }
        Ok(rows
            .iter()
            .filter_map(|r| serde_json::from_str::<Item>(r).ok())
            .map(|mut item| {
                item.modules = by_item.remove(&item.id).unwrap_or_default();
                item
            })
            .collect())
    }

    pub fn by_identifier(&self, identifier: &str) -> Result<Option<Item>> {
        let id: Option<String> = self.with(|c| {
            c.query_row(
                "SELECT id FROM items WHERE identifier=?1",
                [identifier.trim().to_uppercase()],
                |r| r.get(0),
            )
            .optional()
        })?;
        let Some(id) = id else { return Ok(None) };
        let mut item = self.get(&id)?;
        if let Some(item) = item.as_mut() {
            item.modules = self.with(|c| {
                c.prepare("SELECT n.name FROM item_modules m JOIN modules n ON n.id=m.module_id WHERE m.item_id=?1 ORDER BY n.name")?
                    .query_map([&id], |r| r.get(0))?
                    .collect()
            })?;
        }
        Ok(item)
    }

    /// Identifiers of items by id (for parents).
    pub fn identifiers(&self) -> Result<HashMap<String, String>> {
        self.with(|c| {
            c.prepare("SELECT id, identifier FROM items WHERE identifier IS NOT NULL")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
    }

    /// Items, projects, freshness and `me`, for status and query footers.
    pub fn status(&self) -> Result<Value> {
        let (items, projects): (i64, Vec<ProjectRow>) =
            self.with(|c| {
                let items = c.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))?;
                let projects = c
                    .prepare("SELECT id, identifier, synced_at, reconciled_at, error FROM projects ORDER BY identifier")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((items, projects))
            })?;
        let synced = projects.iter().filter(|p| p.2.is_some()).count();
        // The oldest reconciliation: deletions before it are reflected.
        let reconciled = if projects.is_empty() || projects.iter().any(|p| p.3.is_none()) {
            None
        } else {
            projects.iter().filter_map(|p| p.3.clone()).min()
        };
        Ok(json!({
            "items": items,
            "projects": projects.len(),
            "projectsSynced": synced,
            "ready": synced > 0,
            "lastSyncAt": self.meta("lastSyncAt")?,
            "lastReconcileAt": reconciled,
            "me": self.me()?,
            "errors": projects.iter().filter_map(|p| Some(json!({
                "project": p.1.clone().unwrap_or_else(|| p.0.clone()), "error": p.4.clone()?,
            }))).collect::<Vec<_>>(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(id: &str, seq: i64, updated: &str) -> Value {
        json!({"id": id, "sequence_id": seq, "name": format!("Item {seq}"),
            "description_html": "<p>Hello <b>world</b></p>", "priority": "high",
            "updated_at": updated, "created_at": "2026-11-01T00:00:00Z",
            "state": {"id": "s", "name": "In Review", "group": "started"},
            "labels": [{"id": "l", "name": "Bug"}],
            "assignees": [{"id": "u2", "display_name": "nayang", "email": "n@example.com"}],
            "project": {"id": "p1", "identifier": "CLOUD", "name": "Cloud"},
            "parent": "parent-id",
            "created_by": {"id": "u1", "first_name": "Ada", "last_name": "L", "email": "ada@example.com"}})
    }

    #[test]
    fn items_round_trip_and_older_updates_lose() {
        let dir = tempfile::tempdir().unwrap();
        let index = Index::open(dir.path()).unwrap();
        index.bind("api|x|ws").unwrap();
        let item = Item::from_plane(&raw("a", 1, "2026-11-02T00:00:00Z")).unwrap();
        assert_eq!(item.identifier().as_deref(), Some("CLOUD-1"));
        assert_eq!(item.description, "Hello world");
        assert_eq!(item.parent_id.as_deref(), Some("parent-id"));
        assert_eq!(
            item.created_by.as_ref().unwrap().name.as_deref(),
            Some("Ada L")
        );
        index.upsert(&[item]).unwrap();
        let mut older = Item::from_plane(&raw("a", 1, "2026-11-01T00:00:00Z")).unwrap();
        older.name = "stale".into();
        assert_eq!(index.upsert(&[older]).unwrap(), 0);
        assert_eq!(
            index.by_identifier("cloud-1").unwrap().unwrap().name,
            "Item 1"
        );
        // Another workspace starts again.
        index.bind("api|x|other").unwrap();
        assert!(index.all().unwrap().is_empty());
    }

    #[test]
    fn retain_drops_deleted_items_and_their_modules() {
        let dir = tempfile::tempdir().unwrap();
        let index = Index::open(dir.path()).unwrap();
        let items: Vec<Item> = (1..=3)
            .map(|i| Item::from_plane(&raw(&format!("i{i}"), i, "2026-11-02T00:00:00Z")).unwrap())
            .collect();
        index.upsert(&items).unwrap();
        index
            .set_modules(
                "p1",
                &[("m".into(), "Launch".into(), vec!["i1".into(), "i2".into()])],
            )
            .unwrap();
        let keep: HashSet<String> = ["i1".to_string(), "i3".to_string()].into();
        assert_eq!(index.retain("p1", &keep).unwrap(), 1);
        let all = index.all().unwrap();
        assert_eq!(all.len(), 2);
        let i1 = all.iter().find(|i| i.id == "i1").unwrap();
        assert_eq!(i1.modules, vec!["Launch".to_string()]);
        index.retain_projects(&[]).unwrap();
        assert!(index.all().unwrap().is_empty());
    }

    #[test]
    fn bridge_events_update_known_items_only() {
        let dir = tempfile::tempdir().unwrap();
        let index = Index::open(dir.path()).unwrap();
        index
            .upsert(&[Item::from_plane(&raw("a", 1, "2026-11-02T00:00:00Z")).unwrap()])
            .unwrap();
        let event = |id: &str| {
            json!({"occurredAt": "2026-11-03T00:00:00Z", "workItem": {"id": id, "title": "Renamed",
                "state": {"name": "Done", "group": "completed"}, "labels": [{"name": "infra"}], "assignees": []}})
        };
        assert!(index.apply_event(&event("a")).unwrap());
        assert!(!index.apply_event(&event("unknown")).unwrap());
        let item = index.get("a").unwrap().unwrap();
        assert_eq!(item.name, "Renamed");
        assert_eq!(item.state_group.as_deref(), Some("completed"));
        assert_eq!(item.labels, vec!["infra".to_string()]);
        assert!(item.assignees.is_empty());
        assert_eq!(index.all().unwrap().len(), 1);
    }

    #[test]
    fn status_reports_freshness_and_me() {
        let dir = tempfile::tempdir().unwrap();
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.status().unwrap()["ready"], false);
        index
            .upsert(&[Item::from_plane(&raw("a", 1, "2026-11-02T00:00:00Z")).unwrap()])
            .unwrap();
        index.mark_synced("p1").unwrap();
        index.mark_polled().unwrap();
        assert!(index.status().unwrap()["lastReconcileAt"].is_null());
        index.mark_reconciled("p1", None).unwrap();
        index
            .set_me(&Person {
                id: Some("u1".into()),
                name: Some("ada".into()),
                email: None,
            })
            .unwrap();
        let status = index.status().unwrap();
        assert_eq!(status["items"], 1);
        assert_eq!(status["ready"], true);
        assert!(status["lastReconcileAt"].is_string());
        assert!(status["lastSyncAt"].is_string());
        assert_eq!(status["me"]["name"], "ada");
    }
}
