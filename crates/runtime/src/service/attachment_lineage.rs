//! A thread owns the files its prompts name (`[PHOTO ./.temp/threads/<thread>/…]`,
//! `[FILE …]`, see docs/prompt-attachments.md). A fork, side chat or harness
//! fork copies turns into a new thread: it gets its own copies of the files the
//! copied prompts name, and the copies are named instead (`copy_fork_attachments`).
//! Forks made before that still name their source's files; such a file is
//! served for the fork only when the source is in its recorded copy lineage
//! (`attachment_owners`), never from an unrelated thread.
use super::*;
use std::path::Component;

/// The prompt markers whose path is an attachment of the thread.
const ATTACHMENT_MARKERS: [&str; 2] = ["[PHOTO ", "[FILE "];

/// Every attachment path named by a marker in `text`, as written.
pub(crate) fn attachment_refs(text: &str) -> Vec<&str> {
    let mut refs = Vec::new();
    for marker in ATTACHMENT_MARKERS {
        for tail in text.split(marker).skip(1) {
            if let Some((path, _)) = tail.split_once(']') {
                let path = path.trim();
                if !path.is_empty() {
                    refs.push(path);
                }
            }
        }
    }
    refs
}

/// `text` with each marker whose path is a key of `renamed` naming the new path.
pub(crate) fn rewrite_attachment_refs(text: &str, renamed: &HashMap<String, String>) -> String {
    if renamed.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let next = ATTACHMENT_MARKERS
            .iter()
            .filter_map(|marker| rest.find(marker).map(|at| (at, *marker)))
            .min_by_key(|(at, _)| *at);
        let Some((at, marker)) = next else {
            out.push_str(rest);
            return out;
        };
        let body_start = at + marker.len();
        out.push_str(&rest[..body_start]);
        rest = &rest[body_start..];
        let Some(end) = rest.find(']') else {
            continue;
        };
        let path = &rest[..end];
        match renamed.get(path.trim()) {
            Some(new_path) => out.push_str(new_path),
            None => out.push_str(path),
        }
        rest = &rest[end..];
    }
}

/// `./.temp/threads/<owner>/<rest>` split into the owning thread and the path
/// inside its directory; only plain path components are accepted in `rest`.
fn split_attachment_path(path: &str) -> Option<(&str, PathBuf)> {
    let normalized = path
        .strip_prefix("./")
        .or_else(|| path.strip_prefix(".\\"))
        .unwrap_or(path);
    let normalized = normalized
        .strip_prefix(".temp/threads/")
        .or_else(|| normalized.strip_prefix(".temp\\threads\\"))?;
    let (owner, rest) = normalized.split_once(['/', '\\'])?;
    let rest = PathBuf::from(rest.replace('\\', "/"));
    let plain = rest.components().count() > 0
        && rest
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    (!owner.is_empty() && plain).then_some((owner, rest))
}

