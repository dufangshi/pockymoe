use anyhow::{ensure, Result};
use pockymoe_protocol::{EnvironmentDto, EnvironmentMountDto};
use serde_json::{json, Value};

pub(super) const WORKER_PATH: &str = "/opt/pockymoe/bin/pockymoe";
pub(super) const STATE_PATH: &str = "/pockymoe/state";
pub(super) const BRIDGE_PATH: &str = "/pockymoe/bridge";
const NETWORK_KEY: &str = "environment";

pub(super) fn network_name(id: &str) -> String {
    format!("pockymoe-env-{id}-net")
}

fn literal(value: &str) -> String {
    value.replace('$', "$$")
}

pub(super) fn render(dto: &EnvironmentDto, image: &str, uid_gid: &str) -> Result<String> {
    ensure!(
        !dto.id.is_empty()
            && dto.id.len() <= 64
            && dto
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid environment identity for compose resource names"
    );
    ensure!(
        !uid_gid.starts_with("0:"),
        "environment processes cannot run as root"
    );
    let mounts: Vec<Value> = dto.mounts.iter().map(|mount: &EnvironmentMountDto| json!({
        "type":"bind", "source":literal(&mount.source), "target":literal(&mount.target),
        "read_only":mount.read_only, "bind":{"propagation":"rprivate","create_host_path":false}
    })).collect();
    let working = dto.worktree_path.as_ref().unwrap_or(&dto.workspace_path);
    let service = json!({
        "image":literal(image), "container_name":format!("pockymoe-env-{}-g{}",dto.id,dto.generation),
        "entrypoint":[WORKER_PATH], "command":["environment-worker","serve"],
        "user":uid_gid, "working_dir":literal(working), "init":true,
        "ipc":"private", "privileged":false,
        "cap_drop":["ALL"], "security_opt":["no-new-privileges:true"],
        "read_only":true, "restart":"no", "stop_grace_period":"10s",
        "cpus":dto.limits.cpu, "mem_limit":dto.limits.memory_bytes,
        "memswap_limit":dto.limits.memory_bytes, "pids_limit":dto.limits.pids,
        "ulimits":{"nofile":{"soft":dto.limits.nofile,"hard":dto.limits.nofile}},
        "tmpfs":["/tmp:rw,nosuid,nodev,size=268435456","/run:rw,nosuid,nodev,size=16777216"],
        "environment":{
            "HOME":STATE_PATH, "CODEX_HOME":"/pockymoe/state/codex",
            "XDG_CONFIG_HOME":"/pockymoe/state/config", "XDG_CACHE_HOME":"/pockymoe/state/cache",
            "POCKYMOE_ENVIRONMENT_WORKER":"1",
            "POCKYMOE_ENVIRONMENT_ID":dto.id,"POCKYMOE_ENVIRONMENT_GENERATION":dto.generation.to_string()
        },
        "volumes":mounts,
        "networks":[NETWORK_KEY],
        "labels":{
            "ca.pockymoe.environment":dto.id,"ca.pockymoe.generation":dto.generation.to_string()
        }
    });
    Ok(serde_yaml::to_string(&json!({
        "services":{"worker":service},
        "networks":{
            NETWORK_KEY:{"name":network_name(&dto.id),"driver":"bridge"}
        }
    }))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pockymoe_protocol::EnvironmentLimitsDto;

    fn sample_dto(id: &str) -> EnvironmentDto {
        EnvironmentDto {
            id: id.into(),
            name: "test".into(),
            connection_id: "c".into(),
            provider: "dokploy".into(),
            thread_id: "t".into(),
            workspace_id: None,
            created_by: "owner".into(),
            generation: 1,
            state: "stopped".into(),
            container_id: None,
            compose_id: None,
            workspace_path: "/work/$HOME:hello".into(),
            worktree_path: None,
            mounts: vec![
                EnvironmentMountDto {
                    source: "/data/$HOME:hello".into(),
                    target: "/work/$HOME:hello".into(),
                    read_only: false,
                },
                EnvironmentMountDto {
                    source: "/state/env-private".into(),
                    target: STATE_PATH.into(),
                    read_only: false,
                },
                EnvironmentMountDto {
                    source: "/bridge/env-gen1".into(),
                    target: BRIDGE_PATH.into(),
                    read_only: true,
                },
            ],
            extra_mounts: vec![],
            sign_in_mounts: vec![],
            limits: EnvironmentLimitsDto {
                cpu: 1.0,
                memory_bytes: 536870912,
                pids: 128,
                nofile: 1024,
            },
            observed_limits: None,
            last_error: None,
            disk_quota_supported: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn compose_uses_dedicated_bridge_network_and_preserves_file_isolation() {
        let dto = sample_dto("env-alpha");
        let yaml = render(&dto, "fixture:1", "1000:1000").unwrap();
        let value: Value = serde_yaml::from_str(&yaml).unwrap();
        let worker = &value["services"]["worker"];

        // Own Docker bridge network; no network_mode: none, no Dokploy network, no proxy env.
        assert!(worker.get("network_mode").is_none());
        assert_eq!(worker["networks"], json!(["environment"]));
        assert_eq!(
            value["networks"]["environment"],
            json!({"name": "pockymoe-env-env-alpha-net", "driver": "bridge"})
        );
        assert!(!yaml.contains("dokploy-network"));
        for proxy_var in [
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
        ] {
            assert!(
                worker["environment"].get(proxy_var).is_none(),
                "{proxy_var} must not be set in compose"
            );
        }

        // Distinct environments receive distinct bridge networks.
        let other_yaml = render(&sample_dto("env-beta"), "fixture:1", "1000:1000").unwrap();
        let other: Value = serde_yaml::from_str(&other_yaml).unwrap();
        assert_eq!(
            other["networks"]["environment"]["name"],
            "pockymoe-env-env-beta-net"
        );
        assert_ne!(
            value["networks"]["environment"]["name"],
            other["networks"]["environment"]["name"]
        );

        // File isolation invariants remain identical.
        assert_eq!(worker["user"], "1000:1000");
        assert_eq!(worker["privileged"], false);
        assert_eq!(worker["cap_drop"], json!(["ALL"]));
        assert_eq!(worker["security_opt"], json!(["no-new-privileges:true"]));
        assert_eq!(worker["read_only"], true);
        assert_eq!(worker["ipc"], "private");
        assert_eq!(worker["init"], true);
        assert_eq!(worker["environment"]["HOME"], STATE_PATH);
        for forbidden in ["ports", "expose", "devices", "cap_add", "pid", "env_file"] {
            assert!(
                worker.get(forbidden).is_none(),
                "{forbidden} must not be set"
            );
        }
        assert!(!yaml.contains("docker.sock"));
        let volumes = worker["volumes"].as_array().unwrap();
        assert_eq!(volumes.len(), dto.mounts.len());
        assert_eq!(volumes[0]["source"], "/data/$$HOME:hello");
        assert_eq!(volumes[0]["target"], "/work/$$HOME:hello");
        assert_eq!(volumes[0]["bind"]["propagation"], "rprivate");
        assert_eq!(volumes[0]["bind"]["create_host_path"], false);
        assert_eq!(volumes[1]["target"], STATE_PATH);
        assert_eq!(volumes[2]["target"], BRIDGE_PATH);
        assert_eq!(volumes[2]["read_only"], true);
        assert!(render(&dto, "fixture:1", "0:0").is_err());
        assert!(render(&sample_dto("../bad"), "fixture:1", "1000:1000").is_err());
    }
}
