//! Which installed harness versions take a collaboration notice during a turn
//! (`AgentRuntime::notice_slot`).
//!
//! Each version is the one the insertion was checked on, with the real CLI
//! against a scripted model service: a notice sent while a command ran left the
//! command alone and reached the model with its result, in the same turn; while
//! an approval was open it waited for the answer. An older one is not assumed
//! to behave the same, and its thread hears the question at its next wait or
//! when it is idle.
use crate::management;

pub(super) struct Checked {
    agent: &'static str,
    /// What the harness's own `--version` line contains; a wrapper command
    /// that names another program is not taken for it.
    name: &'static str,
    since: [u64; 3],
}

/// `turn/steer`.
pub(super) const CODEX: Checked = Checked {
    agent: "codex",
    name: "codex",
    since: [0, 178, 0],
};
/// A user message with priority `next`. (`now`, which an explicit correction
/// uses, ends the cycle in progress and answers in a second one.)
pub(super) const CLAUDE: Checked = Checked {
    agent: "claude",
    name: "Claude Code",
    since: [2, 1, 356],
};

impl Checked {
    /// Whether the installed `command` is this version or a later one (its
    /// `--version` is cached per binary by `management::inspect`).
    pub(super) async fn covers(&self, command: &str) -> bool {
        management::inspect(command, self.agent)
            .await
            .ok()
            .and_then(|installation| installation.version)
            .is_some_and(|version| self.includes(&version))
    }

    fn includes(&self, line: &str) -> bool {
        line.contains(self.name) && version_of(line).is_some_and(|version| version >= self.since)
    }
}

/// `codex-cli 0.178.0` and `2.1.356 (Claude Code)`. A pre-release is before
/// its version, and no version is asked about that closely, so it has none.
fn version_of(text: &str) -> Option<[u64; 3]> {
    let token = text
        .split_whitespace()
        .find(|part| part.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = token.split('.').map(|part| part.parse::<u64>().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// A command that answers `--version` with `line` and otherwise runs `server`.
#[cfg(all(test, unix))]
pub(super) fn versioned(dir: &std::path::Path, line: &str, server: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(format!("harness-{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(
        &path,
        format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{line}'; exit; fi\nexec {server} \"$@\"\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    shell_words::quote(path.to_str().unwrap()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_checked_versions_and_later_ones_take_notices() {
        for line in ["codex-cli 0.178.0", "codex-cli 0.179.1", "codex-cli 1.0.0"] {
            assert!(CODEX.includes(line), "{line}");
        }
        for line in [
            "codex-cli 0.177.9",
            "codex-cli 0.178.0-alpha.3",
            "codex-cli",
            "Python 3.14.0",
        ] {
            assert!(!CODEX.includes(line), "{line}");
        }
        assert!(CLAUDE.includes("2.1.356 (Claude Code)"));
        assert!(!CLAUDE.includes("2.1.355 (Claude Code)"));
        assert!(!CLAUDE.includes("Python 3.14.0"));
    }
}
