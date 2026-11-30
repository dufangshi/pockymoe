//! Dokploy v0.30.6 REST procedures (no tRPC envelopes), shared by execution
//! environments and sandboxes. Callers choose the resource shape (server,
//! service network, volume deletion); this module never accepts a caller
//! command and never returns raw response bodies in errors.
use std::time::Duration;

use anyhow::{ensure, Result};
use reqwest::{header::HeaderValue, Client, Method};
use serde_json::{json, Value};

/// How a raw Compose resource is created. Environments use
/// [`CreateOptions::ENVIRONMENT`]; it keeps the historical request unchanged.
pub(crate) struct CreateOptions<'a> {
    pub description: &'a str,
    /// `None` deploys on the Dokploy host itself (`serverId: null`).
    pub server_id: Option<&'a str>,
}

impl CreateOptions<'static> {
    pub const ENVIRONMENT: Self = Self {
        description: "Pockymoe execution environment; project and state storage are external",
        server_id: None,
    };
}

/// The managed service and its network policy for `compose.update`.
pub(crate) struct ServiceNetwork<'a> {
    pub service_name: &'a str,
    /// Keep Dokploy from attaching its shared internal network.
    pub detach_dokploy_network: bool,
}

impl ServiceNetwork<'static> {
    pub const ENVIRONMENT: Self = Self {
        service_name: "worker",
        detach_dokploy_network: true,
    };
}

pub(crate) struct DokployClient {
    client: Client,
    base_url: String,
    key: HeaderValue,
}

#[derive(Debug, thiserror::Error)]
#[error("Dokploy {procedure} returned HTTP {status}")]
struct HttpFailure {
    procedure: String,
    status: u16,
}

