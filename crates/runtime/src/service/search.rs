use anyhow::{ensure, Result};
use rusqlite::params;
use serde_json::{json, Value};

use super::Supervisor;

// A pending reply has an empty FTS document, so these candidates are
// disjoint. Join before filtering, ordering and paging, in one SQLite snapshot.
// Short queries have no trigrams and scan the conversational projection.
fn search_documents(needle: &str) -> (&'static str, Option<String>) {
    if needle.chars().count() < 3 {
        ("search_documents d", None)
    } else {
        // CROSS JOIN makes SQLite look up candidate ids, even for thread
        // search where it might otherwise read every document in the thread.
        let documents = "(
             SELECT rowid AS id FROM search_documents_fts WHERE search_documents_fts MATCH ?3
             UNION ALL
             SELECT id FROM search_documents WHERE folded='' AND text<>''
         ) candidates CROSS JOIN search_documents d ON candidates.id=d.id";
        (
            documents,
            Some(format!("\"{}\"", needle.replace('"', "\"\""))),
        )
    }
}

// Verify literal containment even for trigram hits. Only streaming replies
// need Unicode folding at read time.
const CONTAINS: &str =
    "instr(CASE WHEN d.folded='' THEN search_fold(d.text) ELSE d.folded END, ?2)>0";

