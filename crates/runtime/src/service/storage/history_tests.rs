use super::*;
use crate::service::automation::tests::supervisor;
use pockymoe_protocol::ThreadTranscriptQuery;

const OLD: &str = "2000-01-01T00:00:00.000Z";

fn tool(kind: &str, id: &str) -> ThreadHistoryItemDto {
    serde_json::from_value(json!({
        "id":id, "kind":kind, "text":"example.txt", "status":"completed", "createdAt":OLD,
        "detailText":format!("Tool: test\n\nOutput:\n{}", "hidden-output\0字😃\n".repeat(7000)),
        "custom":{"detailText":"preserved"}
    }))
    .unwrap()
}

fn stored(s: &Supervisor, thread: &str, item: &str) -> StoredItem {
    s.db.with(|c| {
        Ok(c.query_row(
        "SELECT item_json, detail_zstd FROM thread_history_items WHERE thread_id=?1 AND item_id=?2",
        params![thread,item], StoredItem::read,
    )?)
    })
    .unwrap()
}

fn turn(s: &Supervisor, thread: &str, id: &str, status: &str) {
    s.db.with(|c| {
        c.execute(
            "INSERT INTO thread_turns(id, thread_id, status, started_at, ordinal)
                   VALUES (?1, ?2, ?3, ?4, 1)",
            params![id, thread, status, OLD],
        )?;
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn history_details_survive_full_reads_export_fork_and_transcript_pages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = supervisor(dir.path());
    let ws = s.create_workspace(CreateWorkspaceInput {
        abs_path: Some(dir.path().to_string_lossy().into()),
        git_url: None,
        label: None,
    })?;
    let id = s
        .create_thread(CreateThreadInput {
            workspace_id: ws.id,
            title: None,
            provider: Some(Provider::Codex),
            agent_id: None,
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await?
        .id;
    turn(&s, &id, "turn", "completed");
    let prompt = serde_json::from_value(
        json!({"kind":"userMessage","text":"find-this","id":"turn:user","createdAt":OLD}),
    )?;
    let cmd = tool("commandExecution", "cmd");
    let diff = tool("fileChange", "diff");
    s.upsert_history_item(&id, "turn", &prompt)?;
    s.upsert_history_item(&id, "turn", &cmd)?;
    s.upsert_history_item(&id, "turn", &diff)?;
    let mut late = cmd.clone();
    late.detail_text = None;
    late.status = Some("running".into());
    s.upsert_history_item(&id, "turn", &late)?;
    let reads = || s.db.access_metrics()["readers"]["calls"].as_u64().unwrap();
    let before = reads();
    let full = s.get_thread_turn_detail(&id, "turn").await?;
    let export = s.get_thread_turns(&id, TurnSelection::Latest(1)).await?;
    let mut snapshot = s.get_thread_detail(&id, None).await?;
    // Each path must decode the frames on a single read-only snapshot.
    assert_eq!(reads() - before, 3);
    let fork_session = |session: &str| crate::actor::StartSessionResult {
        provider_session_id: session.into(),
        model: None,
        reasoning_effort: None,
    };
    let fork = s
        .persist_forked_thread(
            &snapshot,
            fork_session("fork-session"),
            1,
            Some("turn".into()),
            Some(1),
        )?
        .0;
    // A duplicate item forces a failure after the fork wrote its first frames.
    snapshot.turns[0].items.push(cmd.clone());
    assert!(s
        .persist_forked_thread(
            &snapshot,
            fork_session("broken-fork"),
            1,
            Some("turn".into()),
            Some(1)
        )
        .is_err());
    s.db.with(|c| {
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM threads WHERE provider_session_id='broken-fork'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert_eq!(
            c.query_row(
                "SELECT count(detail_zstd) FROM thread_history_items",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            4
        );
        Ok(())
    })?;
    for item in [&cmd, &diff] {
        let expected = item.detail_text.as_ref().unwrap();
        let header = stored(&s, &id, &item.id);
        assert!(header.frame.is_some() && header.bytes() < 2048);
        assert!(!header.json.contains("hidden-output"));
        assert_eq!(header.restore()?, serde_json::to_string(item)?);
        assert_eq!(s.get_history_item_detail(&id, &item.id)?["text"], *expected);
        assert_eq!(
            s.get_history_item_detail(&fork.id, &item.id)?["text"],
            *expected
        );
        assert!(stored(&s, &fork.id, &item.id).frame.is_some());
        for turn in [&full, &export.turns[0].turn] {
            let found = turn.items.iter().find(|i| i.id == item.id).unwrap();
            assert_eq!(found.detail_text.as_ref(), Some(expected));
            assert_eq!(found.extra["custom"]["detailText"], "preserved");
        }
        for raw in [false, true] {
            let mut q = ThreadTranscriptQuery {
                turn_id: Some("turn".into()),
                item_id: Some(item.id.clone()),
                raw,
                ..Default::default()
            };
            let mut text = String::new();
            loop {
                let page = s.transcript(&id, &q)?;
                text.push_str(page["text"].as_str().unwrap());
                let Some(next) = page["nextTextOffset"].as_u64() else {
                    break;
                };
                q.text_offset = Some(next as u32);
            }
            assert_eq!(
                text,
                if raw {
                    serde_json::to_string(item)?
                } else {
                    expected.clone()
                }
            );
        }
    }
    assert_eq!(
        s.search_thread_messages(&id, "hidden-output", 10)?["matches"],
        json!([])
    );
    assert_eq!(
        s.search_thread_messages(&id, "find-this", 10)?["matches"][0]["itemId"],
        "turn:user"
    );
    s.db.with(|c| {
        c.execute("UPDATE thread_history_items SET detail_zstd=x'1234' WHERE thread_id=?1 AND item_id='cmd'",[&id])?;
        Ok(())
    })?;
    // The summary needs neither the frame nor its decoder. Full reads fail
    // explicitly instead of silently exporting an incomplete transcript.
    s.get_thread_detail_view(&id, None, true).await?;
    assert!(s.get_history_item_detail(&id, "cmd").is_err());
    assert!(s
        .get_thread_turns(&id, TurnSelection::Latest(1))
        .await
        .is_err());
    assert!(s.get_thread_turn_detail(&id, "turn").await.is_err());
    let mut small = cmd.clone();
    small.detail_text = Some("small".into());
    s.persist_turn_result(&id, "turn", "completed", None, &[small], OLD)?;
    assert!(stored(&s, &id, "cmd").frame.is_none());
    assert_eq!(s.get_history_item_detail(&id, "cmd")?["text"], "small");
    assert_eq!(
        s.get_history_item_detail(&fork.id, "cmd")?["text"],
        cmd.detail_text.unwrap()
    );
    Ok(())
}

#[tokio::test]
async fn history_details_cleanup_estimates_account_for_frames_and_respect_retention() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let s = supervisor(dir.path());
    let mut cmd = tool("commandExecution", "cmd");
    // Leave enough entropy for the frame to exceed the cleanup marker size.
    cmd.detail_text = Some(format!(
        "Tool: test\n\nOutput:\n{}",
        (0..30000)
            .map(|n| format!("line {n}\n"))
            .collect::<String>()
    ));
    let diff = tool("fileChange", "diff");
    for (id, status) in [
        ("old", "completed"),
        ("busy", "inProgress"),
        ("resuming", "recovering"),
    ] {
        turn(&s, id, id, status);
        s.upsert_history_item(id, id, &cmd)?;
        s.upsert_history_item(id, id, &diff)?;
    }
    let scan = s.storage_scan().await?;
    let estimate = scan.cleanup_estimate.unwrap();
    assert!(!estimate.retention_enabled);
    assert_eq!((estimate.days, estimate.items), (30, 1));
    assert!(estimate.bytes > 0 && estimate.bytes < scan.command_bytes);
    assert_eq!(scan.command_bytes, 3 * stored(&s, "old", "cmd").bytes());
    assert_eq!(
        scan.file_change_bytes,
        3 * stored(&s, "old", "diff").bytes()
    );
    assert!(s.start_storage_prune()?.is_none());
    assert!(stored(&s, "old", "cmd").frame.is_some());
    let mut cleanup = Cleanup {
        cutoff: Some(estimate.cutoff),
        thread: None,
        options: estimate.options,
        dedupe: false,
    };
    s.run_prune(cleanup.clone()).await?;
    let after = s.storage_scan().await?;
    assert_eq!(scan.history_bytes - after.history_bytes, estimate.bytes);
    assert_eq!(after.cleanup_estimate.unwrap().items, 0);
    assert_eq!(after.pruned_items, 1);
    assert_eq!(
        after.pruned_bytes,
        (cmd.detail_text.unwrap().len() - "Tool: test".len()) as u64
    );
    assert!(stored(&s, "old", "cmd").frame.is_none());
    assert!(stored(&s, "busy", "cmd").frame.is_some());
    assert!(stored(&s, "resuming", "cmd").frame.is_some());
    assert!(stored(&s, "old", "diff").frame.is_some());
    cleanup.options.file_diffs = true;
    let rows = prune_candidates(&s.database_path()?, &cleanup)?;
    assert_eq!(rows.len(), 1);
    s.db.with(|c| {
        c.execute(
            "UPDATE thread_turns SET status='running' WHERE id='old'",
            [],
        )?;
        assert_eq!(prune_rows(c, &rows, OLD, &cleanup)?.items, 0);
        c.execute(
            "UPDATE thread_turns SET status='completed' WHERE id='old'",
            [],
        )?;
        Ok(())
    })?;
    s.run_prune(cleanup).await?;
    assert!(stored(&s, "old", "diff").frame.is_none());
    assert_eq!(s.storage_scan().await?.pruned_items, 2);
    Ok(())
}
