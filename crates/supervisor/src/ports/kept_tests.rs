//! Kept mappings and durable guest links: a port that changes hands never
//! shows the next service, and access never grows or comes back by itself.
use super::lifecycle::{current, probe, verify_listener};
use super::*;
use crate::preview_cli::run;

const LOCAL: MappingAuthority<'static> = MappingAuthority::Local;
const NO_END: Terms = Terms::Declared(None);

fn relay(state: &Supervisor, device: &str, grants: bool) {
    let (connection, _outbound) = crate::peer_link::tests::connected(state, device);
    connection.connected(Some(crate::peer_link::RelayIdentity {
        device_id: device.into(),
        device_name: "Device".into(),
        port_preview_base_url: Some("https://preview.example.test".into()),
        preview_sharing: true,
        preview_grants: grants,
        public_base_url: Some("https://remote.example.test".into()),
        owner_name: None,
    }));
    state
        .relay_connected
        .store(true, std::sync::atomic::Ordering::SeqCst);
}

fn fixture() -> (tempfile::TempDir, Arc<Supervisor>) {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
    relay(&state, "device", true);
    (dir, state)
}

/// An HTTP service on a loopback port, stopped when dropped.
struct App(tokio::task::JoinHandle<()>, u16);
impl App {
    async fn on(port: u16) -> Self {
        let mut tries = 0;
        let socket = loop {
            match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(socket) => break socket,
                Err(error) if tries == 50 => panic!("{error}"),
                Err(_) => tries += 1,
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        let port = socket.local_addr().unwrap().port();
        let task =
            tokio::spawn(async move { axum::serve(socket, axum::Router::new()).await.unwrap() });
        Self(task, port)
    }
    async fn stop(self) -> u16 {
        self.0.abort();
        let _ = self.0.await;
        self.1
    }
}

fn state_of(state: &Supervisor, id: &str) -> Value {
    view(state, &current(state, id).unwrap())
}

/// A Supervisor restart keeps the database and loses every observation.
fn restart(state: &Supervisor, id: &str) {
    lifecycle::forget(state, id);
}

async fn kept(state: &Supervisor, port: u16, thread: Option<&str>) -> Mapping {
    let mapping = create_local_mapping(state, port, "site", thread).unwrap();
    assert!(promote(state, &mapping, LOCAL).await.unwrap());
    probe(state, &mapping).await.unwrap().unwrap()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_kept_address_never_shows_the_next_service_until_someone_confirms_it() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let port = app.1;
    let mapping = kept(&state, port, Some("thread")).await;
    let id = mapping.id.clone();
    let shared = share(&state, &mapping, &json!({"mode":"public"}), NO_END, LOCAL)
        .await
        .unwrap();
    let url = shared["sharing"]["url"].clone();
    assert_eq!(state_of(&state, &id)["active"], true);

    app.stop().await;
    probe(&state, &mapping).await.unwrap().unwrap();
    assert_eq!(state_of(&state, &id)["paused"]["reason"], "serviceStopped");
    assert_eq!(state_of(&state, &id)["active"], false);

    // Another service takes the port: neither private nor guest connections
    // reach it, before and after a restart that forgot the pause.
    let other = App::on(port).await;
    for _ in 0..2 {
        let saved = current(&state, &id).unwrap();
        assert!(verify_listener(&state, &saved).await.is_err());
        assert!(probe(&state, &saved).await.unwrap().is_some());
        let shown = state_of(&state, &id);
        assert_eq!(shown["paused"]["reason"], "serviceChanged");
        assert_eq!(shown["health"], "unreachable", "older clients know it");
        assert_eq!(shown["sharing"]["url"], url, "the address stays");
        restart(&state, &id);
    }

    // Looking changes nothing; confirming fits only what was shown.
    let saved = current(&state, &id).unwrap();
    let look = rebind(&state, &saved, None, LOCAL).await.unwrap();
    assert_eq!(look["confirmationRequired"], true);
    assert_eq!(look["restores"]["sharing"]["mode"], "public");
    assert_eq!(look["service"]["processes"][0]["pid"], std::process::id());
    assert!(verify_listener(&state, &saved).await.is_err());
    let token = look["confirm"].as_str().unwrap().to_owned();
    assert!(rebind(&state, &saved, Some("yes"), LOCAL).await.is_err());
    other.stop().await;
    let third = App::on(port).await;
    assert!(
        rebind(&state, &saved, Some(&token), LOCAL).await.is_err(),
        "the confirmation was for the service that is gone"
    );
    let look = rebind(&state, &saved, None, LOCAL).await.unwrap();
    let token = look["confirm"].as_str().unwrap().to_owned();
    share(&state, &saved, &json!({"mode":"private"}), NO_END, LOCAL)
        .await
        .unwrap();
    assert!(
        rebind(&state, &saved, Some(&token), LOCAL).await.is_err(),
        "the access that would return changed"
    );
    let look = rebind(&state, &saved, None, LOCAL).await.unwrap();
    let bound = rebind(&state, &saved, look["confirm"].as_str(), LOCAL)
        .await
        .unwrap();
    assert_eq!(bound["rebound"], true);
    assert_eq!(bound["id"], id);
    assert_eq!(bound["active"], true);
    assert!(verify_listener(&state, &current(&state, &id).unwrap())
        .await
        .is_ok());
    let again = rebind(&state, &saved, None, LOCAL).await.unwrap();
    assert_eq!(again["rebound"], false);
    third.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_replaced_service_gets_no_bytes_and_open_connections_end() {
    let relay_socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (_dir, state) = crate::tunnel::tests::state_with_relay_url(&format!(
        "http://{}",
        relay_socket.local_addr().unwrap()
    ));
    let app = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = app.local_addr().unwrap();
    let mapping = create_local_mapping(&state, address.port(), "site", None).unwrap();
    promote(&state, &mapping, LOCAL).await.unwrap();
    let (outgoing, mut frames) = crate::bounded_channel::channel();
    let connect = || {
        open(
            state.clone(),
            &json!({"mappingId":mapping.id,"ticket":Uuid::new_v4().to_string()}),
            &outgoing,
        )
    };
    connect();
    let (mut upstream, _) = app.accept().await.unwrap();
    let (tcp, _) = relay_socket.accept().await.unwrap();
    let _tunnel = tokio_tungstenite::accept_async(tcp).await.unwrap();
    drop(app);
    let other = tokio::net::TcpListener::bind(address).await.unwrap();
    connect();
    let frame = tokio::time::timeout(std::time::Duration::from_secs(5), frames.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (frame["type"].as_str(), frame["reason"].as_str()),
        (Some("preview.refused"), Some("paused"))
    );
    let (mut probed, _) = other.accept().await.unwrap();
    assert_eq!(probed.read(&mut [0; 1]).await.unwrap(), 0, "no byte sent");
    let mut byte = [0; 1];
    let ended = tokio::time::timeout(std::time::Duration::from_secs(2), upstream.read(&mut byte));
    assert_eq!(ended.await.unwrap().unwrap(), 0, "the old tunnel closed");
    assert_eq!(active_connections(&state, &mapping.id), 0);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_reused_socket_number_after_a_reboot_is_not_the_same_service() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let mapping = kept(&state, app.1, None).await;
    edit(&state, &mapping.id, |_, entry| {
        entry.listener_epoch = Some("an earlier boot".into());
        Ok(())
    })
    .unwrap();
    restart(&state, &mapping.id);
    let saved = current(&state, &mapping.id).unwrap();
    assert!(verify_listener(&state, &saved).await.is_err());
    assert_eq!(
        state_of(&state, &mapping.id)["paused"]["reason"],
        "serviceChanged"
    );
    app.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn promotion_keeps_identity_and_is_never_a_way_to_take_a_mapping() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let port = app.1;
    let create = json!({"operation":"previewCreate","port":port,"embed":true});
    let first = run(&state, &create, Some("a")).await.unwrap();
    assert_eq!(first["persistent"], false);
    let promote = json!({"operation":"previewPromote","target":port.to_string()});
    let long = json!({"operation":"previewCreateLongTerm","port":port});
    for input in [&promote, &long] {
        let error = run(&state, input, Some("b")).await.unwrap_err().to_string();
        assert!(error.starts_with("conflict: "), "{error}");
    }
    let done = run(&state, &promote, Some("a")).await.unwrap();
    assert_eq!((&done["id"], &done["url"]), (&first["id"], &first["url"]));
    assert_eq!(done["promoted"], true);
    assert_eq!(done["threadId"], "a");
    assert_eq!(done["sharing"]["mode"], "private");
    assert_eq!(done["embed"], true);
    for (input, caller) in [(&promote, Some("a")), (&promote, None)] {
        let again = run(&state, input, caller).await.unwrap();
        assert_eq!(again["promoted"], false);
        assert_eq!(again["id"], first["id"]);
    }
    // Once kept, creating the port again does not move it either, and the
    // refusal does not suggest it.
    for input in [
        create.clone(),
        json!({"operation":"previewStop","target":port.to_string()}),
        json!({"operation":"previewGrant","target":port.to_string(),"mode":"public","expiresInSeconds":null}),
        json!({"operation":"previewRebind","target":port.to_string()}),
    ] {
        let error = run(&state, &input, Some("b"))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("conflict: "), "{error}");
        assert!(!error.contains("preview create"), "{error}");
    }
    // The device owner manages it after the thread is gone, and keeps its holder.
    let renewed = run(&state, &create, None).await.unwrap();
    assert_eq!(renewed["id"], first["id"]);
    assert_eq!(
        (&renewed["threadId"], &renewed["persistent"]),
        (&json!("a"), &json!(true))
    );
    let listed = run(&state, &json!({"operation":"previewList"}), Some("a"))
        .await
        .unwrap();
    assert_eq!(listed["scope"], "thread");
    assert_eq!(listed["mappings"].as_array().unwrap().len(), 1);
    app.stop().await;
}

#[tokio::test]
async fn a_long_term_reservation_waits_five_minutes_for_its_service() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let port = app.stop().await;
    let create = json!({"operation":"previewCreateLongTerm","port":port});
    let made = run(&state, &create, None).await.unwrap();
    assert_eq!(made["persistent"], true);
    assert_eq!(made["forwarding"], "starting");
    let id = made["id"].as_str().unwrap().to_owned();
    edit(&state, &id, |_, entry| {
        entry.reserved_at = Some(crate::owner_trust::now() - 300_001);
        Ok(())
    })
    .unwrap();
    let app = App::on(port).await;
    let saved = current(&state, &id).unwrap();
    assert!(probe(&state, &saved).await.unwrap().is_some(), "it is kept");
    assert!(verify_listener(&state, &saved).await.is_err());
    assert_eq!(state_of(&state, &id)["paused"]["reason"], "notConfirmed");
    // Reserving again is the explicit step that lets the service in.
    let again = run(&state, &create, None).await.unwrap();
    assert_eq!(again["id"], id.as_str());
    probe(&state, &saved).await.unwrap().unwrap();
    assert_eq!(state_of(&state, &id)["forwarding"], "online");
    app.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn guest_links_have_the_declared_end_and_survive_a_restart() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let mapping = create_local_mapping(&state, app.1, "site", None).unwrap();
    let id = mapping.id.as_str();
    let guest = || guests::of(&state, &current(&state, id).unwrap());

