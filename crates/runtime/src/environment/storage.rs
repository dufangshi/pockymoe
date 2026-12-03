//! Host directory & credential-tree path validation helpers shared by Dokploy
//! connections and persistent sandboxes.
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use pockymoe_protocol::CredentialMountPurpose;

pub(crate) fn canonical_directory(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "mount paths must be absolute");
    let path = path
        .canonicalize()
        .context("mount directory cannot be resolved")?;
    ensure!(path.is_dir(), "mount source is not a directory");
    ensure!(path.to_str().is_some(), "mount paths must be UTF-8");
    Ok(path)
}

pub(crate) fn allowed_roots(roots: &[String]) -> Result<Vec<PathBuf>> {
    ensure!(
        !roots.is_empty() && roots.len() <= 64,
        "configure explicit allowed mount roots"
    );
    roots
        .iter()
        .map(|root| {
            let root = canonical_directory(Path::new(root))?;
            ensure!(root.components().count() >= 3, "storage root is too broad");
            ensure!(
                !["/etc", "/proc", "/sys", "/dev", "/run", "/var/run", "/root"]
                    .iter()
                    .any(|v| root.starts_with(v)),
                "system storage roots are forbidden"
            );
            Ok(root)
        })
        .collect()
}

pub(crate) fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub(crate) fn normal_absolute(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    ensure!(
        !value.is_empty()
            && value.len() <= 4096
            && path.is_absolute()
            && !value.contains(['\0', '\n', '\r', ',', '$']),
        "mount path must be an absolute normalized UTF-8 path"
    );
    let normalized: PathBuf = path.components().collect();
    ensure!(
        normalized.to_string_lossy() == value && !value.ends_with('/'),
        "mount path must be normalized"
    );
    Ok(path.to_owned())
}

// Only metadata is inspected before mounting. A bind of a directory also binds
// its Unix sockets/hardlinks; those must not become an alternate control-plane
// entry point hidden below an otherwise innocent configuration directory.
fn codex_helper_alias(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let parts = relative
        .iter()
        .filter_map(|p| p.to_str())
        .collect::<Vec<_>>();
    if parts.len() != 4
        || parts[0] != "tmp"
        || !matches!(parts[1], "arg0" | "arg0-linux")
        || !parts[2].starts_with("codex-arg0")
        || !parts[2]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || !matches!(
            parts[3],
            "apply_patch" | "applypatch" | "codex-linux-sandbox" | "codex-execve-wrapper"
        )
    {
        return false;
    }
    // Codex creates these nonsecret dispatch aliases itself. They resolve in
    // the container's mount namespace, not the source's Host namespace.
    let Ok(target) = std::fs::read_link(path) else {
        return false;
    };
    target.file_name().is_some_and(|n| n == "codex")
        && target.to_str().is_some_and(|v| normal_absolute(v).is_ok())
}

pub(crate) fn inspect_credential_tree(root: &Path, purpose: CredentialMountPurpose) -> Result<()> {
    let mut pending = vec![root.to_owned()];
    let mut count = 0usize;
    while let Some(path) = pending.pop() {
        count += 1;
        ensure!(
            count <= 100_000,
            "credential directory exceeds supported metadata review size; use a narrower source"
        );
        let metadata = path
            .symlink_metadata()
            .context("credential directory metadata is unreadable")?;
        if metadata.file_type().is_symlink()
            && purpose == CredentialMountPurpose::Codex
            && codex_helper_alias(root, &path)
        {
            continue;
        }
        ensure!(
            !metadata.file_type().is_symlink() && (metadata.is_dir() || metadata.is_file()),
            "credential directories cannot contain symlinks, sockets or special files"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                !metadata.is_file() || metadata.nlink() == 1,
                "hardlinked credential files cannot be mounted"
            );
        }
        if metadata.is_dir() {
            for entry in
                std::fs::read_dir(&path).context("credential directory metadata is unreadable")?
            {
                pending.push(entry?.path());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_roots_rejects_system_or_too_broad_paths() {
        assert!(allowed_roots(&[]).is_err());
        assert!(allowed_roots(&["/".into()]).is_err());
        assert!(allowed_roots(&["/etc".into()]).is_err());
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("workspace-root");
        std::fs::create_dir_all(&nested).unwrap();
        let roots = allowed_roots(&[nested.to_string_lossy().into_owned()]).unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0], nested.canonicalize().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn inspect_credential_tree_allows_codex_helper_alias_only_for_codex() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("tmp/arg0/codex-arg0123");
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("/usr/local/bin/codex", dir.join("apply_patch")).unwrap();
        assert!(inspect_credential_tree(root.path(), CredentialMountPurpose::Codex).is_ok());
        assert!(inspect_credential_tree(root.path(), CredentialMountPurpose::Generic).is_err());
        std::os::unix::fs::symlink("/etc/passwd", dir.join("other")).unwrap();
        assert!(inspect_credential_tree(root.path(), CredentialMountPurpose::Codex).is_err());
    }
}