impl Supervisor {
    /// The threads whose attachments `id` may show: itself first, then the
    /// threads its turns were copied from (`thread_turns.history_copy_of`),
    /// transitively, when they are in the same workspace under the same profile.
    /// A deleted source is no longer in the lineage.
    pub(crate) fn attachment_owners(&self, id: &str) -> Result<Vec<String>> {
        self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "WITH RECURSIVE lineage(id) AS (
                   SELECT ?1
                   UNION
                   SELECT source.thread_id FROM lineage
                     JOIN all_turn_accounting copy ON copy.thread_id=lineage.id AND copy.history_copy_of IS NOT NULL
                     JOIN all_turn_accounting source ON source.id=copy.history_copy_of
                 )
                 SELECT lineage.id FROM lineage
                   JOIN threads t ON t.id=lineage.id
                   JOIN threads me ON me.id=?1
                  WHERE t.workspace_id=me.workspace_id AND t.profile_user_id IS me.profile_user_id
                  ORDER BY lineage.id<>?1 LIMIT 64",
            )?;
            let owners = stmt
                .query_map([id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(owners)
        })
    }

    /// Whether a user message of `id` names `rel` as a `[PHOTO]` or `[FILE]`.
    fn names_attachment(&self, id: &str, rel: &str) -> Result<bool> {
        let escaped = serde_json::to_string(rel.trim())?;
        let escaped = &escaped[1..escaped.len() - 1];
        if escaped.is_empty() || escaped.contains(']') {
            return Ok(false);
        }
        self.db.with(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_history_items
                   WHERE thread_id=?1 AND item_json LIKE '%\"kind\":\"userMessage\"%'
                     AND (instr(item_json, ?2)>0 OR instr(item_json, ?3)>0))",
                params![
                    id,
                    format!("[PHOTO {escaped}]"),
                    format!("[FILE {escaped}]")
                ],
                |row| row.get(0),
            )?)
        })
    }

    /// The directories a thread's `./.temp/threads/...` paths are relative to:
    /// where its harness runs, then the workspace root.
    fn attachment_roots(&self, thread: &ThreadDto) -> Result<Vec<PathBuf>> {
        let workspace = PathBuf::from(self.get_workspace(&thread.workspace_id)?.abs_path);
        let mut roots = Vec::new();
        if let Some(cwd) = self.session_cwd(thread) {
            roots.push(PathBuf::from(cwd));
        }
        if !roots.contains(&workspace) {
            roots.push(workspace);
        }
        Ok(roots)
    }

    /// Open an image a prompt of `id` names, with the checks of
    /// [`files::open_thread_image`], accepting its copy lineage's directories.
    /// Another thread's file is accepted only when a user message of `id`
    /// names exactly this path, so a reader of a fork cannot reach the rest of
    /// its source's directory.
    pub(crate) fn open_lineage_image(&self, id: &str, rel: &str) -> Result<files::ThreadImageFile> {
        let thread = self.get_thread(id)?;
        let roots = self.attachment_roots(&thread)?;
        let open = |owners: &[&str]| {
            let mut first_error = None;
            for root in &roots {
                match files::open_thread_image_of(root, owners, rel) {
                    Ok(image) => return Ok(image),
                    Err(error) => {
                        first_error.get_or_insert(error);
                    }
                }
            }
            Err(first_error.unwrap_or_else(|| anyhow!("image is not an attachment of this thread")))
        };
        // The thread's own files need no lineage lookup (every thumbnail asks).
        let own = open(&[id]);
        let foreign = split_attachment_path(rel).is_some_and(|(owner, _)| owner != id);
        if own.is_ok() || !foreign || !self.names_attachment(id, rel)? {
            return own;
        }
        let owners = self.attachment_owners(id)?;
        let owners: Vec<&str> = owners.iter().map(String::as_str).collect();
        open(&owners).or(own)
    }

    /// Give a new thread (`new_id`, in `source`'s workspace, running at the
    /// workspace root) its own copies of the attachments named by the user
    /// messages of `turns`, and return each old path with the path that names
    /// the copy. A file outside `source`'s lineage, behind a symbolic link, or
    /// missing is left as it was. Copies are hard links where possible.
    pub(crate) fn copy_fork_attachments(
        &self,
        source: &ThreadDetailDto,
        turns: &[ThreadTurnDto],
        new_id: &str,
    ) -> HashMap<String, String> {
        let mut renamed = HashMap::new();
        let paths: HashSet<String> = turns
            .iter()
            .flat_map(|turn| turn.items.iter())
            .filter(|item| item.kind == "userMessage")
            .flat_map(|item| {
                std::iter::once(item.text.as_str())
                    .chain(item.preview_text.as_deref())
                    .chain(item.detail_text.as_deref())
            })
            .flat_map(attachment_refs)
            .map(str::to_owned)
            .collect();
        if paths.is_empty() {
            return renamed;
        }
        let owners = match self.attachment_owners(&source.thread.id) {
            Ok(owners) => owners,
            Err(error) => {
                tracing::warn!(%error, thread = %source.thread.id, "could not read attachment lineage");
                return renamed;
            }
        };
        let owners: Vec<&str> = owners.iter().map(String::as_str).collect();
        let roots = self.attachment_roots(&source.thread).unwrap_or_default();
        let target = PromptAttachmentDir {
            root: PathBuf::from(&source.workspace.abs_path),
            dir: Path::new(&source.workspace.abs_path)
                .join(".temp")
                .join("threads")
                .join(new_id),
        };
        for path in paths {
            let Some((owner, rest)) = split_attachment_path(&path) else {
                continue;
            };
            if owner == new_id || !owners.contains(&owner) {
                continue;
            }
            let Some(file) = roots.iter().find_map(|root| {
                let resolved = files::assert_within(root, Path::new(&path)).ok()?;
                files::owned_attachment_root(root, &owners, &resolved).ok()?;
                resolved.is_file().then_some(resolved)
            }) else {
                continue;
            };
            let copied = (|| -> Result<()> {
                target.ensure()?;
                let dest = files::assert_within(&target.root, &target.dir.join(&rest))?;
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                if !dest.exists() && std::fs::hard_link(&file, &dest).is_err() {
                    std::fs::copy(&file, &dest)?;
                }
                Ok(())
            })();
            match copied {
                Ok(()) => {
                    let rest = rest.to_string_lossy().replace('\\', "/");
                    renamed.insert(path, format!("./.temp/threads/{new_id}/{rest}"));
                }
                Err(error) => {
                    tracing::warn!(%error, thread = new_id, "could not copy a forked attachment")
                }
            }
        }
        renamed
    }

    /// Remove the attachment copies of a fork that was not saved.
    pub(crate) fn discard_fork_attachments(&self, workspace_root: &str, new_id: &str) {
        let dir = Path::new(workspace_root)
            .join(".temp")
            .join("threads")
            .join(new_id);
        if dir.is_dir() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_only_marked_attachment_paths() {
        let renamed = HashMap::from([(
            "./.temp/threads/a/image-1.png".to_string(),
            "./.temp/threads/b/image-1.png".to_string(),
        )]);
        let text = "see [PHOTO ./.temp/threads/a/image-1.png] and [FILE ./.temp/threads/a/x.txt] ./.temp/threads/a/image-1.png [PHOTO";
        assert_eq!(
            rewrite_attachment_refs(text, &renamed),
            "see [PHOTO ./.temp/threads/b/image-1.png] and [FILE ./.temp/threads/a/x.txt] ./.temp/threads/a/image-1.png [PHOTO"
        );
        assert_eq!(
            attachment_refs(text),
            vec!["./.temp/threads/a/image-1.png", "./.temp/threads/a/x.txt"]
        );
    }

    #[test]
    fn splits_only_plain_attachment_paths() {
        assert_eq!(
            split_attachment_path("./.temp/threads/a/incoming/u/r.bin"),
            Some(("a", PathBuf::from("incoming/u/r.bin")))
        );
        for path in [
            "./.temp/threads/a/../b/x.png",
            "./.temp/threads/a/",
            "./other/a/x.png",
            "/.temp/threads/a/x.png",
        ] {
            assert_eq!(split_attachment_path(path), None, "{path}");
        }
    }
}
