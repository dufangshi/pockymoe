//! Raw Compose spec of one persistent Dokploy sandbox: a networked, non-root
//! (UID 1000) Supervisor with `restart: unless-stopped`, two named volumes
//! (`state` & `work`), mandatory resource limits, privilege profile
//! (`standard` with container-internal `sudo`, or `locked` with read-only root
//! and `no-new-privileges`), optional `/dev/net/tun`, and optional validated
//! host AI sign-in / directory bind mounts.
use std::{collections::BTreeMap, path::Path};

use anyhow::{ensure, Result};
use pockymoe_protocol::{EnvironmentLimitsDto, SandboxPrivilegeProfile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub(crate) const SERVICE: &str = "supervisor";
pub(crate) const STATE_PATH: &str = "/pockymoe/state";
pub(crate) const WORK_PATH: &str = "/pockymoe/workspace";
pub(crate) const LABEL: &str = "ca.pockymoe.sandbox";
const USER: &str = "1000:1000";

/// Capabilities granted to the default `standard` sandbox profile so UID 1000
/// can run `sudo`, install system packages (`apt`), bind low ports inside its
/// isolated network, and manage files/processes — without ever enabling
/// `privileged: true`, `SYS_ADMIN`, `SYS_PTRACE`, `SYS_MODULE`, `NET_RAW`, or
/// `MKNOD`.
pub(crate) const STANDARD_CAP_ADD: &[&str] = &[
    "CHOWN",
    "DAC_OVERRIDE",
    "FOWNER",
    "FSETID",
    "SETUID",
    "SETGID",
    "SETFCAP",
    "KILL",
    "NET_BIND_SERVICE",
    "AUDIT_WRITE",
];

pub(crate) const TUN_DEVICE: &str = "/dev/net/tun:/dev/net/tun";

/// One validated host bind mount rendered into Compose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SandboxBindMount {
    pub source: String,
    pub target: String,
    pub read_only: bool,
}

/// Deterministic names, so host restarts never rebuild the container and
/// another provisioner can adopt org resources.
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
    pub profile: SandboxPrivilegeProfile,
    pub allow_tun: bool,
    pub bind_mounts: &'a [SandboxBindMount],
    /// Provisioner / sign-in variables; the fixed ones below always win.
    pub environment: BTreeMap<String, String>,
}

fn validate_bind_mounts(mounts: &[SandboxBindMount]) -> Result<()> {
    let mut targets: Vec<&Path> = Vec::with_capacity(mounts.len());
    for mount in mounts {
        for (what, raw) in [("source", &mount.source), ("target", &mount.target)] {
            ensure!(
                !raw.is_empty()
                    && raw.len() <= 4096
                    && Path::new(raw).is_absolute()
                    && !raw.contains(['\0', '\r', '\n', ',']),
                "invalid sandbox bind mount {what}"
            );
            let p = Path::new(raw);
            ensure!(p != Path::new("/"), "cannot bind mount filesystem root");
            ensure!(
                !p.file_name().is_some_and(|n| n == "docker.sock") && !raw.contains("docker.sock"),
                "docker.sock cannot be mounted into a sandbox"
            );
        }
        let source = Path::new(&mount.source);
        ensure!(
            !["/etc", "/proc", "/sys", "/dev", "/run", "/var/run", "/root"]
                .iter()
                .any(|sys| source.starts_with(sys)),
            "system host directory cannot be mounted into a sandbox"
        );
        let target = Path::new(&mount.target);
        ensure!(
            target != Path::new(STATE_PATH)
                && target != Path::new(WORK_PATH)
                && !target.starts_with("/opt/pockymoe")
                && target != Path::new("/tmp")
                && !target.starts_with("/proc")
                && !target.starts_with("/sys")
                && !target.starts_with("/dev"),
            "bind mount target collides with reserved sandbox path"
        );
        ensure!(
            !targets
                .iter()
                .any(|existing| crate::environment::storage::overlap(existing, target)),
            "overlapping sandbox bind mount targets"
        );
        targets.push(target);
    }
    Ok(())
}

