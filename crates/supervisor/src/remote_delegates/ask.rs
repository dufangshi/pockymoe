//! `thread ask` to a thread on another device. The question goes as passive
//! mail through the ordinary delivery (and its outbox); the wait is for one
//! recorded question and one recorded thread, and ends as answered, timed out,
//! refused or unconfirmed (docs/cross-device-peer.zh.md §18).
use super::caller_of;
use crate::{peer_api, peer_send, peer_shared};
use anyhow::{ensure, Context, Result};
use pockymoe_runtime::{
    interaction::{clamp_ask_wait, RemoteSender},
    Supervisor,
};
use serde_json::{json, Value};
use std::{sync::Arc, time::Instant};
use uuid::Uuid;

const DECIDE: &str = "Decide from what you know and what you are already authorized to do, and continue. Anything that needs explicit approval still has to wait for that approval.";
const GO_ON: &str = "Continue your task now; do not ask again or hand the work over. Say in your result what you decided without an answer. An answer that still comes is additional information in your inbox.";

pub(super) async fn run(
    state: &Arc<Supervisor>,
    caller: Option<&str>,
    input: &Value,
    device: &str,
    thread: &str,
) -> Result<Value> {
    let asker = caller_of(caller, input, "asking")?;
    let me = state.get_thread(asker)?;
    let subject = input["subject"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("thread ask requires --subject")?;
    let text = input["text"]
        .as_str()
        .context("thread ask requires --text or --text-file")?;
    let request_id = match input["clientRequestId"].as_str() {
        Some(id) => {
            ensure!(!id.is_empty() && id.len() <= 128, "invalid clientRequestId");
            id.to_owned()
        }
        None => format!("ask-{}", Uuid::new_v4()),
    };
    let parent = me.parent_thread_id.is_none()
        && state
            .remote_lineage(asker)?
            .as_ref()
            .and_then(|l| l.parent())
            .is_some_and(|p| p.is(device, thread));
    let started = Instant::now();
    let ask = state.begin_remote_ask(
        asker,
        &request_id,
        device,
        thread,
        parent,
        clamp_ask_wait(input["timeoutSeconds"].as_u64()),
    )?;
    if ask.question_id.is_none()
        && ask.outcome.is_none()
        && !peer_send::outboxed(state, asker, &request_id)?
    {
        peer_api::note_contact(state, device, asker)?;
        let mut request = json!({
            "operation":"send","threadId":thread,"fromThreadId":asker,"text":text,
            "subject":subject,"kind":"question","delivery":"inbox","notifyDelivery":"inbox",
            "clientRequestId":request_id,"ask":true,
        });
        if parent {
            request["askExpiresAt"] = json!(ask.expires_at);
        }
        match peer_send::send(state, device.to_owned(), request).await {
            // Kept for later: the wait goes on, and learns of its delivery.
            Ok(receipt) if receipt["delivery"] == "outboxed" => {}
            Ok(receipt) => state.remote_ask_delivered(asker, &request_id, &receipt)?,
            Err(error) => {
                let error = peer_shared::explain(state, Some(asker), error);
                state.remote_ask_refused(asker, &request_id, &error.to_string())?;
            }
        }
    }
    let ask = state.wait_remote_ask(asker, &request_id).await?;
    let delivery = ask.prompt_delivery.clone().unwrap_or_else(|| json!({}));
    let mut result = json!({
        "threadId": thread,
        "deviceId": device,
        "questionId": ask.question_id,
        "promptDelivery": delivery["promptDelivery"],
        "waitedSeconds": started.elapsed().as_secs(),
        "answered": false,
    });
    if !delivery["promptDeliveryNote"].is_null() {
        result["promptDeliveryNote"] = delivery["promptDeliveryNote"].clone();
    }
    match (ask.outcome.as_deref(), &ask.question_id) {
        (Some("answered"), _) => {
            let reply = ask.reply_id.context("the answer was not recorded")?;
            result["answered"] = json!(true);
            result["reply"] = state
                .take_mail(asker, &reply)
                .unwrap_or_else(|_| json!({"id":reply}));
            result["next"] = json!(format!(
                "Act on the answer. It is marked read, not acknowledged: `pockymoe inbox ack {reply}` once handled."
            ));
        }
        (Some("refused"), _) => {
            result["refused"] = json!(true);
            result["error"] = json!(ask.error);
            result["message"] = json!(format!(
                "The other device refused the question, so nobody there saw it. {DECIDE}"
            ));
            result["next"] = json!("Continue your task now. Say in your result that the question could not be asked, and why.");
        }
        (_, None) => {
            result["timedOut"] = json!(true);
            // Different from silence: the other thread may never have seen it.
            result["deliveryUnconfirmed"] = json!(true);
            result["message"] = json!(format!(
                "The other device did not confirm the question in time, so it is not known whether the thread there ever got it. {DECIDE}"
            ));
            result["next"] = json!(GO_ON);
        }
        (_, Some(_)) if parent => {
            result["timedOut"] = json!(true);
            result["message"] = json!(format!(
                "Your parent thread did not reply in time. {DECIDE}"
            ));
            result["next"] = json!(GO_ON);
        }
        (_, Some(question)) => {
            result["timedOut"] = json!(true);
            result["next"] = json!(format!(
                "No answer yet. The question stays open in the recipient's inbox. Wait again with `pockymoe inbox wait --in-reply-to {question} --timeout 600` (or rerun this ask with the same --request-id), or register `pockymoe inbox wait --in-reply-to {question} --wake` and end your turn."
            ));
        }
    }
    Ok(result)
}

/// A question from the outbox was delivered, or given up.
pub(crate) fn outbox_settled(state: &Supervisor, request: &Value, result: Result<&Value, &str>) {
    if request["ask"] != true {
        return;
    }
    let (Some(asker), Some(id)) = (
        request["fromThreadId"].as_str(),
        request["clientRequestId"].as_str(),
    ) else {
        return;
    };
    let noted = match result {
        Ok(receipt) => state.remote_ask_delivered(asker, id, receipt),
        Err(error) => state.remote_ask_refused(asker, id, error),
    };
    if let Err(error) = noted {
        tracing::warn!(%error, "could not record what became of a question");
    }
}

/// Mail from another device that answers something: judges it against the
/// question here and tells the sender when it came too late.
pub(crate) fn arrived(
    state: &Supervisor,
    thread: &str,
    input: &Value,
    sender: &RemoteSender,
    receipt: &mut Value,
) -> Result<()> {
    let (Some(question), Some(reply)) =
        (input["inReplyTo"].as_str(), receipt["messageId"].as_str())
    else {
        return Ok(());
    };
    if let Some(Value::Object(notes)) =
        state.remote_reply_arrived(thread, question, reply, sender)?
    {
        receipt.as_object_mut().unwrap().extend(notes);
    }
    Ok(())
}
