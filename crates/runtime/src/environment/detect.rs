//! Local Docker/Dokploy detection, version gating and bounded maintenance jobs.
use std::{collections::BTreeSet, path::PathBuf, process::Stdio, time::Duration};

use anyhow::{ensure, Context, Result};
use pockymoe_protocol::{
    ConnectionPurpose, DokployJobDto, DokployStatusDto, EnvironmentConnectionDto,
    EnvironmentLimitsDto,
};
use serde_json::Value;

use super::storage;

pub const RECOMMENDED_DOKPLOY_VERSION: &str = "v0.30.6";
pub const SUPPORTED_DOKPLOY_RANGE: &str = "0.30.x";
pub const DOKPLOY_INSTALL_URL: &str = "https://dokploy.com/install.sh";
pub const DOKPLOY_INSTALL_COMMAND: &str = "curl -sSL https://dokploy.com/install.sh | sh";

pub(crate) fn validate_docker_host(value: Option<&str>) -> Result<()> {
    if let Some(endpoint) = value {
        let path = endpoint.strip_prefix("unix://").ok_or_else(|| {
            anyhow::anyhow!("only a local Unix Docker socket is supported for local Dokploy checks")
        })?;
        ensure!(
            std::path::Path::new(path).is_absolute()
                && !path.contains(['\0', '\n', '\r', '?', '#']),
            "invalid local Docker socket path"
        );
    }
    Ok(())
}

const MAX_LOG_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DokployDetection {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub local_url: Option<String>,
    pub service_name: Option<String>,
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Supported Dokploy REST API range validated by `docs/environments.md`.
pub fn is_supported_dokploy_version(version: &str) -> bool {
    matches!(parse_semver(version), Some((0, 30, _)))
}

pub fn dokploy_update_available(current: &str, target: &str) -> bool {
    match (parse_semver(current), parse_semver(target)) {
        (Some(cur), Some(tgt)) => is_supported_dokploy_version(target) && tgt > cur,
        _ => false,
    }
}

pub fn classify_dokploy_state(
    installed: bool,
    running: bool,
    version: Option<&str>,
) -> &'static str {
    if !installed {
        "notInstalled"
    } else if !running {
        "stopped"
    } else if version.is_some_and(is_supported_dokploy_version) {
        "running"
    } else {
        "unsupportedVersion"
    }
}

pub fn is_dokploy_image(image: &str) -> bool {
    let without_digest = image.split('@').next().unwrap_or(image);
    let repo = without_digest
        .rsplit_once(':')
        .map(|(left, _)| left)
        .unwrap_or(without_digest)
        .to_ascii_lowercase();
    repo == "dokploy/dokploy" || repo.ends_with("/dokploy/dokploy")
}

pub fn parse_dokploy_image_version(image: &str, labels: Option<&Value>) -> Option<String> {
    let without_digest = image.split('@').next().unwrap_or(image);
    if let Some((_, tag)) = without_digest.rsplit_once(':') {
        let tag = tag.trim();
        if parse_semver(tag).is_some() {
            return Some(if tag.starts_with('v') {
                tag.to_owned()
            } else {
                format!("v{tag}")
            });
        }
    }
    if let Some(labels) = labels.and_then(Value::as_object) {
        for key in [
            "org.opencontainers.image.version",
            "org.label-schema.version",
            "version",
        ] {
            if let Some(raw) = labels.get(key).and_then(Value::as_str) {
                if parse_semver(raw).is_some() {
                    let trimmed = raw.trim();
                    return Some(if trimmed.starts_with('v') {
                        trimmed.to_owned()
                    } else {
                        format!("v{trimmed}")
                    });
                }
            }
        }
    }
    None
}

pub fn extract_published_port(inspect: &Value) -> Option<u16> {
    if let Some(ports) = inspect["Endpoint"]["Ports"].as_array() {
        for entry in ports {
            if entry["TargetPort"].as_u64() == Some(3000) {
                if let Some(port) = entry["PublishedPort"]
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok())
                {
                    if port > 0 {
                        return Some(port);
                    }
                }
            }
        }
    }
    for map in [
        inspect["NetworkSettings"]["Ports"].as_object(),
        inspect["HostConfig"]["PortBindings"].as_object(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(bindings) = map.get("3000/tcp").and_then(Value::as_array) {
            for binding in bindings {
                if let Some(port) = binding["HostPort"]
                    .as_str()
                    .and_then(|raw| raw.parse::<u16>().ok())
                    .filter(|p| *p > 0)
                {
                    return Some(port);
                }
            }
        }
    }
    None
}