    // An end eight hours away is no answer to a client that said nothing else.
    assert!(Terms::declared(&json!({"mode":"public"})).is_err());
    assert!(Terms::declared(&json!({"expiresInSeconds":5})).is_err());
    let day = Terms::declared(&json!({"expiresInSeconds":86400})).unwrap();
    let dated = share(&state, &mapping, &json!({"mode":"public"}), day, LOCAL)
        .await
        .unwrap();
    assert_eq!(dated["promoted"], false);
    assert_eq!(dated["persistent"], false);
    let end = dated["sharing"]["expiresAt"].as_i64().unwrap();
    assert!(end > crate::owner_trust::now() + 86_000_000);
    assert_eq!(dated["keptUntil"], end, "the address stays as long");

    let open = share(&state, &mapping, &json!({"mode":"public"}), NO_END, LOCAL)
        .await
        .unwrap();
    assert_eq!(open["promoted"], true);
    assert!(open["sharing"]["expiresAt"].is_null());
    assert_eq!(open["sharing"]["url"], dated["sharing"]["url"]);
    restart(&state, id);
    guests::drop_ended(&state);
    probe(&state, &mapping).await.unwrap().unwrap();
    assert_eq!(state_of(&state, id)["sharing"], open["sharing"]);

    // The Relay can check whose address it is, and repeats the revision.
    let sent = catalog(&state)[0]["guest"].clone();
    assert_eq!(
        sent["id"],
        pockymoe_protocol::preview::guest_id("device", sent["seed"].as_str().unwrap())
    );
    assert!(sent["expiresAt"].is_null());
    let first = guest().unwrap();
    let key = |guest: &guests::Guest| format!("{}:{}", guest.id, guest.revision.as_ref().unwrap());
    assert!(guests::admits(&state, id, &key(&first)));
    assert!(
        !guests::admits(&state, id, &first.id),
        "the revision is required"
    );

