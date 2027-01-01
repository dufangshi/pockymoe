//! Commands a thread is blocked in right now: `thread wait`, `inbox wait` and
//! `thread ask`. A question or message such a command is about to return is
//! left to it, so no wake or notice says the same thing beside it
//! (docs/thread-interaction.md, "One channel per message").
//!
//! In memory only: a restart ends the commands too. A guard dropped with its
//! request (the caller went away) ends the registration, and the worker looks
//! again at what the command left.
use super::{
    agents::clip,
    inbox::{self, MailFilter},
    notice::answer_command,
    wakes::{drop_delegate_wakes, open_questions_to},
};
use anyhow::Result;
use pockymoe_protocol::now_rfc3339;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

enum Waiting {
    /// `thread wait`: returns when one of these blocks.
    Threads(Vec<String>),
    /// `inbox wait`: returns on matching mail; `seen` are ids it ignores (`--new`).
    Mail {
        filter: MailFilter,
        seen: Vec<String>,
    },
    /// `thread ask`: returns only when `to` answers `question`.
    Answer { to: String, question: String },
}

#[derive(Default)]
pub struct Waits {
    next: AtomicU64,
    live: Mutex<HashMap<u64, (String, Waiting)>>,
}

/// One asker of a wait cycle: `from` waits for `to` to answer `question`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Edge {
    pub from: String,
    pub to: String,
    pub question: String,
}

pub(super) struct WaitGuard {
    waits: Arc<Waits>,
    id: u64,
    wake: Arc<tokio::sync::Notify>,
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        self.waits.live.lock().unwrap().remove(&self.id);
        self.wake.notify_one();
    }
}

impl super::InteractionState {
    fn begin_wait(&self, caller: &str, waiting: Waiting) -> WaitGuard {
        let id = self.waits.next.fetch_add(1, Ordering::SeqCst);
        self.waits
            .live
            .lock()
            .unwrap()
            .insert(id, (caller.to_owned(), waiting));
        WaitGuard {
            waits: self.waits.clone(),
            id,
            wake: self.wake.clone(),
        }
    }

    pub(super) fn wait_on_threads(&self, caller: &str, ids: &[String]) -> WaitGuard {
        self.begin_wait(caller, Waiting::Threads(ids.to_vec()))
    }

    pub(super) fn wait_on_mail(
        &self,
        caller: &str,
        filter: &MailFilter,
        seen: &[String],
    ) -> WaitGuard {
        self.begin_wait(
            caller,
            Waiting::Mail {
                filter: filter.clone(),
                seen: seen.to_vec(),
            },
        )
    }

    /// Registers that `asker` waits for `to` to answer `question`, unless `to`
    /// is itself waiting, directly or through others it asked, for `asker` to
    /// answer. Then neither would ever return: the chain is returned instead,
    /// from `to`'s question on. One lock, so of two simultaneous asks only the
    /// later sees the cycle.
    pub(super) fn wait_on_answer(
        &self,
        asker: &str,
        to: &str,
        question: &str,
    ) -> Result<WaitGuard, Vec<Edge>> {
        let mut live = self.waits.live.lock().unwrap();
        if let Some(chain) = chain(&live, to, asker) {
            return Err(chain);
        }
        let id = self.waits.next.fetch_add(1, Ordering::SeqCst);
        live.insert(
            id,
            (
                asker.to_owned(),
                Waiting::Answer {
                    to: to.to_owned(),
                    question: question.to_owned(),
                },
            ),
        );
        Ok(WaitGuard {
            waits: self.waits.clone(),
            id,
            wake: self.wake.clone(),
        })
    }

    /// Whether a command `caller` is blocked in returns `mail` of its inbox.
    pub(super) fn wait_covers_mail(&self, caller: &str, mail: &Value) -> bool {
        let sender = mail["fromThreadId"].as_str();
        let blocking = mail["kind"] == "question";
        self.waits
            .live
            .lock()
            .unwrap()
            .values()
            .filter(|(thread, _)| thread == caller)
            .any(|(_, waiting)| match waiting {
                Waiting::Threads(ids) => {
                    blocking && sender.is_some_and(|sender| ids.iter().any(|id| id == sender))
                }
                Waiting::Mail { filter, seen } => {
                    !mail["id"]
                        .as_str()
                        .is_some_and(|id| seen.iter().any(|seen| seen == id))
                        && filter.accepts(mail)
                }
                Waiting::Answer { question, .. } => mail["inReplyTo"] == question.as_str(),
            })
    }

