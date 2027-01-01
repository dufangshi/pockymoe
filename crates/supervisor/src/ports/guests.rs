//! Guest access to a mapping: who granted it, until when, and with which
//! address and passphrase. Stored with the mapping, so it survives a restart
//! and ends with it (docs/port-previews.md#guest-links).
use super::*;
use anyhow::{ensure, Context};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

/// What an older client gets, which does not say how long a link lasts.
const LEGACY_LIFETIME_MS: i64 = 8 * 60 * 60 * 1000;
const MINIMUM_SECONDS: i64 = 60;
const MAXIMUM_SECONDS: i64 = 3650 * 24 * 60 * 60;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Guest {
    /// The ID in the guest address. Also the salt of `verifier`.
    pub id: String,
    /// Proves to the Relay that `id` belongs to this device. Absent on a link
    /// an older client made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    /// New with every change of the grant. The Relay repeats it when it opens
    /// a connection, so one allowed under the earlier terms is refused here
    /// even before the Relay knows the new ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
    /// `None`: until someone revokes it.
    pub expires_at: Option<i64>,
    /// The conversation that held the mapping. Another holder is another grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The relay device the link was granted on.
    pub device: String,
    /// The owner browser that granted it from the Web: removing that browser
    /// ends the grant. Absent for the device's own CLI and local Web.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grantor: Option<Grantor>,
    /// Set on a link an older client made: it ends with this run of the
    /// Supervisor, as that client tells its user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Grantor {
    browser_id: String,
    account_key_id: String,
}

impl Guest {
    /// Whether the mapping stays for this link's sake.
    pub(super) fn keeps(&self, now: i64) -> bool {
        self.run.is_none() && self.expires_at.is_none_or(|at| at > now)
    }
    pub(super) fn mode(&self) -> &'static str {
        if self.verifier.is_some() {
            "password"
        } else {
            "public"
        }
    }
}

fn run_id() -> &'static str {
    static RUN: OnceLock<String> = OnceLock::new();
    RUN.get_or_init(|| Uuid::new_v4().to_string())
}

fn grantor_stands(conn: &rusqlite::Connection, guest: &Guest) -> Result<bool> {
    let Some(grantor) = &guest.grantor else {
        return Ok(true);
    };
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM browser_registrations b
           JOIN device_owner_trust t ON t.account_key_id=b.account_key_id
         WHERE b.browser_id=?1 AND b.account_key_id=?2 AND b.role='owner'
           AND NOT EXISTS(SELECT 1 FROM account_revocations r
             WHERE r.account_key_id=b.account_key_id AND r.kind='browser' AND r.subject_id=b.browser_id))",
        [&grantor.browser_id, &grantor.account_key_id],
        |row| row.get(0),
    )?)
}

/// The guest access `mapping` has now, if its grant still stands.
pub(super) fn of(state: &Supervisor, mapping: &Mapping) -> Option<Guest> {
    let guest = mapping.guest.as_ref()?;
    let device = crate::peer_link::relay_identity(state).map(|relay| relay.device_id);
    (guest
        .expires_at
        .is_none_or(|at| at > crate::owner_trust::now())
        && guest.run.as_deref().is_none_or(|run| run == run_id())
        && guest.thread == mapping.thread_id
        && device.is_none_or(|device| device == guest.device)
        && !lifecycle::protected(state, mapping)
        && state
            .db
            .with(|conn| grantor_stands(conn, guest))
            .unwrap_or(false))
    .then(|| guest.clone())
}

/// Whether the Relay may open a guest connection with `key`: the link's ID,
/// and its revision unless an older client made the link.
pub(super) fn admits(state: &Supervisor, id: &str, key: &str) -> bool {
    let (public, revision) = match key.split_once(':') {
        Some((public, revision)) => (public, Some(revision)),
        None => (key, None),
    };
    snapshot(state)
        .iter()
        .find(|mapping| mapping.id == id)
        .and_then(|mapping| of(state, mapping))
        .is_some_and(|guest| guest.id == public && guest.revision.as_deref() == revision)
}

/// Removes grants that ended, so that nothing (a clock set back, a browser
/// registered again) can bring one back.
pub(super) fn drop_ended(state: &Supervisor) {
    for mapping in snapshot(state) {
        if mapping.guest.is_some() && of(state, &mapping).is_none() {
            let ended = mapping.guest;
            let removed = edit(state, &mapping.id, |_, entry| {
                let same = entry.guest == ended;
                if same {
                    entry.guest = None;
                }
                Ok(same)
            });
            if removed.unwrap_or(false) {
                close_connections(state, &mapping.id, true);
                changed(state);
            }
        }
    }
}