    // Another kind of access: another address, and the old one is dead.
    let secret = json!({"mode":"password","password":"a passphrase"});
    let locked = share(&state, &mapping, &secret, NO_END, LOCAL)
        .await
        .unwrap();
    assert_ne!(locked["sharing"]["url"], open["sharing"]["url"]);
    assert!(!guests::admits(&state, id, &key(&first)));
    let second = guest().unwrap();
    // A new passphrase keeps the address but ends what the old one opened.
    let other = json!({"mode":"password","password":"another passphrase"});
    let relocked = share(&state, &mapping, &other, NO_END, LOCAL)
        .await
        .unwrap();
    assert_eq!(relocked["sharing"]["url"], locked["sharing"]["url"]);
    assert!(!guests::admits(&state, id, &key(&second)));
    let third = guest().unwrap();
    assert_ne!(third.verifier, second.verifier);
    // Only a new date: the passphrase may be left out.
    share(&state, &mapping, &json!({"mode":"password"}), day, LOCAL)
        .await
        .unwrap();
    assert_eq!(guest().unwrap().verifier, third.verifier);
    for text in [
        state_of(&state, id).to_string(),
        json!(catalog(&state)).to_string(),
    ] {
        assert!(!text.contains("passphrase") && !text.contains("grantor"));
        assert!(!text.contains("listener") && !text.contains("homeDevice"));
    }

