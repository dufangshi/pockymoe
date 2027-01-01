//! Removing a workspace (docs/workspaces.md, "Removing a workspace"). Its
//! threads are deleted like single ones; files on disk stay. An agent thread
//! working in another workspace for a conversation here is not part of this
//! workspace: it is kept, and re-rooted so it still belongs to a conversation
//! a person can find.
use super::*;
use crate::actor::ReleaseReason;
use pockymoe_protocol::{ThreadEventEnvelope, ThreadEventType};

struct Node {
    parent: Option<String>,
    root: Option<String>,
}

/// New lineage of one kept thread: nearest kept ancestor, root and depth.
#[derive(Debug, PartialEq)]
struct Lineage {
    id: String,
    parent: Option<String>,
    root: Option<String>,
    depth: i64,
}

/// Lineages of the kept threads whose ancestors are about to be deleted.
fn kept_lineages(nodes: &HashMap<String, Node>, removed: &HashSet<String>) -> Vec<Lineage> {
    let families: HashSet<&str> = removed
        .iter()
        .filter_map(|id| Some(nodes.get(id)?.root.as_deref().unwrap_or(id)))
        .collect();
    let kept = |id: &str| nodes.contains_key(id) && !removed.contains(id);
    // The nearest ancestor that stays. One deleted earlier still leaves the root.
    let parent_of = |id: &str| -> Option<String> {
        let node = nodes.get(id)?;
        let mut parent = node.parent.as_deref();
        // Lineages are a few levels deep; the bound only guards bad data.
        for _ in 0..16 {
            let current = parent?;
            if kept(current) {
                return Some(current.to_owned());
            }
            let Some(next) = nodes.get(current) else {
                break;
            };
            parent = next.parent.as_deref();
        }
        node.root
            .as_deref()
            .filter(|root| *root != id && kept(root))
            .map(str::to_owned)
    };
    nodes
        .iter()
        .filter(|(id, node)| {
            kept(id)
                && node.parent.as_ref().is_some_and(|parent| {
                    removed.contains(parent)
                        || node
                            .root
                            .as_deref()
                            .is_some_and(|root| families.contains(root))
                })
        })
        .map(|(id, _)| {
            let parent = parent_of(id);
            let (mut root, mut depth) = (parent.clone(), i64::from(parent.is_some()));
            while let Some(above) = root.as_deref().and_then(parent_of) {
                if depth >= 16 {
                    break;
                }
                root = Some(above);
                depth += 1;
            }
            Lineage {
                id: id.clone(),
                parent,
                root,
                depth,
            }
        })
        .collect()
}

