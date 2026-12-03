use anyhow::{ensure, Context, Result};
use clap::Subcommand;
use pockymoe_protocol::{
    CreateEnvironmentRequest, ExtraMountSpec, PartialEnvironmentLimitsDto, SignInPickSpec,
};
use serde_json::{json, Value};
use std::path::PathBuf;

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
    // `ssh:PATH` names one private key under ~/.ssh; plain `ssh` picks the default.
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

#[derive(Subcommand)]
pub enum EnvironmentCommand {
    /// Discover non-secret connections, limits and installed harness sign-in options.
    Connections,
    /// Create an isolated environment directly (all flags optional).
    #[command(after_long_help = r#"Rules:
  Owner machine credentials and the owner's local Host threads create environments
  directly with no owner approval step. Threads running inside an isolated
  environment, shared/guest threads, project members, and remote peers are refused.

  Every flag is optional:
    --name NAME                  Auto-generated from workspace if omitted
    --cpu CORES                  CPU limit (blank uses connection default)
    --memory GIB                 Memory limit in GiB (blank uses connection default)
    --mount PATH[:ro|:rw]        Extra directory inside allowedRoots (default: ro)
    --sign-in HARNESS[:ro|:rw]   Mount an installed harness sign-in (codex, claude,
                                 github, gemini, grok, deepseek, opencode)
    --sign-in ssh[:PATH]         Mount one SSH key from ~/.ssh read-only for git
                                 (default: id_ed25519, id_ecdsa or id_rsa)
    --start                      Start the environment immediately after creation