pub(crate) fn render(spec: &SandboxSpec<'_>) -> Result<String> {
    ensure!(
        super::valid_id(spec.id),
        "invalid sandbox identity for resource names"
    );
    ensure!(
        !spec.allow_tun || spec.profile == SandboxPrivilegeProfile::Standard,
        "allowTun is only supported with the standard privilege profile"
    );
    validate_bind_mounts(spec.bind_mounts)?;

    let mut environment: BTreeMap<String, String> = spec
        .environment
        .iter()
        .map(|(k, v)| (k.clone(), literal(v)))
        .collect();
    environment.insert("HOME".into(), STATE_PATH.into());
    environment.insert("POCKYMOE_WORKSPACE_ROOT".into(), WORK_PATH.into());
    environment.insert("POCKYMOE_HOST".into(), "127.0.0.1".into());

    let mut volumes = vec![
        json!({"type": "volume", "source": "state", "target": STATE_PATH}),
        json!({"type": "volume", "source": "work", "target": WORK_PATH}),
    ];
    for mount in spec.bind_mounts {
        volumes.push(json!({
            "type": "bind",
            "source": literal(&mount.source),
            "target": literal(&mount.target),
            "read_only": mount.read_only,
            "bind": { "create_host_path": false }
        }));
    }

    let limits = spec.limits;
    let mut service = serde_json::Map::from_iter([
        ("image".into(), json!(literal(spec.image))),
        ("container_name".into(), json!(app_name(spec.id))),
        ("user".into(), json!(USER)),
        ("init".into(), json!(true)),
        ("ipc".into(), json!("private")),
        ("privileged".into(), json!(false)),
        ("cap_drop".into(), json!(["ALL"])),
        ("restart".into(), json!("unless-stopped")),
        ("stop_grace_period".into(), json!("30s")),
        ("cpus".into(), json!(limits.cpu)),
        ("mem_limit".into(), json!(limits.memory_bytes)),
        ("memswap_limit".into(), json!(limits.memory_bytes)),
        ("pids_limit".into(), json!(limits.pids)),
        (
            "ulimits".into(),
            json!({"nofile": {"soft": limits.nofile, "hard": limits.nofile}}),
        ),
        (
            "tmpfs".into(),
            json!(["/tmp:rw,nosuid,nodev,size=1073741824,mode=1777"]),
        ),
        ("environment".into(), json!(environment)),
        ("volumes".into(), Value::Array(volumes)),
        ("networks".into(), json!(["sandbox"])),
        ("labels".into(), json!({LABEL: spec.id})),
    ]);

    match spec.profile {
        SandboxPrivilegeProfile::Standard => {
            service.insert("read_only".into(), json!(false));
            let mut caps: Vec<&str> = STANDARD_CAP_ADD.to_vec();
            if spec.allow_tun {
                caps.push("NET_ADMIN");
                service.insert("devices".into(), json!([TUN_DEVICE]));
            }
            service.insert("cap_add".into(), json!(caps));
        }
        SandboxPrivilegeProfile::Locked => {
            service.insert("read_only".into(), json!(true));
            service.insert("security_opt".into(), json!(["no-new-privileges:true"]));
        }
    }

    Ok(serde_yaml::to_string(&json!({
        "services": { SERVICE: Value::Object(service) },
        "networks": { "sandbox": { "name": network(spec.id), "driver": "bridge" } },
        "volumes": {
            "state": { "name": state_volume(spec.id) },
            "work": { "name": work_volume(spec.id) }
        }
    }))?)
}