/// Return only conversational excerpts. Searching must not hydrate tool output,
/// pricing or harness sessions, or transfer entire history to the browser.
impl Supervisor {
    /// Searches only this device's durable journal. Workspace/thread scope is
    /// part of the SQL predicate, never a browser-side result filter.
    pub fn search_conversations(
        &self,
        query: &str,
        workspace_id: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Value> {
        let query = query.trim();
        ensure!(
            !query.is_empty() && query.chars().count() <= 200,
            "bad_request: query must contain 1 to 200 characters"
        );
        ensure!(
            (1..=100).contains(&limit) && offset <= 10_000,
            "bad_request: limit must be 1 to 100 and offset at most 10000"
        );
        if let Some(id) = workspace_id {
            self.get_workspace(id)?;
        }
        let needle = query.to_lowercase();
        let (documents, fts_query) = search_documents(&needle);
        let visible = if self.thread_host.get().is_some() {
            Some(serde_json::to_string(
                &self
                    .list_threads(None, true)?
                    .iter()
                    .map(|t| &t.id)
                    .collect::<Vec<_>>(),
            )?)
        } else {
            None
        };
        self.db.with(|conn| {
            let sql = format!(
                "SELECT d.thread_id, t.title, t.workspace_id, w.label, w.abs_path,
                        d.turn_id, d.item_id, d.kind, d.text, d.created_at,
                        (SELECT provider FROM thread_turns WHERE id=d.turn_id),
                        (SELECT agent_id FROM thread_turns WHERE id=d.turn_id)
                 FROM {documents}
                 JOIN threads t ON t.id=d.thread_id
                 JOIN workspaces w ON w.id=t.workspace_id
                 WHERE (?1 IS NULL OR t.workspace_id=?1)
                   AND (?6 IS NULL OR t.id IN (SELECT value FROM json_each(?6)))
                   AND {CONTAINS}
                   AND (d.kind='title' OR EXISTS (
                     SELECT 1 FROM thread_turns r WHERE r.id=d.turn_id AND r.thread_id=d.thread_id))
                   AND (t.source!='local_codex_import' OR d.kind='title' OR NOT EXISTS (
                     SELECT 1 FROM search_documents earlier
                     WHERE earlier.thread_id=d.thread_id AND earlier.turn_id=d.turn_id
                       AND earlier.kind=d.kind AND earlier.text=d.text
                       AND (earlier.phase='commentary')=(d.phase='commentary')
                       AND (earlier.created_at<d.created_at OR
                         (earlier.created_at=d.created_at AND earlier.id<d.id))))
                 ORDER BY d.created_at DESC, d.id DESC LIMIT ?4 OFFSET ?5"
            );
            let mut stmt = conn.prepare_cached(&sql)?;
            let mut rows = stmt.query(params![workspace_id, needle, fts_query, limit + 1, offset, visible])?;
            let mut matches = Vec::new();
            while let Some(row) = rows.next()? {
                let kind: String = row.get(7)?;
                let text: String = row.get(8)?;
                let Some(excerpt) = search_excerpt(&text, &needle) else { continue };
                matches.push(json!({
                    "provider": row.get::<_,Option<String>>(10)?,
                    "agentId": row.get::<_,Option<String>>(11)?,
                    "threadId": row.get::<_, String>(0)?,
                    "threadTitle": row.get::<_, String>(1)?,
                    "workspaceId": row.get::<_, String>(2)?,
                    "workspaceLabel": row.get::<_, String>(3)?,
                    "workspacePath": row.get::<_, String>(4)?,
                    "turnId": row.get::<_, Option<String>>(5)?,
                    "itemId": row.get::<_, Option<String>>(6)?,
                    "kind": if kind == "title" { "title" } else { "message" },
                    "role": match kind.as_str() { "userMessage" => "You", "agentMessage" => "Assistant", _ => "Title" },
                    "text": excerpt,
                    "createdAt": row.get::<_, String>(9)?,
                }));
            }
            let has_more = matches.len() > limit;
            matches.truncate(limit);
            Ok(json!({"matches": matches, "hasMore": has_more,
                "nextOffset": if has_more { Some(offset + limit) } else { None },
                "scope": "device"}))
        })
    }

    /// Same projection and literal matching as [`Self::search_conversations`],
    /// scoped to one thread without decoding journal JSON.
    pub fn search_thread_messages(&self, id: &str, query: &str, limit: usize) -> Result<Value> {
        let imported = self.get_thread(id)?.source == "local_codex_import";
        let query = query.trim();
        ensure!(
            !query.is_empty() && query.chars().count() <= 200,
            "bad_request: query must contain 1 to 200 characters"
        );
        ensure!(
            (1..=100).contains(&limit),
            "bad_request: limit must be between 1 and 100"
        );
        let needle = query.to_lowercase();
        let (documents, fts_query) = search_documents(&needle);
        self.db.with(|conn| {
            // Keep transcript order, including items with equal timestamps.
            let sql = format!(
                "SELECT d.turn_id, d.item_id, d.kind, d.text, i.created_at, d.phase
                 FROM {documents}
                 JOIN thread_turns t ON t.id=d.turn_id AND t.thread_id=d.thread_id
                 JOIN thread_history_items i
                   ON i.thread_id=d.thread_id AND i.turn_id=d.turn_id AND i.item_id=d.item_id
                 WHERE d.thread_id=?1 AND d.kind IN ('userMessage', 'agentMessage')
                   AND {CONTAINS}
                 ORDER BY t.ordinal DESC, i.created_at ASC, i.rowid ASC"
            );
            let mut statement = conn.prepare_cached(&sql)?;
            let mut rows = match fts_query {
                Some(fts) => statement.query(params![id, needle, fts])?,
                None => statement.query(params![id, needle])?,
            };
            let mut matches = Vec::new();
            let mut has_more = false;
            let mut current_turn = String::new();
            let mut seen = std::collections::HashSet::new();
            while let Some(row) = rows.next()? {
                let turn_id: String = row.get(0)?;
                let kind: String = row.get(2)?;
                // The projection already holds the imported request text
                // without injected context.
                let text: String = row.get(3)?;
                if imported {
                    // Duplicates share their text, so the earliest copy is
                    // always among the matches and wins.
                    if current_turn != turn_id {
                        current_turn.clone_from(&turn_id);
                        seen.clear();
                    }
                    let commentary =
                        kind == "agentMessage" && row.get::<_, String>(5)? == "commentary";
                    if !seen.insert((kind.clone(), text.trim().to_string(), commentary)) {
                        continue;
                    }
                }
                let Some(excerpt) = search_excerpt(&text, &needle) else {
                    continue;
                };
                if matches.len() == limit {
                    has_more = true;
                    break;
                }
                matches.push(json!({
                    "turnId": turn_id,
                    "itemId": row.get::<_, String>(1)?,
                    "role": if kind == "userMessage" { "You" } else { "Assistant" },
                    "text": excerpt,
                    "createdAt": row.get::<_, String>(4)?,
                }));
            }
            Ok(json!({ "matches": matches, "hasMore": has_more }))
        })
    }
}

fn search_excerpt(text: &str, needle: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let start = lower.find(needle)?;
    let end = start + needle.len();
    // Lowercasing can expand a Unicode character. Map the folded match back to
    // original characters before slicing, retaining emoji and non-ASCII case.
    // Stop at the end of the match. Avoid allocating a character array
    // for every entire reply when only a small excerpt is returned.
    let (first, last) = if text.is_ascii() {
        (start, end)
    } else {
        let mut folded = 0;
        let mut first = None;
        let mut last = 0;
        for (offset, ch) in text.char_indices() {
            folded += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
            if folded > start && first.is_none() {
                first = Some(offset);
            }
            if folded >= end {
                last = offset + ch.len_utf8();
                break;
            }
        }
        (first?, last)
    };
    let begin = text[..first]
        .char_indices()
        .rev()
        .nth(99)
        .map_or(0, |(i, _)| i);
    let finish = text[last..]
        .char_indices()
        .nth(240)
        .map_or(text.len(), |(i, _)| last + i);
    Some(format!(
        "{}{}{}",
        if begin > 0 { "…" } else { "" },
        &text[begin..finish],
        if finish < text.len() { "…" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::search_excerpt;

    #[test]
    fn clipping_counts_original_characters_around_case_expansions() {
        for (before, term, after, needle) in [
            ("B", "Term", "c", "term"),
            ("界", "İ", "😀", "i\u{307}"),
            ("İ", "中", "Σ", "中"),
            ("界", "İ", "🦀", "\u{307}"),
        ] {
            let text = format!("{}{term}{}", before.repeat(101), after.repeat(241));
            let expected = format!("…{}{term}{}…", before.repeat(100), after.repeat(240));
            assert_eq!(search_excerpt(&text, needle).unwrap(), expected);
            let exact = format!("{}{term}{}", before.repeat(100), after.repeat(240));
            assert_eq!(search_excerpt(&exact, needle).unwrap(), exact);
        }
    }

    #[test]
    fn excerpts_keep_literal_unicode_matches_bounded() {
        let text = format!(
            "{}🙂 İSTANBUL 中文 100% _ {}",
            "before ".repeat(300),
            "after ".repeat(300)
        );
        let excerpt = search_excerpt(&text, "i\u{307}stanbul 中文 100% _").unwrap();
        assert!(excerpt.contains("🙂 İSTANBUL 中文 100% _"));
        assert!(excerpt.starts_with('…') && excerpt.ends_with('…'));
        assert!(excerpt.chars().count() < 400);
        assert_eq!(search_excerpt("ÄÖ 中文", "äö 中文"), Some("ÄÖ 中文".into()));
        assert!(search_excerpt("different", "missing").is_none());
    }
}