    // Ending access leaves the long-term mapping, and is final.
    let last = guest().unwrap();
    share(&state, &mapping, &json!({"mode":"private"}), NO_END, LOCAL)
        .await
        .unwrap();
    assert!(!guests::admits(&state, id, &key(&last)));
    assert_eq!(state_of(&state, id)["persistent"], true);
    assert!(catalog(&state)[0]["guest"].is_null());
    let reopened = share(&state, &mapping, &json!({"mode":"public"}), NO_END, LOCAL)
        .await
        .unwrap();
    assert_ne!(reopened["sharing"]["url"], open["sharing"]["url"]);
    assert!(
        share(&state, &mapping, &json!({"mode":"password"}), NO_END, LOCAL)
            .await
            .is_err(),
        "no passphrase to keep"
    );
    app.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_dated_link_keeps_a_temporary_mapping_only_until_its_end() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let port = app.1;
    let mapping = create_local_mapping(&state, port, "site", None).unwrap();
    let hour = Terms::Declared(Some(3600));
    share(&state, &mapping, &json!({"mode":"public"}), hour, LOCAL)
        .await
        .unwrap();
    app.stop().await;
    let other = App::on(port).await;
    for _ in 0..5 {
        assert!(probe(&state, &mapping).await.unwrap().is_some());
    }
    assert_eq!(
        state_of(&state, &mapping.id)["paused"]["reason"],
        "serviceChanged"
    );
    edit(&state, &mapping.id, |_, entry| {
        entry.guest.as_mut().unwrap().expires_at = Some(crate::owner_trust::now() - 1);
        Ok(())
    })
    .unwrap();
    // The address ends; it does not pass to the service that took the port.
    assert!(
        verify_listener(&state, &current(&state, &mapping.id).unwrap())
            .await
            .is_err()
    );
    assert!(snapshot(&state).is_empty());
    other.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_older_client_or_relay_never_gets_more_than_it_knows() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let mapping = create_local_mapping(&state, app.1, "site", None).unwrap();
    let id = mapping.id.as_str();
    let legacy = json!({"operation":"previewShare","target":id,"mode":"public"});
    let shared = run(&state, &legacy, None).await.unwrap();
    let left = shared["sharing"]["expiresAt"].as_i64().unwrap() - crate::owner_trust::now();
    assert!((28_700_000..=28_800_000).contains(&left));
    assert_eq!(shared["persistent"], false);
    let sent = catalog(&state)[0]["guest"].clone();
    assert!(sent.get("seed").is_none() && sent.get("revision").is_none());
    // That client said the link ends with the Supervisor.
    edit(&state, id, |_, entry| {
        entry.guest.as_mut().unwrap().run = Some("an earlier run".into());
        Ok(())
    })
    .unwrap();
    assert_eq!(state_of(&state, id)["sharing"]["mode"], "private");
    guests::drop_ended(&state);
    assert!(current(&state, id).unwrap().guest.is_none());

