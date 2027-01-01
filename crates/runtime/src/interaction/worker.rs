//! The interaction worker (docs/thread-interaction.md, "The interaction
//! worker"): starts queued continuations, fires wakes, delivers `thread ask`
//! questions, runs due automations and the periodic interaction upkeep.
//!
//! It runs a pass when something may have work: a site that queued a
//! continuation or registered a wake, ask or automation calls
//! `Supervisor::notify_interaction`; a thread event can make a wake, ask or
//! queue ready; a known deadline passes (a time rule, a mail wake's expiry, a
//! queue's backoff, a member about to count as stalled); or `BASE_PASS` passes
//! without any of these. A pass begins with one combined read, and reads the
//! details only of the parts that have work.
use super::coordination;
use crate::{service::automation, Supervisor};
use anyhow::Result;
use pockymoe_protocol::{now_rfc3339, ThreadEventEnvelope};
use rusqlite::{params, Connection};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

/// The longest the worker waits between passes. Work that announces itself
/// starts at once; this bounds only what changes without an announcement.
pub(crate) const BASE_PASS: Duration = Duration::from_millis(500);
/// Upkeep that catches what the event paths missed: completion notifications
/// of a turn that ended across a crash, wakes and asks that became ready
/// without an event, the Plane plugin's background task.
const RECOVERY: Duration = Duration::from_secs(30);
const INBOX_REMINDER: Duration = Duration::from_secs(30);
const USAGE_LIMIT: Duration = Duration::from_secs(30);
const COMMAND_CLEANUP: Duration = Duration::from_secs(30);
const RECEIPT_PRUNE: Duration = Duration::from_secs(600);
/// Passes woken by events are at least this far apart, so a burst of updates
/// (a pricing change touches every thread) is one pass.
const MIN_GAP: Duration = Duration::from_millis(10);

/// What the combined read found.
#[derive(Debug, Default)]
pub(crate) struct Probe {
    pub automation_work: bool,
    pub automation_epoch: i64,
    /// The earliest `next_run_at` of an enabled time rule.
    pub next_time_rule: Option<String>,
    pub wakes: bool,
    /// The earliest `expiresAt` of a pending mail wake.
    pub mail_expiry: Option<String>,
    pub asks: bool,
    /// Threads with queued continuations that are not running.
    pub queued: Vec<String>,
}

/// Everything a pass needs to know first, in one statement: an idle pass is
/// one short read transaction.
pub(crate) fn probe(c: &Connection, now_key: &str) -> Result<Probe> {
    let sql = format!(
        "SELECT {work}, {epoch},
           (SELECT next_run_at FROM automations WHERE state='enabled' AND next_run_at IS NOT NULL
              AND trigger_kind IN {time} ORDER BY next_run_at LIMIT 1),
           EXISTS(SELECT 1 FROM kv WHERE key GLOB 'cli:wake:*'),
           (SELECT min(json_extract(value,'$.expiresAt')) FROM kv WHERE key GLOB 'cli:wake:*'
              AND json_extract(value,'$.kind')='mail'),
           EXISTS(SELECT 1 FROM kv WHERE key GLOB 'cli:ask:*'),
           (SELECT group_concat(thread_id,' ') FROM (SELECT DISTINCT p.thread_id
              FROM thread_pending_steers p JOIN threads t ON t.id=p.thread_id
              WHERE p.delivery='continuation' AND t.status!='running'))",
        work = automation::work_sql(),
        epoch = automation::EPOCH_SQL,
        time = automation::TIME_KINDS,
    );
    Ok(c.query_row(&sql, params![now_key], |r| {
        Ok(Probe {
            automation_work: r.get(0)?,
            automation_epoch: r.get(1)?,
            next_time_rule: r.get(2)?,
            wakes: r.get(3)?,
            mail_expiry: r.get(4)?,
            asks: r.get(5)?,
            queued: r
                .get::<_, Option<String>>(6)?
                .map(|ids| ids.split(' ').map(str::to_owned).collect())
                .unwrap_or_default(),
        })
    })?)
}

