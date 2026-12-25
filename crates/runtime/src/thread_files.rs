use crate::{config::home_dir, file_documents::root_revision, Supervisor};
use anyhow::{ensure, Result};
use pockymoe_protocol::{now_rfc3339, ThreadEventEnvelope, ThreadEventType};
use regex::Regex;
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::LazyLock,
};

static PATHS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|[\s`'"(=])((?:~/|/|[A-Za-z]:[\\/])[^\s`'"()<>|;&，。]+)"#).unwrap()
});
static CD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:^|[;&|\n])\s*(?:cd|pushd|git\s+-C)\s+(?:--\s+)?(?:"([^"]+)"|'([^']+)'|([^\s;&|]+))"#,
    )
    .unwrap()
});
static OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?:>>?\s*|(?:^|\s)(?:-o|--output)(?:=|\s+)|(?:^|[;&|\n])\s*(?:cp|mv)\s+(?:-\S+\s+)*(?:"[^"]+"|'[^']+'|[^\s;&|]+)\s+)(?:"([^"]+)"|'([^']+)'|([^\s;&|]+))"#).unwrap()
});
static FRAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[-_ .]|frame|page|step|render)\d{3,}$").unwrap());

fn absolute(value: &str, base: &Path) -> PathBuf {
    if let Some(rest) = value.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        base.join(value)
    }
}

fn noise(path: &Path) -> bool {
    path.components().any(|part| {
        let name = part.as_os_str().to_string_lossy();
        matches!(
            name.as_ref(),
            ".git"
                | ".cache"
                | ".venv"
                | ".next"
                | ".ssh"
                | ".aws"
                | ".local"
                | ".config"
                | "node_modules"
                | "__pycache__"
                | "target"
                | "venv"
                | "site-packages"
                | "vendor"
        )
    })
}

fn category(path: &Path) -> Option<u8> {
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "pdf" | "docx" | "pptx" | "xlsx" | "odt" | "odp" | "key" | "epub" | "zip" | "gz"
            | "7z" | "mp4" | "mov" | "webm" | "mp3" | "wav" => 3,
            "html" | "csv" | "md" | "txt" | "drawio" => 2,
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "avif" => 1,
            _ => return None,
        },
    )
}

#[derive(Default)]
struct Evidence {
    dirs: HashMap<PathBuf, (u8, usize, usize)>,
    files: HashMap<PathBuf, (u8, usize)>,
    buckets: HashMap<u8, usize>,
    order: usize,
}

impl Evidence {
    fn directory(&mut self, path: &Path, priority: u8) {
        if !path.is_absolute() || (priority < 6 && noise(path)) || path.parent().is_none() {
            return;
        }
        if self.dirs.len() >= 256 && priority < 5 && !self.dirs.contains_key(path) {
            return;
        }
        self.order += 1;
        let entry = self
            .dirs
            .entry(path.into())
            .or_insert((priority, 0, self.order));
        entry.0 = entry.0.max(priority);
        entry.1 += 1;
    }

    fn file(&mut self, path: PathBuf, priority: u8) {
        if !path.is_absolute() || noise(&path) {
            return;
        }
        let category = category(&path);
        let stem = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if category == Some(1) && priority < 5 && FRAME.is_match(stem) {
            return;
        }
        if let Some(parent) = path.parent() {
            if self.dirs.len() < 512 || self.dirs.contains_key(parent) {
                self.directory(parent, priority);
            }
        }
        let Some(category) = category else { return };
        if priority < 3
            || (priority < 5
                && (path.starts_with(std::env::temp_dir())
                    || matches!(
                        stem.to_ascii_uppercase().as_str(),
                        "README" | "LICENSE" | "CHANGELOG" | "AGENTS"
                    )))
        {
            return;
        }
        self.order += 1;
        let score = priority * 4 + category;
        if let Some(entry) = self.files.get_mut(&path) {
            if score > entry.0 {
                *entry = (score, self.order);
            }
        } else {
            let count = self.buckets.entry(score).or_default();
            if *count >= 64 {
                return;
            }
            *count += 1;
            self.files.insert(path, (score, self.order));
        }
    }