/// Structural safety checks the tests rely on; never trust a template.
#[cfg(test)]
pub(crate) fn assert_safe_profile(
    yaml: &str,
    profile: SandboxPrivilegeProfile,
    allow_tun: bool,
    allow_bind_mounts: bool,
) -> Value {
    let value: Value = serde_yaml::from_str(yaml).unwrap();
    let services = value["services"].as_object().unwrap();
    assert_eq!(services.len(), 1);
    let service = &value["services"][SERVICE];
    for forbidden in ["ports", "expose", "network_mode", "pid", "env_file"] {
        assert!(service.get(forbidden).is_none(), "{forbidden} is set");
    }
    assert_eq!(service["privileged"], false);
    assert_eq!(service["user"], USER);
    assert_eq!(service["restart"], "unless-stopped");
    assert_eq!(service["cap_drop"], json!(["ALL"]));
    assert!(!yaml.contains("docker.sock"));
    for forbidden_cap in ["SYS_ADMIN", "SYS_PTRACE", "SYS_MODULE", "NET_RAW", "MKNOD"] {
        assert!(
            !yaml.contains(forbidden_cap),
            "forbidden capability {forbidden_cap} present"
        );
    }

    match profile {
        SandboxPrivilegeProfile::Standard => {
            assert_eq!(service["read_only"], false);
            assert!(
                service.get("security_opt").is_none(),
                "standard profile must not set no-new-privileges so sudo works"
            );
            let mut expected_caps: Vec<&str> = STANDARD_CAP_ADD.to_vec();
            if allow_tun {
                expected_caps.push("NET_ADMIN");
                assert_eq!(service["devices"], json!([TUN_DEVICE]));
            } else {
                assert!(service.get("devices").is_none());
            }
            assert_eq!(service["cap_add"], json!(expected_caps));
        }
        SandboxPrivilegeProfile::Locked => {
            assert_eq!(service["read_only"], true);
            assert_eq!(service["security_opt"], json!(["no-new-privileges:true"]));
            assert!(service.get("cap_add").is_none());
            assert!(service.get("devices").is_none());
        }
    }

    let volumes = service["volumes"].as_array().unwrap();
    assert!(volumes.len() >= 2);
    assert_eq!(volumes[0]["type"], "volume");
    assert_eq!(volumes[1]["type"], "volume");
    if !allow_bind_mounts {
        for volume in volumes {
            assert_eq!(volume["type"], "volume", "only named volumes expected");
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_profile_enables_sudo_without_privileged_or_dangerous_caps() {
        let limits = pockymoe_protocol::SandboxSize::Small.limits();
        let mut environment = BTreeMap::new();
        environment.insert("POCKYMOE_RELAY_AGENT_TOKEN".into(), "tok$en".into());
        environment.insert("HOME".into(), "/root".into());
        let yaml = render(&SandboxSpec {
            id: "abc-1",
            image: "ghcr.io/dufangshi/pockymoe-sandbox:1.2.3",
            limits: &limits,
            profile: SandboxPrivilegeProfile::Standard,
            allow_tun: false,
            bind_mounts: &[],
            environment,
        })
        .unwrap();
        let value = assert_safe_profile(&yaml, SandboxPrivilegeProfile::Standard, false, false);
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
        assert_eq!(service["init"], true);
        assert_eq!(service["networks"][0], "sandbox");
        assert_eq!(value["networks"]["sandbox"]["driver"], "bridge");
        assert_eq!(value["volumes"]["state"]["name"], "pmsbx-abc-1-state");
        assert_eq!(value["volumes"]["work"]["name"], "pmsbx-abc-1-work");
    }

    #[test]
    fn standard_profile_with_tun_adds_net_admin_and_dev_net_tun() {
        let limits = pockymoe_protocol::SandboxSize::Medium.limits();
        let yaml = render(&SandboxSpec {
            id: "tun-1",
            image: "ghcr.io/dufangshi/pockymoe-sandbox:1.2.3",
            limits: &limits,
            profile: SandboxPrivilegeProfile::Standard,
            allow_tun: true,
            bind_mounts: &[],
            environment: BTreeMap::new(),
        })
        .unwrap();
        assert_safe_profile(&yaml, SandboxPrivilegeProfile::Standard, true, false);
    }

    #[test]
    fn locked_profile_sets_read_only_and_no_new_privileges_and_rejects_tun() {
        let limits = pockymoe_protocol::SandboxSize::Small.limits();
        let yaml = render(&SandboxSpec {
            id: "lock-1",
            image: "ghcr.io/dufangshi/pockymoe-sandbox:1.2.3",
            limits: &limits,
            profile: SandboxPrivilegeProfile::Locked,
            allow_tun: false,
            bind_mounts: &[],
            environment: BTreeMap::new(),
        })
        .unwrap();
        assert_safe_profile(&yaml, SandboxPrivilegeProfile::Locked, false, false);

        assert!(render(&SandboxSpec {
            id: "lock-2",
            image: "ghcr.io/dufangshi/pockymoe-sandbox:1.2.3",
            limits: &limits,
            profile: SandboxPrivilegeProfile::Locked,
            allow_tun: true,
            bind_mounts: &[],
            environment: BTreeMap::new(),
        })
        .is_err());
    }

    #[test]
    fn bind_mounts_render_long_syntax_and_reject_dangerous_paths() {
        let limits = pockymoe_protocol::SandboxSize::Small.limits();
        let mounts = vec![
            SandboxBindMount {
                source: "/home/alice/.claude/.credentials.json".into(),
                target: "/pockymoe/state/claude/.credentials.json".into(),
                read_only: true,
            },
            SandboxBindMount {
                source: "/srv/projects/app$1".into(),
                target: "/srv/projects/app$1".into(),
                read_only: false,
            },
        ];
        let yaml = render(&SandboxSpec {
            id: "mnt-1",
            image: "ghcr.io/dufangshi/pockymoe-sandbox:1.2.3",
            limits: &limits,
            profile: SandboxPrivilegeProfile::Standard,
            allow_tun: false,
            bind_mounts: &mounts,
            environment: BTreeMap::from([(
                "CLAUDE_CONFIG_DIR".into(),
                "/pockymoe/state/claude".into(),
            )]),
        })
        .unwrap();
        let value = assert_safe_profile(&yaml, SandboxPrivilegeProfile::Standard, false, true);
        let volumes = value["services"]["supervisor"]["volumes"]
            .as_array()
            .unwrap();
        assert_eq!(volumes.len(), 4);
        assert_eq!(volumes[2]["type"], "bind");
        assert_eq!(volumes[2]["read_only"], true);
        assert_eq!(volumes[2]["bind"]["create_host_path"], false);
        assert_eq!(volumes[3]["source"], "/srv/projects/app$$1");
        assert_eq!(volumes[3]["read_only"], false);
        assert_eq!(
            value["services"]["supervisor"]["environment"]["CLAUDE_CONFIG_DIR"],
            "/pockymoe/state/claude"
        );

        // Forbidden sources / targets are rejected.
        for bad in [
            SandboxBindMount {
                source: "/var/run/docker.sock".into(),
                target: "/credentials/sock".into(),
                read_only: true,
            },
            SandboxBindMount {
                source: "/".into(),
                target: "/host".into(),
                read_only: true,
            },
            SandboxBindMount {
                source: "/srv/data".into(),
                target: "/pockymoe/state".into(),
                read_only: false,
            },
        ] {
            assert!(render(&SandboxSpec {
                id: "mnt-bad",
                image: "ghcr.io/dufangshi/pockymoe-sandbox:1.2.3",
                limits: &limits,
                profile: SandboxPrivilegeProfile::Standard,
                allow_tun: false,
                bind_mounts: &[bad],
                environment: BTreeMap::new(),
            })
            .is_err());
        }

        // Invalid sandbox ID is rejected.
        assert!(render(&SandboxSpec {
            id: "../x",
            image: "i:1",
            limits: &limits,
            profile: SandboxPrivilegeProfile::Standard,
            allow_tun: false,
            bind_mounts: &[],
            environment: BTreeMap::new(),
        })
        .is_err());
    }
}
