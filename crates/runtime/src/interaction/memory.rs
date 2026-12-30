use super::SendMode;
use crate::{
    execution::host_process::memory::{reset_threshold, sample},
    Supervisor,
};
use anyhow::Result;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

pub(super) fn start(state: &Arc<Supervisor>) {
    let directory = state.environments.host_process_context("").directory;
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        let mut warned = HashSet::new();
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Some(state) = weak.upgrade() else { break };
            let path = directory.clone();
            let Ok(Some((total, usage))) = tokio::task::spawn_blocking(move || sample(&path)).await
            else {
                continue;
            };
            check(&state, &mut warned, total, usage).await;
        }
    });
}

pub(super) async fn check(
    state: &Supervisor,
    warned: &mut HashSet<String>,
    total: u64,
    usage: HashMap<String, u64>,
) {
    warned.retain(|thread| {
        usage
            .get(thread)
            .is_some_and(|bytes| *bytes > reset_threshold(total))
    });
    for (thread, bytes) in usage {
        if bytes <= total / 2 || warned.contains(&thread) {
            continue;
        }
        match notify(state, &thread, bytes, total).await {
            Ok(()) => {
                warned.insert(thread);
            }
            Err(error) => tracing::warn!(%error, thread, "could not deliver memory warning"),
        }
    }
}

async fn notify(state: &Supervisor, thread: &str, bytes: u64, total: u64) -> Result<()> {
    let target = state.get_thread(thread)?;
    if target.closed_at.is_some() {
        return Ok(());
    }
    let gib = 1024_f64.powi(3);
    let text = format!(
        "[Pockymoe 系统内存提醒] 本线程的进程合计约占用 {:.1} GiB，设备物理内存共 {:.1} GiB（占用 {:.1}%）。请检查本线程的内存使用情况。如果符合预期，请忽略此提醒。如果异常，请在当前任务权限内处理，仅处理本线程的进程。",
        bytes as f64 / gib, total as f64 / gib, bytes as f64 * 100.0 / total as f64
    );
    if target.status == "running" {
        let input = serde_json::from_value(json!({"text":text, "delivery":"steer"}))?;
        let mode = SendMode {
            system: true,
            ..Default::default()
        };
        if let Ok(receipt) = state.send_to_thread_impl(thread, input, mode) {
            if let Some(pending) = receipt["pendingSteerId"].as_str() {
                if state.steer_pending_prompt(thread, pending).await.is_ok() {
                    return Ok(());
                }
                let removed = state.db.with(|db| {
                    let tx = db.unchecked_transaction()?;
                    let removed = tx.execute(
                        "DELETE FROM thread_pending_steers WHERE thread_id=?1 AND id=?2 AND delivery='cli-steer'",
                        [thread, pending],
                    )?;
                    if removed > 0 {
                        tx.execute("DELETE FROM kv WHERE key=?1", [format!("cli:prompt-origin:{pending}")])?;
                    }
                    tx.commit()?;
                    Ok(removed)
                })?;
                if removed == 0 {
                    return Ok(());
                }
            }
        }
    }
    state.send_to_thread_locally(
        thread,
        serde_json::from_value(json!({
            "text":text, "delivery":"inbox", "topicKey":"pockymoe-memory-warning"
        }))?,
    )?;
    Ok(())
}