    fn item(&mut self, kind: &str, text: &str, locations: &[Value], base: &Path) {
        let base = locations
            .iter()
            .find(|entry| {
                matches!(
                    entry["source"].as_str(),
                    Some("command" | "terminal" | "cwdChanged")
                )
            })
            .and_then(|entry| entry["path"].as_str())
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .unwrap_or(base);
        for location in locations.iter().take(8) {
            let Some(path) = location["path"]
                .as_str()
                .map(Path::new)
                .filter(|path| path.is_absolute())
            else {
                continue;
            };
            match location["source"].as_str() {
                Some("file" | "filePath" | "write" | "edit") => {
                    self.file(path.into(), if kind == "fileChange" { 4 } else { 1 })
                }
                _ => self.directory(path, 4),
            }
        }
        if kind == "commandExecution" {
            let mut cwd = base.to_path_buf();
            let mut changes = CD.captures_iter(text).take(6).peekable();
            for output in OUTPUT.captures_iter(text).take(16) {
                while changes.peek().is_some_and(|change| {
                    change.get(0).unwrap().start() < output.get(0).unwrap().start()
                }) {
                    let change = changes.next().unwrap();
                    if let Some(path) = change.iter().skip(1).flatten().next() {
                        cwd = absolute(path.as_str(), &cwd);
                        self.directory(&cwd, 2);
                    }
                }
                if let Some(path) = output.iter().skip(1).flatten().next() {
                    self.file(absolute(path.as_str(), &cwd), 3);
                }
            }
            for matched in changes {
                if let Some(path) = matched.iter().skip(1).flatten().next() {
                    cwd = absolute(path.as_str(), &cwd);
                    self.directory(&cwd, 2);
                }
            }
            return;
        }
        if !matches!(kind, "agentMessage" | "fileChange" | "artifact") {
            return;
        }
        let reply = matches!(kind, "agentMessage" | "artifact");
        if reply || kind == "fileChange" {
            for value in text
                .split('`')
                .skip(1)
                .step_by(2)
                .chain((kind == "fileChange").then_some(text))
                .take(32)
            {
                if !value.contains(['\n', '\0'])
                    && value.len() < 1024
                    && (category(Path::new(value)).is_some() || kind == "fileChange")
                {
                    self.file(absolute(value, base), if reply { 5 } else { 4 });
                }
            }
        }
        for matched in PATHS.captures_iter(text).take(32) {
            let value = matched[1].trim_end_matches(['.', ',', ':', ']', '）']);
            if value.len() > 1024 {
                continue;
            }
            let path = absolute(value, base);
            if category(&path).is_some() || kind == "fileChange" {
                self.file(path, if reply { 5 } else { 4 });
            }
        }
    }

    fn artifacts(self_files: HashMap<PathBuf, (u8, usize)>) -> Vec<PathBuf> {
        let mut ranked: Vec<_> = self_files.into_iter().collect();
        ranked.sort_by_key(|(_, (score, order))| (std::cmp::Reverse(*score), *order));
        let mut result = Vec::new();
        let mut per_dir = HashMap::new();
        let mut images = 0;
        let mut checked = [0; 2];
        for (path, _) in ranked {
            let image = category(&path) == Some(1);
            let count = per_dir
                .entry((path.parent().map(Path::to_owned), image))
                .or_insert(0);
            if *count >= if image { 2 } else { 5 } || (image && images >= 4) {
                continue;
            }
            let probes = &mut checked[usize::from(image)];
            if *probes >= if image { 16 } else { 64 } {
                continue;
            }
            *probes += 1;
            if !path.is_file() {
                continue;
            }
            images += usize::from(image);
            *count += 1;
            result.push(path);
            if result.len() == 12 {
                break;
            }
        }
        result
    }
}

fn project(path: &Path, explicit: bool) -> Option<PathBuf> {
    let dir = path.canonicalize().ok()?;
    if explicit {
        return dir.is_dir().then_some(dir);
    }
    if !dir.is_dir() || noise(&dir) {
        return None;
    }
    let root = dir
        .ancestors()
        .take(7)
        .find(|ancestor| ancestor.join(".git").exists())
        .unwrap_or(&dir);
    if root == home_dir()
        || root.parent()?.parent().is_none()
        || root.starts_with(std::env::temp_dir()) && !root.join(".git").exists()
    {
        return None;
    }
    Some(root.into())
}

