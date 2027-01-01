use anyhow::{bail, ensure, Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{IsTerminal, Read, Write},
};

#[derive(Subcommand)]
pub enum ModelCommand {
    /// Every model source of a device: who serves it, which agents can select
    /// it, and whether you can call it directly. Shows no keys or addresses.
    List {
        /// Ask this harness and show what its threads can select. Pass a
        /// `selectionId` to `thread create --model`.
        #[arg(long)]
        agent: Option<String>,
        /// Another device, by relay device ID or unique name. While it is
        /// offline you get its last answer, marked as a snapshot.
        #[arg(long)]
        device: Option<String>,
        /// Workspace ID; some harnesses list models per workspace.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Call a saved upstream and print the answer text.
    #[command(alias = "ask")]
    Call {
        /// Connection id or name, from `model list`.
        connection: String,
        /// The question; `-` reads it from stdin.
        text: String,
        /// A model the connection serves; default is the connection's own.
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        system: Option<String>,
        #[arg(long, default_value_t = 1024)]
        max_tokens: u64,
    },
    /// Print `export` lines that point the OpenAI and Anthropic SDKs at a
    /// connection: `eval "$(pockymoe model env CONNECTION)"`. They hold a
    /// personal key for this device; keep them out of logs.
    Env {
        /// Connection id or name; optional when only one is open to you.
        connection: Option<String>,
    },
    /// Send one raw API request and print the upstream's response body.
    Request {
        connection: String,
        /// Route in the connection's wire format, e.g. v1/chat/completions,
        /// v1/responses, v1/messages, v1/models.
        path: String,
        /// Request body as JSON; `-` reads stdin. Without a body the request is a GET.
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        #[arg(long)]
        body_file: Option<std::path::PathBuf>,
    },
    /// Send one short real request and say which stage fails. The upstream may
    /// bill it; a pass says nothing about the connection's other models.
    Test {
        connection: String,
        /// The model to test; default is the connection's own.
        #[arg(long)]
        model: Option<String>,
    },
    /// Save a new connection. It serves nothing until the owner applies it, and
    /// agents cannot call it until `model allow`.
    Create {
        #[arg(long)]
        name: String,
        /// openai_chat, openai_responses, anthropic or gemini.
        #[arg(long)]
        protocol: String,
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        model: Option<String>,
        #[command(flatten)]
        private: PrivateFields,
    },
    /// Change only the given fields of a connection. A new address or API
    /// format needs its key again.
    Update {
        connection: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        protocol: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[command(flatten)]
        private: PrivateFields,
        #[arg(long, conflicts_with = "headers_file")]
        clear_headers: bool,
        /// Refuse the change when the connection is no longer at this revision.
        #[arg(long)]
        revision: Option<String>,
        /// Read the upstream's models again.
        #[arg(long)]
        refresh_models: bool,
    },
    /// Delete a connection. One in use is kept, with a list of what needs it.
    Delete {
        connection: String,
        /// Also put the harnesses that use it back on their native defaults
        /// and take it out of groups and thread sources.
        #[arg(long)]
        force: bool,
    },
    /// Copy a connection with its key between two of your devices. The target
    /// keeps its defaults, and its agents cannot call the copy until allowed.
    #[command(group(clap::ArgGroup::new("direction").required(true).args(["from_device", "to_device"])))]
    Sync {
        /// Connection id or name; with `--from-device`, as the other device knows it.
        connection: String,
        /// Copy from this device.
        #[arg(long = "from-device", value_name = "DEVICE")]
        from_device: Option<String>,
        /// Copy to this device.
        #[arg(long = "to-device", value_name = "DEVICE")]
        to_device: Option<String>,
        /// Overwrite the target's copy when the two differ.
        #[arg(long)]
        replace: bool,
    },
    /// Let this device's agents call a connection.
    Allow(Access),
    /// Stop agents from calling a connection.
    Deny(Access),
}

#[derive(Args)]
pub struct Access {
    #[arg(required_unless_present = "manage", conflicts_with = "manage")]
    connection: Option<String>,
    /// Owner only: whether agents and your other devices may create, change,
    /// delete and copy this device's connections.
    #[arg(long)]
    manage: bool,
}

/// Values that never belong on a command line.
#[derive(Args)]
pub struct PrivateFields {
    /// How the key is sent: api_key or bearer (Anthropic only).
    #[arg(long)]
    auth_type: Option<String>,
    /// Read the API key from stdin.
    #[arg(long, conflicts_with = "api_key_env")]
    api_key_stdin: bool,
    /// Read the API key from this environment variable.
    #[arg(long, value_name = "VARIABLE")]
    api_key_env: Option<String>,
    /// JSON object of custom header names and values.
    #[arg(long)]
    headers_file: Option<std::path::PathBuf>,
}

const KEY_BYTES: u64 = 8192;

impl PrivateFields {
    /// `ask` prompts on a terminal when no source was named.
    fn key(&self, input: &mut impl Read, ask: bool) -> Result<Option<String>> {
        let key = if self.api_key_stdin {
            let mut text = String::new();
            input
                .take(KEY_BYTES + 2)
                .read_to_string(&mut text)
                .map_err(|_| anyhow::anyhow!("the API key is not text"))?;
            text
        } else if let Some(name) = &self.api_key_env {
            std::env::var(name).with_context(|| format!("{name} is not set"))?
        } else if ask && std::io::stdin().is_terminal() {
            prompt("API key: ")?
        } else {
            return Ok(None);
        };
        let key = key.trim().to_owned();
        ensure!(
            !key.is_empty() && key.len() as u64 <= KEY_BYTES,
            "the API key is empty or too long"
        );
        Ok(Some(key))
    }