fn is_primary_dokploy_name(name: &str) -> bool {
    let clean = name.trim_start_matches('/');
    clean == "dokploy" || clean.starts_with("dokploy.") || clean.starts_with("dokploy-")
}

/// Prefer the primary `dokploy` Swarm service or container over unrelated test
/// fixtures that happen to use the same image.
pub fn parse_dokploy_detection(
    services: &[Value],
    containers: &[Value],
    health_3000_ok: bool,
) -> DokployDetection {
    let mut service_match = services
        .iter()
        .filter(|svc| {
            let name = svc["Spec"]["Name"].as_str().unwrap_or("");
            let image = svc["Spec"]["TaskTemplate"]["ContainerSpec"]["Image"]
                .as_str()
                .unwrap_or("");
            name == "dokploy" || is_dokploy_image(image)
        })
        .collect::<Vec<_>>();
    service_match.sort_by_key(|svc| usize::from(svc["Spec"]["Name"].as_str() != Some("dokploy")));

    let mut container_matches = containers
        .iter()
        .filter(|c| {
            let image = c["Config"]["Image"].as_str().unwrap_or("");
            is_dokploy_image(image)
        })
        .collect::<Vec<_>>();
    container_matches.sort_by_key(|c| {
        let name = c["Name"].as_str().unwrap_or("");
        let swarm_service = c["Config"]["Labels"]["com.docker.swarm.service.name"]
            .as_str()
            .unwrap_or("");
        let running = c["State"]["Running"] == true;
        let primary = swarm_service == "dokploy" || is_primary_dokploy_name(name);
        (usize::from(!primary), usize::from(!running))
    });

    if let Some(service) = service_match.first() {
        let service_name = service["Spec"]["Name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let image = service["Spec"]["TaskTemplate"]["ContainerSpec"]["Image"]
            .as_str()
            .unwrap_or("");
        let matching_container = container_matches.iter().find(|c| {
            service_name
                .as_deref()
                .is_some_and(|name| c["Config"]["Labels"]["com.docker.swarm.service.name"] == name)
        });
        let running = matching_container
            .map(|c| c["State"]["Running"] == true)
            .unwrap_or_else(|| {
                service["ServiceStatus"]["RunningTasks"]
                    .as_u64()
                    .is_some_and(|n| n > 0)
            });
        let version =
            parse_dokploy_image_version(image, matching_container.map(|c| &c["Config"]["Labels"]))
                .or_else(|| {
                    matching_container.and_then(|c| {
                        parse_dokploy_image_version(
                            c["Config"]["Image"].as_str().unwrap_or(""),
                            Some(&c["Config"]["Labels"]),
                        )
                    })
                });
        let port = extract_published_port(service)
            .or_else(|| matching_container.and_then(|c| extract_published_port(c)))
            .or_else(|| (running && health_3000_ok).then_some(3000));
        return DokployDetection {
            installed: true,
            running,
            version,
            local_url: port.map(|p| format!("http://127.0.0.1:{p}")),
            service_name,
        };
    }

    if let Some(container) = container_matches.first() {
        let running = container["State"]["Running"] == true;
        let version = parse_dokploy_image_version(
            container["Config"]["Image"].as_str().unwrap_or(""),
            Some(&container["Config"]["Labels"]),
        );
        let port = extract_published_port(container)
            .or_else(|| (running && health_3000_ok).then_some(3000));
        return DokployDetection {
            installed: true,
            running,
            version,
            local_url: port.map(|p| format!("http://127.0.0.1:{p}")),
            service_name: container["Config"]["Labels"]["com.docker.swarm.service.name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        };
    }

    DokployDetection {
        installed: false,
        running: false,
        version: None,
        local_url: None,
        service_name: None,
    }
}

pub fn default_limits_for_host(
    cpus: Option<f64>,
    memory_bytes: Option<u64>,
) -> EnvironmentLimitsDto {
    let cpu = cpus
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| (v / 2.0).floor().clamp(2.0, 8.0))
        .unwrap_or(4.0);
    let gib = 1024 * 1024 * 1024_u64;
    let memory_bytes = memory_bytes
        .filter(|v| *v > 0)
        .map(|v| (v / 2).clamp(4 * gib, 16 * gib))
        .unwrap_or(8 * gib);
    EnvironmentLimitsDto {
        cpu,
        memory_bytes,
        pids: pockymoe_protocol::SandboxSize::PIDS,
        nofile: pockymoe_protocol::SandboxSize::NOFILE,
    }
}

pub fn default_allowed_roots(candidates: &[PathBuf]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for candidate in candidates {
        if let Ok(roots) = storage::allowed_roots(&[candidate.to_string_lossy().into_owned()]) {
            for root in roots {
                let text = root.to_string_lossy().into_owned();
                if seen.insert(text.clone()) {
                    out.push(text);
                }
            }
        }
    }
    out
}

fn docker_executable() -> PathBuf {
    which::which("docker").unwrap_or_else(|_| PathBuf::from("docker"))
}

async fn docker_output(
    docker_host: Option<&str>,
    args: &[String],
    timeout_secs: u64,
) -> Result<Vec<u8>> {
    let endpoint = docker_host.unwrap_or("unix:///var/run/docker.sock");
    validate_docker_host(Some(endpoint))?;
    let config = tempfile::tempdir()?;
    let mut command = tokio::process::Command::new(docker_executable());
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .arg("--config")
        .arg(config.path())
        .arg("--host")
        .arg(endpoint)
        .args(args)
        .kill_on_drop(true)
        .stdin(Stdio::null());
    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), command.output())
        .await
        .map_err(|_| anyhow::anyhow!("local Docker command timed out"))?
        .map_err(|_| anyhow::anyhow!("local Docker executable could not start"))?;
    ensure!(
        output.status.success(),
        "{}",
        truncate_logs(&output.stderr, &output.stdout)
    );
    Ok(output.stdout)
}