/// The moment a stored RFC 3339 time comes (or came).
fn instant_at(stamp: &str) -> Option<Instant> {
    let at = chrono::DateTime::parse_from_rfc3339(stamp)
        .ok()?
        .with_timezone(&chrono::Utc);
    let (wall, now) = (chrono::Utc::now(), Instant::now());
    Some(match (at - wall).to_std() {
        Ok(ahead) => now + ahead,
        Err(_) => now
            .checked_sub((wall - at).to_std().unwrap_or_default())
            .unwrap_or(now),
    })
}

/// What the worker remembers between passes.
pub(super) struct Worker {
    /// Queues being started; a failed start keeps its queue here through the
    /// retry pause.
    running: Arc<Mutex<HashSet<String>>>,
    /// Queues whose record said "not yet": not read again before this.
    deferred: HashMap<String, Instant>,
    cleanup_running: Arc<AtomicBool>,
    next_recovery: Instant,
    next_inbox_reminder: Instant,
    next_usage_limit: Instant,
    limit_running: Arc<AtomicBool>,
    next_command_cleanup: Instant,
    next_receipt_prune: Instant,
    /// Pending wakes and asks are read only when something that can make one
    /// ready changed since the last read.
    wakes_dirty: bool,
    asks_dirty: bool,
    expire_wakes: bool,
    /// Threads whose updates can make a pending wake or ask ready.
    watched_wakes: HashSet<String>,
    watched_asks: HashSet<String>,
    /// When a waiting wake must be read again although nothing announces it.
    wake_recheck: Option<Instant>,
    /// When a question for a running thread must be looked at again.
    ask_recheck: Option<Instant>,
    mail_expiry: Option<Instant>,
    automation_due: Option<Instant>,
    /// `BASE_PASS`, except in tests.
    base: Duration,
    #[cfg(test)]
    pub(super) report: PassReport,
}

/// The detailed checks the last pass ran, for tests.
#[cfg(test)]
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct PassReport {
    pub automation: bool,
    pub wakes: bool,
    pub asks: bool,
    pub recovery: bool,
    pub queues: Vec<String>,
}

impl Worker {
    pub(super) fn new(base: Duration) -> Self {
        let now = Instant::now();
        Self {
            running: Default::default(),
            deferred: HashMap::new(),
            cleanup_running: Default::default(),
            next_recovery: now,
            next_inbox_reminder: now,
            next_usage_limit: now,
            limit_running: Default::default(),
            next_command_cleanup: now,
            next_receipt_prune: now,
            wakes_dirty: true,
            asks_dirty: true,
            expire_wakes: true,
            watched_wakes: HashSet::new(),
            watched_asks: HashSet::new(),
            wake_recheck: None,
            ask_recheck: None,
            mail_expiry: None,
            automation_due: None,
            base,
            #[cfg(test)]
            report: PassReport::default(),
        }
    }

    /// Something announced new work (`notify_interaction`). The announcement
    /// does not say which, so wakes and asks are read again, and queues held
    /// back by their failure record are read again: new work restarts them.
    pub(super) fn notified(&mut self) {
        self.wakes_dirty = true;
        self.asks_dirty = true;
        self.deferred.clear();
    }

    /// Whether `event` can have made work ready; marks what it may have changed.
    pub(super) fn observe(&mut self, event: &ThreadEventEnvelope) -> bool {
        let watched = self.watched_wakes.contains(&event.thread_id)
            || self.watched_asks.contains(&event.thread_id);
        let ended =
            event.event_type == "thread.turn.completed" || event.event_type == "thread.turn.failed";
        let updated = event.event_type == "thread.updated";
        // A status change (a turn ended, a thread recovered) can leave mail for
        // any thread's mail wake, so it counts wherever it happens.
        let status = updated && event.payload.get("status").is_some();
        let request = event.event_type == "thread.request.created"
            || event.event_type == "thread.request.resolved";
        if ended || status || (watched && (updated || request)) {
            self.wakes_dirty = true;
            self.asks_dirty = true;
        }
        // Any update can leave a queue ready to start; the pass reads that in
        // its combined read.
        ended || updated || (watched && request)
    }

