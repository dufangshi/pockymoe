//! Read-only project views: `pockymoe device projects` and `pockymoe project
//! list|show`. Account keys live only in browsers, so the CLI never signs or
//! changes project records (docs/orgs-and-projects.md, "Command line").
use anyhow::Result;
use clap::Subcommand;
use serde_json::{json, Value};

#[derive(Subcommand)]
pub enum ProjectCommand {
    /// Projects this device is attached to, with attachment and member counts.
    List,
    /// One project: its attachments here, its org's state and its members.
    Show {
        /// Project ID, as in `project list`.
        id: String,
    },
    /// Threads on other people's devices this thread may send inbox mail to:
    /// in its projects, and in projects an admin opened a channel to.
    /// Each `target` is what `thread send` takes.
    Threads {
        /// Only routes from or to this project.
        #[arg(long)]
        project: Option<String>,
    },
}

/// The request for an older Supervisor's "unknown CLI operation" says why.
fn explain(error: anyhow::Error) -> anyhow::Error {
    if error.to_string().contains("unknown CLI operation") {
        anyhow::anyhow!("This Supervisor does not support projects yet. Update it from Settings (Check for updates), then try again.")
    } else {
        error
    }
}

impl crate::threads::Client {
    pub async fn device_projects(&self) -> Result<Value> {
        self.request(json!({"operation":"deviceProjects"}))
            .await
            .map_err(explain)
    }

    pub async fn project(&self, command: ProjectCommand) -> Result<Value> {
        let input = match command {
            ProjectCommand::List => json!({"operation":"projectList"}),
            ProjectCommand::Show { id } => json!({"operation":"projectShow","projectId":id}),
            ProjectCommand::Threads { project } => {
                json!({"operation":"projectThreads","projectId":project,"fromThreadId":self.from})
            }
        };
        self.request(input).await.map_err(explain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{threads::DeviceCommand, Cli, Commands};
    use clap::Parser;

    #[test]
    fn project_commands_parse_read_only_views() {
        let cli = Cli::try_parse_from(["pockymoe", "device", "projects"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Device {
                command: DeviceCommand::Projects
            }
        ));
        let cli = Cli::try_parse_from(["pockymoe", "project", "list"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Project {
                command: ProjectCommand::List
            }
        ));
        let cli = Cli::try_parse_from(["pockymoe", "project", "show", "p-1"]).unwrap();
        let Commands::Project {
            command: ProjectCommand::Show { id },
        } = cli.command
        else {
            panic!("expected show")
        };
        assert_eq!(id, "p-1");
        let cli =
            Cli::try_parse_from(["pockymoe", "project", "threads", "--project", "p-1"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Project {
                command: ProjectCommand::Threads { project: Some(_) }
            }
        ));
        for args in [
            vec!["project"],
            vec!["project", "show"],
            vec!["project", "attach", "p-1"],
            vec!["project", "list", "extra"],
            vec!["device", "projects", "p-1"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("pockymoe").chain(args.clone())).is_err(),
                "{args:?}"
            );
        }
    }

    #[test]
    fn an_older_supervisor_is_named_as_the_reason() {
        let error = explain(anyhow::Error::msg(
            r#"HTTP 400 Bad Request: {"error":"unknown CLI operation"}"#,
        ));
        assert!(error.to_string().contains("does not support projects"));
        let error = explain(anyhow::anyhow!("not_bound: this device is not bound"));
        assert!(error.to_string().starts_with("not_bound: "));
    }
}