impl DokployClient {
    pub fn new(base_url: &str, api_key: &str, user_agent: &'static str) -> Result<Self> {
        let mut key = HeaderValue::from_str(api_key)
            .map_err(|_| anyhow::anyhow!("invalid Dokploy API credential"))?;
        key.set_sensitive(true);
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .user_agent(user_agent)
                .build()
                .map_err(|_| anyhow::anyhow!("Dokploy HTTP client could not be initialized"))?,
            base_url: base_url.trim_end_matches('/').to_owned(),
            key,
        })
    }

    async fn request(&self, method: Method, procedure: &str, payload: Value) -> Result<Value> {
        let request = self
            .client
            .request(method.clone(), format!("{}/api/{procedure}", self.base_url))
            .header("x-api-key", self.key.clone());
        let request = if method == Method::GET {
            request.query(&payload)
        } else {
            request.json(&payload)
        };
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Dokploy {procedure} transport failed"))?;
        if !response.status().is_success() {
            return Err(HttpFailure {
                procedure: procedure.into(),
                status: response.status().as_u16(),
            }
            .into());
        }
        ensure!(
            response
                .content_length()
                .is_none_or(|n| n <= 8 * 1024 * 1024),
            "Dokploy response exceeds the size limit"
        );
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("Dokploy {procedure} response could not be read"))?
        {
            ensure!(
                body.len() + chunk.len() <= 8 * 1024 * 1024,
                "Dokploy response exceeds the size limit"
            );
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body)
            .map_err(|_| anyhow::anyhow!("Dokploy {procedure} returned invalid JSON"))
    }

    pub async fn projects(&self) -> Result<Value> {
        self.request(Method::GET, "project.all", json!({})).await
    }

    pub async fn create_project(
        &self,
        name: &str,
        description: &str,
    ) -> Result<(String, Option<String>)> {
        let value = self
            .request(
                Method::POST,
                "project.create",
                json!({"name": name, "description": description}),
            )
            .await?;
        let project_id = value["project"]["projectId"]
            .as_str()
            .or_else(|| value["projectId"].as_str())
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("Dokploy project.create returned no projectId"))?;
        let environment_id = value["environment"]["environmentId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        Ok((project_id, environment_id))
    }

    pub async fn create_environment(
        &self,
        project_id: &str,
        name: &str,
        description: &str,
    ) -> Result<String> {
        let value = self
            .request(
                Method::POST,
                "environment.create",
                json!({"projectId": project_id, "name": name, "description": description}),
            )
            .await?;
        value["environmentId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("Dokploy environment.create returned no environmentId"))
    }

    /// Reuse an existing "Pockymoe" project/environment if present; otherwise
    /// create a dedicated one so owner workloads stay separated.
    pub async fn find_or_create_pockymoe_environment(&self) -> Result<String> {
        let projects = self.projects().await?;
        if let Some(items) = projects.as_array() {
            if let Some(project) = items.iter().find(|item| {
                item["name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case("pockymoe"))
            }) {
                if let Some(envs) = project["environments"].as_array() {
                    if let Some(env_id) = envs
                        .iter()
                        .find(|env| env["isDefault"] == true)
                        .or_else(|| envs.first())
                        .and_then(|env| env["environmentId"].as_str())
                        .filter(|id| !id.is_empty())
                    {
                        return Ok(env_id.to_owned());
                    }
                }
                if let Some(project_id) = project["projectId"].as_str().filter(|id| !id.is_empty())
                {
                    return self
                        .create_environment(
                            project_id,
                            "production",
                            "Pockymoe isolated execution environments",
                        )
                        .await;
                }
            }
        }
        let (project_id, env_id) = self
            .create_project(
                "Pockymoe",
                "Dedicated project for Pockymoe isolated execution environments",
            )
            .await?;
        if let Some(env_id) = env_id {
            return Ok(env_id);
        }
        self.create_environment(
            &project_id,
            "production",
            "Pockymoe isolated execution environments",
        )
        .await
    }

    pub async fn compose(&self, id: &str) -> Result<Value> {
        let value = self
            .request(Method::GET, "compose.one", json!({"composeId":id}))
            .await?;
        ensure!(
            value["composeId"] == id,
            "Dokploy Compose detail identity differs"
        );
        Ok(value)
    }

    pub async fn environment(&self, id: &str) -> Result<Value> {
        self.request(Method::GET, "environment.one", json!({"environmentId":id}))
            .await
    }

    pub async fn optional_compose(&self, id: &str) -> Result<Option<Value>> {
        match self.compose(id).await {
            Ok(value) => Ok(Some(value)),
            Err(error)
                if error
                    .downcast_ref::<HttpFailure>()
                    .is_some_and(|v| v.status == 404) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub async fn jobs_idle(&self, id: &str) -> Result<bool> {
        let jobs = self
            .request(Method::GET, "deployment.queueList", json!({}))
            .await?;
        let jobs = jobs
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Dokploy deployment queue response is invalid"))?;
        Ok(!jobs.iter().any(|job| job["data"]["composeId"] == id))
    }

    pub async fn create(
        &self,
        environment_id: &str,
        app_name: &str,
        compose: &str,
        options: &CreateOptions<'_>,
    ) -> Result<String> {
        let response = self
            .request(
                Method::POST,
                "compose.create",
                create_payload(environment_id, app_name, compose, options),
            )
            .await?;
        response["composeId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Dokploy did not return a compose identity; reconcile before retrying"
                )
            })
    }

    /// Replace the raw spec and clear any lifecycle command. This does not deploy.
    pub async fn update(
        &self,
        id: &str,
        compose: &str,
        network: &ServiceNetwork<'_>,
    ) -> Result<()> {
        self.request(
            Method::POST,
            "compose.update",
            update_payload(id, compose, network),
        )
        .await?;
        Ok(())
    }

    pub async fn deploy(&self, id: &str) -> Result<()> {
        self.request(
            Method::POST,
            "compose.deploy",
            json!({"composeId":id,"freshVolumes":false}),
        )
        .await?;
        Ok(())
    }

    /// Dokploy v0.30.6 stop/delete omit an explicit Compose file/cwd. Execute
    /// the fixed lifecycle command through its deployment runner, which runs in
    /// the managed raw Compose code directory. Never accept a caller command.
    pub async fn stop_or_down(&self, id: &str, app_name: &str, destroy: bool) -> Result<()> {
        ensure!(
            !app_name.is_empty()
                && app_name.len() <= 63
                && app_name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "invalid managed Compose project identity"
        );
        let operation = if destroy {
            "down --remove-orphans"
        } else {
            "stop"
        };
        self.run_fixed(
            id,
            &format!("compose -p {app_name} -f docker-compose.yml {operation}"),
        )
        .await
    }

    /// Remove named Docker volumes on the resource's server through the same
    /// deployment runner. Names are validated, `-f` makes missing ones a no-op.
    /// Call only after the owned containers are down.
    pub async fn remove_volumes(&self, id: &str, names: &[&str]) -> Result<()> {
        ensure!(
            !names.is_empty()
                && names.iter().all(|name| {
                    !name.is_empty()
                        && name.len() <= 128
                        && name.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                        })
                }),
            "invalid managed volume identity"
        );
        self.run_fixed(id, &format!("volume rm -f {}", names.join(" ")))
            .await
    }

    async fn run_fixed(&self, id: &str, command: &str) -> Result<()> {
        self.request(
            Method::POST,
            "compose.update",
            json!({"composeId":id,"command":command}),
        )
        .await?;
        self.deploy(id).await
    }

    pub async fn clean_queues(&self, id: &str) -> Result<()> {
        self.request(Method::POST, "compose.cleanQueues", json!({"composeId":id}))
            .await?;
        Ok(())
    }

    pub async fn delete(&self, id: &str, delete_volumes: bool) -> Result<()> {
        self.request(
            Method::POST,
            "compose.delete",
            json!({"composeId":id,"deleteVolumes":delete_volumes}),
        )
        .await?;
        Ok(())
    }
}

