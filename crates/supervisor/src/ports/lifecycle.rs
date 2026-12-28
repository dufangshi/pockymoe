use super::*;
use anyhow::{ensure, Context};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::time::Duration;

const STARTUP_MS: i64 = 300_000;

#[derive(Clone)]
struct Guest {
    id: String,
    thread: Option<String>,
    lease: Lease,
    verifier: Option<String>,
}

#[derive(Default)]
struct Watch {
    failures: u8,
    checked: Option<i64>,
    guest: Option<Guest>,
    pending: Option<Uuid>,
}

type Watches = Mutex<HashMap<(std::path::PathBuf, String), Watch>>;

fn watches() -> &'static Watches {
    static ALL: OnceLock<Watches> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

fn key(state: &Supervisor, id: &str) -> (std::path::PathBuf, String) {
    (state.config.database_url.clone(), id.to_owned())
}

pub(super) fn forget(state: &Supervisor, id: &str) {
    watches().lock().unwrap().remove(&key(state, id));
}

fn guest(state: &Supervisor, id: &str) -> Option<Guest> {
    let guest = watches()
        .lock()
        .unwrap()
        .get(&key(state, id))?
        .guest
        .clone()?;
    (guest.lease.expires_at > crate::owner_trust::now()
        && lease_record_live(state, id, &guest.lease.lease_id))
    .then_some(guest)
}

pub(super) fn guest_live(state: &Supervisor, id: &str, public_id: &str) -> bool {
    guest(state, id).is_some_and(|guest| guest.id == public_id)
}

fn protected(state: &Supervisor, mapping: &Mapping) -> bool {
    mapping.managed
        || mapping.environment_id.is_some()
        || mapping.label.starts_with(DSH_CONSOLE)
        || upstream_cookie(state, &mapping.id).is_some()
}

pub(super) fn reconcile(state: &Supervisor, mapping: &Mapping) {
    if protected(state, mapping)
        || guest(state, &mapping.id).is_some_and(|guest| guest.thread != mapping.thread_id)
    {
        revoke(state, &mapping.id);
    }
}

fn revoke(state: &Supervisor, id: &str) {
    let _ = replace_guest(state, id, None, None);
}

fn replace_guest(
    state: &Supervisor,
    id: &str,
    pending: Option<Uuid>,
    guest: Option<Guest>,
) -> Result<()> {
    let key = key(state, id);
    let mut handles = active().lock().unwrap();
    {
        let mut all = watches().lock().unwrap();
        let watch = all.entry(key.clone()).or_default();
        ensure!(
            pending.is_none() || watch.pending == pending,
            "Sharing settings changed. Try again"
        );
        watch.pending = None;
        watch.guest = guest;
    }
    if let Some(handles) = handles.get_mut(&key) {
        handles.retain(|entry| {
            if entry
                .lease_id
                .as_deref()
                .is_some_and(|lease| lease.starts_with("guest:"))
            {
                entry.handle.abort();
                return false;
            }
            true
        });
    }
    Ok(())
}

fn base_url(state: &Supervisor) -> Option<url::Url> {
    let identity = crate::peer_link::relay_identity(state)?;
    if !identity.preview_sharing {
        return None;
    }
    let url = url::Url::parse(identity.port_preview_base_url.as_deref()?).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some())
    .then_some(url)
}

fn describe_access(state: &Supervisor, mapping: &Mapping) -> Value {
    let mut info = json!({"mode":"private","canShare":!protected(state, mapping) && base_url(state).is_some()});
    if let (Some(guest), Some(mut url)) = (guest(state, &mapping.id), base_url(state)) {
        if url
            .set_host(Some(&format!("p-{}.{}", guest.id, url.host_str().unwrap())))
            .is_ok()
        {
            info["mode"] = json!(if guest.verifier.is_some() {
                "password"
            } else {
                "public"
            });
            info["url"] = json!(url.as_str());
            info["expiresAt"] = json!(guest.lease.expires_at);
        }
    }
    info
}

fn metadata(mapping: &Mapping) -> Value {
    let mut item = json!(mapping);
    item.as_object_mut().unwrap().remove("listener");
    item
}

