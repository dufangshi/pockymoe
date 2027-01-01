use anyhow::{bail, ensure, Result};
use clap::Subcommand;
use pockymoe_protocol::{
    CreateStandaloneSandboxRequest, ExtraMountSpec, PartialEnvironmentLimitsDto,
    SandboxPrivilegeProfile, SandboxSize, SignInPickSpec,
};
use serde_json::{json, Value};

fn parse_mount_arg(raw: &str) -> Result<ExtraMountSpec> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "mount path cannot be empty");
    let (path, read_only) = if let Some(prefix) = trimmed.strip_suffix(":ro") {
        (prefix, true)
    } else if let Some(prefix) = trimmed.strip_suffix(":rw") {
        (prefix, false)
    } else {
        (trimmed, true)
    };
    ensure!(!path.trim().is_empty(), "mount path cannot be empty");
    Ok(ExtraMountSpec {
        source: path.trim().to_owned(),
        read_only,
    })
}

fn parse_sign_in_arg(raw: &str) -> Result<SignInPickSpec> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "sign-in harness cannot be empty");
    // `ssh:PATH` names one private key in ~/.ssh; plain `ssh` picks the default.
    if let Some(path) = trimmed
        .get(..4)
        .filter(|p| p.eq_ignore_ascii_case("ssh:"))
        .map(|_| trimmed[4..].trim())
    {
        ensure!(!path.is_empty(), "ssh sign-in key path cannot be empty");
        return Ok(SignInPickSpec {
            harness: "ssh".into(),
            read_only: None,
            key_path: Some(path.to_owned()),
        });
    }
    let (harness, read_only) = if let Some(prefix) = trimmed.strip_suffix(":ro") {
        (prefix, Some(true))
    } else if let Some(prefix) = trimmed.strip_suffix(":rw") {
        (prefix, Some(false))
    } else {
        (trimmed, None)
    };
    let harness = harness.trim().to_ascii_lowercase();
    ensure!(!harness.is_empty(), "sign-in harness cannot be empty");
    Ok(SignInPickSpec {
        harness,
        read_only,
        key_path: None,
    })
}

fn parse_size(raw: &str) -> Result<SandboxSize> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "small" => Ok(SandboxSize::Small),
        "medium" => Ok(SandboxSize::Medium),
        "large" => Ok(SandboxSize::Large),
        other => bail!("invalid --size `{other}`: expected small, medium, or large"),
    }
}

fn parse_profile(raw: &str) -> Result<SandboxPrivilegeProfile> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "standard" => Ok(SandboxPrivilegeProfile::Standard),
        "locked" => Ok(SandboxPrivilegeProfile::Locked),
        other => bail!("invalid --profile `{other}`: expected standard or locked"),
    }
}

#[derive(Subcommand)]
pub enum EnvironmentCommand {
    /// Discover non-secret Dokploy connections, budgets, and installed host AI sign-in options.
    Connections,
    /// Create a persistent standalone Dokploy sandbox container (no Org required).
    #[command(after_long_help = r#"Rules:
  Persistent sandboxes are Dokploy-managed standalone Linux containers running an
  independent Pockymoe instance (`container-run`, `restart: unless-stopped`).
  Host Supervisor restarts or upgrades NEVER interrupt or rebuild them.

  Profiles:
    --profile standard (default)   Runs as UID 1000 with unrestricted in-container `sudo`
                                   and writable container filesystem (no --privileged).
    --profile locked               Read-only rootfs + no-new-privileges (disables `sudo`).
    --allow-tun                    Adds NET_ADMIN + /dev/net/tun (standard profile only;
                                   enables native Tailscale / WireGuard).