fn truncate_logs(stderr: &[u8], stdout: &[u8]) -> String {
    let mut combined = String::new();
    let out = String::from_utf8_lossy(stdout);
    let err = String::from_utf8_lossy(stderr);
    if !out.trim().is_empty() {
        combined.push_str(out.trim());
    }
    if !err.trim().is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(err.trim());
    }
    if combined.len() > MAX_LOG_BYTES {
        let mut start = combined.len() - MAX_LOG_BYTES;
        while start < combined.len() && !combined.is_char_boundary(start) {
            start += 1;
        }
        combined = combined[start..].to_owned();
    }
    combined
}

async fn probe_loopback_dokploy_health() -> bool {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(2))
        .build()
    else {
        return false;
    };
    let Ok(response) = client.get("http://127.0.0.1:3000/api/health").send().await else {
        return false;
    };
    response.status().is_success()
}

pub fn dokploy_update_command(service_name: &str, target_version: &str) -> Result<String> {
    ensure!(
        !service_name.is_empty()
            && service_name.len() <= 128
            && service_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "invalid Dokploy service name"
    );
    ensure!(
        is_supported_dokploy_version(target_version),
        "target Dokploy version is outside the validated range ({SUPPORTED_DOKPLOY_RANGE})"
    );
    let normalized = if target_version.starts_with('v') {
        target_version.to_owned()
    } else {
        format!("v{target_version}")
    };
    Ok(format!(
        "docker service update --force --image dokploy/dokploy:{normalized} {service_name}"
    ))
}

pub fn select_connected_environment_connection<'a>(
    connections: &'a [EnvironmentConnectionDto],
    local_url: Option<&str>,
) -> Option<&'a EnvironmentConnectionDto> {
    let sandbox_conns =
        |c: &&EnvironmentConnectionDto| c.configured && c.serves(ConnectionPurpose::Sandboxes);
    connections
        .iter()
        .find(|c| {
            sandbox_conns(c)
                && local_url.is_some_and(|local| {
                    c.base_url.trim_end_matches('/') == local.trim_end_matches('/')
                })
        })
        .or_else(|| connections.iter().find(sandbox_conns))
        .or_else(|| connections.iter().find(|c| c.configured))
}