pub(crate) fn view(state: &Supervisor, mapping: &Mapping) -> Value {
    let mut item = metadata(mapping);
    item["sharing"] = describe_access(state, mapping);
    let all = watches().lock().unwrap();
    let watch = all.get(&key(state, &mapping.id));
    item["checkedAt"] = json!(watch.and_then(|watch| watch.checked));
    item["health"] = json!(if watch.is_some_and(|watch| watch.failures > 0) {
        "unreachable"
    } else if mapping.listener.is_none() {
        "starting"
    } else if watch.is_some_and(|watch| watch.checked.is_some()) {
        "online"
    } else {
        "checking"
    });
    item
}

pub(crate) fn catalog(state: &Supervisor) -> Vec<Value> {
    snapshot(state).iter().map(|mapping| {
        let mut item = metadata(mapping);
        if let Some(guest) = guest(state, &mapping.id).filter(|guest| guest.thread == mapping.thread_id && !protected(state, mapping)) {
            item["guest"] = json!({"id":guest.id,"expiresAt":guest.lease.expires_at,
                "mode":if guest.verifier.is_some() { "password" } else { "public" },"verifier":guest.verifier});
        }
        item
    }).collect()
}

async fn identity(port: u16) -> Result<Vec<u64>> {
    Ok(tokio::task::spawn_blocking(move || pockymoe_runtime::listener_identity(port)).await?)
}

fn current(state: &Supervisor, id: &str) -> Result<Mapping> {
    snapshot(state)
        .into_iter()
        .find(|mapping| mapping.id == id)
        .context("Port mapping stopped")
}

pub(crate) async fn pin_if_running(state: &Supervisor, mapping: &Mapping) -> Result<Mapping> {
    let ids = identity(mapping.port).await?;
    if !ids.is_empty() {
        pin(state, mapping, ids)?;
    }
    current(state, &mapping.id)
}

pub(super) async fn verify_listener(state: &Supervisor, mapping: &Mapping) -> Result<()> {
    let ids = identity(mapping.port).await?;
    pin(state, mapping, ids)
}

fn pin(state: &Supervisor, mapping: &Mapping, ids: Vec<u64>) -> Result<()> {
    if let Some(previous) = &mapping.listener {
        if previous == &ids {
            return Ok(());
        }
        remove_mapping(state, &mapping.id)?;
        return Err(Refusal::MappingStopped.into());
    }
    let matched = state.db.with(|conn| {
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let saved: String =
            tx.query_row("SELECT value FROM kv WHERE key=?1", [KEY], |row| row.get(0))?;
        let mut mappings: Vec<Mapping> = serde_json::from_str(&saved)?;
        let entry = mappings
            .iter_mut()
            .find(|entry| entry.id == mapping.id)
            .context(Refusal::MappingStopped)?;
        if let Some(previous) = &entry.listener {
            return Ok(*previous == ids);
        }
        entry.listener = Some(ids);
        tx.execute(
            "UPDATE kv SET value=?1 WHERE key=?2",
            [&serde_json::to_string(&mappings)?, KEY],
        )?;
        tx.commit()?;
        Ok(true)
    })?;
    if !matched {
        remove_mapping(state, &mapping.id)?;
        return Err(Refusal::MappingStopped.into());
    }
    Ok(())
}

async fn reachable(port: u16) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
    else {
        return false;
    };
    for host in ["127.0.0.1", "[::1]"] {
        match client
            .head(format!("http://{host}:{port}/"))
            .header("host", format!("127.0.0.1:{port}"))
            .send()
            .await
        {
            Ok(_) => return true,
            Err(error) if error.is_connect() => continue,
            Err(_) => break,
        }
    }
    false
}

pub(crate) async fn probe(state: &Supervisor, mapping: &Mapping) -> Result<Option<Mapping>> {
    ensure!(mapping.environment_id.is_none(), "Unavailable environment");
    if let Err(error) = pin_if_running(state, mapping).await {
        if error.is::<Refusal>() {
            return Ok(None);
        }
        return Err(error);
    }
    let up = reachable(mapping.port).await;
    record_probe(state, mapping, up).await
}

