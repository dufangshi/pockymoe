//! One set of selectable models per harness, for the Web picker, the CLI and
//! the checks before a thread starts. The last list a harness reported is kept
//! so the whole device's models can be shown without starting any harness.
use super::*;
use crate::upstreams::{self, connections, policy, thread_sources};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Workspaces whose last list is kept per harness.
const REMEMBERED: usize = 8;

/// A harness's models as far as this device knows them without asking it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberedModels {
    pub checked_at: String,
    /// The connections the harness used then; see `model_revision`.
    pub revision: String,
    pub models: Vec<ModelOptionDto>,
}

/// Where a selectable model comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelOrigin {
    Connection(String),
    /// The harness's own sign-in or configuration; DSH names its provider.
    Native(Option<String>),
}

fn remembered_key(agent: &str) -> String {
    format!("model-options:{agent}")
}

impl Supervisor {
    /// Whether single threads of this harness may use the owner's extra sources.
    pub(super) fn offers_thread_sources(agent: &str) -> bool {
        matches!(agent, "codex" | "claude") && crate::interaction::launch_profile().is_none()
    }

    /// Changes whenever another connection or revision serves the harness.
    pub fn model_revision(&self, agent: &str) -> Result<String> {
        let harness = agent.strip_prefix("acp:").unwrap_or(agent);
        let dir = upstreams::directory(&self.config.database_url);
        let sources = if harness == agent {
            connections::thread_sources_of(&dir, harness)?
        } else {
            BTreeMap::new()
        };
        let raw = json!([connections::binding(&dir, harness)?, sources]).to_string();
        Ok(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(raw)))
    }

    pub(super) fn remember_models(
        &self,
        agent: &str,
        cwd: Option<&str>,
        models: &[ModelOptionDto],
    ) -> Result<()> {
        let mut lists = self.remembered(agent)?;
        lists.insert(
            cwd.unwrap_or_default().to_owned(),
            RememberedModels {
                checked_at: now_rfc3339(),
                revision: self.model_revision(agent)?,
                models: models
                    .iter()
                    .cloned()
                    .map(|mut option| {
                        option.acp_agent = None;
                        option
                    })
                    .collect(),
            },
        );
        while lists.len() > REMEMBERED {
            let oldest = lists
                .iter()
                .min_by(|a, b| a.1.checked_at.cmp(&b.1.checked_at))
                .map(|(cwd, _)| cwd.clone());
            lists.remove(&oldest.unwrap_or_default());
        }
        self.db
            .set_kv(&remembered_key(agent), &serde_json::to_string(&lists)?)
    }

    fn remembered(&self, agent: &str) -> Result<BTreeMap<String, RememberedModels>> {
        // A list an older or newer version wrote is only a lost shortcut.
        Ok(self
            .db
            .get_kv(&remembered_key(agent))?
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default())
    }

    /// The harness's last reported list: for `cwd`, or else the newest one.
    pub fn last_models(&self, agent: &str, cwd: Option<&str>) -> Result<Option<RememberedModels>> {
        let mut lists = self.remembered(agent)?;
        Ok(cwd.and_then(|cwd| lists.remove(cwd)).or_else(|| {
            lists
                .into_values()
                .max_by(|a, b| a.checked_at.cmp(&b.checked_at))
        }))
    }

    /// Harnesses with a remembered list.
    pub fn remembered_harnesses(&self) -> Result<Vec<String>> {
        self.db.with(|conn| {
            let mut query =
                conn.prepare("SELECT substr(key, 15) FROM kv WHERE key LIKE 'model-options:%'")?;
            let rows = query
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    /// What the saved connections alone give a harness: a chosen selection and
    /// the extra thread sources. Nothing here comes from the harness itself.
    pub fn configured_models(&self, agent: &str) -> Result<Vec<ModelOptionDto>> {
        self.prepare_models(
            Provider::Acp,
            Some(agent),
            Vec::new(),
            Self::offers_thread_sources(agent),
        )
    }

    /// Names the source of each model of `agent`, in order.
    pub fn model_origins(
        &self,
        agent: &str,
        models: &[ModelOptionDto],
    ) -> Result<Vec<ModelOrigin>> {
        let harness = agent.strip_prefix("acp:").unwrap_or(agent);
        // A person's profile never runs on the owner's connections.
        if crate::interaction::launch_profile().is_some() {
            return Ok(models.iter().map(|_| ModelOrigin::Native(None)).collect());
        }
        let dir = upstreams::directory(&self.config.database_url);
        let default = connections::binding(&dir, harness)?.map(|binding| binding.connection_id);
        let providers = if harness == "deepseek" {
            connections::dsh_providers(&dir)?
        } else {
            BTreeMap::new()
        };
        Ok(models
            .iter()
            .map(|option| {
                let model = option.model.as_str();
                if let Some((id, _)) = thread_sources::route(model).or_else(|| policy::route(model))
                {
                    return ModelOrigin::Connection(id.to_owned());
                }
                if harness == "deepseek" {
                    let provider = serde_json::from_str::<[String; 2]>(model)
                        .map(|[provider, _]| provider)
                        .ok();
                    return match provider.as_ref().and_then(|name| providers.get(name)) {
                        Some(id) => ModelOrigin::Connection(id.clone()),
                        None => ModelOrigin::Native(provider),
                    };
                }
                match &default {
                    Some(id) => ModelOrigin::Connection(id.clone()),
                    None => ModelOrigin::Native(None),
                }
            })
            .collect())
    }
}

/// The name the upstream itself uses for a selectable model.
pub fn upstream_model(model: &str) -> String {
    serde_json::from_str::<[String; 2]>(model)
        .map(|[_, id]| id)
        .unwrap_or_else(|_| policy::wire_id(thread_sources::wire(model)).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(model: &str) -> ModelOptionDto {
        serde_json::from_value(
            json!({"id":model,"model":model,"displayName":model,"description":"",
            "isDefault":false,"hidden":false,"supportedReasoningEfforts":[]}),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn remembers_lists_per_workspace_and_names_every_models_source() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = crate::config::RuntimeConfig::from_env().unwrap();
        config.database_url = temp.path().join("test.sqlite");
        config.workspace_root = temp.path().into();
        config.relay_server_url = None;
        config.relay_agent_token = None;
        let db = Database::open(&config.database_url).unwrap();
        let state = Supervisor::new(config, db, vec![]);
        assert!(state.last_models("codex", None).unwrap().is_none());
        for index in 0..REMEMBERED + 2 {
            state
                .remember_models("codex", Some(&format!("/w{index}")), &[option("native")])
                .unwrap();
        }
        assert_eq!(state.remembered("codex").unwrap().len(), REMEMBERED);
        assert_eq!(state.remembered_harnesses().unwrap(), ["codex"]);

        let dir = upstreams::directory(&state.config.database_url);
        let saved = connections::upsert(
            &dir,
            serde_json::from_value(json!({"name":"Extra","protocol":"openai_responses",
                "baseUrl":"https://example.invalid/v1","apiKey":"fixture-secret","model":"same"}))
            .unwrap(),
        )
        .unwrap();
        let (id, revision) = (
            saved["id"].as_str().unwrap().to_owned(),
            saved["revision"].as_str().unwrap().to_owned(),
        );
        let before = state.model_revision("codex").unwrap();
        connections::set_thread_sources(
            &dir,
            "codex",
            &BTreeMap::new(),
            BTreeMap::from([(id.clone(), revision)]),
        )
        .unwrap();
        assert_ne!(state.model_revision("codex").unwrap(), before);
        let configured = state.configured_models("codex").unwrap();
        let extra = format!("pmthread-{id}-same");
        assert_eq!(configured[0].model, extra);
        assert_eq!(upstream_model(&extra), "same");
        assert!(state.configured_models("acp:codex").unwrap().is_empty());
        // The same name from two sources stays two entries.
        assert_eq!(
            state
                .model_origins("codex", &[option("same"), option(&extra)])
                .unwrap(),
            [ModelOrigin::Native(None), ModelOrigin::Connection(id)]
        );
        let dsh = r#"["deepseek-official","v4"]"#;
        assert_eq!(upstream_model(dsh), "v4");
        assert_eq!(
            state.model_origins("deepseek", &[option(dsh)]).unwrap(),
            [ModelOrigin::Native(Some("deepseek-official".into()))]
        );
    }
}
