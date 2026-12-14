use super::tests::state_with_relay_url;
use super::*;
use crate::owner_trust::tests::{decoded, encrypted, encrypted_with_key};
use pockymoe_runtime::source_control::SourceControlWorkerMetrics;
use std::sync::atomic::Ordering;

async fn assert_scans(state: &Supervisor, scans: u64) {
    // Let Tokio deliver the timer tick after advancing the paused clock.
    for _ in 0..100 {
        tokio::task::yield_now().await;
        if state.source_control_worker_metrics().scans >= scans {
            break;
        }
    }
    assert_eq!(
        state.source_control_worker_metrics(),
        SourceControlWorkerMetrics {
            starts: 1,
            active: 1,
            scans,
        }
    );
}

#[tokio::test(start_paused = true)]
async fn local_plain_and_encrypted_dispatch_share_routes_and_one_worker_per_device() {
    let (_a, first) = state_with_relay_url("http://127.0.0.1:1");
    let (_b, second) = state_with_relay_url("http://127.0.0.1:1");
    first.relay_connected.store(true, Ordering::SeqCst);
    let mut a = HttpApp::new(first.clone(), 0).unwrap();
    let mut b = HttpApp::new(second.clone(), 0).unwrap();
    let a_calls = a.track_requests();
    let b_calls = b.track_requests();
    let extra = crate::router(first.clone());
    drop(crate::router(second.clone()));
    tokio::time::advance(Duration::from_millis(1)).await;
    for state in [&first, &second] {
        assert_scans(state, 1).await;
    }
    for (app, expected) in [(&a, true), (&b, false)] {
        let local = app
            .router()
            .oneshot(
                axum::http::Request::get("/healthz")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(local.status(), 200);
        let plain = forward_request(app, json!({"method":"GET","path":"/healthz"}), None).await;
        let body: Value = serde_json::from_str(plain["body"].as_str().unwrap()).unwrap();
        assert_eq!(body["relayConnected"], expected);
        let (request, key, aad) = encrypted(app.state(), "GET", "/healthz", Value::Null, None);
        let (status, body) = decoded(forward_request(app, request, None).await, &key, &aad);
        assert_eq!(status, 200);
        assert_eq!(body["relayConnected"], expected);
    }
    assert_eq!(a_calls.load(Ordering::Relaxed), 3);
    assert_eq!(b_calls.load(Ordering::Relaxed), 3);
    for scans in 2..=4 {
        tokio::time::advance(Duration::from_secs(120)).await;
        assert_scans(&first, scans).await;
        assert_scans(&second, scans).await;
    }
    let weak = Arc::downgrade(&first);
    drop((extra, a, first));
    tokio::task::yield_now().await;
    assert!(weak.upgrade().is_none());
    tokio::time::advance(Duration::from_secs(120)).await;
    assert_scans(&second, 5).await;
}

#[tokio::test]
async fn shared_router_rechecks_profile_grants_for_each_encrypted_request() {
    let d = crate::profiles::tests::device().await;
    let app = HttpApp::new(d.state.clone(), 0).unwrap();
    let profile = || async {
        let (req, key, aad) = encrypted_with_key(
            &d.state,
            "GET",
            "/api/profile",
            Value::Null,
            Some(&d.bob),
            &d.bob_key,
        );
        decoded(forward_request(&app, req, None).await, &key, &aad)
    };
    let (status, body) = profile().await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["userId"], "recipient");
    let mut grant = d.bob_grant.clone();
    grant.own_profile = false;
    grant.version = 1;
    crate::profiles::tests::put_grant(&d, &grant).await;
    let (status, body) = profile().await;
    assert_eq!(status, 403);
    assert_eq!(body["code"], "profile_required");
}

#[tokio::test(start_paused = true)]
#[ignore = "100,000 forwards for the tunnel lifecycle stress check"]
async fn hundred_thousand_forwards_keep_one_worker() {
    let (_dir, state) = state_with_relay_url("http://127.0.0.1:1");
    let mut app = HttpApp::new(state.clone(), 0).unwrap();
    let calls = app.track_requests();
    tokio::time::advance(Duration::from_millis(1)).await;
    assert_scans(&state, 1).await;
    for batch in 1..=4 {
        for _ in 0..25_000 {
            let response =
                forward_request(&app, json!({"method":"GET","path":"/api/version"}), None).await;
            assert_eq!(response["statusCode"], 200);
        }
        assert_eq!(calls.load(Ordering::Relaxed), batch * 25_000);
        tokio::time::advance(Duration::from_secs(120)).await;
        assert_scans(&state, batch as u64 + 1).await;
    }
}

#[tokio::test]
async fn cancelling_serve_drops_the_listener_tunnel_and_supervisor() {
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (dir, state) = state_with_relay_url(&format!("ws://{}", relay.local_addr().unwrap()));
    state.set_git_tools(pockymoe_runtime::source_control::git_state::GitTools::new(
        dir.path().join("home"),
        "gh",
    ));
    let weak = Arc::downgrade(&state);
    let serving = tokio::spawn(crate::serve(state.clone()));
    let (tcp, _) = tokio::time::timeout(Duration::from_secs(5), relay.accept())
        .await
        .unwrap()
        .unwrap();
    let _socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
    assert_eq!(state.source_control_worker_metrics().active, 1);
    drop(state);
    serving.abort();
    assert!(serving.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(3), async {
        while weak.strong_count() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a background task retained the Supervisor");
}

#[tokio::test]
async fn outbound_tunnel_disables_nagle() {
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let handshake = format!("ws://{}/supervisor/tunnel", relay.local_addr().unwrap())
        .into_client_request()
        .unwrap();
    let (client, _server) = tokio::join!(connect_tunnel(handshake), async {
        let (socket, _) = relay.accept().await.unwrap();
        tokio_tungstenite::accept_async(socket).await.unwrap()
    });
    let socket = client.unwrap();
    let tokio_tungstenite::MaybeTlsStream::Plain(tcp) = socket.get_ref() else {
        panic!("expected a plain loopback connection");
    };
    assert!(tcp.nodelay().unwrap());
}
