use super::*;
use sha2::{Digest, Sha256};

#[cfg(test)]
mod tests;

pub(super) fn matches(thread: &ThreadDto, agent: &str, raw: &str) -> bool {
    thread
        .agent_id
        .as_deref()
        .unwrap_or_else(|| crate::import_id::default_agent_for_provider(thread.provider))
        == agent
        && thread
            .provider_session_id
            .as_deref()
            .is_some_and(|stored| session_ids_match(stored, &scoped_session_id(agent, raw)))
}

pub(super) fn digest(session: &ImportSessionMeta) -> Result<String> {
    let mut hash = Sha256::new();
    for turn in &session.turns {
        serde_json::to_writer(&mut hash, turn)?;
    }
    Ok(format!(
        "{}:{}",
        session.history_branch.as_deref().unwrap_or_default(),
        hex::encode(hash.finalize())
    ))
}

pub(super) fn prepare(
    conn: &Connection,
    thread: &str,
    session: &ImportSessionMeta,
) -> Result<Option<HashSet<usize>>> {
    let key = format!("import:snapshot:{thread}");
    let previous: Option<String> = conn
        .query_row("SELECT value FROM kv WHERE key=?1", [key], |row| row.get(0))
        .optional()?;
    if previous.as_deref() == Some(&digest(session)?) {
        return Ok(None);
    }
    let changed_branch = session.history_branch.as_deref().is_some_and(|branch| {
        previous
            .as_deref()
            .and_then(|snapshot| snapshot.rsplit_once(':'))
            .map(|(value, _)| value)
            != Some(branch)
    });
    if !session.session_id.is_empty() {
        let current:Option<String> = conn.query_row("SELECT provider_session_id FROM threads WHERE id=?1 AND source IN ('local_provider_import','local_codex_import') AND status NOT IN ('running','recovering')",[thread],|row|row.get(0)).optional()?.flatten();
        if !current.is_some_and(|id| {
            session_ids_match(
                &id,
                &scoped_session_id(&session.agent_id, &session.session_id),
            )
        }) {
            return Ok(None);
        }
    }
    let mut by_id = HashMap::new();
    let mut by_prompt = HashMap::new();
    for (index, turn) in session.turns.iter().enumerate() {
        if !turn.id.is_empty() {
            by_id.insert(turn.id.as_str(), index);
        }
        if let Some(prompt) = turn
            .items
            .iter()
            .find(|item| item.kind == "userMessage" && !item.text.is_empty())
        {
            by_prompt
                .entry(prompt.text.as_str())
                .and_modify(|entry| *entry = None)
                .or_insert(Some(index));
        }
    }
    let mut retained = HashSet::new();
    let mut saved = Vec::new();
    let mut stmt=conn.prepare("SELECT id,origin,display_prompt,history_copy_of FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal")?;
    let mut rows = stmt.query([thread])?;
    let mut last = None;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let origin: String = row.get(1)?;
        if origin == "unknown" && changed_branch {
            continue;
        }
        let prompt: Option<String> = row.get(2)?;
        let source: Option<String> = row.get(3)?;
        let index = by_id
            .get(source.as_deref().unwrap_or(&id))
            .copied()
            .or_else(|| {
                prompt
                    .as_deref()
                    .and_then(|text| by_prompt.get(text).copied().flatten())
            });
        let Some(index) = index.filter(|index| last.is_none_or(|previous| *index > previous))
        else {
            tracing::warn!(
                thread,
                "Keeping existing history because imported turns could not be aligned"
            );
            return Ok(None);
        };
        if origin != "unknown" {
            retained.insert(index);
            saved.push((id, index));
        } else if !matches!(session.agent_id.as_str(), "codex" | "claude")
            && prompt.as_deref()
                != session.turns[index]
                    .items
                    .iter()
                    .find(|item| item.kind == "userMessage")
                    .map(|item| item.text.as_str())
        {
            return Ok(None);
        }
        last = Some(index);
    }
    for table in [
        "thread_history_items",
        "thread_turn_metadata",
        "search_documents",
    ] {
        if sqlite_table_exists(conn, table)? {
            conn.execute(&format!("DELETE FROM {table} WHERE thread_id=?1 AND turn_id IN (SELECT id FROM thread_turns WHERE thread_id=?1 AND origin='unknown')"),[thread])?;
        }
    }
    conn.execute(
        "DELETE FROM thread_turns WHERE thread_id=?1 AND origin='unknown'",
        [thread],
    )?;
    for (id, index) in saved {
        conn.execute(
            "UPDATE thread_turns SET ordinal=?2 WHERE id=?1",
            params![id, index + 1],
        )?;
    }
    Ok(Some(retained))
}

impl Supervisor {
    pub(super) async fn local_import(
        &self,
        agent: &str,
        raw: &str,
    ) -> Result<Option<ImportSessionMeta>> {
        let homes = self.local_session_homes.clone();
        let agent = agent.to_owned();
        let id = raw.to_owned();
        tokio::task::spawn_blocking(move || {
            if agent == "codex" {
                crate::local_sessions::find_codex_session(&homes.codex_home, &id)
            } else {
                Ok(find_local_session(&homes, &agent, &id))
            }
        })
        .await?
    }

    pub(super) async fn refresh_import(&self, thread: &ThreadDto) -> Result<()> {
        if !matches!(
            thread.source.as_str(),
            "local_codex_import" | "local_provider_import"
        ) || thread.profile_user_id.is_some()
            || thread.active_turn_id.is_some()
        {
            return Ok(());
        }
        let Some(id) = thread.provider_session_id.as_deref() else {
            return Ok(());
        };
        let agent = thread
            .agent_id
            .as_deref()
            .unwrap_or_else(|| crate::import_id::default_agent_for_provider(thread.provider));
        if let Some(session) = self
            .local_import(agent, crate::import_id::raw_session_id(id))
            .await?
        {
            self.persist_imported_turns(&thread.id, &session)?;
        }
        Ok(())
    }
}