    fn headers(&self) -> Result<Option<BTreeMap<String, String>>> {
        let Some(path) = &self.headers_file else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        // The parser's message could quote a value.
        serde_json::from_str(&text).map(Some).map_err(|_| {
            anyhow::anyhow!(
                "{} must be a JSON object of header names and text values",
                path.display()
            )
        })
    }
}

/// Reads one line without showing it. Only Unix terminals can be told to.
#[cfg(unix)]
fn prompt(label: &str) -> Result<String> {
    struct Echo;
    impl Drop for Echo {
        fn drop(&mut self) {
            let _ = std::process::Command::new("stty").arg("echo").status();
            eprintln!();
        }
    }
    eprint!("{label}");
    std::io::stderr().flush()?;
    let hidden = std::process::Command::new("stty")
        .arg("-echo")
        .status()
        .is_ok_and(|status| status.success());
    ensure!(
        hidden,
        "cannot hide what you type here; use --api-key-stdin or --api-key-env"
    );
    let _echo = Echo;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line)
}
#[cfg(not(unix))]
fn prompt(_: &str) -> Result<String> {
    bail!("use --api-key-stdin or --api-key-env")
}

fn stdin_or(text: String) -> Result<String> {
    if text != "-" {
        return Ok(text);
    }
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    Ok(input)
}

/// A Supervisor from before the operation existed.
fn is_old(error: &anyhow::Error) -> bool {
    error.to_string().contains("unknown CLI operation")
}

/// An older Supervisor's list without the key and addresses it carries.
fn redact(listed: &Value) -> Value {
    let sources: Vec<Value> = listed["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            json!({
                "kind": "connection", "connectionId": c["id"], "name": c["name"],
                "callable": c.get("agentAccess").cloned().unwrap_or(json!(true)),
                "protocols": c["protocols"], "defaultModel": c["defaultModel"], "models": c["models"],
            })
        })
        .collect();
    json!({
        "sources": sources,
        "notice": "This Supervisor is older: it lists only the connections you can call. Update it to see what each agent can select.",
    })
}

fn exports(answer: &Value) -> Result<String> {
    let found = &answer["connection"];
    let key = answer["apiKey"].as_str().context("no model key returned")?;
    let quote = |value: &str| format!("'{}'", value.replace('\'', r"'\''"));
    let mut lines = vec![format!("export POCKYMOE_MODEL_API_KEY={}", quote(key))];
    for (sdk, base, secret) in [
        ("openai", "OPENAI_BASE_URL", "OPENAI_API_KEY"),
        ("anthropic", "ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY"),
    ] {
        if let Some(url) = found["sdk"][sdk]["baseUrl"].as_str() {
            lines.push(format!("export {base}={}", quote(url)));
            lines.push(format!("export {secret}=\"$POCKYMOE_MODEL_API_KEY\""));
        }
    }
    if let Some(model) = found["defaultModel"].as_str().filter(|m| !m.is_empty()) {
        lines.push(format!("export POCKYMOE_MODEL={}", quote(model)));
    }
    Ok(lines.join("\n"))
}

