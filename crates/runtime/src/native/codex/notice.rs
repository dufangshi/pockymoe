//! Collaboration notices during a native Codex turn: `turn/steer` adds the text
//! to the turn's input, which Codex reads at its next model request.
use super::{native_raw, CodexRuntime};
use crate::actor::NoticeInsertion;
use serde_json::{json, Value};
use std::time::Duration;

const ANSWER_WITHIN: Duration = Duration::from_secs(5);

impl CodexRuntime {
    /// The native ID of the running turn. Codex checks it (`expectedTurnId`),
    /// so a turn that ended meanwhile refuses the notice.
    pub(super) async fn open_notice_slot(&self, id: &str) -> Option<String> {
        let running = self.session(id).ok()?.active.read().unwrap().clone()?;
        let command = self
            .command
            .clone()
            .or_else(|| std::env::var("CODEX_COMMAND").ok())
            .unwrap_or_else(|| "codex".into());
        crate::native::notice::CODEX
            .covers(&command)
            .await
            .then_some(running)
    }

    pub(super) async fn steer_notice(&self, id: &str, slot: &str, text: &str) -> NoticeInsertion {
        let session = match self.session(id) {
            Ok(session) => session,
            Err(error) => return NoticeInsertion::Refused(error.to_string()),
        };
        let request = session.request(
            "turn/steer",
            json!({"threadId":native_raw(id),"expectedTurnId":slot,"input":[{"type":"text","text":text}]}),
        );
        match tokio::time::timeout(ANSWER_WITHIN, request).await {
            // Taken, but by a turn other than the one it was for.
            Ok(Ok(answer)) if answer["turnId"].as_str().is_some_and(|turn| turn != slot) => {
                NoticeInsertion::Uncertain("Codex put the notice into another turn".into())
            }
            Ok(Ok(_)) => NoticeInsertion::Inserted,
            // Codex's own error object: it did not take the message.
            Ok(Err(error)) if refusal(&error.to_string()) => {
                NoticeInsertion::Refused(error.to_string())
            }
            Ok(Err(error)) => NoticeInsertion::Uncertain(error.to_string()),
            Err(_) => NoticeInsertion::Uncertain("Codex did not answer turn/steer".into()),
        }
    }
}

fn refusal(error: &str) -> bool {
    serde_json::from_str::<Value>(error).is_ok_and(|error| error["code"].is_i64())
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::{input, runtime, turn};
    use crate::actor::{AgentRuntime, EventBus, NoticeInsertion};
    use std::{sync::Arc, time::Duration};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn a_notice_joins_only_the_turn_it_names_on_a_checked_version() {
        let (dir, runtime) = runtime();
        let mut runtime = Arc::into_inner(runtime).unwrap();
        let server = runtime.command.clone().unwrap();
        for (version, takes) in [("0.177.0", false), ("0.178.0", true)] {
            runtime.command = Some(crate::native::notice::versioned(
                dir.path(),
                &format!("codex-cli {version}"),
                &server,
            ));
            let shared = Arc::new(runtime);
            let id = shared
                .start_session(input())
                .await
                .unwrap()
                .provider_session_id;
            assert_eq!(shared.notice_slot(&id, "pockymoe-turn").await, None);
            let (runner, session) = (shared.clone(), id.clone());
            let task = tokio::spawn(async move {
                runner
                    .start_turn(
                        turn(&session, "wait"),
                        EventBus::new(),
                        CancellationToken::new(),
                    )
                    .await
            });
            let native = async {
                while shared
                    .session(&id)
                    .unwrap()
                    .active
                    .read()
                    .unwrap()
                    .is_none()
                {
                    tokio::task::yield_now().await;
                }
            };
            tokio::time::timeout(Duration::from_secs(10), native)
                .await
                .unwrap();
            let slot = shared.notice_slot(&id, "pockymoe-turn").await;
            assert_eq!(slot.as_deref(), takes.then_some("native-turn"), "{version}");
            if takes {
                assert!(matches!(
                    shared.insert_notice(&id, "native-turn", "elsewhere").await,
                    NoticeInsertion::Uncertain(_)
                ));
                let other = shared.insert_notice(&id, "earlier-turn", "notice").await;
                assert!(
                    matches!(&other, NoticeInsertion::Refused(why) if why.contains("no active turn")),
                    "{other:?}"
                );
                assert_eq!(
                    shared.insert_notice(&id, "native-turn", "notice").await,
                    NoticeInsertion::Inserted
                );
            } else {
                shared.interrupt(&id, "pockymoe-turn").await.unwrap();
            }
            tokio::time::timeout(Duration::from_secs(10), task)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(shared.notice_slot(&id, "pockymoe-turn").await, None);
            shared.release_session(&id).await.unwrap();
            runtime = unshared(shared).await;
        }
    }

    async fn unshared<T>(mut shared: Arc<T>) -> T {
        for _ in 0..500 {
            match Arc::try_unwrap(shared) {
                Ok(value) => return value,
                Err(still) => shared = still,
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the runtime is still in use");
    }
}