pub(crate) async fn record_probe(
    state: &Supervisor,
    mapping: &Mapping,
    up: bool,
) -> Result<Option<Mapping>> {
    let now = crate::owner_trust::now();
    let current_mapping = current(state, &mapping.id)?;
    let started = current_mapping.listener.is_some();
    if up {
        if let Err(error) = verify_listener(state, &current_mapping).await {
            if error.is::<Refusal>() {
                return Ok(None);
            }
            return Err(error);
        }
    }
    let expired = chrono::DateTime::parse_from_rfc3339(&mapping.created_at)
        .map_or(true, |created| {
            now - created.timestamp_millis() >= STARTUP_MS
        });
    let stop = {
        let mut all = watches().lock().unwrap();
        let watch = all.entry(key(state, &mapping.id)).or_default();
        watch.checked = Some(now);
        watch.failures = if up || !started {
            0
        } else {
            watch.failures.saturating_add(1)
        };
        !up && (if started {
            watch.failures >= 3
        } else {
            expired
        })
    };
    if stop {
        remove_mapping(state, &mapping.id)?;
        return Ok(None);
    }
    Ok(Some(current(state, &mapping.id)?))
}

pub(crate) async fn monitor(state: Arc<Supervisor>) {
    if !state.host_capabilities.previews {
        return;
    }
    loop {
        let items = snapshot(&state);
        watches().lock().unwrap().retain(|(database, id), watch| {
            if database != &state.config.database_url {
                return true;
            }
            if watch
                .guest
                .as_ref()
                .is_some_and(|guest| guest.lease.expires_at <= crate::owner_trust::now())
            {
                watch.guest = None;
            }
            items.iter().any(|mapping| mapping.id == *id)
        });
        let supervisor = state.as_ref();
        futures_util::stream::iter(items)
            .for_each_concurrent(8, |mapping| async move {
                let _ = probe(supervisor, &mapping).await;
            })
            .await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

pub(crate) async fn check_endpoint(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Response {
    let Ok(mapping) = current(&state, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match probe(&state, &mapping).await {
        Ok(Some(mapping)) => Json(view(&state, &mapping)).into_response(),
        Ok(None) => Json(json!({"stopped":true})).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"message":error.to_string()})),
        )
            .into_response(),
    }
}

pub(crate) async fn share(
    state: &Supervisor,
    mapping: &Mapping,
    input: &Value,
    authority: MappingAuthority<'_>,
) -> Result<Value> {
    if let MappingAuthority::Tunnel(owner) = authority {
        let owner =
            owner.context("Enable device protection and register this browser before sharing")?;
        ensure!(
            state.db.with(|conn| owner_in(conn, owner))?,
            "Owner required"
        );
    }
    let mode = input["mode"]
        .as_str()
        .context("Choose private, public or password")?;
    let id = &mapping.id;
    if mode == "private" {
        revoke(state, id);
    } else {
        ensure!(
            base_url(state).is_some(),
            "Sharing requires an updated HTTPS Relay"
        );
        ensure!(
            !protected(state, mapping),
            "Internal device panels cannot be shared"
        );
        let public_id = Uuid::new_v4().simple().to_string();
        let pending = Uuid::new_v4();
        watches()
            .lock()
            .unwrap()
            .entry(key(state, id))
            .or_default()
            .pending = Some(pending);
        let verifier = match mode {
            "public" => {
                ensure!(
                    input["password"].is_null(),
                    "Choose password mode to use a passphrase"
                );
                None
            }
            "password" => {
                let password = input["password"]
                    .as_str()
                    .context("A passphrase is required")?;
                ensure!(
                    password.trim().chars().count() >= 8 && password.len() <= 256,
                    "Use at least 8 characters, up to 256 bytes"
                );
                let password = password.to_owned();
                let salt = public_id.clone();
                Some(
                    tokio::task::spawn_blocking(move || -> Result<String> {
                        let mut output = [0; 32];
                        scrypt::scrypt(
                            password.as_bytes(),
                            salt.as_bytes(),
                            &scrypt::Params::new(14, 8, 1, 32)?,
                            &mut output,
                        )?;
                        Ok(URL_SAFE_NO_PAD.encode(output))
                    })
                    .await??,
                )
            }
            _ => bail!("Choose private, public or password"),
        };
        let checked = probe(state, mapping)
            .await?
            .context("Service changed or stopped")?;
        ensure!(
            checked.thread_id == mapping.thread_id
                && !protected(state, &checked)
                && checked.listener.as_ref().is_some_and(|ids| !ids.is_empty())
                && view(state, &checked)["health"] == "online",
            "Start the HTTP service on a verifiable local listener before sharing"
        );
        let lease = create_lease(state, id, authority)?;
        let guest = Guest {
            id: public_id,
            thread: mapping.thread_id.clone(),
            lease,
            verifier,
        };
        replace_guest(state, id, Some(pending), Some(guest))?;
        reconcile(state, &current(state, id)?);
    }
    changed(state);
    Ok(view(state, &current(state, id)?))
}