pub async fn probe_local_dokploy(
    docker_host: Option<&str>,
    connections: &[EnvironmentConnectionDto],
    allowed_root_candidates: &[PathBuf],
    job: Option<DokployJobDto>,
) -> DokployStatusDto {
    let default_roots = default_allowed_roots(allowed_root_candidates);
    // Sandboxes deploy this runtime's sandbox image unless a request names
    // another, so that is the image worth pulling (a connection saved for the
    // removed execution environments may still name the old worker image).
    let configured_image = crate::sandbox::default_sandbox_image();
    let pull_image_command = format!("docker image pull {configured_image}");

    let info_raw = docker_output(
        docker_host,
        &["info".into(), "--format".into(), "{{json .}}".into()],
        10,
    )
    .await;
    let info: Value = match info_raw.and_then(|bytes| {
        serde_json::from_slice(&bytes).context("Docker info returned invalid JSON")
    }) {
        Ok(value) => value,
        Err(error) => {
            let connected_conn = select_connected_environment_connection(connections, None);
            return DokployStatusDto {
                state: "notInstalled".into(),
                docker_available: false,
                docker_error: Some(error.to_string()),
                storage_driver: None,
                disk_quota_supported: false,
                host_cpus: None,
                host_memory_bytes: None,
                version: None,
                supported_version_range: SUPPORTED_DOKPLOY_RANGE.into(),
                recommended_version: RECOMMENDED_DOKPLOY_VERSION.into(),
                update_available: false,
                detected_via: "localDocker".into(),
                local_url: None,
                service_name: None,
                connected: connected_conn.is_some(),
                connected_connection_id: connected_conn.map(|c| c.id.clone()),
                default_image: configured_image,
                default_image_pulled: false,
                default_allowed_roots: default_roots,
                default_limits: default_limits_for_host(None, None),
                can_install: false,
                install_command: DOKPLOY_INSTALL_COMMAND.into(),
                can_update: false,
                update_command: None,
                pull_image_command,
                job,
            };
        }
    };

    let storage_driver = info["Driver"].as_str().map(str::to_owned);
    let host_cpus = info["NCPU"].as_f64().filter(|n| *n > 0.0);
    let host_memory_bytes = info["MemTotal"].as_u64().filter(|n| *n > 0);
    let is_linux = info["OSType"] == "linux";
    let swarm_active = info["Swarm"]["LocalNodeState"] == "active";

    let mut services = Vec::new();
    if swarm_active {
        if let Ok(raw) = docker_output(
            docker_host,
            &["service".into(), "ls".into(), "--quiet".into()],
            10,
        )
        .await
        {
            let ids = String::from_utf8_lossy(&raw)
                .split_whitespace()
                .take(64)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                let mut args = vec!["service".into(), "inspect".into()];
                args.extend(ids);
                if let Ok(raw_inspect) = docker_output(docker_host, &args, 10).await {
                    if let Ok(Value::Array(items)) = serde_json::from_slice(&raw_inspect) {
                        services = items;
                    }
                }
            }
        }
    }

    let mut containers = Vec::new();
    if let Ok(raw) = docker_output(
        docker_host,
        &[
            "container".into(),
            "ls".into(),
            "--all".into(),
            "--format".into(),
            "{{.ID}}\t{{.Image}}\t{{.Names}}".into(),
        ],
        10,
    )
    .await
    {
        let ids = String::from_utf8_lossy(&raw)
            .lines()
            .filter_map(|line| {
                let mut cols = line.split('\t');
                let id = cols.next()?.trim();
                let image = cols.next().unwrap_or("");
                let name = cols.next().unwrap_or("");
                if !id.is_empty() && (is_dokploy_image(image) || is_primary_dokploy_name(name)) {
                    Some(id.to_owned())
                } else {
                    None
                }
            })
            .take(16)
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            let mut args = vec!["container".into(), "inspect".into()];
            args.extend(ids);
            if let Ok(raw_inspect) = docker_output(docker_host, &args, 10).await {
                if let Ok(Value::Array(items)) = serde_json::from_slice(&raw_inspect) {
                    containers = items;
                }
            }
        }
    }

    let health_3000_ok = if !services.is_empty() || !containers.is_empty() {
        probe_loopback_dokploy_health().await
    } else {
        false
    };
    let detected = parse_dokploy_detection(&services, &containers, health_3000_ok);
    let state = classify_dokploy_state(
        detected.installed,
        detected.running,
        detected.version.as_deref(),
    );

    let default_image_pulled = docker_output(
        docker_host,
        &["image".into(), "inspect".into(), configured_image.clone()],
        10,
    )
    .await
    .is_ok();

    let update_available = detected
        .version
        .as_deref()
        .is_some_and(|v| dokploy_update_available(v, RECOMMENDED_DOKPLOY_VERSION));
    let update_command = detected
        .service_name
        .as_deref()
        .filter(|_| is_linux && cfg!(target_os = "linux"))
        .and_then(|service| dokploy_update_command(service, RECOMMENDED_DOKPLOY_VERSION).ok());
    let can_update =
        update_command.is_some() && (update_available || state == "unsupportedVersion");

    let connected_conn =
        select_connected_environment_connection(connections, detected.local_url.as_deref());

    DokployStatusDto {
        state: state.into(),
        docker_available: true,
        docker_error: None,
        storage_driver,
        // Bind-mounted project/state storage has no enforceable Docker disk quota.
        disk_quota_supported: false,
        host_cpus,
        host_memory_bytes,
        version: detected.version,
        supported_version_range: SUPPORTED_DOKPLOY_RANGE.into(),
        recommended_version: RECOMMENDED_DOKPLOY_VERSION.into(),
        update_available,
        detected_via: "localDocker".into(),
        local_url: detected.local_url,
        service_name: detected.service_name,
        connected: connected_conn.is_some(),
        connected_connection_id: connected_conn.map(|c| c.id.clone()),
        default_image: configured_image,
        default_image_pulled,
        default_allowed_roots: default_roots,
        default_limits: default_limits_for_host(host_cpus, host_memory_bytes),
        can_install: cfg!(target_os = "linux") && is_linux && state == "notInstalled",
        install_command: DOKPLOY_INSTALL_COMMAND.into(),
        can_update,
        update_command,
        pull_image_command,
        job,
    }
}