impl Supervisor {
    pub fn thread_file_read(
        &self,
        thread: &str,
        root: &str,
        action: &str,
        path: &str,
        actor: &str,
    ) -> Result<Value> {
        self.get_thread(thread)?;
        let root = Path::new(root);
        ensure!(root.is_absolute() && root.is_dir(), "invalidRoot");
        ensure!(!Path::new(path).is_absolute(), "relativePathRequired");
        Ok(match action {
            "tree" => {
                json!({"name":root.file_name().unwrap_or_default().to_string_lossy(),"kind":"directory","path":path,"childrenLoaded":true,"children":crate::files::list_tree(root,path)?})
            }
            "document" => {
                serde_json::to_value(crate::file_documents::read_document(root, path)?.0)?
            }
            "operation" => self.file_operation_at(
                actor,
                &format!("thread:{thread}:{}", root_revision(root)?),
                path,
                root,
            )?,
            _ => anyhow::bail!("invalidAction"),
        })
    }

    pub fn thread_file_save(
        &self,
        thread: &str,
        root: &str,
        actor: &str,
        input: crate::file_documents::SaveDocument,
    ) -> Result<Value> {
        let revision = input.workspace_revision.clone();
        self.file_save_at(actor,&format!("thread:{thread}:{revision}"),input,Path::new(root), || {
            let allowed: bool = self.db.with(|conn| Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM thread_file_locations WHERE thread_id=?1 AND path=?2 AND kind='edit' AND revision=?3)",params![thread,root,revision],|row| row.get(0))?))?;
            ensure!(allowed && root_revision(Path::new(root))? == revision, "externalFolderReadOnly");
            Ok(())
        })
    }

    pub fn set_thread_location(&self, thread: &str, path: &str, kind: &str) -> Result<Value> {
        self.update_location(thread, path, kind, "auto", false)
    }

    pub fn publish_file(&self, thread: &str, input: &Value) -> Result<Value> {
        let view = input["show"].as_str().unwrap_or("auto");
        ensure!(
            matches!(view, "auto" | "card" | "preview" | "canvas" | "source"),
            "invalidPresentation"
        );
        self.update_location(
            thread,
            input["path"].as_str().unwrap_or_default(),
            "publish",
            view,
            input["snapshot"] == true,
        )
    }

    fn update_location(
        &self,
        thread: &str,
        path: &str,
        kind: &str,
        view: &str,
        snapshot: bool,
    ) -> Result<Value> {
        let target = self.get_thread(thread)?;
        ensure!(
            Path::new(path).is_absolute() || path.starts_with("~/"),
            "absolutePathRequired"
        );
        let path = absolute(path, Path::new("")).canonicalize()?;
        ensure!(
            matches!(
                kind,
                "publish" | "suggest" | "pin" | "hide" | "edit" | "remove"
            ),
            "invalidLocation"
        );
        ensure!(
            if kind == "publish" {
                path.is_file()
            } else {
                path.is_dir()
            },
            "invalidLocation"
        );
        let revision = (kind == "edit").then(|| root_revision(&path)).transpose()?;
        let _gate = crate::file_documents::mutation_guard();
        let content = if snapshot {
            let workspace = self.get_workspace(&target.workspace_id)?;
            let root = Path::new(&workspace.abs_path).canonicalize()?;
            let relative = path
                .strip_prefix(root)?
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("invalidPath"))?;
            let doc = self.file_document(&workspace.id, relative)?;
            ensure!(
                !doc.truncated && doc.content.is_some(),
                "snapshotUnavailable"
            );
            doc.content
        } else {
            None
        };
        let path = path.to_string_lossy();
        let delivery =
            (kind == "publish").then(|| json!({"kind":"file","path":path,"presentation":view}));
        let mut result = json!({"path":path});
        self.db.with(|conn| {
            let conn = conn.unchecked_transaction()?;
            if kind == "remove" {
                conn.execute("DELETE FROM thread_file_locations WHERE thread_id=?1 AND path=?2", params![target.id,path])?;
            } else {
                if kind == "publish" {
                    conn.execute("DELETE FROM thread_file_locations WHERE thread_id=?1 AND path=?2 AND kind='publish'",params![thread,path])?;
                }
                conn.execute("INSERT INTO thread_file_locations(thread_id,path,kind,revision) VALUES(?1,?2,?3,?4)
                  ON CONFLICT(thread_id,path) DO UPDATE SET kind=excluded.kind,revision=excluded.revision
                  WHERE excluded.kind NOT IN ('suggest','publish') OR thread_file_locations.kind IN ('suggest','publish')", params![target.id,path,kind,revision])?;
                conn.execute("DELETE FROM thread_file_locations WHERE rowid IN (SELECT rowid FROM thread_file_locations WHERE thread_id=?1 AND kind=?2 AND kind IN ('publish','suggest') ORDER BY rowid DESC LIMIT -1 OFFSET 32)", params![target.id,kind])?;
            }
            if let Some(data) = delivery {
                result["delivery"] = record_delivery(&conn, thread, data, content)?;
            }
            conn.commit()?;
            Ok(())
        })?;
        if kind == "publish" {
            self.notify_delivery(thread, &result["delivery"]);
        }
        Ok(result)
    }

