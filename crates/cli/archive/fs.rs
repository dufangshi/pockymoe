use anyhow::{ensure, Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::{io::Read, path::PathBuf};

#[derive(Subcommand)]
pub enum FsCommand {
    /// List one directory in a remote workspace.
    Ls {
        device: String,
        #[arg(long)]
        workspace: String,
        #[arg(default_value = ".")]
        path: String,
    },
    /// Download a remote workspace file and verify its hash.
    Get {
        device: String,
        #[arg(long)]
        workspace: String,
        path: String,
        /// Local destination; defaults to the caller's .temp downloads directory.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

impl Client {
    pub async fn fs(&self, command: FsCommand) -> Result<Value> {
        let input = match command {
            FsCommand::Ls {
                device,
                workspace,
                path,
            } => {
                json!({"operation":"fsList","deviceId":device,"workspaceId":workspace,"path":path})
            }
            FsCommand::Get {
                device,
                workspace,
                path,
                out,
            } => {
                let out = out
                    .map(|p| -> Result<PathBuf> {
                        Ok(if p.is_absolute() {
                            p
                        } else {
                            std::env::current_dir()?.join(p)
                        })
                    })
                    .transpose()?;
                json!({"operation":"fsGet","deviceId":device,"workspaceId":workspace,"path":path,"out":out,"fromThreadId":self.from})
            }
        };
        self.request(input).await
    }
}