fn named(c: &Value, wanted: &str) -> bool {
    c["id"] == wanted
        || c["name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
}

impl crate::threads::Client {
    async fn model_env(&self, connection: Option<String>) -> Result<Value> {
        match self
            .request(json!({"operation":"modelEnv","connectionId":connection}))
            .await
        {
            Err(error) if is_old(&error) => {}
            answer => return answer,
        }
        let listed = self.request(json!({"operation":"modelList"})).await?;
        let all = listed["connections"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let found = match connection {
            Some(wanted) => all.iter().find(|c| named(c, &wanted)),
            None if all.len() == 1 => all.first(),
            None => bail!(
                "{} connections are open to you; name one (see `pockymoe model list`)",
                all.len()
            ),
        }
        .context("no such connection is open to you; see `pockymoe model list`")?;
        Ok(json!({"connection": found, "apiKey": listed["apiKey"]}))
    }

    /// Prints what the command returns; a raw request prints the upstream's body as is.
    pub async fn model(&self, command: ModelCommand) -> Result<()> {
        let mut problem = None;
        let value = match command {
            ModelCommand::List {
                agent,
                device,
                workspace,
            } => {
                let plain = agent.is_none() && device.is_none() && workspace.is_none();
                let mut input = json!({"operation":"modelCatalog"});
                for (key, value) in [
                    ("agentId", agent),
                    ("deviceId", device),
                    ("workspaceId", workspace),
                ] {
                    if let Some(value) = value {
                        input[key] = json!(value);
                    }
                }
                match self.request(input).await {
                    Err(error) if plain && is_old(&error) => {
                        redact(&self.request(json!({"operation":"modelList"})).await?)
                    }
                    answer => answer?,
                }
            }
            ModelCommand::Env { connection } => {
                println!("{}", exports(&self.model_env(connection).await?)?);
                return Ok(());
            }
            ModelCommand::Call {
                connection,
                text,
                model,
                system,
                max_tokens,
            } => {
                let answer = self
                    .request_for(
                        json!({"operation":"modelComplete","connectionId":connection,"user":stdin_or(text)?,
                            "system":system.unwrap_or_default(),"model":model.unwrap_or_default(),"maxTokens":max_tokens}),
                        120,
                    )
                    .await?;
                println!("{}", answer["text"].as_str().context("no answer text")?);
                return Ok(());
            }
            ModelCommand::Request {
                connection,
                path,
                body,
                body_file,
            } => {
                let body = match (body, body_file) {
                    (Some(body), _) => Some(stdin_or(body)?),
                    (None, Some(file)) => Some(
                        std::fs::read_to_string(&file)
                            .with_context(|| format!("cannot read {}", file.display()))?,
                    ),
                    (None, None) => None,
                };
                if let Some(body) = &body {
                    serde_json::from_str::<Value>(body).context("the request body is not JSON")?;
                }
                let (status, text) = self.model_proxy(&connection, &path, body).await?;
                println!("{text}");
                if !(200..300).contains(&status) {
                    bail!("HTTP {status}");
                }
                return Ok(());
            }
            ModelCommand::Test { connection, model } => {
                let report = self
                    .request_for(
                        json!({"operation":"modelTest","connectionId":connection,"model":model.unwrap_or_default()}),
                        120,
                    )
                    .await?;
                if report["ok"] != true {
                    problem = Some(format!(
                        "the test failed at: {}",
                        report["stage"].as_str().unwrap_or("unknown")
                    ));
                }
                report
            }
            ModelCommand::Create {
                name,
                protocol,
                base_url,
                model,
                private,
            } => {
                let key = private
                    .key(&mut std::io::stdin(), true)?
                    .context("an API key is required: --api-key-stdin or --api-key-env")?;
                let fields = json!({"name":name,"protocol":protocol,"baseUrl":base_url,"model":model,
                    "authType":private.auth_type,"apiKey":key,"headers":private.headers()?});
                self.request_for(json!({"operation":"modelCreate","fields":fields}), 60)
                    .await?
            }
            ModelCommand::Update {
                connection,
                name,
                protocol,
                base_url,
                model,
                private,
                clear_headers,
                revision,
                refresh_models,
            } => {
                let headers = if clear_headers {
                    Some(BTreeMap::new())
                } else {
                    private.headers()?
                };
                let fields = json!({"name":name,"protocol":protocol,"baseUrl":base_url,"model":model,
                    "authType":private.auth_type,"apiKey":private.key(&mut std::io::stdin(), false)?,"headers":headers});
                self.request_for(
                    json!({"operation":"modelUpdate","connectionId":connection,"fields":fields,
                        "revision":revision,"refreshModels":refresh_models}),
                    60,
                )
                .await?
            }
            ModelCommand::Delete { connection, force } => {
                let result = self
                    .request(
                        json!({"operation":"modelDelete","connectionId":connection,"force":force}),
                    )
                    .await?;
                if result["deleted"] != true {
                    let hint = if result["code"] == "connection_in_use" {
                        " Nothing was deleted; --force restores the defaults listed above."
                    } else {
                        ""
                    };
                    problem = Some(format!(
                        "{}{hint}",
                        result["message"].as_str().unwrap_or("not deleted")
                    ));
                }
                result
            }
            ModelCommand::Sync {
                connection,
                from_device,
                to_device,
                replace,
            } => {
                let result = self
                    .request_for(
                        json!({"operation":"modelSync","connectionId":connection,"fromDevice":from_device,
                            "toDevice":to_device,"replace":replace}),
                        60,
                    )
                    .await?;
                if result["synced"] != true {
                    problem = Some(
                        result["message"]
                            .as_str()
                            .unwrap_or("not synchronized")
                            .to_owned(),
                    );
                }
                result
            }
            ModelCommand::Allow(access) => self.model_access(access, true).await?,
            ModelCommand::Deny(access) => self.model_access(access, false).await?,
        };
        println!("{}", serde_json::to_string_pretty(&value)?);
        if let Some(problem) = problem {
            bail!("{problem}");
        }
        Ok(())
    }

    async fn model_access(&self, access: Access, enabled: bool) -> Result<Value> {
        self.request(match access.connection {
            Some(connection) => {
                json!({"operation":"modelAccess","connectionId":connection,"enabled":enabled})
            }
            None => json!({"operation":"modelManagement","enabled":enabled}),
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: ModelCommand,
    }
    fn parse(args: &[&str]) -> Result<ModelCommand, clap::Error> {
        Cli::try_parse_from(std::iter::once("model").chain(args.iter().copied()))
            .map(|cli| cli.command)
    }

    #[test]
    fn ask_stays_an_alias_and_no_flag_takes_a_secret() {
        for name in ["call", "ask"] {
            assert!(matches!(
                parse(&[
                    name,
                    "gateway",
                    "hi",
                    "--model",
                    "m",
                    "--system",
                    "s",
                    "--max-tokens",
                    "9"
                ]),
                Ok(ModelCommand::Call { max_tokens: 9, .. })
            ));
        }
        assert!(parse(&[
            "list",
            "--agent",
            "codex",
            "--device",
            "d",
            "--workspace",
            "w"
        ])
        .is_ok());
        let create = [
            "create",
            "--name",
            "n",
            "--protocol",
            "anthropic",
            "--base-url",
            "https://x",
        ];
        assert!(parse(&create).is_ok());
        for secret in [["--api-key", "sk"], ["--header", "x: y"]] {
            assert!(parse(&[&create[..], &secret[..]].concat()).is_err());
        }
        assert!(parse(&["sync", "c"]).is_err());
        assert!(parse(&["sync", "c", "--from-device", "a", "--to-device", "b"]).is_err());
        assert!(parse(&["sync", "c", "--from-device", "a"]).is_ok());
        assert!(parse(&["allow"]).is_err());
        assert!(parse(&["allow", "c", "--manage"]).is_err());
        assert!(parse(&["deny", "--manage"]).is_ok());
    }

    #[test]
    fn keys_come_from_stdin_and_errors_do_not_repeat_private_values() {
        let private = |args: &[&str]| {
            let create = [
                "create",
                "--name",
                "n",
                "--protocol",
                "gemini",
                "--base-url",
                "https://x",
            ];
            match parse(&[&create[..], args].concat()).unwrap() {
                ModelCommand::Create { private, .. } => private,
                _ => unreachable!(),
            }
        };
        let stdin = private(&["--api-key-stdin"]);
        assert_eq!(
            stdin
                .key(&mut "secret\n".as_bytes(), false)
                .unwrap()
                .unwrap(),
            "secret"
        );
        assert!(stdin.key(&mut " \n".as_bytes(), false).is_err());
        assert!(private(&[])
            .key(&mut "".as_bytes(), false)
            .unwrap()
            .is_none());
        let file = std::env::temp_dir().join(format!("pockymoe-headers-{}", std::process::id()));
        std::fs::write(&file, r#"{"x-team": 7, "x-key": "hush"}"#).unwrap();
        let error = private(&["--headers-file", file.to_str().unwrap()])
            .headers()
            .unwrap_err();
        std::fs::remove_file(file).unwrap();
        assert!(!error.to_string().contains("hush"));
    }

    #[test]
    fn an_older_supervisors_list_loses_its_key_and_addresses() {
        let listed = json!({"apiKey":"pmk_secret","connections":[{"id":"1","name":"Gateway","agentAccess":false,
            "protocols":["anthropic"],"defaultModel":"m","models":["m"],"sdk":{"anthropic":{"baseUrl":"http://127.0.0.1:1/x"}}}]});
        let text = redact(&listed).to_string();
        assert!(text.contains("Gateway"));
        assert!(!text.contains("pmk_") && !text.contains("127.0.0.1"));
        let answer = json!({"connection": listed["connections"][0], "apiKey": "pmk_it's"});
        let lines = exports(&answer).unwrap();
        assert!(lines.contains(r"export POCKYMOE_MODEL_API_KEY='pmk_it'\''s'"));
        assert!(lines.contains("export ANTHROPIC_BASE_URL='http://127.0.0.1:1/x'"));
        assert!(!lines.contains("OPENAI"));
    }
}
