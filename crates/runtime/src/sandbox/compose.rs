//! Raw Compose spec of one sandbox (design #194 §4.1): a networked, non-root
//! Supervisor with two named volumes, no published ports, no Docker socket and
//! no host bind mounts.
use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use pockymoe_protocol::EnvironmentLimitsDto;
use serde_json::json;
#[cfg(test)]
use serde_json::Value;

pub(crate) const SERVICE: &str = "supervisor";
pub(crate) const STATE_PATH: &str = "/pockymoe/state";
pub(crate) const WORK_PATH: &str = "/pockymoe/workspace";
pub(crate) const LABEL: &str = "ca.pockymoe.sandbox";
const USER: &str = "1000:1000";

/// Deterministic names, so another provisioner can adopt the resources.
pub(crate) fn app_name(id: &str) -> String {
    format!("pmsbx-{id}")
}

pub(crate) fn state_volume(id: &str) -> String {
    format!("pmsbx-{id}-state")
}

pub(crate) fn work_volume(id: &str) -> String {
    format!("pmsbx-{id}-work")
}

fn network(id: &str) -> String {
    format!("pmsbx-{id}-net")
}

/// Compose interpolates `$`; every value here is literal.
fn literal(value: &str) -> String {
    value.replace('$', "$$")
}

pub(crate) struct SandboxSpec<'a> {
    pub id: &'a str,
    pub image: &'a str,
    pub limits: &'a EnvironmentLimitsDto,
    /// Provisioner-supplied variables; the fixed ones below always win.
    pub environment: BTreeMap<&'static str, String>,
}

pub(crate) fn render(spec: &SandboxSpec<'_>) -> Result<String> {
    ensure!(
        super::valid_id(spec.id),
        "invalid sandbox identity for resource names"
    );
    let mut environment: BTreeMap<&str, String> = spec
        .environment
        .iter()
        .map(|(k, v)| (*k, literal(v)))
        .collect();
    environment.insert("HOME", STATE_PATH.into());
    environment.insert("POCKYMOE_WORKSPACE_ROOT", WORK_PATH.into());
    environment.insert("POCKYMOE_HOST", "127.0.0.1".into());
    let limits = spec.limits;
    let service = json!({
        "image":literal(spec.image), "container_name":app_name(spec.id),
        "user":USER, "init":true, "ipc":"private", "privileged":false,
        "cap_drop":["ALL"], "security_opt":["no-new-privileges:true"],
        "read_only":true, "restart":"unless-stopped", "stop_grace_period":"30s",
        "cpus":limits.cpu, "mem_limit":limits.memory_bytes,
        "memswap_limit":limits.memory_bytes, "pids_limit":limits.pids,
        "ulimits":{"nofile":{"soft":limits.nofile,"hard":limits.nofile}},
        // The image contract (containers/sandbox): only /tmp is writable
        // besides the two volumes.
        "tmpfs":["/tmp:rw,nosuid,nodev,size=1073741824,mode=1777"],
        "environment":environment,
        "volumes":[
            {"type":"volume","source":"state","target":STATE_PATH},
            {"type":"volume","source":"work","target":WORK_PATH}
        ],
        "networks":["sandbox"],
        "labels":{LABEL:spec.id}
    });
    Ok(serde_yaml::to_string(&json!({
        "services":{SERVICE:service},
        "networks":{"sandbox":{"name":network(spec.id),"driver":"bridge"}},
        "volumes":{
            "state":{"name":state_volume(spec.id)},
            "work":{"name":work_volume(spec.id)}
        }
    }))?)
}

/// Structural checks the tests (and callers) rely on; never trust a template.
#[cfg(test)]
pub(crate) fn assert_confined(yaml: &str) -> Value {
    let value: Value = serde_yaml::from_str(yaml).unwrap();
    let services = value["services"].as_object().unwrap();
    assert_eq!(services.len(), 1);
    let service = &value["services"][SERVICE];
    for forbidden in [
        "ports",
        "expose",
        "network_mode",
        "devices",
        "cap_add",
        "pid",
        "env_file",
    ] {
        assert!(service.get(forbidden).is_none(), "{forbidden} is set");
    }
    assert_eq!(service["privileged"], false);
    assert_eq!(service["read_only"], true);
    assert_eq!(service["user"], USER);
    assert_eq!(service["restart"], "unless-stopped");
    for volume in service["volumes"].as_array().unwrap() {
        assert_eq!(volume["type"], "volume", "only named volumes");
        assert!(!volume["source"].as_str().unwrap().starts_with('/'));
    }
    assert!(!yaml.contains("docker.sock"));
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_compose_is_networked_confined_and_literal() {
        let limits = pockymoe_protocol::SandboxSize::Small.limits();
        let mut environment = BTreeMap::new();
        environment.insert("POCKYMOE_RELAY_AGENT_TOKEN", "tok$en".to_owned());
        environment.insert("HOME", "/root".to_owned());
        let yaml = render(&SandboxSpec {
            id: "abc-1",
            image: "ghcr.io/dufangshi/pockymoe-sandbox:1.2.3",
            limits: &limits,
            environment,
        })
        .unwrap();
        let value = assert_confined(&yaml);
        let service = &value["services"]["supervisor"];
        assert_eq!(
            service["environment"]["POCKYMOE_RELAY_AGENT_TOKEN"],
            "tok$$en"
        );
        assert_eq!(service["environment"]["HOME"], STATE_PATH);
        assert_eq!(service["environment"]["POCKYMOE_WORKSPACE_ROOT"], WORK_PATH);
        assert_eq!(service["cpus"], 2.0);
        assert_eq!(service["mem_limit"], limits.memory_bytes);
        assert_eq!(service["memswap_limit"], limits.memory_bytes);
        assert_eq!(service["pids_limit"], 4096);
        assert_eq!(service["ulimits"]["nofile"]["hard"], 65536);
        assert_eq!(service["cap_drop"], json!(["ALL"]));
        assert_eq!(service["init"], true);
        assert_eq!(service["security_opt"], json!(["no-new-privileges:true"]));
        assert_eq!(
            service["tmpfs"],
            json!(["/tmp:rw,nosuid,nodev,size=1073741824,mode=1777"]),
            "only /tmp, world-writable with the sticky bit"
        );
        assert!(service["environment"].get("POCKYMOE_SANDBOX_ID").is_none());
        assert_eq!(service["networks"][0], "sandbox");
        assert_eq!(value["networks"]["sandbox"]["driver"], "bridge");
        assert_eq!(value["volumes"]["state"]["name"], "pmsbx-abc-1-state");
        assert_eq!(value["volumes"]["work"]["name"], "pmsbx-abc-1-work");
        assert_eq!(service["volumes"][0]["target"], STATE_PATH);
        assert_eq!(service["volumes"][1]["target"], WORK_PATH);
        assert!(render(&SandboxSpec {
            id: "../x",
            image: "i:1",
            limits: &limits,
            environment: BTreeMap::new(),
        })
        .is_err());
    }
}