    /// Whether `caller` is blocked in a `thread wait` on all of `members`.
    pub(super) fn wait_covers_threads(&self, caller: &str, members: &[String]) -> bool {
        self.waits
            .live
            .lock()
            .unwrap()
            .values()
            .any(|(thread, waiting)| {
                thread == caller
                    && matches!(waiting, Waiting::Threads(ids)
                        if members.iter().all(|member| ids.contains(member)))
            })
    }
}

/// The questions that lead from `start` to `goal`, each asked by a thread that
/// is blocked until it is answered.
fn chain(live: &HashMap<u64, (String, Waiting)>, start: &str, goal: &str) -> Option<Vec<Edge>> {
    let mut paths: Vec<Vec<Edge>> = vec![Vec::new()];
    let mut visited = HashSet::from([start.to_owned()]);
    while let Some(path) = paths.pop() {
        let at = path.last().map_or(start, |edge| edge.to.as_str());
        for (from, waiting) in live.values() {
            let Waiting::Answer { to, question } = waiting else {
                continue;
            };
            if from != at {
                continue;
            }
            let mut longer = path.clone();
            longer.push(Edge {
                from: from.clone(),
                to: to.clone(),
                question: question.clone(),
            });
            if to == goal {
                return Some(longer);
            }
            if visited.insert(to.clone()) {
                paths.push(longer);
            }
        }
    }
    None
}

/// Results a `thread wait` returns with their text.
const MAX_RESULTS: i64 = 20;