    // A Relay that cannot keep the link: refused, not shortened.
    relay(&state, "device", false);
    assert_eq!(state_of(&state, id)["sharing"]["durable"], false);
    for seconds in [Value::Null, json!(3600)] {
        let grant = json!({"operation":"previewGrant","target":id,"mode":"public","expiresInSeconds":seconds});
        let error = run(&state, &grant, None).await.unwrap_err().to_string();
        assert!(error.contains("Update the Relay"), "{error}");
    }
    assert!(current(&state, id).unwrap().guest.is_none());
    assert!(!current(&state, id).unwrap().persistent);
    app.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn access_ends_with_the_browser_the_account_or_the_device_that_granted_it() {
    let (_dir, state) = fixture();
    let owner = crate::owner_trust::tests::live_owner(&state);
    let app = App::on(0).await;
    let mapping = kept(&state, app.1, None).await;
    let id = mapping.id.as_str();
    let public = json!({"mode":"public"});
    for authority in [MappingAuthority::Tunnel(None)] {
        assert!(share(&state, &mapping, &public, NO_END, authority)
            .await
            .is_err());
        assert!(promote(&state, &mapping, authority).await.is_err());
        assert!(rebind(&state, &mapping, None, authority).await.is_err());
    }
    let web = MappingAuthority::Tunnel(Some(&owner));
    share(&state, &mapping, &public, NO_END, web).await.unwrap();
    crate::owner_trust::apply_revocations(
        &state,
        &[crate::owner_trust::tests::browser_revocation(&owner)],
    )
    .unwrap();
    let left = current(&state, id).unwrap();
    assert!(left.guest.is_none(), "the grant ended with its browser");
    assert!(left.persistent);

    share(&state, &mapping, &public, NO_END, LOCAL)
        .await
        .unwrap();
    crate::owner_trust::reset_account_trust(&state.config.database_url).unwrap();
    assert!(current(&state, id).unwrap().guest.is_none());

    share(&state, &mapping, &public, NO_END, LOCAL)
        .await
        .unwrap();
    relay(&state, "another device", true);
    assert!(probe(&state, &mapping).await.unwrap().is_some());
    assert_eq!(state_of(&state, id)["paused"]["reason"], "deviceChanged");
    assert!(verify_listener(&state, &current(&state, id).unwrap())
        .await
        .is_err());
    guests::drop_ended(&state);
    assert!(current(&state, id).unwrap().guest.is_none());
    let look = rebind(&state, &mapping, None, LOCAL).await.unwrap();
    assert_eq!(look["restores"]["sharing"]["mode"], "private");
    rebind(&state, &mapping, look["confirm"].as_str(), LOCAL)
        .await
        .unwrap();
    assert_eq!(state_of(&state, id)["forwarding"], "online");
    app.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_panel_on_a_kept_port_gets_its_own_address() {
    let (_dir, state) = fixture();
    let app = App::on(0).await;
    let port = app.1;
    let site = kept(&state, port, Some("thread")).await;
    app.stop().await;
    let panel_service = App::on(port).await;
    let panel = create_panel_mapping(&state, port, "panel", LOCAL).unwrap();
    assert_ne!(panel.id, site.id);
    assert!(promote(&state, &panel, LOCAL).await.is_err());
    assert!(
        share(&state, &panel, &json!({"mode":"public"}), NO_END, LOCAL)
            .await
            .is_err()
    );
    for mapping in [&site, &panel] {
        probe(&state, mapping).await.unwrap().unwrap();
    }
    let views: Vec<Value> = snapshot(&state).iter().map(|m| view(&state, m)).collect();
    assert_eq!(
        active_count(&state, &views),
        Some(1),
        "only the panel answers"
    );
    state
        .relay_connected
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(active_count(&state, &views), None, "unknown, not zero");
    panel_service.stop().await;
}

/// With the real service manager. Run on purpose:
/// `cargo test -p pockymoe-supervisor systemd_vouches -- --ignored`.
#[cfg(target_os = "linux")]
#[ignore = "starts and removes transient systemd user units"]
#[tokio::test]
async fn systemd_vouches_for_a_restarted_unit_and_not_for_another_one() {
    fn systemctl(args: &[&str]) {
        let status = std::process::Command::new("systemctl")
            .arg("--user")
            .args(args)
            .status();
        assert!(status.unwrap().success(), "{args:?}");
    }
    struct Unit(String);
    impl Unit {
        fn start(name: &str, port: u16, directory: &std::path::Path) -> Self {
            let unit = format!("{name}-{}.service", std::process::id());
            let status = std::process::Command::new("systemd-run")
                .args(["--user", "--quiet", "--collect", "--unit", &unit])
                .arg(format!("--working-directory={}", directory.display()))
                .args(["python3", "-I", "-m", "http.server", "--bind", "127.0.0.1"])
                .arg(port.to_string())
                .status();
            assert!(status.unwrap().success());
            Self(unit)
        }
    }
    impl Drop for Unit {
        fn drop(&mut self) {
            systemctl(&["stop", &self.0]);
        }
    }
    async fn until(state: &Supervisor, id: &str, wanted: &str) {
        let mut seen = Value::Null;
        for _ in 0..50 {
            probe(state, &current(state, id).unwrap()).await.unwrap();
            seen = state_of(state, id);
            if seen["forwarding"] == wanted {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("not {wanted}: {seen}");
    }
    let (dir, state) = fixture();
    let port = App::on(0).await.stop().await;
    let site = Unit::start("pockymoe-preview-test", port, dir.path());
    while tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_err()
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let mapping = kept(&state, port, None).await;
    let id = mapping.id.as_str();
    let bound = current(&state, id).unwrap();
    assert_eq!(bound.service.as_ref().unwrap().unit, site.0);
    systemctl(&["restart", &site.0]);
    until(&state, id, "online").await;
    let resumed = current(&state, id).unwrap();
    assert_ne!(resumed.listener, bound.listener, "a new process, confirmed");
    drop(site);
    let _stranger = Unit::start("pockymoe-preview-other", port, dir.path());
    while tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_err()
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    until(&state, id, "paused").await;
    assert_eq!(state_of(&state, id)["paused"]["reason"], "serviceChanged");
}