  Optional host mounts (local Dokploy host only):
    --mount PATH[:ro|:rw]          Host directory inside connection allowedRoots (default: ro)
    --sign-in HARNESS[:ro|:rw]     Host AI login (codex, claude, github, gemini,
                                   antigravity, grok, deepseek, opencode)
    --sign-in ssh[:PATH]           One SSH key from ~/.ssh, read-only, for git
                                   (default id_ed25519, id_ecdsa or id_rsa); agents
                                   in the sandbox can read it: use a deploy key

  Optional Relay registration (the sandbox becomes a device of the account
  whose Devices → Add device command supplied these values):
    --relay-url URL [--web-origin URL] [--account-key KEY]
    with POCKYMOE_SANDBOX_RELAY_TOKEN and POCKYMOE_SANDBOX_ENROLL_SECRET in the
    environment (or --relay-token / --enroll-secret).

  Only the device owner's own threads, or this computer's CLI credential, may
  manage sandboxes; shared threads are refused."#)]
    Create {
        /// Optional sandbox display name.
        #[arg(long)]
        name: Option<String>,
        /// Optional Dokploy connection ID (defaults to the configured sandbox connection).
        #[arg(long)]
        connection: Option<String>,
        /// Preset size: small (2 CPU / 4 GiB), medium (4 CPU / 8 GiB), or large (8 CPU / 16 GiB).
        #[arg(long)]
        size: Option<String>,
        /// Custom CPU core limit (cannot be combined with --size).
        #[arg(long)]
        cpu: Option<f64>,
        /// Custom memory limit in GiB (cannot be combined with --size).
        #[arg(long)]
        memory: Option<f64>,
        /// Custom PIDs limit (defaults to 4096 when using custom limits).
        #[arg(long)]
        pids: Option<u32>,
        /// Custom open-file limit (defaults to 65536 when using custom limits).
        #[arg(long)]
        nofile: Option<u32>,
        /// Optional pinned sandbox container image (tag or digest).
        #[arg(long)]
        image: Option<String>,
        /// Privilege profile: `standard` (default, allows sudo) or `locked` (read-only, no sudo).
        #[arg(long, default_value = "standard")]
        profile: String,
        /// Grant NET_ADMIN + /dev/net/tun inside the container (standard profile only).
        #[arg(long)]
        allow_tun: bool,
        /// Extra host directory to bind mount: PATH[:ro|:rw] (repeatable, default ro).
        #[arg(long = "mount")]
        mounts: Vec<String>,
        /// Host AI sign-in to mount: HARNESS[:ro|:rw] or ssh[:PATH] (repeatable).
        #[arg(long = "sign-in")]
        sign_ins: Vec<String>,
        /// Optional Relay origin URL so the sandbox auto-connects as a standalone device.
        #[arg(long)]
        relay_url: Option<String>,
        /// Optional Relay device token. Prefer the environment variable: a flag
        /// value is visible to other processes on this computer.
        #[arg(long, env = "POCKYMOE_SANDBOX_RELAY_TOKEN", hide_env_values = true)]
        relay_token: Option<String>,
        /// Optional Web origin URL for Relay enrollment.
        #[arg(long)]
        web_origin: Option<String>,
        /// Optional account public key for strict owner binding.
        #[arg(long)]
        account_key: Option<String>,
        /// Optional enrolment secret paired with --account-key (or the
        /// environment variable, as for the token).
        #[arg(long, env = "POCKYMOE_SANDBOX_ENROLL_SECRET", hide_env_values = true)]
        enroll_secret: Option<String>,
        /// Start and deploy the sandbox container immediately after creation.
        #[arg(long)]
        start: bool,
    },
    /// List all persistent sandboxes on this device.
    List,
    /// Inspect status of a persistent sandbox (or full device snapshot when ID is omitted).
    Status {
        /// Optional sandbox ID.
        id: Option<String>,
    },
    /// Inspect a persistent sandbox by ID.
    Show { id: String },
    /// Start a stopped persistent sandbox.
    Start { id: String },
    /// Stop a running persistent sandbox (keeps state and work volumes).
    Stop { id: String },
    /// Explicitly rebuild a persistent sandbox container (keeps state and work volumes).
    Rebuild {
        id: String,
        /// Optional new pinned image tag or digest.
        #[arg(long)]
        image: Option<String>,
    },
    /// Delete a persistent sandbox and its Docker volumes.
    #[command(alias = "destroy")]
    Delete { id: String },
}