/// What a returning `thread wait` of `caller` adds to the members' `states`:
/// the questions they, and its other direct children, are blocked on, and the
/// results they mailed. All of it is marked shown, in one transaction, so it
/// reaches the caller once; a question it was shown before is only named. A
/// delegate wake on members that have all settled is dropped: it would repeat
/// this answer.
pub(super) fn collect(
    conn: &Connection,
    caller: &str,
    states: &[Value],
) -> Result<Vec<(&'static str, Value)>> {
    let tx = conn.unchecked_transaction()?;
    let now = now_rfc3339();
    let mut askers: Vec<(String, Option<String>)> = states
        .iter()
        .filter_map(|state| {
            Some((
                state["threadId"].as_str()?.to_owned(),
                state["name"].as_str().map(str::to_owned),
            ))
        })
        .collect();
    let members = askers.len();
    {
        let mut stmt = tx.prepare(
            "SELECT id,agent_name FROM threads WHERE parent_thread_id=?1 AND closed_at IS NULL",
        )?;
        let children = stmt
            .query_map([caller], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<(String, Option<String>)>, _>>()?;
        for child in children {
            if !askers.iter().any(|(id, _)| *id == child.0) {
                askers.push(child);
            }
        }
    }
    for member in super::remote::records(&tx)? {
        if member.active_child_of(&member.device_id, caller) {
            if let Some(id) = member.thread_id {
                if !askers.iter().any(|(asker, _)| *asker == id) {
                    askers.push((id, member.name));
                }
            }
        }
    }
    let mut questions = Vec::new();
    for (index, (asker, name)) in askers.iter().enumerate() {
        // A member that settled blocks on nothing; what it left is mail.
        if states
            .get(index)
            .is_some_and(|state| state["state"] != "blocked")
        {
            continue;
        }
        for question in open_questions_to(&tx, caller, asker)? {
            let outside = index >= members;
            // Another child's question is added only when it is news and that
            // child is blocked in `thread ask`.
            if outside && (question.shown || question.expires_at.is_none()) {
                continue;
            }
            let id = &question.id;
            let mut entry = json!({
                "id": id, "threadId": asker, "name": name, "subject": question.subject,
                "answerCommand": answer_command(question.reply_to.as_deref().or(name.as_deref()).unwrap_or(asker), id),
            });
            if let Some(expires) = &question.expires_at {
                entry["expiresAt"] = json!(expires);
            }
            if outside {
                entry["notWaitedFor"] = json!(true);
            }
            if question.shown {
                entry["shownBefore"] = json!(true);
                entry["readCommand"] = json!(format!("pockymoe inbox read {id}"));
            } else {
                entry["text"] = json!(clip(&question.text, 4000));
                entry["textLength"] = json!(question.text.chars().count());
                inbox::mark_shown(&tx, caller, id, &now)?;
                tx.execute(
                    "DELETE FROM kv WHERE key=?1",
                    [format!("cli:ask:{caller}:{id}")],
                )?;
            }
            questions.push(entry);
        }
    }
    let settled: Vec<&Value> = states
        .iter()
        .filter(|state| state["settled"] == true && state["state"] != "blocked")
        .collect();
    let mut results = Vec::new();
    for state in &settled {
        let Some(member) = state["threadId"].as_str() else {
            continue;
        };
        let mail = {
            let mut stmt = tx.prepare(
                "SELECT value FROM kv WHERE key GLOB ?1
                   AND json_extract(value,'$.fromThreadId')=?2
                   AND json_extract(value,'$.kind')='result'
                   AND json_extract(value,'$.acknowledgedAt') IS NULL
                   AND json_extract(value,'$.supersededBy') IS NULL
                   AND json_extract(value,'$.fromProject') IS NULL
                   AND json_extract(value,'$.readAt') IS NULL
                   AND json_extract(value,'$.promptedAt') IS NULL
                 ORDER BY json_extract(value,'$.createdAt') LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(
                    params![
                        format!("cli:inbox:{caller}:*"),
                        member,
                        MAX_RESULTS - results.len() as i64
                    ],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows
        };
        let closing = state["lastTurn"]["closingMessage"].as_str();
        for raw in mail {
            let mail: Value = serde_json::from_str(&raw)?;
            let id = mail["id"].as_str().unwrap_or_default();
            let text = mail["text"].as_str().unwrap_or_default();
            let mut entry = json!({
                "id": id, "threadId": member, "name": state["name"], "subject": mail["subject"],
                "inReplyTo": mail["inReplyTo"],
            });
            // Queued assignments can finish before a single wait. Only fold
            // notifications for the exact turn reported in lastTurn.
            let duplicate = if let Some(turn) = mail["turnId"].as_str() {
                entry["turnId"] = json!(turn);
                state["lastTurn"]["turnId"] == turn
            } else {
                closing.is_some_and(|closing| closing.trim() == text.trim())
            };
            if duplicate {
                entry["sameAsClosingMessage"] = json!(true);
            } else {
                entry["text"] = json!(clip(text, 4000));
                entry["textLength"] = json!(text.chars().count());
            }
            inbox::mark_shown(&tx, caller, id, &now)?;
            results.push(entry);
        }
    }
    let done: Vec<&str> = settled
        .iter()
        .filter_map(|state| state["threadId"].as_str())
        .collect();
    drop_delegate_wakes(&tx, caller, &done)?;
    tx.commit()?;
    let mut found = Vec::new();
    if !questions.is_empty() {
        found.push(("questions", json!(questions)));
    }
    if !results.is_empty() {
        found.push(("results", json!(results)));
        found.push((
            "acknowledge",
            json!("`questions` and `results` are marked read. Acknowledge a result once you have handled it: `pockymoe inbox ack ID...`."),
        ));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::InteractionState;
    use serde_json::json;

    #[test]
    fn a_mutual_ask_is_found_through_others_and_only_while_it_lasts() {
        let state = InteractionState::default();
        let a = state.wait_on_answer("a", "b", "q1").ok().unwrap();
        let _b = state.wait_on_answer("b", "c", "q2").ok().unwrap();
        // A thread can be waited for by many without a cycle.
        let _d = state.wait_on_answer("d", "b", "q3").ok().unwrap();
        let found = state.wait_on_answer("c", "a", "q4").err().unwrap();
        assert_eq!(
            found
                .iter()
                .map(|e| e.question.as_str())
                .collect::<Vec<_>>(),
            ["q1", "q2"]
        );
        assert_eq!(found.last().unwrap().to, "c");
        drop(a);
        assert!(state.wait_on_answer("c", "a", "q4").is_ok());
    }

    #[test]
    fn a_wait_covers_only_what_it_would_return() {
        let state = InteractionState::default();
        let question = json!({"id":"q","fromThreadId":"r1","kind":"question"});
        let progress = json!({"id":"s","fromThreadId":"r1","kind":"status"});
        {
            let _wait = state.wait_on_threads("lead", &["r1".into(), "r2".into()]);
            assert!(state.wait_covers_mail("lead", &question));
            assert!(!state.wait_covers_mail("lead", &progress));
            assert!(!state.wait_covers_mail("other", &question));
            assert!(state.wait_covers_threads("lead", &["r2".into()]));
            assert!(!state.wait_covers_threads("lead", &["r3".into()]));
        }
        assert!(!state.wait_covers_mail("lead", &question), "it ended");
        let filter = MailFilter {
            kinds: vec!["question".into()],
            ..Default::default()
        };
        let _wait = state.wait_on_mail("lead", &filter, &["old".into()]);
        assert!(state.wait_covers_mail("lead", &question));
        assert!(!state.wait_covers_mail("lead", &progress));
        assert!(!state.wait_covers_mail("lead", &json!({"id":"old","kind":"question"})));
        // Another account's mail never satisfies an unfiltered wait.
        assert!(!state.wait_covers_mail(
            "lead",
            &json!({"id":"p","kind":"question","fromThreadId":"project:d/t","fromProject":{}})
        ));
    }
}