    /// When the next pass is due without an announcement.
    pub(super) fn next_pass(&self, now: Instant) -> Instant {
        self.deferred
            .values()
            .copied()
            .chain(self.wake_recheck)
            .chain(self.ask_recheck)
            .chain(self.mail_expiry)
            .chain(self.automation_due)
            // A past deadline was handled by the pass that just ran.
            .filter(|at| *at > now)
            .fold(now + self.base, Instant::min)
    }

    pub(super) async fn pass(&mut self, state: &Arc<Supervisor>) {
        #[cfg(test)]
        {
            self.report = PassReport::default();
        }
        let now = now_rfc3339();
        let probe =
            match automation::now_key(&now).and_then(|key| state.db.with(|c| probe(c, &key))) {
                Ok(probe) => probe,
                Err(error) => {
                    tracing::warn!(%error, "interaction worker could not read its work");
                    return;
                }
            };
        if probe.automation_work || state.automation_sweep_due(probe.automation_epoch) {
            #[cfg(test)]
            {
                self.report.automation = true;
            }
            if let Err(error) = state.automation_tick(&now).await {
                tracing::warn!(%error, "automation tick failed");
            }
        }
        self.automation_due = probe.next_time_rule.as_deref().and_then(instant_at);
        if let Err(error) = state.external_plugin_tick() {
            tracing::warn!(%error, "plugin schedule tick failed");
        }
        if Instant::now() >= self.next_recovery {
            self.next_recovery = Instant::now() + RECOVERY;
            #[cfg(test)]
            {
                self.report.recovery = true;
            }
            // Turning Plane on or off starts or stops it directly; this
            // restarts a task that ended on its own.
            state.builtin_plugin_background_tick();
            if let Err(error) = state.recover_cli_notifications() {
                tracing::warn!(%error, "CLI notification recovery failed");
            }
            self.wakes_dirty = true;
            self.asks_dirty = true;
            self.expire_wakes = true;
        }
        self.wakes(state, &probe).await;
        self.asks(state, &probe).await;
        if Instant::now() >= self.next_inbox_reminder {
            if let Err(error) = state.inbox_reminder_tick(&now_rfc3339()).await {
                tracing::warn!(%error, "unread inbox reminder failed");
            }
            self.next_inbox_reminder = Instant::now() + INBOX_REMINDER;
        }
        // Beside the worker: it may ask the account when its allowance is back.
        if Instant::now() >= self.next_usage_limit
            && !self.limit_running.swap(true, Ordering::SeqCst)
        {
            self.next_usage_limit = Instant::now() + USAGE_LIMIT;
            let state = state.clone();
            let running = self.limit_running.clone();
            tokio::spawn(async move {
                if let Err(error) = state.usage_limit_tick(chrono::Utc::now()).await {
                    tracing::warn!(%error, "usage limit check failed");
                }
                running.store(false, Ordering::SeqCst);
            });
        }
        // Proving a held command stopped can wait on its guardian, so it runs
        // beside the worker rather than delaying the next pass.
        if Instant::now() >= self.next_command_cleanup
            && !self.cleanup_running.swap(true, Ordering::SeqCst)
        {
            self.next_command_cleanup = Instant::now() + COMMAND_CLEANUP;
            let state = state.clone();
            let cleanup_running = self.cleanup_running.clone();
            tokio::spawn(async move {
                if let Err(error) = state.reconcile_command_cleanup().await {
                    tracing::warn!(%error, "command cleanup check failed");
                }
                cleanup_running.store(false, Ordering::SeqCst);
            });
        }
        // Stopped guardian receipts are deleted when their stop is observed;
        // this catches the rest (exits nobody waited for, failed launches).
        if Instant::now() >= self.next_receipt_prune {
            self.next_receipt_prune = Instant::now() + RECEIPT_PRUNE;
            let state = state.clone();
            tokio::task::spawn_blocking(move || match state.environments.prune_host_receipts() {
                Ok(0) => {}
                Ok(removed) => tracing::info!(removed, "pruned Host guardian receipts"),
                Err(error) => tracing::warn!(%error, "Host guardian receipt prune failed"),
            });
        }
        self.queues(state, probe.queued);
    }