/// Re-roots the kept threads in the caller's transaction, before the rows of
/// `removed` go. Returns the ids it changed.
pub(super) fn keep_lineages(conn: &Connection, removed: &HashSet<String>) -> Result<Vec<String>> {
    let nodes = conn
        .prepare("SELECT id,parent_thread_id,root_thread_id FROM threads")?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Node {
                    parent: row.get(1)?,
                    root: row.get(2)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let lineages = kept_lineages(&nodes, removed);
    for lineage in &lineages {
        conn.execute(
            "UPDATE threads SET parent_thread_id=?2,root_thread_id=?3,lineage_depth=?4 WHERE id=?1",
            params![lineage.id, lineage.parent, lineage.root, lineage.depth],
        )?;
        // The task board is kept per root: a new root takes a copy, so its
        // threads can still read and finish their tasks.
        let old_root = nodes[&lineage.id].root.as_deref();
        if let (None, Some(old_root)) = (&lineage.parent, old_root) {
            conn.execute(
                "INSERT OR IGNORE INTO agent_tasks(root_thread_id,number,title,detail,status,owner_thread_id,created_by,result,created_at,updated_at)
                 SELECT ?1,number,title,detail,status,owner_thread_id,created_by,result,created_at,updated_at
                 FROM agent_tasks WHERE root_thread_id=?2",
                params![lineage.id, old_root],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO agent_task_deps(root_thread_id,number,depends_on)
                 SELECT ?1,number,depends_on FROM agent_task_deps WHERE root_thread_id=?2",
                params![lineage.id, old_root],
            )?;
        }
    }
    Ok(lineages.into_iter().map(|lineage| lineage.id).collect())
}

impl Supervisor {
    /// Removes a workspace and its threads, ending their harnesses. Answers
    /// once they are gone from every list; history follows in the background.
    pub async fn delete_workspace_releasing(&self, id: &str) -> Result<()> {
        if let Some(host) = self.thread_host.get() {
            let mut threads = self.list_threads(Some(id), true)?;
            threads.sort_by_key(|t| std::cmp::Reverse(t.lineage_depth));
            for thread in threads {
                host.before_delete(&thread)?;
            }
        }
        let threads = self.list_threads_unfiltered(Some(id), true)?;
        futures_util::future::join_all(
            threads
                .iter()
                .map(|thread| self.release_for_removal(thread, ReleaseReason::Deleted)),
        )
        .await;
        let released: HashSet<&str> = threads.iter().map(|t| t.id.as_str()).collect();
        let (removed, kept) = super::thread_delete::off_worker(|| {
            self.db.with(|conn| {
                let tx = conn.unchecked_transaction()?;
                // Read again: a thread may have been created meanwhile.
                let removed = tx
                    .prepare("SELECT id FROM threads WHERE workspace_id=?1")?
                    .query_map([id], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<HashSet<_>>>()?;
                // Never delete a late arrival whose harness was not in the
                // release pass. Its owner may already have started work.
                anyhow::ensure!(
                    removed.iter().all(|thread| released.contains(thread.as_str())),
                    "conflict: a thread was added while removing the workspace; review its threads and try again"
                );
                let kept = keep_lineages(&tx, &removed)?;
                for thread in &removed {
                    super::thread_delete::queue_thread_deletion(&tx, thread)?;
                }
                tx.execute("DELETE FROM workspaces WHERE id=?1", [id])?;
                tx.commit()?;
                Ok((removed, kept))
            })
        })?;
        for thread in &removed {
            self.context_steps.remove(thread);
            self.quick_asks.cancel_thread(thread);
            self.revoke_cli_thread_token(thread);
            self.continue_thread_deletion(thread);
        }
        for thread in &threads {
            self.discard_side_chat_store(thread).await;
        }
        self.notify_lineage_changes(kept);
        Ok(())
    }

    pub(super) fn notify_lineage_changes(&self, kept: Vec<String>) {
        for thread_id in kept {
            self.bus.emit(ThreadEventEnvelope {
                event_type: ThreadEventType::ThreadUpdated,
                thread_id,
                timestamp: now_rfc3339(),
                payload: json!({"reason":"lineage_changed"}),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nodes(rows: &[(&str, Option<&str>, Option<&str>)]) -> HashMap<String, Node> {
        rows.iter()
            .map(|(id, parent, root)| {
                let node = Node {
                    parent: parent.map(Into::into),
                    root: root.map(Into::into),
                };
                (id.to_string(), node)
            })
            .collect()
    }

    fn lineages(
        nodes: &HashMap<String, Node>,
        removed: &[&str],
    ) -> Vec<(String, Option<String>, Option<String>, i64)> {
        let removed = removed.iter().map(|id| id.to_string()).collect();
        let mut rows: Vec<_> = kept_lineages(nodes, &removed)
            .into_iter()
            .map(|l| (l.id, l.parent, l.root, l.depth))
            .collect();
        rows.sort();
        rows
    }

    #[test]
    fn kept_threads_follow_their_nearest_kept_ancestor() {
        let some = |id: &str| Some(id.to_string());
        let tree = nodes(&[
            ("root", None, None),
            ("a", Some("root"), Some("root")),
            ("b", Some("a"), Some("root")),
            ("other", None, None),
            ("c", Some("other"), Some("other")),
        ]);
        // The root goes: the first kept thread starts a conversation of its own.
        assert_eq!(
            lineages(&tree, &["root"]),
            vec![
                ("a".into(), None, None, 0),
                ("b".into(), some("a"), some("a"), 1)
            ]
        );
        // A middle thread goes: its child moves up, under the same root.
        assert_eq!(
            lineages(&tree, &["a"]),
            vec![("b".into(), some("root"), some("root"), 1)]
        );
        // An unrelated conversation is not touched.
        assert!(lineages(&tree, &["c"]).is_empty());
    }
}
