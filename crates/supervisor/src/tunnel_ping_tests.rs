//! How often a relayed Web socket checks its browser, and that a revocation
//! still ends it at the next message (docs/account-key-trust.md).
use super::*;
use crate::owner_trust::{
    tests::{decoded, encrypted, live_owner},
    VALID_CHECKS,
};

async fn next(output: &mut mpsc::Receiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(2), output.recv())
        .await
        .expect("a frame")
        .expect("open")
}

fn checks() -> usize {
    VALID_CHECKS.with(|checks| checks.get())
}

#[tokio::test]
async fn a_relayed_ping_checks_its_browser_once_and_a_revocation_closes_the_next_one() {
    let (_dir, state) = super::tests::state_with_relay_url("http://127.0.0.1:1");
    let owner = live_owner(&state);
    let (request, key, aad) = encrypted(
        &state,
        "POST",
        "/api/transport/session",
        Value::Null,
        Some(&owner),
    );
    let (status, body) = decoded(forward_local(&state, request, None).await, &key, &aad);
    assert_eq!(status, 200);
    let transport = crate::secure_transport::transport(&state).unwrap();
    let channel = transport
        .session(body["channelId"].as_str().unwrap())
        .unwrap();
    let browser = channel.client_view();
    let (outgoing, mut output) = mpsc::channel();
    let mut clients = HashMap::new();
    connect_relay_client(
        state.clone(),
        &mut clients,
        &outgoing,
        "web".into(),
        Some(channel.id()),
    );
    let connected = next(&mut output).await;
    assert_eq!(
        browser.open(&connected["payload"]).unwrap()["type"],
        "supervisor.connected"
    );
    // The first of the bridge's 5-second checks runs at once.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let ping = |at: &str| {
        json!({"type":"relay.client.message","clientId":"web",
            "payload":browser.seal(&json!({"type":"supervisor.ping","timestamp":at})).unwrap()})
    };

    for at in ["one", "two"] {
        let before = checks();
        handle_relay_message(state.clone(), &mut clients, &outgoing, ping(at));
        let pong = next(&mut output).await;
        assert_eq!(pong["type"], "relay.server.message");
        let pong = browser.open(&pong["payload"]).unwrap();
        assert_eq!(pong["type"], "supervisor.pong");
        assert_eq!(pong["payload"]["requestTimestamp"], at);
        assert_eq!(checks() - before, 1, "one browser check per ping");
    }

    // Revoked by a path that does not close the channel itself: the next
    // ping is refused, the client closed, and no pong is sent.
    state
        .db
        .with(|c| {
            c.execute(
                "INSERT INTO account_revocations(account_key_id,kind,subject_id,revocation_json) VALUES(?1,'browser',?2,'{}')",
                rusqlite::params![owner.account_key_id, owner.browser_id],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(channel.alive());
    handle_relay_message(state.clone(), &mut clients, &outgoing, ping("three"));
    assert!(!clients.contains_key("web"));
    assert_eq!(
        next(&mut output).await,
        json!({"type":"relay.client.close","clientId":"web"})
    );
    let late = tokio::time::timeout(Duration::from_millis(200), output.recv()).await;
    assert!(
        late.is_err()
            || late
                .as_ref()
                .unwrap()
                .as_ref()
                .is_none_or(|frame| frame["type"] != "relay.server.message"),
        "no frame reaches a revoked browser: {late:?}"
    );
}

#[tokio::test]
async fn a_relayed_session_still_checks_its_browser_for_every_event() {
    let (_dir, state) = super::tests::state_with_relay_url("http://127.0.0.1:1");
    let owner = live_owner(&state);
    let (request, key, aad) = encrypted(
        &state,
        "POST",
        "/api/transport/session",
        Value::Null,
        Some(&owner),
    );
    let (_, body) = decoded(forward_local(&state, request, None).await, &key, &aad);
    let transport = crate::secure_transport::transport(&state).unwrap();
    let channel = transport
        .session(body["channelId"].as_str().unwrap())
        .unwrap();
    let browser = channel.client_view();
    let (outgoing, mut output) = mpsc::channel();
    let mut clients = HashMap::new();
    connect_relay_client(
        state.clone(),
        &mut clients,
        &outgoing,
        "web".into(),
        Some(channel.id()),
    );
    browser.open(&next(&mut output).await["payload"]).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    // What the device sent meanwhile; the browser opens frames in order.
    while let Ok(Some(frame)) = tokio::time::timeout(Duration::from_millis(50), output.recv()).await
    {
        browser.open(&frame["payload"]).unwrap();
    }
    let event = || pockymoe_protocol::ThreadEventEnvelope {
        event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
        thread_id: "t".into(),
        timestamp: now_rfc3339(),
        payload: json!({"reason":"test"}),
    };
    let before = checks();
    state.bus.emit(event());
    let frame = next(&mut output).await;
    assert_eq!(
        browser.open(&frame["payload"]).unwrap()["type"],
        "thread.updated"
    );
    assert_eq!(checks() - before, 1, "one browser check per event");

    state
        .db
        .with(|c| {
            c.execute(
                "INSERT INTO account_revocations(account_key_id,kind,subject_id,revocation_json) VALUES(?1,'browser',?2,'{}')",
                rusqlite::params![owner.account_key_id, owner.browser_id],
            )?;
            Ok(())
        })
        .unwrap();
    state.bus.emit(event());
    assert_eq!(
        next(&mut output).await,
        json!({"type":"relay.client.close","clientId":"web"}),
        "the event is not delivered; the connection ends"
    );
}