/// Linux-only official Dokploy installation job. Never accepts a caller command.
pub async fn run_dokploy_install() -> Result<String> {
    ensure!(
        cfg!(target_os = "linux"),
        "Dokploy installation is supported on Linux only"
    );
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?
        .get(DOKPLOY_INSTALL_URL)
        .send()
        .await
        .context("failed to download official Dokploy install script")?
        .error_for_status()
        .context("official Dokploy install script returned an HTTP error")?;
    let script = crate::http_body::limited(response, 1024 * 1024).await?;
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("install.sh");
    std::fs::write(&file, script)?;
    let mut command = tokio::process::Command::new("sh");
    for key in crate::child_process::supervisor_secret_env() {
        command.env_remove(key);
    }
    command
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(600), command.output())
        .await
        .map_err(|_| anyhow::anyhow!("Dokploy install timed out"))?
        .context("could not launch sh for Dokploy install")?;
    let logs = truncate_logs(&output.stderr, &output.stdout);
    ensure!(
        output.status.success(),
        "Dokploy install failed ({}): {}",
        output.status,
        logs
    );
    Ok(logs)
}

/// Update an existing local Dokploy Swarm service to a validated pinned version.
pub async fn run_dokploy_update(
    docker_host: Option<&str>,
    service_name: &str,
    target_version: &str,
) -> Result<String> {
    ensure!(
        cfg!(target_os = "linux"),
        "Dokploy updates are supported on Linux only"
    );
    let _ = dokploy_update_command(service_name, target_version)?;
    let normalized = if target_version.starts_with('v') {
        target_version.to_owned()
    } else {
        format!("v{target_version}")
    };
    let stdout = docker_output(
        docker_host,
        &[
            "service".into(),
            "update".into(),
            "--force".into(),
            "--image".into(),
            format!("dokploy/dokploy:{normalized}"),
            service_name.into(),
        ],
        300,
    )
    .await?;
    Ok(truncate_logs(&[], &stdout))
}

