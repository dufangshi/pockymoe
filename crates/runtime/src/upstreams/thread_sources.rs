use super::{
    connections::{thread_connections, Connection},
    policy::ModelPolicy,
    *,
};
use anyhow::ensure;
use pockymoe_protocol::ModelOptionDto;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub(super) fn selection(connection: &Connection, harness: &str) -> Result<ModelPolicy> {
    let rules = if let Some(policy) = connection.model_policies.get(harness) {
        policy.clone()
    } else {
        let mut ids = Vec::new();
        if !connection.model.is_empty() {
            ids.push(connection.model.clone());
        }
        for model in connection
            .catalog
            .iter()
            .flat_map(|catalog| &catalog.models)
        {
            if !ids.contains(&model.id) {
                ids.push(model.id.clone());
            }
        }
        ModelPolicy {
            default_model: ids
                .first()
                .context("Choose models for this connection first")?
                .clone(),
            model_ids: ids,
            ..Default::default()
        }
    };
    rules.validate(harness)?;
    ensure!(
        rules.model_ids.iter().all(|id| id.len() + 46 <= 200),
        "Thread model identifier too long"
    );
    Ok(rules)
}

pub fn route(model: &str) -> Option<(&str, &str)> {
    let rest = model.strip_prefix("pmthread-")?;
    let id = rest.get(..36)?;
    Uuid::parse_str(id).ok()?;
    Some((id, rest.get(36..)?.strip_prefix('-')?))
}

pub(crate) fn source(model: Option<&str>) -> Option<&str> {
    model.and_then(route).map(|(id, _)| id)
}

pub(crate) fn wire(model: &str) -> &str {
    route(model).map_or(model, |(_, name)| name)
}

pub(crate) fn append_models(
    dir: &Path,
    harness: &str,
    pricing: &Value,
    models: &mut Vec<ModelOptionDto>,
) -> Result<()> {
    let mut sources = thread_connections(dir, harness)?;
    sources.sort_by_key(|connection| connection.name.to_lowercase());
    let native_count = models.len();
    for connection in sources {
        let rules = selection(&connection, harness)?;
        let profile = connection.profile(harness, &connection.id, &rules.default_model)?;
        for entry in rules.resolve(&connection, pricing) {
            let fallback = models[..native_count]
                .iter()
                .find(|option| option.model == entry.id);
            let mut option = entry.option(&profile, fallback);
            option.model = format!("pmthread-{}-{}", connection.id, entry.id);
            option.id = option.model.clone();
            option.display_name = format!("{} · {}", connection.name, option.display_name);
            option.is_default &=
                native_count == 0 && !models.iter().any(|option| option.is_default);
            models.push(option);
        }
    }
    Ok(())
}

pub(crate) fn resolve(dir: &Path, harness: &str, model: &str) -> Result<Connection> {
    let (id, name) = route(model).context("Invalid thread source")?;
    let connection = connections::thread_connection(dir, harness, id)?;
    ensure!(
        selection(&connection, harness)?
            .model_ids
            .iter()
            .any(|entry| entry == name),
        "Model not enabled on this thread source"
    );
    Ok(connection)
}

struct Grant {
    directory: PathBuf,
    harness: String,
    id: String,
    revision: String,
}

#[derive(Clone, Default)]
pub struct Registry(Arc<Mutex<BTreeMap<String, Grant>>>);

tokio::task_local! { static ROUTER: Option<(String, Registry)>; }

impl Registry {
    pub(crate) async fn scope<T>(
        &self,
        url: Option<String>,
        future: impl std::future::Future<Output = T>,
    ) -> T {
        ROUTER
            .scope(url.map(|url| (url, self.clone())), future)
            .await
    }
}

pub(crate) struct Launch {
    registry: Registry,
    pub token: String,
    pub url: String,
    pub rules: ModelPolicy,
}

impl Drop for Launch {
    fn drop(&mut self) {
        self.registry.0.lock().unwrap().remove(&self.token);
    }
}

pub(crate) fn launch(
    dir: Option<&Path>,
    harness: &str,
    model: Option<&str>,
) -> Result<Option<Launch>> {
    let Some(model) = model.filter(|name| name.starts_with("pmthread-")) else {
        return Ok(None);
    };
    ensure!(
        crate::interaction::launch_profile().is_none(),
        "Thread sources require the device owner profile"
    );
    let dir = dir.context("Thread routing unavailable")?;
    let connection = resolve(dir, harness, model)?;
    let rules = selection(&connection, harness)?;
    let (url, registry) = ROUTER
        .try_with(Clone::clone)
        .ok()
        .flatten()
        .context("Thread routing requires a local Supervisor")?;
    let url = format!("{}/api/harness-models/{harness}", url.trim_end_matches('/'));
    let token = format!("pmt_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    registry.0.lock().unwrap().insert(
        token.clone(),
        Grant {
            directory: dir.into(),
            harness: harness.into(),
            id: connection.id,
            revision: connection.revision,
        },
    );
    Ok(Some(Launch {
        registry,
        token,
        url,
        rules,
    }))
}

impl Registry {
    pub fn retain_sources(&self, dir: &Path, harness: &str, sources: &BTreeMap<String, String>) {
        self.0.lock().unwrap().retain(|_, grant| {
            grant.directory != dir
                || grant.harness != harness
                || sources.get(&grant.id) == Some(&grant.revision)
        });
    }

    pub fn authorized(
        &self,
        dir: &Path,
        harness: &str,
        token: &str,
    ) -> Result<(Connection, Vec<String>)> {
        use subtle::ConstantTimeEq;
        let (id, revision) = {
            let grants = self.0.lock().unwrap();
            let (_, grant) = grants
                .iter()
                .find(|(key, _)| bool::from(key.as_bytes().ct_eq(token.as_bytes())))
                .context("Invalid thread source token")?;
            ensure!(
                grant.directory == dir && grant.harness == harness,
                "Wrong thread source"
            );
            (grant.id.clone(), grant.revision.clone())
        };
        let connection = connections::thread_connection(dir, harness, &id)?;
        ensure!(
            connection.revision == revision,
            "Thread source changed; reload the session"
        );
        let allowed = selection(&connection, harness)?.model_ids;
        Ok((connection, allowed))
    }
}