    async fn wakes(&mut self, state: &Arc<Supervisor>, probe: &Probe) {
        if !probe.wakes {
            self.watched_wakes.clear();
            self.wake_recheck = None;
            self.mail_expiry = None;
            self.wakes_dirty = false;
            self.expire_wakes = false;
            return;
        }
        self.mail_expiry = probe.mail_expiry.as_deref().and_then(instant_at);
        let now = Instant::now();
        let expire = self.expire_wakes || self.mail_expiry.is_some_and(|at| at <= now);
        let recheck = self.wake_recheck.is_some_and(|at| at <= now);
        if !(self.wakes_dirty || expire || recheck) {
            return;
        }
        #[cfg(test)]
        {
            self.report.wakes = true;
        }
        self.wakes_dirty = false;
        self.expire_wakes = false;
        match state.fire_wakes(expire).await {
            Ok(scan) => {
                self.watched_wakes = scan.watched;
                self.wake_recheck = scan.recheck.map(|due| Instant::now() + due);
            }
            Err(error) => {
                tracing::warn!(%error, "delegate wake failed");
                // Tried again at the next pass.
                self.wakes_dirty = true;
                self.expire_wakes = expire;
            }
        }
    }

    async fn asks(&mut self, state: &Arc<Supervisor>, probe: &Probe) {
        if !probe.asks {
            self.watched_asks.clear();
            self.ask_recheck = None;
            self.asks_dirty = false;
            return;
        }
        let recheck = self.ask_recheck.is_some_and(|at| at <= Instant::now());
        if !(self.asks_dirty || recheck) {
            return;
        }
        #[cfg(test)]
        {
            self.report.asks = true;
        }
        self.asks_dirty = false;
        match state.deliver_asks().await {
            Ok(scan) => {
                self.watched_asks = scan.watched;
                self.ask_recheck = scan.recheck.map(|due| Instant::now() + due);
            }
            Err(error) => {
                tracing::warn!(%error, "thread ask delivery failed");
                self.asks_dirty = true;
            }
        }
    }

    /// Starts every queue that may start: not running, not paused, and not
    /// held back by its failure record (`coordination::start_deferred`).
    fn queues(&mut self, state: &Arc<Supervisor>, queued: Vec<String>) {
        self.deferred.retain(|id, _| queued.contains(id));
        for id in queued {
            if state.integration_thread_paused(&id)
                && !(state.thread_host.get().is_some()
                    && state.get_thread(&id).is_ok_and(|t| t.closed_at.is_some()))
            {
                continue;
            }
            // A queue that keeps failing to start backs off, then parks until
            // new work arrives, instead of starting a harness (and its
            // guardian) every few seconds for as long as it fails.
            let timers = state.interaction.timers();
            if self
                .deferred
                .get(&id)
                .is_some_and(|until| Instant::now() < *until)
            {
                continue;
            }
            match state
                .db
                .with(|c| coordination::start_deferred(c, &id, timers))
            {
                Ok(None) => {
                    self.deferred.remove(&id);
                }
                Ok(Some(wait)) => {
                    self.deferred.insert(id, Instant::now() + wait);
                    continue;
                }
                Err(_) => {
                    self.deferred
                        .insert(id, Instant::now() + timers.deferred_recheck);
                    continue;
                }
            }
            if !self.running.lock().unwrap().insert(id.clone()) {
                continue;
            }
            #[cfg(test)]
            self.report.queues.push(id.clone());
            let state = state.clone();
            let running = self.running.clone();
            tokio::spawn(async move {
                let attempt_started = now_rfc3339();
                if let Err(error) = state.drain_steers(&id).await {
                    tracing::warn!(%error, thread_id = %id, "queued prompt deferred");
                    if !error.to_string().starts_with("conflict:") {
                        let timers = state.interaction.timers();
                        let _ = state.db.with(|c| {
                            c.execute(
                                "UPDATE threads SET last_error=?1 WHERE id=?2",
                                params![format!("{error:#}"), id],
                            )?;
                            // Durable, so a waiting coordinator learns the
                            // queue cannot start (`stalled`) instead of
                            // waiting for a turn that never comes.
                            coordination::record_start_failure(
                                c,
                                &id,
                                &attempt_started,
                                &format!("{error:#}"),
                                timers,
                            )
                        });
                        // A wake on this thread may report it stalled now.
                        state.notify_interaction();
                        // A missing/unavailable harness should not be
                        // restarted at every pass.
                        tokio::time::sleep(timers.start_retry).await;
                        running.lock().unwrap().remove(&id);
                        // Its backoff is read at once instead of at the next pass.
                        state.notify_interaction();
                        return;
                    }
                }
                running.lock().unwrap().remove(&id);
            });
        }
    }
}