/// Pull an explicit versioned harness image using local Docker.
pub async fn run_docker_pull(docker_host: Option<&str>, image: &str) -> Result<String> {
    let image = image.trim();
    ensure!(
        !image.is_empty()
            && image.len() <= 512
            && !image.contains(|c: char| c.is_whitespace() || matches!(c, '$' | '\0'))
            && (image.contains('@')
                || image
                    .rsplit('/')
                    .next()
                    .is_some_and(|part| part.contains(':') && !part.ends_with(":latest"))),
        "worker image must have an explicit version tag or digest"
    );
    let stdout = docker_output(
        docker_host,
        &["image".into(), "pull".into(), image.into()],
        600,
    )
    .await?;
    Ok(truncate_logs(&[], &stdout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_dokploy_versions_from_tags_digests_and_labels() {
        assert_eq!(
            parse_dokploy_image_version("dokploy/dokploy:v0.30.6", None).as_deref(),
            Some("v0.30.6")
        );
        assert_eq!(
            parse_dokploy_image_version("dokploy/dokploy:v0.30.6@sha256:1d6bd69ba58c1b4e", None)
                .as_deref(),
            Some("v0.30.6")
        );
        assert_eq!(
            parse_dokploy_image_version("ghcr.io/dokploy/dokploy:0.30.7", None).as_deref(),
            Some("v0.30.7")
        );
        assert_eq!(
            parse_dokploy_image_version(
                "dokploy/dokploy:latest",
                Some(&json!({"org.opencontainers.image.version": "0.30.6"}))
            )
            .as_deref(),
            Some("v0.30.6")
        );
        assert_eq!(
            parse_dokploy_image_version("dokploy/dokploy:latest", None),
            None
        );
    }

    #[test]
    fn enforces_validated_version_range_and_update_gating() {
        assert!(is_supported_dokploy_version("v0.30.0"));
        assert!(is_supported_dokploy_version("v0.30.6"));
        assert!(is_supported_dokploy_version("0.30.12"));
        assert!(!is_supported_dokploy_version("v0.29.9"));
        assert!(!is_supported_dokploy_version("v0.31.0"));
        assert!(!is_supported_dokploy_version("latest"));

        assert_eq!(classify_dokploy_state(false, false, None), "notInstalled");
        assert_eq!(
            classify_dokploy_state(true, false, Some("v0.30.6")),
            "stopped"
        );
        assert_eq!(
            classify_dokploy_state(true, true, Some("v0.30.6")),
            "running"
        );
        assert_eq!(
            classify_dokploy_state(true, true, Some("v0.29.1")),
            "unsupportedVersion"
        );
        assert_eq!(
            classify_dokploy_state(true, true, None),
            "unsupportedVersion"
        );

        assert!(dokploy_update_available("v0.30.4", "v0.30.6"));
        assert!(!dokploy_update_available("v0.30.6", "v0.30.6"));
        assert!(!dokploy_update_available("v0.30.8", "v0.30.6"));
        assert!(!dokploy_update_available("v0.30.6", "v0.31.0"));
    }

    #[test]
    fn detects_primary_swarm_service_over_fixture_containers_and_extracts_ports() {
        let services = vec![json!({
            "Spec": {
                "Name": "dokploy",
                "TaskTemplate": {
                    "ContainerSpec": {
                        "Image": "dokploy/dokploy:v0.30.6@sha256:abc"
                    }
                }
            },
            "Endpoint": { "Ports": [] }
        })];
        let containers = vec![
            json!({
                "Name": "/local-paas-git-fixture",
                "Config": { "Image": "dokploy/dokploy:v0.29.0", "Labels": {} },
                "State": { "Running": true }
            }),
            json!({
                "Name": "/dokploy.1.task123",
                "Config": {
                    "Image": "dokploy/dokploy:v0.30.6@sha256:abc",
                    "Labels": { "com.docker.swarm.service.name": "dokploy" }
                },
                "State": { "Running": true }
            }),
        ];
        let found = parse_dokploy_detection(&services, &containers, true);
        assert!(found.installed);
        assert!(found.running);
        assert_eq!(found.version.as_deref(), Some("v0.30.6"));
        assert_eq!(found.service_name.as_deref(), Some("dokploy"));
        assert_eq!(found.local_url.as_deref(), Some("http://127.0.0.1:3000"));
    }

    #[test]
    fn detects_standalone_container_with_custom_published_port() {
        let containers = vec![json!({
            "Name": "/dokploy",
            "Config": { "Image": "dokploy/dokploy:v0.30.5", "Labels": {} },
            "State": { "Running": true },
            "NetworkSettings": {
                "Ports": {
                    "3000/tcp": [{ "HostIp": "127.0.0.1", "HostPort": "3100" }]
                }
            }
        })];
        let found = parse_dokploy_detection(&[], &containers, false);
        assert!(found.installed);
        assert!(found.running);
        assert_eq!(found.version.as_deref(), Some("v0.30.5"));
        assert_eq!(found.local_url.as_deref(), Some("http://127.0.0.1:3100"));
    }

    #[test]
    fn update_command_rejects_unsupported_versions_and_unsafe_service_names() {
        assert_eq!(
            dokploy_update_command("dokploy", "v0.30.6").unwrap(),
            "docker service update --force --image dokploy/dokploy:v0.30.6 dokploy"
        );
        assert!(dokploy_update_command("dokploy;rm -rf /", "v0.30.6").is_err());
        assert!(dokploy_update_command("dokploy", "latest").is_err());
        assert!(dokploy_update_command("dokploy", "v0.31.0").is_err());
    }
}