    pub fn deliver_site(
        &self,
        thread: &str,
        mapping: &str,
        path: &str,
        port: u16,
    ) -> Result<Value> {
        self.deliver_link(
            thread,
            json!({"kind":"site","mappingId":mapping,"port":port,"path":path,"presentation":"web"}),
        )
    }

    pub fn dock_link(&self, thread: &str, panel: &str, target: &str) -> Result<Value> {
        ensure!(
            !target.is_empty() && target.len() <= 4096 && !target.chars().any(char::is_control),
            "invalidTarget"
        );
        let title = match panel {
            "git" => {
                ensure!(
                    !target.contains('\\')
                        && !target.starts_with('/')
                        && !target
                            .split('/')
                            .any(|part| matches!(part, "" | "." | "..")),
                    "repositoryRelativePathRequired"
                );
                target.to_owned()
            }
            "schedules" => self.automation_show(thread, target)?["definition"]["name"]
                .as_str()
                .unwrap_or(target)
                .to_owned(),
            _ => anyhow::bail!("invalidPanel"),
        };
        self.deliver_link(
            thread,
            json!({"kind":"dock","presentation":panel,"path":target,"title":title}),
        )
    }

    fn deliver_link(&self, thread: &str, metadata: Value) -> Result<Value> {
        let delivery = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let data = record_delivery(&tx, thread, metadata, None)?;
            tx.commit()?;
            Ok(data)
        })?;
        self.notify_delivery(thread, &delivery);
        Ok(delivery)
    }

    fn notify_delivery(&self, thread: &str, data: &Value) {
        self.bus.emit(ThreadEventEnvelope {
            event_type: ThreadEventType::ThreadUpdated,
            thread_id: thread.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"artifact_published","deliveryId":data["id"]}),
        });
    }

    pub fn thread_deliveries(&self, thread: &str) -> Result<Value> {
        self.get_thread(thread)?;
        self.db.with(|conn| {
            let mut query = conn.prepare("SELECT seq,metadata FROM thread_deliveries WHERE thread_id=?1 ORDER BY seq DESC LIMIT 32")?;
            let mut rows = query.query([thread])?;
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                let mut data: Value = serde_json::from_str(&row.get::<_,String>(1)?)?;
                data["revision"] = json!(row.get::<_,i64>(0)?);
                items.push(data);
            }
            Ok(json!({"deliveries":items}))
        })
    }

    pub fn delivery_snapshot(&self, thread: &str, id: &str) -> Result<Value> {
        self.get_thread(thread)?;
        self.db.with(|conn| {
            let text: String = conn.query_row("SELECT snapshot FROM thread_deliveries WHERE thread_id=?1 AND id=?2 AND snapshot IS NOT NULL",params![thread,id],|row|row.get(0))?;
            Ok(json!({"content": text}))
        })
    }

    pub fn thread_files(&self, thread: &str) -> Result<Value> {
        let target = self.get_thread(thread)?;
        let workspace = PathBuf::from(self.get_workspace(&target.workspace_id)?.abs_path);
        let base = target
            .worktree_path
            .as_deref()
            .map(Path::new)
            .unwrap_or(&workspace);
        let mut evidence = Evidence::default();
        let mut hidden = HashSet::new();
        let mut pins = Vec::new();
        let mut history = Vec::new();
        self.db.with(|conn| {
            let mut query = conn.prepare("SELECT path,kind,revision FROM thread_file_locations WHERE thread_id=?1 ORDER BY rowid DESC")?;
            let mut rows = query.query([thread])?;
            while let Some(row) = rows.next()? {
                let path = PathBuf::from(row.get::<_,String>(0)?);
                match row.get::<_,String>(1)?.as_str() {
                    "hide" => { hidden.insert(path); },
                    "publish" => { evidence.files.insert(path.clone(), (30, evidence.files.len())); if let Some(parent) = path.parent() { evidence.directory(parent, 6); } },
                    "suggest" => evidence.directory(&path, 6),
                    _ => pins.push((path, row.get::<_,Option<String>>(2)?)),
                }
            }
            let mut copies = conn.prepare("SELECT w.root,t.source FROM thread_working_copies t JOIN working_copies w ON w.id=t.copy_id WHERE t.thread_id=?1 ORDER BY t.rowid DESC LIMIT 32")?;
            let mut rows = copies.query([thread])?;
            while let Some(row) = rows.next()? {
                evidence.directory(Path::new(&row.get::<_,String>(0)?), if row.get::<_,String>(1)? == "observed" { 2 } else { 5 });
            }
            let mut turns = conn.prepare("SELECT id FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal DESC LIMIT 64")?;
            let mut items = conn.prepare("SELECT json_extract(item_json,'$.kind'),substr(json_extract(item_json,'$.text'),1,8192),
                substr(json_extract(item_json,'$.workingLocations'),1,8192), json_extract(item_json,'$.artifact.path')
                FROM thread_history_items WHERE rowid IN (
                    SELECT rowid FROM thread_history_items WHERE thread_id=?1 AND turn_id=?2 ORDER BY rowid DESC LIMIT 48
                ) AND length(CAST(item_json AS BLOB)) <= 131072 ORDER BY rowid DESC")?;
            let mut bytes = 0;
            for turn in turns.query_map([thread], |row| row.get::<_,String>(0))? {
                if bytes >= 2*1024*1024 { break; }
                let mut rows = items.query(params![thread,turn?])?;
                while let Some(row) = rows.next()? {
                    let kind: String = row.get(0)?;
                    let locations: Option<String> = row.get(2)?;
                    if let Some(path) = row.get::<_,Option<String>>(3)? {
                        if path.len() < 1024 { evidence.file(absolute(&path,base),5); }
                    }
                    if locations.is_some() || matches!(kind.as_str(), "agentMessage" | "fileChange" | "commandExecution" | "artifact") {
                        let text = row.get::<_,Option<String>>(1)?.unwrap_or_default();
                        bytes += text.len()+locations.as_ref().map_or(0,String::len);
                        history.push((kind,text,locations));
                        if bytes >= 2*1024*1024 { break; }
                    }
                }
            }
            Ok(())
        })?;
        for (kind, text, locations) in history {
            let locations: Vec<Value> = locations
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            evidence.item(&kind, &text, &locations, base);
        }
        let mut roots = vec![json!({"path":workspace,"source":"workspace"})];
        let mut seen = HashSet::from([workspace.canonicalize().unwrap_or(workspace.clone())]);
        if base != workspace {
            pins.push((base.into(), None));
        }
        for (path, revision) in pins {
            if path.is_dir() && !hidden.contains(&path) && seen.insert(path.clone()) {
                let editable = revision.is_some() && root_revision(&path).ok() == revision;
                roots.push(json!({"path":path,"source":if path == base { "worktree" } else { "pin" },"editable":editable}));
            }
        }
        let mut dirs: Vec<_> = evidence.dirs.into_iter().collect();
        dirs.sort_by_key(|(_, (priority, count, order))| {
            (
                std::cmp::Reverse(*priority),
                std::cmp::Reverse((*count).min(4)),
                *order,
            )
        });
        let mut added = 0;
        for (dir, (priority, count, _)) in dirs.into_iter().take(64) {
            if dir.starts_with(&workspace) || (priority == 1 && count < 2) {
                continue;
            }
            let Some(path) = project(&dir, priority == 6) else {
                continue;
            };
            if path.starts_with(&workspace)
                || workspace.starts_with(&path)
                || hidden.iter().any(|root| path.starts_with(root))
                || !seen.insert(path.clone())
            {
                continue;
            }
            roots.push(
                json!({"path":path,"source":if priority == 2 { "candidate" } else { "observed" }}),
            );
            added += 1;
            if added == 8 {
                break;
            }
        }
        evidence
            .files
            .retain(|path, _| !hidden.iter().any(|root| path.starts_with(root)));
        let artifacts = Evidence::artifacts(evidence.files);
        Ok(json!({"roots":roots,"artifacts":artifacts}))
    }
}