fn create_payload(
    environment_id: &str,
    app_name: &str,
    compose: &str,
    options: &CreateOptions<'_>,
) -> Value {
    json!({
        "name":app_name, "appName":app_name, "environmentId":environment_id,
        "description":options.description,
        "sourceType":"raw", "composeType":"docker-compose", "composeFile":compose,
        "serverId":options.server_id
    })
}

fn update_payload(id: &str, compose: &str, network: &ServiceNetwork<'_>) -> Value {
    json!({
        "composeId":id, "sourceType":"raw", "composeType":"docker-compose",
        "composeFile":compose, "autoDeploy":false, "randomize":false,
        "isolatedDeployment":false, "isolatedDeploymentsVolume":false,
        "createEnvFile":false, "env":"", "command":"",
        "serviceNetworks":[{
            "serviceName":network.service_name,"networkIds":[],
            "detachDokployNetwork":network.detach_dokploy_network
        }]
    })
}

pub(crate) fn find_owned_compose(
    value: &Value,
    name: &str,
    environment: &str,
) -> Result<Option<String>> {
    // v0.30.6 environment.one returns name/id summaries, without appName or
    // environmentId on each Compose. Fetch compose.one before trusting a match.
    ensure!(
        value["environmentId"] == environment,
        "Dokploy environment identity differs"
    );
    let entries = value["compose"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Dokploy environment Compose listing is unavailable"))?;
    let mut matches = entries
        .iter()
        .filter(|entry| entry["name"] == name)
        .map(|entry| {
            entry["composeId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| anyhow::anyhow!("Dokploy Compose listing has no identity"))
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        matches.len() <= 1,
        "multiple Dokploy resources claim the environment identity"
    );
    Ok(matches.pop())
}

/// Environments: the resource must run on the Dokploy host itself, because
/// execution needs the Supervisor's own storage.
pub(crate) fn verify_owned_compose(
    value: &Value,
    name: &str,
    environment: &str,
    expected_app_name: Option<&str>,
) -> Result<String> {
    ensure!(
        value["name"] == name && value["environmentId"] == environment,
        "Dokploy resource ownership differs"
    );
    ensure!(
        value.get("serverId") == Some(&Value::Null),
        "remote Dokploy execution has no same-storage adapter"
    );
    verify_owned_shape(value, name, expected_app_name)
}

/// Sandboxes: the resource must be on the configured server (`None` is the
/// Dokploy host). It brings its own named volumes, so a remote server is fine.
pub(crate) fn verify_owned_compose_on_server(
    value: &Value,
    name: &str,
    environment: &str,
    server_id: Option<&str>,
    expected_app_name: Option<&str>,
) -> Result<String> {
    ensure!(
        value["name"] == name && value["environmentId"] == environment,
        "Dokploy resource ownership differs"
    );
    let expected_server = server_id.map_or(Value::Null, |id| Value::String(id.into()));
    ensure!(
        value.get("serverId").unwrap_or(&Value::Null) == &expected_server,
        "Dokploy resource runs on a different server"
    );
    verify_owned_shape(value, name, expected_app_name)
}

fn verify_owned_shape(
    value: &Value,
    name: &str,
    expected_app_name: Option<&str>,
) -> Result<String> {
    ensure!(
        value["sourceType"] == "raw" && value["composeType"] == "docker-compose",
        "Dokploy resource is not the managed raw Compose application"
    );
    let app_name = value["appName"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Dokploy Compose project identity is unavailable"))?;
    ensure!(
        !app_name.is_empty()
            && app_name.len() <= 63
            && app_name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && (app_name == name
                || app_name
                    .strip_prefix(name)
                    .is_some_and(|suffix| suffix.starts_with('-') && suffix.len() > 1)),
        "Dokploy Compose project identity differs"
    );
    ensure!(
        expected_app_name.is_none_or(|expected| expected == app_name),
        "Dokploy Compose project identity changed"
    );
    Ok(app_name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The client was extracted from environments; their requests must stay
    /// byte-identical to the historical literals.
    #[test]
    fn environment_requests_are_unchanged_by_the_extraction() {
        assert_eq!(
            create_payload("env", "app", "yaml", &CreateOptions::ENVIRONMENT),
            json!({
                "name":"app", "appName":"app", "environmentId":"env",
                "description":"Pockymoe execution environment; project and state storage are external",
                "sourceType":"raw", "composeType":"docker-compose", "composeFile":"yaml",
                "serverId":null
            })
        );
        assert_eq!(
            update_payload("id", "yaml", &ServiceNetwork::ENVIRONMENT),
            json!({
                "composeId":"id", "sourceType":"raw", "composeType":"docker-compose",
                "composeFile":"yaml", "autoDeploy":false, "randomize":false,
                "isolatedDeployment":false, "isolatedDeploymentsVolume":false,
                "createEnvFile":false, "env":"", "command":"",
                "serviceNetworks":[{"serviceName":"worker","networkIds":[],"detachDokployNetwork":true}]
            })
        );
    }

    #[test]
    fn server_scoped_ownership_accepts_only_the_configured_server() {
        let owned = json!({
            "name":"pmsbx-a","environmentId":"env","serverId":"srv",
            "sourceType":"raw","composeType":"docker-compose","appName":"pmsbx-a-x1y2z3"
        });
        assert!(
            verify_owned_compose_on_server(&owned, "pmsbx-a", "env", Some("srv"), None).is_ok()
        );
        assert!(verify_owned_compose_on_server(&owned, "pmsbx-a", "env", None, None).is_err());
        assert!(
            verify_owned_compose_on_server(&owned, "pmsbx-a", "env", Some("other"), None).is_err()
        );
        assert!(verify_owned_compose(&owned, "pmsbx-a", "env", None).is_err());
        let mut local = owned.clone();
        local["serverId"] = Value::Null;
        assert!(verify_owned_compose_on_server(&local, "pmsbx-a", "env", None, None).is_ok());
    }
}