/// The preview base, when its Relay serves guest links.
fn base_url(state: &Supervisor) -> Option<(crate::peer_link::RelayIdentity, url::Url)> {
    let identity = crate::peer_link::relay_identity(state)?;
    if !identity.preview_sharing {
        return None;
    }
    let url = url::Url::parse(identity.port_preview_base_url.as_deref()?).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some())
    .then_some((identity, url))
}

pub(super) fn describe(state: &Supervisor, mapping: &Mapping) -> Value {
    let base = base_url(state);
    let mut info = json!({"mode":"private",
        "canShare":!lifecycle::protected(state, mapping) && base.is_some(),
        "durable":base.as_ref().is_some_and(|(relay, _)| relay.preview_grants)});
    if let Some(guest) = of(state, mapping) {
        info["mode"] = json!(guest.mode());
        info["expiresAt"] = json!(guest.expires_at);
        // Without the Relay the access stands but its address is not known.
        if let Some((_, mut url)) = base {
            let host = format!("p-{}.{}", guest.id, url.host_str().unwrap());
            if url.set_host(Some(&host)).is_ok() {
                info["url"] = json!(url.as_str());
            }
        }
    }
    info
}

/// What the Relay needs to serve the link: never the passphrase or the grantor.
pub(super) fn for_relay(state: &Supervisor, mapping: &Mapping) -> Option<Value> {
    let guest = of(state, mapping)?;
    if guest.seed.is_some()
        && !crate::peer_link::relay_identity(state).is_some_and(|relay| relay.preview_grants)
    {
        return None;
    }
    let mut item = json!({"id":guest.id,"expiresAt":guest.expires_at,"mode":guest.mode(),
        "verifier":guest.verifier});
    if let (Some(seed), Some(revision)) = (guest.seed, guest.revision) {
        item["seed"] = json!(seed);
        item["revision"] = json!(revision);
    }
    Some(item)
}

/// How long a new link lasts, and with it which protocol the client speaks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Terms {
    /// The client did not say: an older one, whose links last eight hours and
    /// end with the Supervisor.
    Legacy,
    /// The client named a number of seconds, or `None` for no end.
    Declared(Option<i64>),
}

impl Terms {
    /// `expiresInSeconds` must be there: a client that means "no end" says so.
    pub(crate) fn declared(input: &Value) -> Result<Self> {
        match input.get("expiresInSeconds") {
            None => bail!(
                "Say how long the link lasts: expiresInSeconds is a number, or null for no end"
            ),
            Some(Value::Null) => Ok(Self::Declared(None)),
            Some(value) => value
                .as_i64()
                .filter(|seconds| (MINIMUM_SECONDS..=MAXIMUM_SECONDS).contains(seconds))
                .map(|seconds| Self::Declared(Some(seconds)))
                .context("A guest link lasts from one minute to ten years, or has no end"),
        }
    }
}

async fn verifier(password: &str, salt: &str) -> Result<String> {
    ensure!(
        password.trim().chars().count() >= 8 && password.len() <= 256,
        "Use at least 8 characters, up to 256 bytes"
    );
    let (password, salt) = (password.to_owned(), salt.to_owned());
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
    .await?
}

fn random_id() -> String {
    Uuid::new_v4().simple().to_string()
}