pub(crate) async fn share_endpoint(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
    Json(input): Json<Value>,
) -> Response {
    let Ok(mapping) = current(&state, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let authority = MappingAuthority::for_request(
        forwarded.as_ref().map(|value| &value.0),
        owner.as_ref().map(|value| &value.0),
    );
    match share(&state, &mapping, &input, authority).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"message":error.to_string()})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reservation_survives_startup_but_failed_service_is_removed() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mapping =
            create_local_mapping(&state, socket.local_addr().unwrap().port(), "example", None)
                .unwrap();
        for _attempt in 0..4 {
            assert!(record_probe(&state, &mapping, false)
                .await
                .unwrap()
                .is_some());
        }
        let started = record_probe(&state, &mapping, true).await.unwrap().unwrap();
        assert_eq!(view(&state, &started)["health"], "online");
        drop(socket);
        for _attempt in 0..2 {
            let failed = probe(&state, &started).await.unwrap().unwrap();
            assert_eq!(view(&state, &failed)["health"], "unreachable");
        }
        assert!(probe(&state, &started).await.unwrap().is_none());
        assert!(snapshot(&state).is_empty());
    }

    #[tokio::test]
    async fn guests_require_verified_services_and_revoke_independently_of_private_access() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://preview.example.test".into()),
            preview_sharing: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state
            .relay_connected
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let mapping = create_local_mapping(&state, port, "example", Some("thread")).unwrap();
        let service =
            tokio::spawn(async move { axum::serve(socket, axum::Router::new()).await.unwrap() });
        let authority = MappingAuthority::Local;
        let public = json!({"mode":"public"});
        assert!(
            share(&state, &mapping, &public, MappingAuthority::Tunnel(None))
                .await
                .is_err()
        );
        let other_thread = json!({"operation":"previewShare","mode":"public","target":mapping.id});
        assert!(
            crate::preview_cli::run(&state, &other_thread, Some("different"))
                .await
                .is_err()
        );
        let info = share(&state, &mapping, &public, authority).await.unwrap();
        assert_eq!(info["sharing"]["mode"], "public");
        let first = guest(&state, &mapping.id).unwrap();
        assert!(guest_live(&state, &mapping.id, &first.id));
        assert_ne!(first.id, mapping.id);
        let secret = json!({"mode":"password","password":"test password"});
        let protected = share(&state, &mapping, &secret, authority).await.unwrap();
        assert!(!guest_live(&state, &mapping.id, &first.id));
        assert!(!protected.to_string().contains("test password"));
        assert!(!protected.to_string().contains("verifier"));
        assert!(catalog(&state)[0]["guest"]["verifier"].is_string());
        let private = share(&state, &mapping, &json!({"mode":"private"}), authority)
            .await
            .unwrap();
        assert_eq!(private["sharing"]["mode"], "private");
        assert!(catalog(&state)[0]["guest"].is_null());
        assert!(local_lease(&state, &mapping.id).unwrap().is_some());
        let panel = create_panel_mapping(&state, port, "panel", authority).unwrap();
        assert!(share(&state, &panel, &public, authority).await.is_err());
        service.abort();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn rapid_port_reuse_stops_mapping_before_forwarding() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let mapping = create_local_mapping(&state, address.port(), "first", None).unwrap();
        pin_if_running(&state, &mapping).await.unwrap();
        drop(socket);
        let _other = tokio::net::TcpListener::bind(address).await.unwrap();
        assert!(verify_listener(&state, &mapping).await.is_err());
        assert!(snapshot(&state).is_empty());
    }
}
