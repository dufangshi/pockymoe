//! The running turn's checklist, for a page that opens or reloads mid-turn.
//! `thread.plan.updated` carries it while a page listens; the summary view leaves
//! plan rows out, so without this a reload forgot the plan until its next step.

use super::*;

impl Supervisor {
    pub(super) fn live_plan(&self, thread: &ThreadDto) -> Result<Option<Value>> {
        let Some(turn_id) = thread.active_turn_id.as_deref() else {
            return Ok(None);
        };
        let row = self.db.with(|conn| {
            Ok(conn
                .query_row(
                    "SELECT item_json, detail_zstd, updated_at FROM thread_history_items
                     WHERE thread_id=?1 AND turn_id=?2 AND item_id=?3 LIMIT 1",
                    params![thread.id, turn_id, format!("{turn_id}:plan")],
                    |row| Ok((StoredItem::read(row)?, row.get::<_, String>(2)?)),
                )
                .optional()?)
        })?;
        let Some((stored, updated_at)) = row else {
            return Ok(None);
        };
        let item: Value = serde_json::from_str(&stored.restore()?)?;
        // Rows written before `steps` existed only keep the ticked list.
        let Some(steps) = item["steps"].as_array().filter(|steps| !steps.is_empty()) else {
            return Ok(None);
        };
        Ok(Some(json!({
            "turnId": turn_id,
            "explanation": null,
            "plan": steps,
            "updatedAt": updated_at,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_page_that_opens_mid_turn_gets_the_running_plan_and_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let s = automation::tests::supervisor(dir.path());
        let workspace = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into()),
                git_url: None,
                label: None,
            })
            .unwrap();
        let id = s
            .create_thread(CreateThreadInput {
                workspace_id: workspace.id,
                title: None,
                provider: Some(Provider::Codex),
                agent_id: None,
                model: "ios-e2e-stream".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap()
            .id;
        let row = |turn: &str, status: &str, ordinal: i64, item: Value| {
            s.db.with(|c| {
                c.execute(
                    "INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES(?1,?2,?3,?4)",
                    params![turn, id, status, ordinal],
                )?;
                c.execute(
                    "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                     VALUES(?1,?2,?3,?1,?4,'2026-12-28T10:00:00Z','2026-12-28T10:00:05Z')",
                    params![format!("{turn}:plan"), id, turn, item.to_string()],
                )?;
                Ok(())
            })
            .unwrap()
        };
        let plan = |turn: &str, steps: Value| json!({"id":format!("{turn}:plan"),"kind":"plan","text":"- [x] Read\n- [ ] Write","status":"inProgress","steps":steps});
        let steps =
            json!([{"step":"Read","status":"completed"},{"step":"Write","status":"in_progress"}]);
        row("old", "completed", 1, plan("old", steps.clone()));
        assert_eq!(s.live_plan(&s.get_thread(&id).unwrap()).unwrap(), None);

        row("now", "inProgress", 2, plan("now", steps.clone()));
        let detail = s.get_thread_detail_view(&id, Some(3), true).await.unwrap();
        assert_eq!(
            serde_json::to_value(&detail).unwrap()["livePlan"],
            json!({"turnId":"now","explanation":null,"plan":steps,"updatedAt":"2026-12-28T10:00:05Z"})
        );

        // A row from before the steps were stored only has the ticked list.
        s.db.with(|c| {
            c.execute(
                "UPDATE thread_history_items SET item_json=?1 WHERE item_id='now:plan'",
                [plan("now", Value::Null).to_string()],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(s.live_plan(&s.get_thread(&id).unwrap()).unwrap(), None);
    }
}