  Extra mounts outside allowedRoots are rejected; only the device owner can extend
  allowedRoots in Settings -> Environments. Selected sign-in mounts are recorded
  on the environment and displayed in Web."#)]
    Create {
        /// Optional environment display name (auto-generated if omitted).
        #[arg(long)]
        name: Option<String>,
        /// Optional Dokploy connection ID (defaults to the matching connection).
        #[arg(long)]
        connection: Option<String>,
        /// Optional CPU core limit (e.g. 2.0). Omit for connection default.
        #[arg(long)]
        cpu: Option<f64>,
        /// Optional memory limit in GiB (e.g. 4). Omit for connection default.
        #[arg(long)]
        memory: Option<f64>,
        /// Optional PIDs limit. Omit for connection default.
        #[arg(long)]
        pids: Option<u32>,
        /// Optional open-file limit. Omit for connection default.
        #[arg(long)]
        nofile: Option<u32>,
        /// Extra host directory to bind mount: PATH[:ro|:rw] (repeatable, default ro).
        #[arg(long = "mount")]
        mounts: Vec<String>,
        /// Installed harness sign-in to mount: HARNESS[:ro|:rw] or ssh[:PATH] (repeatable).
        #[arg(long = "sign-in")]
        sign_ins: Vec<String>,
        /// Deprecated and ignored: isolated environments have open outbound network by default.
        #[arg(long = "egress", hide = true)]
        egress_hosts: Vec<String>,
        /// Optional thread ID (owner CLI only; thread CLI always uses its own thread).
        #[arg(long)]
        thread: Option<String>,
        /// Optional workspace ID (owner CLI only).
        #[arg(long)]
        workspace: Option<String>,
        /// Start the environment immediately after creating it.
        #[arg(long)]
        start: bool,
    },
    /// List environments visible to this credential (or all environments for owner).
    List,
    /// Inspect live state of an environment (or this thread's active/owned environment).
    Status {
        /// Optional environment ID; omits to show this thread's environment or full device snapshot.
        id: Option<String>,
    },
    /// Inspect an environment (or legacy environment request) by ID.
    Show { id: String },
    /// Start an environment owned by this thread (or any environment as owner).
    Start { id: String },
    /// Stop an environment owned by this thread (or any environment as owner).
    Stop { id: String },
    /// Destroy an environment owned by this thread (or any environment as owner).
    Destroy { id: String },
    /// Submit a legacy metadata-only migration request (for approval-based migration flows).
    Request {
        #[arg(long)]
        spec: PathBuf,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// List this authenticated thread's legacy migration requests.
    Requests,
    /// Revoke a pending/waiting legacy migration request before the Host fence is established.
    Cancel { id: String },
}

impl EnvironmentCommand {
    fn request(self) -> Result<Value> {
        Ok(match self {
            Self::Connections => json!({"operation":"environmentConnections"}),
            Self::Create {
                name,
                connection,
                cpu,
                memory,
                pids,
                nofile,
                mounts,
                sign_ins,
                egress_hosts,
                thread,
                workspace,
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
                let limits = if cpu.is_some()
                    || memory_bytes.is_some()
                    || pids.is_some()
                    || nofile.is_some()
                {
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
                if !egress_hosts.is_empty() {
                    eprintln!(
                        "note: --egress is ignored; isolated environments now have open outbound network by default"
                    );
                }
                let spec = CreateEnvironmentRequest {
                    connection_id: connection.unwrap_or_default(),
                    thread_id: thread.unwrap_or_default(),
                    workspace_id: workspace,
                    name,
                    limits,
                    extra_mounts,
                    sign_in_picks,
                    egress_hosts: Vec::new(),
                };
                json!({
                    "operation": "environmentCreate",
                    "spec": spec,
                    "start": start,
                })
            }
            Self::List => json!({"operation":"environmentList"}),
            Self::Status { id } => json!({"operation":"environmentStatus","environmentId":id}),
            Self::Show { id } => json!({"operation":"environmentShow","id":id}),
            Self::Start { id } => json!({"operation":"environmentStart","environmentId":id}),
            Self::Stop { id } => json!({"operation":"environmentStop","environmentId":id}),
            Self::Destroy { id } => json!({"operation":"environmentDestroy","environmentId":id}),
            Self::Requests => json!({"operation":"environmentRequests"}),
            Self::Cancel { id } => json!({"operation":"environmentRequestCancel","requestId":id}),
            Self::Request { spec, request_id } => {
                let bytes =
                    std::fs::read(spec).context("cannot read metadata-only environment spec")?;
                ensure!(
                    bytes.len() <= 128 * 1024,
                    "environment spec exceeds 128 KiB"
                );
                let mut spec:pockymoe_protocol::ProposeEnvironmentRequest=serde_json::from_slice(&bytes).map_err(|_|anyhow::anyhow!("invalid metadata-only environment spec (unknown fields, including secret values, are rejected)"))?;
                if let Some(id) = request_id {
                    spec.client_request_id = Some(id);
                }
                json!({"operation":"environmentRequest","spec":spec})
            }
        })
    }
}

impl crate::threads::Client {
    pub async fn environment(&self, command: EnvironmentCommand) -> Result<Value> {
        let mut input = command.request()?;
        // The server uses the credential's identity. `from` is advisory only.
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
    fn create_supports_empty_and_rich_flags() {
        let bare = Wrapper::try_parse_from(["env", "create"]).unwrap();
        let req = bare.cmd.request().unwrap();
        assert_eq!(req["operation"], "environmentCreate");
        assert_eq!(req["start"], false);
        assert!(req["spec"]["limits"].is_null());
        assert_eq!(req["spec"]["extraMounts"].as_array().unwrap().len(), 0);

        let full = Wrapper::try_parse_from([
            "env",
            "create",
            "--name",
            "test-box",
            "--cpu",
            "2",
            "--memory",
            "4",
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
            "--sign-in",
            "ssh",
            "--egress",
            "api.github.com",
            "--start",
        ])
        .unwrap();
        let req = full.cmd.request().unwrap();
        assert_eq!(req["operation"], "environmentCreate");
        assert_eq!(req["start"], true);
        assert_eq!(req["spec"]["name"], "test-box");
        assert_eq!(req["spec"]["limits"]["cpu"], 2.0);
        assert_eq!(
            req["spec"]["limits"]["memoryBytes"],
            4u64 * 1024 * 1024 * 1024
        );
        assert_eq!(req["spec"]["extraMounts"][0]["source"], "/tmp/data");
        assert_eq!(req["spec"]["extraMounts"][0]["readOnly"], true);
        assert_eq!(req["spec"]["extraMounts"][1]["source"], "/tmp/out");
        assert_eq!(req["spec"]["extraMounts"][1]["readOnly"], false);
        assert_eq!(req["spec"]["signInPicks"][0]["harness"], "codex");
        assert!(req["spec"]["signInPicks"][0]["readOnly"].is_null());
        assert_eq!(req["spec"]["signInPicks"][1]["harness"], "claude");
        assert_eq!(req["spec"]["signInPicks"][1]["readOnly"], false);
        assert_eq!(req["spec"]["signInPicks"][2]["harness"], "ssh");
        assert_eq!(
            req["spec"]["signInPicks"][2]["keyPath"],
            "/home/me/.ssh/id_work"
        );
        assert_eq!(req["spec"]["signInPicks"][3]["harness"], "ssh");
        assert!(req["spec"]["signInPicks"][3].get("keyPath").is_none());
        assert_eq!(req["spec"]["egressHosts"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn lifecycle_and_status_subcommands_build_expected_operations() {
        for (args, expected_op) in [
            (vec!["env", "list"], "environmentList"),
            (vec!["env", "status"], "environmentStatus"),
            (vec!["env", "status", "env-1"], "environmentStatus"),
            (vec!["env", "show", "env-1"], "environmentShow"),
            (vec!["env", "start", "env-1"], "environmentStart"),
            (vec!["env", "stop", "env-1"], "environmentStop"),
            (vec!["env", "destroy", "env-1"], "environmentDestroy"),
        ] {
            let parsed = Wrapper::try_parse_from(args).unwrap();
            let req = parsed.cmd.request().unwrap();
            assert_eq!(req["operation"], expected_op);
        }
    }
}