impl EnvironmentCommand {
    fn request(self) -> Result<Value> {
        Ok(match self {
            Self::Connections => json!({"operation": "sandboxConnections"}),
            Self::Create {
                name,
                connection,
                size,
                cpu,
                memory,
                pids,
                nofile,
                image,
                profile,
                allow_tun,
                mounts,
                sign_ins,
                relay_url,
                relay_token,
                web_origin,
                account_key,
                enroll_secret,
                start,
            } => {
                let extra_mounts = mounts
                    .iter()
                    .map(|raw| parse_mount_arg(raw))
                    .collect::<Result<Vec<_>>>()?;
                let sign_in_picks = sign_ins
                    .iter()
                    .map(|raw| parse_sign_in_arg(raw))
                    .collect::<Result<Vec<_>>>()?;
                let profile = parse_profile(&profile)?;
                ensure!(
                    !allow_tun || profile == SandboxPrivilegeProfile::Standard,
                    "--allow-tun requires --profile standard"
                );
                let parsed_size = size.as_deref().map(parse_size).transpose()?;
                let has_custom =
                    cpu.is_some() || memory.is_some() || pids.is_some() || nofile.is_some();
                ensure!(
                    !(parsed_size.is_some() && has_custom),
                    "specify either --size or custom resource flags (--cpu/--memory), not both"
                );
                let limits = if has_custom {
                    let memory_bytes = match memory {
                        Some(gib) => {
                            ensure!(
                                gib.is_finite() && gib > 0.0 && gib <= 1024.0,
                                "--memory must be a finite positive number of GiB"
                            );
                            Some((gib * 1024.0 * 1024.0 * 1024.0).round() as u64)
                        }
                        None => None,
                    };
                    Some(PartialEnvironmentLimitsDto {
                        cpu,
                        memory_bytes,
                        pids,
                        nofile,
                        disk_bytes: None,
                    })
                } else {
                    None
                };
                let mut spec = serde_json::to_value(CreateStandaloneSandboxRequest {
                    connection_id: connection.unwrap_or_default(),
                    name,
                    size: parsed_size,
                    limits,
                    image,
                    profile,
                    allow_tun,
                    extra_mounts,
                    sign_in_picks,
                    relay_server_url: relay_url,
                    relay_agent_token: None,
                    web_origin,
                    account_key,
                    enroll_secret: None,
                    start,
                    // Offering to a friend needs a signed-in browser (the Web).
                    friend: None,
                })?;
                if let Some(token) = relay_token {
                    spec["relayAgentToken"] = json!(token);
                }
                if let Some(secret) = enroll_secret {
                    spec["enrollSecret"] = json!(secret);
                }
                json!({
                    "operation": "sandboxCreate",
                    "spec": spec,
                    "start": start,
                })
            }
            Self::List => json!({"operation": "sandboxList"}),
            Self::Status { id } => json!({"operation": "sandboxStatus", "sandboxId": id}),
            Self::Show { id } => json!({"operation": "sandboxShow", "id": id}),
            Self::Start { id } => json!({"operation": "sandboxStart", "sandboxId": id}),
            Self::Stop { id } => json!({"operation": "sandboxStop", "sandboxId": id}),
            Self::Rebuild { id, image } => {
                json!({"operation": "sandboxRebuild", "sandboxId": id, "image": image})
            }
            Self::Delete { id } => json!({"operation": "sandboxDelete", "sandboxId": id}),
        })
    }
}

