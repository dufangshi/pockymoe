use super::*;
use anyhow::{bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    time::Duration,
};

pub const REPO: &str = "https://github.com/dufangshi/pockymoe";
/// GitHub's REST listing of the same releases, newest first.
const RELEASES_API: &str = "https://api.github.com/repos/dufangshi/pockymoe/releases";
pub const WEB: &str = "remote-codex-web.zip";
const SUMS: &str = "SHA256SUMS";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub version: String,
    pub executable: PathBuf,
    pub web_dist: PathBuf,
}
pub fn stable_version(raw: &str) -> Result<String> {
    let v = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    ensure!(
        v.split('.').count() == 3
            && v.split('.').all(|p| !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u32>().is_ok()),
        "Invalid stable runtime version"
    );
    Ok(v.into())
}
pub fn platform() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("remote-codex-linux-x64-gnu"),
        ("linux", "aarch64") => Ok("remote-codex-linux-arm64-gnu"),
        ("macos", "aarch64") => Ok("remote-codex-darwin-arm64"),
        ("windows", "x86_64") => Ok("remote-codex-win32-x64-msvc-cli.exe"),
        _ => bail!("Unsupported runtime platform"),
    }
}
/// The operating system's name in messages about a missing build.
pub fn platform_label() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        _ => "Linux",
    }
}
pub fn version_parts(version: &str) -> Result<(u32, u32, u32)> {
    let normalized = stable_version(version)?;
    let parts = normalized
        .split('.')
        .map(str::parse::<u32>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok((parts[0], parts[1], parts[2]))
}
fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("pockymoe-native-updater")
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300))
        .build()?)
}
async fn latest() -> Result<String> {
    let response = client()?
        .get(format!(
            "{REPO}/releases/latest/download/runtime-version.txt"
        ))
        .timeout(Duration::from_secs(15))
        .send()
        .await?
        .error_for_status()?;
    let bytes = pockymoe_runtime::http_body::limited(response, 128).await?;
    stable_version(std::str::from_utf8(&bytes)?)
}
pub fn checksums(text: &str) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let parts: Vec<_> = line.split_whitespace().collect();
        ensure!(
            parts.len() == 2
                && parts[0].len() == 64
                && parts[0].bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid release checksum entry"
        );
        let name = parts[1].trim_start_matches('*');
        ensure!(
            !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..",
            "Invalid release asset name"
        );
        ensure!(
            result
                .insert(name.into(), parts[0].to_ascii_lowercase())
                .is_none(),
            "Duplicate release checksum"
        );
    }
    Ok(result)
}
async fn release_sums(repo: &str, version: &str) -> Result<BTreeMap<String, String>> {
    let response = client()?
        .get(format!("{repo}/releases/download/v{version}/{SUMS}"))
        .send()
        .await?
        .error_for_status()?;
    let bytes = pockymoe_runtime::http_body::limited(response, 64 * 1024 - 1).await?;
    checksums(std::str::from_utf8(&bytes)?)
}
/// The checksums of a release this device can install. A release need not
/// carry every platform (the Windows build is optional), only this one's.
async fn sums(repo: &str, version: &str) -> Result<BTreeMap<String, String>> {
    let sums = release_sums(repo, version).await?;
    for name in [platform()?, WEB] {
        ensure!(
            sums.contains_key(name),
            "Runtime release {version} has no {name}"
        );
    }
    Ok(sums)
}
/// GitHub latest and the newest release that has this platform's build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Available {
    pub latest: String,
    /// Latest itself when it has this platform's build; `None` when no
    /// searched release has one.
    pub version: Option<String>,
}
/// A runtime release builds Windows only when the owner asks for it, so
/// GitHub latest may have no Windows build. A device then gets the newest
/// release that has its build.
pub async fn available() -> Result<Available> {
    let latest = latest().await?;
    let asset = platform()?;
    if release_sums(REPO, &latest).await?.contains_key(asset) {
        return Ok(Available {
            version: Some(latest.clone()),
            latest,
        });
    }
    // Releases are immutable, so the answer for one latest never changes;
    // remembering it keeps Check within GitHub's unauthenticated API limit.
    type Newest = Option<(String, Option<String>)>;
    static NEWEST: std::sync::Mutex<Newest> = std::sync::Mutex::new(None);
    let cached = NEWEST.lock().ok().and_then(|cache| cache.clone());
    let version = match cached {
        Some((cached_latest, version)) if cached_latest == latest => version,
        _ => {
            let version = newest_with_build(RELEASES_API, &latest, asset).await?;
            if let Ok(mut cache) = NEWEST.lock() {
                *cache = Some((latest.clone(), version.clone()));
            }
            version
        }
    };
    Ok(Available { latest, version })
}
/// What Check offers this device: the version to report as its latest and,
/// when that is not GitHub latest, a note saying why. An older build is
/// never offered; without a newer one the device is up to date.
pub fn offer(
    available: &Available,
    running: &str,
    label: &str,
) -> Result<(String, Option<String>)> {
    let latest = &available.latest;
    Ok(match &available.version {
        Some(version) if version == latest => (version.clone(), None),
        Some(version) if version_parts(version)? > version_parts(running)? => (
            version.clone(),
            Some(format!(
                "Pockymoe {latest} has no {label} build; {version} is the newest release with one."
            )),
        ),
        _ => (
            running.into(),
            Some(format!(
                "Pockymoe {latest} has no {label} build, and no {label} build is newer than {running}."
            )),
        ),
    })
}
#[derive(Deserialize)]
struct ListedRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ListedAsset>,
}
#[derive(Deserialize)]
struct ListedAsset {
    name: String,
}
/// The newest stable runtime release, not newer than `latest`, that carries
/// `asset` with the Web bundle and checksums. Other tags (the Windows Device
/// Manager's) are not runtime versions.
fn newest_build(releases: &[ListedRelease], latest: &str, asset: &str) -> Option<String> {
    let ceiling = version_parts(latest).ok()?;
    releases
        .iter()
        .filter(|release| !release.draft && !release.prerelease)
        .filter(|release| {
            [asset, WEB, SUMS]
                .iter()
                .all(|name| release.assets.iter().any(|a| a.name == *name))
        })
        .filter_map(|release| {
            let version = stable_version(release.tag_name.strip_prefix('v')?).ok()?;
            let parts = version_parts(&version).ok()?;
            (release.tag_name == format!("v{version}") && parts <= ceiling)
                .then_some((parts, version))
        })
        .max_by_key(|(parts, _)| *parts)
        .map(|(_, version)| version)
}
/// A Windows build is rarely more than a few dozen releases back; each page
/// is one request of the 60 an address may make per hour without a token.
const RELEASES_PER_PAGE: usize = 20;
const RELEASE_PAGES: usize = 5;
async fn newest_with_build(api: &str, latest: &str, asset: &str) -> Result<Option<String>> {
    let client = client()?;
    for page in 1..=RELEASE_PAGES {
        let response = client
            .get(format!("{api}?per_page={RELEASES_PER_PAGE}&page={page}"))
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .context("Could not list GitHub releases to find the newest build for this device")?;
        let status = response.status();
        ensure!(
            status != reqwest::StatusCode::FORBIDDEN
                && status != reqwest::StatusCode::TOO_MANY_REQUESTS,
            "GitHub refused to list releases (HTTP {}), usually its hourly limit for this network. Pockymoe {latest} has no {} build; check again later.",
            status.as_u16(),
            platform_label()
        );
        let response = response
            .error_for_status()
            .context("Could not list GitHub releases to find the newest build for this device")?;
        let bytes = pockymoe_runtime::http_body::limited(response, 8 * 1024 * 1024).await?;
        let releases: Vec<ListedRelease> =
            serde_json::from_slice(&bytes).context("GitHub returned an unreadable release list")?;
        if let Some(version) = newest_build(&releases, latest, asset) {
            return Ok(Some(version));
        }
        if releases.len() < RELEASES_PER_PAGE {
            break;
        }
    }
    Ok(None)
}
async fn download(
    repo: &str,
    version: &str,
    name: &str,
    target: &Path,
    digest: &str,
) -> Result<()> {
    eprintln!("Downloading {name}…");
    let mut response = client()?
        .get(format!("{repo}/releases/download/v{version}/{name}"))
        .send()
        .await?
        .error_for_status()?;
    let total = response.content_length();
    ensure!(
        total.unwrap_or(0) <= 256 * 1024 * 1024,
        "Release asset too large"
    );
    let mut file = std::fs::File::create(target)?;
    let mut hash = Sha256::new();
    let mut count = 0u64;
    let mut last = 0;
    while let Some(chunk) = response.chunk().await? {
        count += chunk.len() as u64;
        ensure!(count <= 256 * 1024 * 1024, "Release asset too large");
        hash.update(&chunk);
        file.write_all(&chunk)?;
        if let Some(total) = total.filter(|t| *t > 0) {
            let pct = count * 100 / total;
            if pct >= last + 10 {
                eprintln!("  {name}: {pct}%");
                last = pct;
            }
        }
    }
    file.sync_all()?;
    ensure!(
        hex::encode(hash.finalize()) == digest,
        "Checksum failed for {name}"
    );
    Ok(())
}
pub fn unpack_web(archive: &Path, target: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    ensure!(zip.len() <= 5000, "Web archive has too many entries");
    private_dir(target)?;
    let mut size = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let relative = entry
            .enclosed_name()
            .context("Unsafe path in Web archive")?;
        ensure!(
            entry.unix_mode().unwrap_or(0) & 0o170000 != 0o120000,
            "Symlinks are not allowed in Web archive"
        );
        size = size
            .checked_add(entry.size())
            .context("Web archive size overflow")?;
        ensure!(size <= 256 * 1024 * 1024, "Expanded Web archive too large");
        let path = target.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
        } else {
            std::fs::create_dir_all(path.parent().unwrap())?;
            let mut out = std::fs::File::create(path)?;
            let limit = entry.size();
            let written = std::io::copy(&mut entry.by_ref().take(limit + 1), &mut out)?;
            ensure!(written == limit, "Web archive entry size mismatch");
        }
    }
    ensure!(
        target.join("index.html").is_file(),
        "Release Web bundle has no index.html"
    );
    Ok(())
}
pub async fn install(version: &str, bootstrap: Option<&Path>) -> Result<Installed> {
    install_from(&install_root().join("releases"), REPO, version, bootstrap).await
}
async fn install_from(
    root: &Path,
    repo: &str,
    version: &str,
    bootstrap: Option<&Path>,
) -> Result<Installed> {
    let version = stable_version(version)?;
    private_dir(&root)?;
    let target = root.join(&version);
    let metadata = target.join("installed.json");
    if let Ok(installed) = read::<Installed>(&metadata) {
        if installed.version == version
            && installed.executable.is_file()
            && installed.web_dist.join("index.html").is_file()
        {
            verify_binary(&installed.executable, &version).await?;
            return Ok(installed);
        }
    }
    ensure!(
        !target.exists(),
        "Incomplete staged release {}; remove it after checking the update log",
        target.display()
    );
    let stage = root.join(format!("stage-{}", uuid::Uuid::new_v4()));
    private_dir(&stage)?;
    let result = async {
        let sums = sums(repo, &version).await?;
        let binary = stage.join(binary_name());
        let asset = platform()?;
        if let Some(source) = bootstrap {
            std::fs::copy(source, &binary)?;
            ensure!(
                hex::encode(Sha256::digest(std::fs::read(&binary)?)) == sums[asset],
                "Bootstrap binary checksum mismatch"
            );
        } else {
            download(repo, &version, asset, &binary, &sums[asset]).await?;
        }
        executable(&binary)?;
        verify_binary(&binary, &version).await?;
        let archive = stage.join(WEB);
        download(repo, &version, WEB, &archive, &sums[WEB]).await?;
        unpack_web(&archive, &stage.join("web"))?;
        std::fs::remove_file(archive)?;
        let installed = Installed {
            version: version.clone(),
            executable: target.join(binary_name()),
            web_dist: target.join("web"),
        };
        write(&stage.join("installed.json"), &installed)?;
        std::fs::rename(&stage, &target)?;
        Ok(installed)
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_dir_all(stage);
    }
    result
}
async fn verify_binary(binary: &Path, version: &str) -> Result<()> {
    // A process forked elsewhere while the binary was being written can briefly
    // hold its write descriptor; Linux then refuses to execute it (ETXTBSY).
    let mut attempt = 0;
    let checked = loop {
        let mut command = tokio::process::Command::new(binary);
        command.arg("version").kill_on_drop(true);
        match tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .context("Runtime version check timed out")?
        {
            Err(error) if error.raw_os_error() == Some(26) && attempt < 20 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            result => break result?,
        }
    };
    ensure!(
        checked.status.success() && String::from_utf8_lossy(&checked.stdout).trim() == version,
        "Downloaded runtime version mismatch"
    );
    Ok(())
}
pub fn current() -> Result<Installed> {
    read(&install_root().join("current.json"))
}
pub fn activate(installed: &Installed) -> Result<()> {
    write(&install_root().join("current.json"), installed)?;
    #[cfg(unix)]
    {
        // A stable native CLI entry follows subsequent updates. Never overwrite
        // an unrelated executable or link in the user's local bin directory.
        let current = install_root().join("current");
        let staged = install_root().join(format!(".current-{}", uuid::Uuid::new_v4()));
        std::os::unix::fs::symlink(
            installed
                .executable
                .parent()
                .context("Missing release directory")?,
            &staged,
        )?;
        std::fs::rename(staged, &current)?;
        let bin = home().join(".local/bin");
        std::fs::create_dir_all(&bin)?;
        // `remote-codex` is the pre-rename command that scripts and hooks use.
        for command in ["pockymoe", "remote-codex"] {
            let cli = bin.join(command);
            if std::fs::symlink_metadata(&cli).is_err() {
                std::os::unix::fs::symlink(current.join(binary_name()), cli)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_metadata_rejects_unstable_versions_and_ambiguous_checksums() {
        assert_eq!(stable_version("v0.12.75\n").unwrap(), "0.12.75");
        for invalid in ["", "1.2", "1.2.3-next", "../0.12.75", "1.2.3.4"] {
            assert!(stable_version(invalid).is_err());
        }
        let digest = "a".repeat(64);
        assert_eq!(
            checksums(&format!("{digest}  runtime\n")).unwrap()["runtime"],
            digest
        );
        for invalid in [
            format!("{digest}  ../runtime"),
            format!("{digest}  runtime\n{digest}  runtime"),
            "nohash runtime".into(),
        ] {
            assert!(checksums(&invalid).is_err());
        }
    }
    fn web_zip(name: &str, content: &[u8]) -> Vec<u8> {
        let cursor = std::io::Cursor::new(Vec::new());
        let mut archive = zip::ZipWriter::new(cursor);
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(content).unwrap();
        archive.finish().unwrap().into_inner()
    }
    #[test]
    fn native_web_archive_rejects_traversal_and_incomplete_bundles() {
        let root = tempfile::tempdir().unwrap();
        for (index, name) in ["../outside.html", "assets/only.js"].iter().enumerate() {
            let archive = root.path().join(format!("{index}.zip"));
            std::fs::write(&archive, web_zip(name, b"fixture")).unwrap();
            assert!(unpack_web(&archive, &root.path().join(index.to_string())).is_err());
        }
        assert!(!root.path().join("outside.html").exists());
        let archive = root.path().join("good.zip");
        std::fs::write(&archive, web_zip("index.html", b"<html>fixture</html>")).unwrap();
        unpack_web(&archive, &root.path().join("good")).unwrap();
        assert_eq!(
            std::fs::read(root.path().join("good/index.html")).unwrap(),
            b"<html>fixture</html>"
        );
    }
    #[cfg(unix)]
    async fn fixture(corrupt: bool, binary_version: &str) -> (String, tokio::task::JoinHandle<()>) {
        fixture_with(corrupt, binary_version, true).await
    }
    /// A release with this platform's build only when `own_build`; it never
    /// carries the other platforms, like a release built without Windows.
    #[cfg(unix)]
    async fn fixture_with(
        corrupt: bool,
        binary_version: &str,
        own_build: bool,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let binary = format!("#!/bin/sh\nprintf '%s\\n' '{binary_version}'\n").into_bytes();
        let web = web_zip("index.html", b"<html>fixture</html>");
        let hash = if corrupt {
            "a".repeat(64)
        } else {
            hex::encode(Sha256::digest(&binary))
        };
        let mut sums = String::new();
        if own_build {
            sums.push_str(&format!("{hash}  {}\n", platform().unwrap()));
        }
        sums.push_str(&format!("{}  {WEB}\n", hex::encode(Sha256::digest(&web))));
        let files = BTreeMap::from([
            (
                format!("releases/download/v9.1.0/{}", platform().unwrap()),
                binary,
            ),
            (format!("releases/download/v9.1.0/{WEB}"), web),
            (
                "releases/download/v9.1.0/SHA256SUMS".into(),
                sums.into_bytes(),
            ),
        ]);
        async fn serve(
            axum::extract::State(files): axum::extract::State<BTreeMap<String, Vec<u8>>>,
            axum::extract::Path(path): axum::extract::Path<String>,
        ) -> (axum::http::StatusCode, Vec<u8>) {
            match files.get(&path) {
                Some(bytes) => (axum::http::StatusCode::OK, bytes.clone()),
                None => (axum::http::StatusCode::NOT_FOUND, Vec::new()),
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new()
            .route("/{*path}", axum::routing::get(serve))
            .with_state(files);
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (address, task)
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn native_release_download_verifies_before_activation_and_reuses_complete_install() {
        let root = tempfile::tempdir().unwrap();
        let (repo, server) = fixture(false, "9.1.0").await;
        let installed = install_from(root.path(), &repo, "9.1.0", None)
            .await
            .unwrap();
        assert!(installed.executable.is_file());
        assert!(installed.web_dist.join("index.html").is_file());
        assert!(!root.path().join("current.json").exists());
        server.abort();
        let reused = install_from(root.path(), &repo, "9.1.0", None)
            .await
            .unwrap();
        assert_eq!(reused.executable, installed.executable);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn native_release_rejects_corrupt_or_wrong_version_without_partial_install() {
        for (corrupt, version) in [(true, "9.1.0"), (false, "9.9.9")] {
            let root = tempfile::tempdir().unwrap();
            let (repo, server) = fixture(corrupt, version).await;
            assert!(install_from(root.path(), &repo, "9.1.0", None)
                .await
                .is_err());
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
            server.abort();
        }
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn a_release_without_this_platform_s_build_is_refused_before_download() {
        let root = tempfile::tempdir().unwrap();
        let (repo, server) = fixture_with(false, "9.1.0", false).await;
        let error = install_from(root.path(), &repo, "9.1.0", None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains(platform().unwrap()), "{error:#}");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        server.abort();
    }

    fn listed(tag: &str, assets: &[&str]) -> ListedRelease {
        ListedRelease {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: assets
                .iter()
                .map(|name| ListedAsset {
                    name: (*name).into(),
                })
                .collect(),
        }
    }
    const WINDOWS: &str = "remote-codex-win32-x64-msvc-cli.exe";
    #[test]
    fn the_newest_complete_build_for_a_platform_is_chosen_from_the_listing() {
        let full = [WINDOWS, WEB, SUMS];
        let mut draft = listed("v0.15.2", &full);
        draft.draft = true;
        let mut prerelease = listed("v0.15.1", &full);
        prerelease.prerelease = true;
        let releases = [
            listed("v0.16.0", &full),
            listed("v0.15.4", &[WEB, SUMS]),
            draft,
            prerelease,
            listed("windows-device-manager-v0.3.0", &full),
            listed("v0.15.0", &[WINDOWS, SUMS]),
            listed("v0.14.30", &full),
            listed("v0.14.9", &full),
        ];
        // Not newer than latest, stable, complete, a runtime tag.
        assert_eq!(
            newest_build(&releases, "0.15.4", WINDOWS).as_deref(),
            Some("0.14.30")
        );
        assert_eq!(newest_build(&releases[..2], "0.15.4", WINDOWS), None);
        assert_eq!(newest_build(&releases, "invalid", WINDOWS), None);
    }
    #[test]
    fn check_offers_an_older_release_only_when_it_is_newer_than_the_running_one() {
        let offered = |latest: &str, version: Option<&str>, running: &str| {
            let available = Available {
                latest: latest.into(),
                version: version.map(Into::into),
            };
            offer(&available, running, "Windows").unwrap()
        };
        assert_eq!(
            offered("0.15.0", Some("0.15.0"), "0.14.9"),
            ("0.15.0".into(), None)
        );
        let (version, note) = offered("0.15.4", Some("0.15.1"), "0.15.0");
        assert_eq!(version, "0.15.1");
        assert_eq!(
            note.unwrap(),
            "Pockymoe 0.15.4 has no Windows build; 0.15.1 is the newest release with one."
        );
        // The running version, never a downgrade, when nothing newer exists.
        for (version, running) in [
            (Some("0.15.1"), "0.15.1"),
            (Some("0.15.0"), "0.15.1"),
            (None, "0.15.1"),
        ] {
            let (offered_version, note) = offered("0.15.4", version, running);
            assert_eq!(offered_version, "0.15.1");
            assert_eq!(
                note.unwrap(),
                "Pockymoe 0.15.4 has no Windows build, and no Windows build is newer than 0.15.1."
            );
        }
    }
    /// Serves `pages` of a GitHub release listing, or `status` for every page.
    async fn listing(
        pages: Vec<Vec<serde_json::Value>>,
        status: u16,
    ) -> (String, tokio::task::JoinHandle<()>) {
        type Pages = std::sync::Arc<(Vec<Vec<serde_json::Value>>, u16)>;
        async fn serve(
            axum::extract::State(state): axum::extract::State<Pages>,
            axum::extract::Query(query): axum::extract::Query<BTreeMap<String, String>>,
        ) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
            let (pages, status) = &*state;
            assert_eq!(query["per_page"], RELEASES_PER_PAGE.to_string());
            let page: usize = query["page"].parse().unwrap();
            let body = pages.get(page - 1).cloned().unwrap_or_default();
            (
                axum::http::StatusCode::from_u16(*status).unwrap(),
                axum::Json(serde_json::Value::Array(body)),
            )
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/releases", listener.local_addr().unwrap());
        let router = axum::Router::new()
            .route("/releases", axum::routing::get(serve))
            .with_state(std::sync::Arc::new((pages, status)));
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (address, task)
    }
    #[tokio::test]
    async fn the_release_listing_is_paged_until_a_build_is_found_and_rate_limits_are_explained() {
        let release = |tag: &str, assets: &[&str]| {
            serde_json::json!({
                "tag_name": tag, "draft": false, "prerelease": false,
                "assets": assets.iter().map(|name| serde_json::json!({"name": name})).collect::<Vec<_>>(),
            })
        };
        let without = |n: usize| {
            (0..RELEASES_PER_PAGE)
                .map(|i| {
                    release(
                        &format!("v0.15.{}", 99 - n * RELEASES_PER_PAGE - i),
                        &[WEB, SUMS],
                    )
                })
                .collect::<Vec<_>>()
        };
        let (api, server) = listing(
            vec![
                without(0),
                without(1),
                vec![release("v0.14.30", &[WINDOWS, WEB, SUMS])],
            ],
            200,
        )
        .await;
        assert_eq!(
            newest_with_build(&api, "0.15.99", WINDOWS)
                .await
                .unwrap()
                .as_deref(),
            Some("0.14.30")
        );
        server.abort();
        // A short page ends the search.
        let (api, server) = listing(vec![vec![release("v0.15.0", &[WEB, SUMS])]], 200).await;
        assert_eq!(
            newest_with_build(&api, "0.15.0", WINDOWS).await.unwrap(),
            None
        );
        server.abort();
        let (api, server) = listing(Vec::new(), 403).await;
        let error = newest_with_build(&api, "0.15.0", WINDOWS)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("HTTP 403"), "{error:#}");
        server.abort();
    }
}