impl Supervisor {
    /// Wakes the interaction worker: something it acts on may have changed (a
    /// continuation was queued, mail stored, a wake, ask or automation
    /// registered). Call it after the change commits. Cheap; repeated calls
    /// before the worker runs make one pass.
    pub fn notify_interaction(&self) {
        self.interaction.wake.notify_one();
    }

    pub fn start_interaction_worker(self: &Arc<Self>) {
        if self.interaction.started.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(target_os = "linux")]
        if crate::execution::host_process::is_enabled() {
            super::memory::start(self);
        }
        let weak = Arc::downgrade(self);
        let wake = self.interaction.wake.clone();
        let mut events = self.bus.subscribe();
        #[cfg(test)]
        let base = self
            .interaction
            .base_pass
            .lock()
            .unwrap()
            .unwrap_or(BASE_PASS);
        #[cfg(not(test))]
        let base = BASE_PASS;
        tokio::spawn(async move {
            let mut worker = Worker::new(base);
            loop {
                let Some(state) = weak.upgrade() else {
                    break;
                };
                worker.pass(&state).await;
                drop(state);
                let finished = Instant::now();
                let deadline = worker.next_pass(finished);
                let woken = loop {
                    tokio::select! {
                        _ = tokio::time::sleep_until(deadline.into()) => break false,
                        _ = wake.notified() => {
                            worker.notified();
                            break true;
                        }
                        event = events.recv() => match event {
                            Ok(event) => {
                                if worker.observe(&event) {
                                    break true;
                                }
                            }
                            // Missed events may have made anything ready.
                            Err(RecvError::Lagged(_)) => {
                                worker.notified();
                                break true;
                            }
                            Err(RecvError::Closed) => return,
                        },
                    }
                };
                if woken {
                    tokio::time::sleep_until((finished + MIN_GAP).into()).await;
                    loop {
                        match events.try_recv() {
                            Ok(event) => {
                                worker.observe(&event);
                            }
                            Err(TryRecvError::Lagged(_)) => worker.notified(),
                            Err(_) => break,
                        }
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Provider};
    use serde_json::json;

    async fn thread(s: &Supervisor, parent: Option<&str>) -> String {
        let workspace = match s.list_workspaces().unwrap().into_iter().next() {
            Some(workspace) => workspace.id,
            None => {
                s.create_workspace(CreateWorkspaceInput {
                    abs_path: Some(s.config.workspace_root.to_string_lossy().into()),
                    git_url: None,
                    label: None,
                })
                .unwrap()
                .id
            }
        };
        s.create_thread(CreateThreadInput {
            workspace_id: workspace,
            title: None,
            provider: Some(Provider::Codex),
            agent_id: None,
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: parent.map(str::to_owned),
        })
        .await
        .unwrap()
        .id
    }

    /// A pass right after the first, once what the first one started has ended.
    async fn settled_worker(s: &Arc<Supervisor>) -> Worker {
        let mut worker = Worker::new(BASE_PASS);
        worker.pass(s).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        worker
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn memory_warning_steers_once_until_usage_recovers_and_mails_idle_threads() {
        use crate::{
            fake::{model_prompts, FixtureEventInput},
            interaction::memory::check,
        };
        let dir = tempfile::tempdir().unwrap();
        let state = crate::service::automation::tests::supervisor(dir.path());
        let target = thread(&state, None).await;
        let other = thread(&state, None).await;
        let event = |kind: &str| FixtureEventInput {
            r#type: kind.into(),
            thread_id: target.clone(),
            text: None,
        };
        state.fixture_event(event("start")).await.unwrap();
        let session = state
            .get_thread(&target)
            .unwrap()
            .provider_session_id
            .unwrap();
        let mut warned = HashSet::new();
        let gib = 1_u64 << 30;
        let usage = |size: u64| HashMap::from([(target.clone(), size * gib)]);
        check(&state, &mut warned, 60 * gib, usage(30)).await;
        assert!(model_prompts(&session).is_empty());
        for size in [31, 42, 29, 31] {
            check(&state, &mut warned, 60 * gib, usage(size)).await;
        }
        let messages = model_prompts(&session);
        assert_eq!(messages.len(), 1);
        for expected in ["31.0 GiB", "60.0 GiB", "51.7%", "忽略"] {
            assert!(messages[0].contains(expected));
        }
        assert_eq!(state.inbox_unread_count(&target).unwrap(), 0);
        state.fixture_event(event("complete")).await.unwrap();
        check(&state, &mut warned, 60 * gib, usage(27)).await;
        check(&state, &mut warned, 60 * gib, usage(36)).await;
        let mail = state.inbox_list(&target, &json!({})).unwrap();
        assert!(mail["messages"][0]["preview"]
            .as_str()
            .unwrap()
            .contains("36.0 GiB"));
        assert_eq!(state.inbox_unread_count(&other).unwrap(), 0);
        assert_eq!(state.get_thread(&target).unwrap().status, "idle");
    }

    fn updated(thread: &str, payload: serde_json::Value) -> ThreadEventEnvelope {
        ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread.into(),
            timestamp: now_rfc3339(),
            payload,
        }
    }

    #[tokio::test]
    async fn an_idle_pass_is_one_read_and_runs_no_detailed_check() {
        let dir = tempfile::tempdir().unwrap();
        let s = crate::service::automation::tests::supervisor(dir.path());
        thread(&s, None).await;
        let mut worker = settled_worker(&s).await;
        let statements = s.db.count_statements();
        worker.pass(&s).await;
        assert_eq!(worker.report, PassReport::default());
        assert_eq!(statements.load(Ordering::SeqCst), 1, "one combined read");
        // Nothing announced: the next pass is the base pass.
        let now = Instant::now();
        assert_eq!(worker.next_pass(now), now + BASE_PASS);
    }

    #[tokio::test]
    async fn pending_wakes_are_read_only_after_something_that_can_make_them_ready() {
        let dir = tempfile::tempdir().unwrap();
        let s = crate::service::automation::tests::supervisor(dir.path());
        let lead = thread(&s, None).await;
        let member = thread(&s, Some(&lead)).await;
        let other = thread(&s, None).await;
        // Busy, so the wake waits.
        s.db.with(|c| {
            c.execute("UPDATE threads SET status='running' WHERE id=?1", [&member])?;
            Ok(())
        })
        .unwrap();
        let mut worker = settled_worker(&s).await;
        s.register_wake(&lead, std::slice::from_ref(&member))
            .unwrap();
        worker.notified();
        worker.pass(&s).await;
        assert!(worker.report.wakes);
        assert_eq!(
            worker.watched_wakes,
            HashSet::from([lead.clone(), member.clone()])
        );

        let statements = s.db.count_statements();
        worker.pass(&s).await;
        assert!(!worker.report.wakes, "nothing changed");
        assert_eq!(statements.load(Ordering::SeqCst), 1);

        // Another thread's update without a status change leaves it alone...
        assert!(worker.observe(&updated(&other, json!({"reason":"view"}))));
        worker.pass(&s).await;
        assert!(!worker.report.wakes);
        // ...a member's update reads it again.
        assert!(worker.observe(&updated(&member, json!({"reason":"closed"}))));
        worker.pass(&s).await;
        assert!(worker.report.wakes);
        // A turn ending anywhere can leave mail for a mail wake.
        assert!(worker.observe(&updated(&other, json!({"status":"idle","turnId":"t"}))));
        worker.pass(&s).await;
        assert!(worker.report.wakes);

        // The member settles: the wake fires and queues the lead's next turn.
        s.db.with(|c| {
            c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&member])?;
            Ok(())
        })
        .unwrap();
        assert!(worker.observe(&updated(&member, json!({"status":"idle"}))));
        worker.pass(&s).await;
        assert!(worker.report.wakes);
        assert!(s.pending_wakes(&lead).unwrap().is_empty());
        worker.pass(&s).await;
        assert_eq!(worker.report.queues, vec![lead.clone()]);
    }

    #[tokio::test]
    async fn a_queued_continuation_starts_at_once_without_waiting_for_a_pass() {
        let dir = tempfile::tempdir().unwrap();
        let s = crate::service::automation::tests::supervisor(dir.path());
        let id = thread(&s, None).await;
        // No periodic pass during the test: only the announcement can start it.
        *s.interaction.base_pass.lock().unwrap() = Some(Duration::from_secs(600));
        s.start_interaction_worker();
        tokio::time::sleep(Duration::from_millis(300)).await;
        for round in 1..=3 {
            let started = Instant::now();
            s.send_to_thread(
                &id,
                serde_json::from_value(json!({"text":format!("task {round}"),"delivery":"queue"}))
                    .unwrap(),
            )
            .unwrap();
            loop {
                let turns: i64 =
                    s.db.with(|c| {
                        Ok(c.query_row(
                            "SELECT count(*) FROM thread_turns WHERE thread_id=?1",
                            [&id],
                            |r| r.get(0),
                        )?)
                    })
                    .unwrap();
                if turns >= round {
                    break;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(2),
                    "round {round} did not start"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(
                started.elapsed() < BASE_PASS,
                "round {round} took {:?}",
                started.elapsed()
            );
            // Let the turn finish before the next send.
            while s.get_thread(&id).unwrap().status == "running" {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }

    #[test]
    fn deadlines_bring_the_next_pass_forward_and_past_ones_do_not_spin() {
        let mut worker = Worker::new(BASE_PASS);
        let now = Instant::now();
        assert_eq!(worker.next_pass(now), now + BASE_PASS);
        worker.automation_due = Some(now + Duration::from_millis(120));
        worker.wake_recheck = Some(now + Duration::from_millis(80));
        worker.mail_expiry = Some(now - Duration::from_secs(1));
        worker
            .deferred
            .insert("queue".into(), now + Duration::from_secs(30));
        assert_eq!(worker.next_pass(now), now + Duration::from_millis(80));
        worker.wake_recheck = None;
        worker.automation_due = None;
        assert_eq!(worker.next_pass(now), now + BASE_PASS);
        // A stored time that passed is a moment that passed, so it counts as due.
        let past = (chrono::Utc::now() - chrono::Duration::seconds(1))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        assert!(instant_at(&past).unwrap() <= Instant::now());
        let soon = (chrono::Utc::now() + chrono::Duration::seconds(5))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        assert!(instant_at(&soon).unwrap() > Instant::now() + Duration::from_secs(4));
    }
}