impl crate::threads::Client {
    pub async fn environment(&self, command: EnvironmentCommand) -> Result<Value> {
        let mut input = command.request()?;
        input["fromThreadId"] = json!(self.from);
        self.request(input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Wrapper {
        #[command(subcommand)]
        cmd: EnvironmentCommand,
    }

    #[test]
    fn create_supports_standard_sudo_tun_mounts_and_relay_flags() {
        let bare = Wrapper::try_parse_from(["sandbox", "create"]).unwrap();
        let req = bare.cmd.request().unwrap();
        assert_eq!(req["operation"], "sandboxCreate");
        assert_eq!(req["start"], false);
        assert_eq!(req["spec"]["profile"], "standard");
        assert_eq!(req["spec"]["allowTun"], false);

        let full = Wrapper::try_parse_from([
            "sandbox",
            "create",
            "--name",
            "dev-box",
            "--size",
            "medium",
            "--profile",
            "standard",
            "--allow-tun",
            "--mount",
            "/tmp/data:ro",
            "--mount",
            "/tmp/out:rw",
            "--sign-in",
            "codex",
            "--sign-in",
            "claude:rw",
            "--sign-in",
            "ssh:/home/me/.ssh/id_work",
            "--relay-url",
            "wss://relay.example",
            "--relay-token",
            "rcd_tok",
            "--start",
        ])
        .unwrap();
        let req = full.cmd.request().unwrap();
        assert_eq!(req["operation"], "sandboxCreate");
        assert_eq!(req["start"], true);
        assert_eq!(req["spec"]["name"], "dev-box");
        assert_eq!(req["spec"]["size"], "medium");
        assert_eq!(req["spec"]["profile"], "standard");
        assert_eq!(req["spec"]["allowTun"], true);
        assert_eq!(req["spec"]["extraMounts"][0]["source"], "/tmp/data");
        assert_eq!(req["spec"]["extraMounts"][0]["readOnly"], true);
        assert_eq!(req["spec"]["extraMounts"][1]["source"], "/tmp/out");
        assert_eq!(req["spec"]["extraMounts"][1]["readOnly"], false);
        assert_eq!(req["spec"]["signInPicks"][0]["harness"], "codex");
        assert_eq!(req["spec"]["signInPicks"][1]["harness"], "claude");
        assert_eq!(req["spec"]["signInPicks"][1]["readOnly"], false);
        assert_eq!(req["spec"]["signInPicks"][2]["harness"], "ssh");
        assert_eq!(
            req["spec"]["signInPicks"][2]["keyPath"],
            "/home/me/.ssh/id_work"
        );
        assert!(req["spec"]["signInPicks"][1].get("keyPath").is_none());
        assert_eq!(req["spec"]["relayServerUrl"], "wss://relay.example");
        assert_eq!(req["spec"]["relayAgentToken"], "rcd_tok");

        let locked_tun =
            Wrapper::try_parse_from(["sandbox", "create", "--profile", "locked", "--allow-tun"])
                .unwrap();
        assert!(locked_tun.cmd.request().is_err());
    }

    #[test]
    fn lifecycle_subcommands_build_expected_operations() {
        for (args, expected_op) in [
            (vec!["sandbox", "list"], "sandboxList"),
            (vec!["sandbox", "status"], "sandboxStatus"),
            (vec!["sandbox", "show", "sbx-1"], "sandboxShow"),
            (vec!["sandbox", "start", "sbx-1"], "sandboxStart"),
            (vec!["sandbox", "stop", "sbx-1"], "sandboxStop"),
            (vec!["sandbox", "rebuild", "sbx-1"], "sandboxRebuild"),
            (vec!["sandbox", "delete", "sbx-1"], "sandboxDelete"),
            (vec!["sandbox", "destroy", "sbx-1"], "sandboxDelete"),
        ] {
            let parsed = Wrapper::try_parse_from(args).unwrap();
            let req = parsed.cmd.request().unwrap();
            assert_eq!(req["operation"], expected_op);
        }
    }
}