/// Opens a mapping to guests, changes their terms, or (`private`) ends their
/// access. Returns the mapping as [`view`] shows it, with `promoted` when it
/// became long-term because its link has no end.
pub(crate) async fn share(
    state: &Supervisor,
    mapping: &Mapping,
    input: &Value,
    terms: Terms,
    authority: MappingAuthority<'_>,
) -> Result<Value> {
    let grantor = match authority {
        MappingAuthority::Local => None,
        MappingAuthority::Tunnel(owner) => {
            let owner = owner
                .context("Enable device protection and register this browser before sharing")?;
            ensure!(
                state.db.with(|conn| owner_in(conn, owner))?,
                "Owner required"
            );
            Some(Grantor {
                browser_id: owner.browser_id.clone(),
                account_key_id: owner.account_key_id.clone(),
            })
        }
    };
    let id = &mapping.id;
    let mode = input["mode"]
        .as_str()
        .context("Choose private, public or password")?;
    if mode == "private" {
        lifecycle::take_pending(state, id, None);
        edit(state, id, |_, entry| {
            entry.guest = None;
            Ok(())
        })?;
        close_connections(state, id, true);
        changed(state);
        return Ok(view(state, &lifecycle::current(state, id)?));
    }
    let password = match (mode, input["password"].as_str()) {
        ("public", None) => None,
        ("public", Some(_)) => bail!("Choose password mode to use a passphrase"),
        ("password", password) => password,
        _ => bail!("Choose private, public or password"),
    };
    let (relay, _) = base_url(state).context("Sharing requires an updated HTTPS Relay")?;
    ensure!(
        !lifecycle::protected(state, mapping),
        "Internal device panels cannot be shared"
    );
    // Never fall back to a shorter link than the one asked for.
    ensure!(
        terms == Terms::Legacy || relay.preview_grants,
        "This Relay only supports eight-hour guest links. Update the Relay, then share again"
    );
    let previous = lifecycle::current(state, id)?.guest;
    // The same kind of access keeps its address. Anything else gets a new one,
    // so an old link never opens more than it did, and stays dead once revoked.
    let same = match terms {
        Terms::Legacy => None,
        Terms::Declared(_) => of(state, &lifecycle::current(state, id)?)
            .filter(|guest| guest.seed.is_some() && guest.mode() == mode),
    };
    let pending = Uuid::new_v4();
    lifecycle::set_pending(state, id, pending);
    let (public, seed) = match (&same, terms) {
        (Some(guest), _) => (guest.id.clone(), guest.seed.clone()),
        (None, Terms::Legacy) => (random_id(), None),
        (None, Terms::Declared(_)) => {
            let seed = random_id();
            (
                pockymoe_protocol::preview::guest_id(&relay.device_id, &seed),
                Some(seed),
            )
        }
    };
    let verifier = match (mode, password) {
        ("public", _) => None,
        (_, Some(password)) => Some(verifier(password, &public).await?),
        // Only the date changes: the passphrase stays, and so do its guests.
        (_, None) => Some(
            same.as_ref()
                .and_then(|guest| guest.verifier.clone())
                .context("A passphrase is required")?,
        ),
    };
    let checked = lifecycle::probe(state, mapping)
        .await?
        .context("Service changed or stopped")?;
    ensure!(
        checked.thread_id == mapping.thread_id
            && !lifecycle::protected(state, &checked)
            && checked.listener.as_ref().is_some_and(|ids| !ids.is_empty())
            && (terms == Terms::Legacy || checked.listener_epoch.is_some())
            && view(state, &checked)["forwarding"] == "online",
        "Start the HTTP service on a verifiable local listener before sharing"
    );
    let now = crate::owner_trust::now();
    let declared = terms != Terms::Legacy;
    let guest = Guest {
        id: public,
        seed,
        revision: declared.then(random_id),
        verifier,
        expires_at: match terms {
            Terms::Legacy => Some(now + LEGACY_LIFETIME_MS),
            Terms::Declared(seconds) => seconds.map(|seconds| now + seconds * 1000),
        },
        thread: mapping.thread_id.clone(),
        device: relay.device_id.clone(),
        grantor,
        run: (!declared).then(|| run_id().to_owned()),
    };
    ensure!(
        lifecycle::take_pending(state, id, Some(pending)),
        "Sharing settings changed. Try again"
    );
    let promoted = edit(state, id, |conn, entry| {
        ensure!(
            entry.thread_id == checked.thread_id
                && entry.listener == checked.listener
                && entry.listener_epoch == checked.listener_epoch
                && entry.guest == previous
                && !lifecycle::internal(entry),
            "The mapping changed meanwhile. Try again"
        );
        ensure!(grantor_stands(conn, &guest)?, "Owner required");
        // A link without an end cannot hang on a mapping that ends by itself.
        let promoted = guest.expires_at.is_none() && !entry.persistent;
        if promoted {
            entry.persistent = true;
            entry.home_device = Some(guest.device.clone());
        }
        entry.guest = Some(guest);
        Ok(promoted)
    })?;
    close_connections(state, id, true);
    if declared {
        long_term::remember_service(state, id).await;
    }
    changed(state);
    let mut result = view(state, &lifecycle::current(state, id)?);
    result["promoted"] = json!(promoted);
    Ok(result)
}

/// `POST /api/port-mappings/{id}/share`: the older protocol, without a term.
pub(crate) async fn share_endpoint(
    state: State<Arc<Supervisor>>,
    id: Path<String>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
    Json(input): Json<Value>,
) -> Response {
    respond(state, id, owner, forwarded, input, Ok(Terms::Legacy)).await
}

/// `POST /api/port-mappings/{id}/grant`: `{mode, password?, expiresInSeconds}`.
/// A separate route, so a Supervisor that would quietly make an eight-hour
/// link answers 404 instead.
pub(crate) async fn grant_endpoint(
    state: State<Arc<Supervisor>>,
    id: Path<String>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
    Json(input): Json<Value>,
) -> Response {
    let terms = if input["mode"] == "private" {
        Ok(Terms::Declared(None))
    } else {
        Terms::declared(&input)
    };
    respond(state, id, owner, forwarded, input, terms).await
}

async fn respond(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
    input: Value,
    terms: Result<Terms>,
) -> Response {
    let Ok(mapping) = lifecycle::current(&state, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let authority = MappingAuthority::for_request(
        forwarded.as_ref().map(|value| &value.0),
        owner.as_ref().map(|value| &value.0),
    );
    let result = async { share(&state, &mapping, &input, terms?, authority).await }.await;
    lifecycle::answer(result)
}