fn record_delivery(
    conn: &rusqlite::Connection,
    thread: &str,
    mut data: Value,
    snapshot: Option<String>,
) -> Result<Value> {
    use rusqlite::OptionalExtension;
    let turn: Option<String> = conn.query_row("SELECT id FROM thread_turns WHERE thread_id=?1 AND status='inProgress' ORDER BY ordinal DESC LIMIT 1",[thread],|row|row.get(0)).optional()?;
    let id = uuid::Uuid::new_v4().to_string();
    data["id"] = json!(id);
    data["turnId"] = json!(turn);
    data["createdAt"] = json!(now_rfc3339());
    data["snapshot"] = json!(snapshot.is_some());
    conn.execute("INSERT INTO thread_deliveries(id,thread_id,turn_id,metadata,snapshot) VALUES(?1,?2,?3,?4,?5)",params![id,thread,turn,data.to_string(),snapshot])?;
    data["revision"] = json!(conn.last_insert_rowid());
    conn.execute("DELETE FROM thread_deliveries WHERE seq IN (SELECT seq FROM thread_deliveries WHERE thread_id=?1 ORDER BY seq DESC LIMIT -1 OFFSET 32)",[thread])?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_flood_does_not_displace_the_report_or_expand_the_probe_budget() {
        let temp = tempfile::tempdir().unwrap();
        let mut evidence = Evidence::default();
        for index in 0..10_000 {
            let image = temp.path().join(format!("set-{index}/image.png"));
            if index < 6 {
                std::fs::create_dir_all(image.parent().unwrap()).unwrap();
                std::fs::write(&image, []).unwrap();
            }
            evidence.file(image, 5);
        }
        let report = temp.path().join("final report.pdf");
        std::fs::write(&report, []).unwrap();
        evidence.item("agentMessage", "`final report.pdf`", &[], temp.path());
        evidence.file(report.clone(), 5);
        assert_eq!(evidence.files.len(), 65);
        let picks = Evidence::artifacts(evidence.files);
        assert_eq!(picks[0], report);
        assert_eq!(picks.len(), 5);
    }

    #[test]
    fn a_stale_image_batch_cannot_starve_real_documents() {
        let temp = tempfile::tempdir().unwrap();
        let mut evidence = Evidence::default();
        for index in 0..200 {
            evidence.file(temp.path().join(format!("missing-{index}.png")), 5);
        }
        let report = temp.path().join("final.pdf");
        std::fs::write(&report, []).unwrap();
        evidence.files.insert(report.clone(), (15, 999));
        assert_eq!(Evidence::artifacts(evidence.files), vec![report]);
    }

    #[test]
    fn only_output_positions_are_candidates_and_shell_hints_are_not_cwd_facts() {
        let base = home_dir().join("work");
        let mut evidence = Evidence::default();
        evidence.item("commandExecution", "cd 'paper copy' && cp source.pdf final.pdf && cat readme.txt > notes.txt && convert a.png -o frame_00001.png", &[], &base);
        let folder = base.join("paper copy");
        assert_eq!(evidence.files.len(), 2);
        assert!(evidence.files.contains_key(&folder.join("final.pdf")));
        assert!(evidence.files.contains_key(&folder.join("notes.txt")));
        evidence.item(
            "commandExecution",
            "git -C repo status",
            &[json!({"path":base,"source":"command"})],
            &folder,
        );
        assert_eq!(evidence.dirs[&base.join("repo")].0, 2);
        assert_eq!(evidence.dirs[&base].0, 4);
    }
}
