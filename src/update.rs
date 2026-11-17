//! In-app updates from GitHub Releases.
//!
//! * Windows builds follow `v*` releases, Linux builds follow `linux-v*`.
//! * Windows (installed): runs the new installer silently, then relaunches.
//! * Windows (portable) / Linux: replaces the running executable in place and
//!   restarts the engine.
//!
//! Releases must be publicly reachable. For a private repository, set
//! `RUST_EQ_MAX_GITHUB_TOKEN` to a token with read access to it.

use serde::Deserialize;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const REPO: &str = "BooperFlow/rust-eq-max";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const TOKEN_ENV: &str = "RUST_EQ_MAX_GITHUB_TOKEN";

/// One release per version (`vX.Y.Z`) holds the Windows and Linux files.
pub const TAG_PREFIX: &str = "v";

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    /// API URL; with `Accept: application/octet-stream` it serves the file.
    url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    pub page_url: String,
    pub notes: String,
    pub asset_name: String,
    pub asset_url: String,
    pub size: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    /// The Windows installer is running; the caller must exit right away.
    InstallerStarted,
    /// The executable was replaced and the engine restarted.
    Replaced,
}

/// "1.2.3" (optionally with a "-suffix"/"+build") -> (1, 2, 3)
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let core = s.trim().split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (it.next()??, it.next().unwrap_or(Some(0))?, it.next().unwrap_or(Some(0))?);
    it.next().is_none().then_some(v)
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("rust-eq-max/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn request(agent: &ureq::Agent, url: &str, accept: &str) -> ureq::Request {
    let mut r = agent
        .get(url)
        .set("Accept", accept)
        .set("X-GitHub-Api-Version", "2022-11-28");
    if let Ok(token) = std::env::var(TOKEN_ENV) {
        if !token.trim().is_empty() {
            r = r.set("Authorization", &format!("Bearer {}", token.trim()));
        }
    }
    r
}

fn describe_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(401 | 404, _) => {
            "Can't reach the releases: the GitHub repository is private (or was moved). \
             Updates will work once the repository is public."
                .into()
        }
        ureq::Error::Status(403 | 429, _) => {
            "GitHub's rate limit was reached; try again in a while.".into()
        }
        ureq::Error::Status(code, _) => format!("GitHub returned HTTP {code}."),
        ureq::Error::Transport(t) => format!("Network error: {t}"),
    }
}

/// Name of the release file this build updates from.
fn asset_name_for(version: &str) -> String {
    #[cfg(windows)]
    {
        if cfg!(feature = "direct") {
            format!("rust-eq-max-{version}-direct.exe")
        } else if is_installed() {
            format!("rust-eq-max-Setup-{version}.exe")
        } else {
            format!("rust-eq-max-{version}-portable.exe")
        }
    }
    #[cfg(not(windows))]
    {
        format!("rust-eq-max-{version}-linux-{}.tar.gz", std::env::consts::ARCH)
    }
}

/// Installed by the Windows installer (vs. the portable exe)?
#[cfg(windows)]
pub fn is_installed() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("unins000.exe").exists()))
        .unwrap_or(false)
}

/// Look for a newer release for this platform. `Ok(None)` = up to date.
pub fn check() -> Result<Option<Update>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=50");
    let releases: Vec<GhRelease> = request(&agent(), &url, "application/vnd.github+json")
        .call()
        .map_err(describe_error)?
        .into_json()
        .map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
    pick_update(releases, CURRENT_VERSION)
}

fn pick_update(releases: Vec<GhRelease>, current: &str) -> Result<Option<Update>, String> {
    let current = parse_version(current).ok_or("invalid current version")?;
    // Newest newer release that has a download for this build (a release
    // may contain only some platforms).
    let newest = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let v = r.tag_name.strip_prefix(TAG_PREFIX)?.to_string();
            let pv = parse_version(&v)?;
            let want = asset_name_for(&v);
            let i = r.assets.iter().position(|a| a.name == want)?;
            (pv > current).then_some((pv, v, i, r))
        })
        .max_by_key(|(pv, _, _, _)| *pv);
    let Some((_, version, i, rel)) = newest else {
        return Ok(None);
    };
    let asset = &rel.assets[i];
    Ok(Some(Update {
        version,
        page_url: rel.html_url.clone(),
        notes: rel.body.clone().unwrap_or_default(),
        asset_name: asset.name.clone(),
        asset_url: asset.url.clone(),
        size: asset.size,
    }))
}

/// Download the update file. `progress(done, total)` is called as it goes.
pub fn download(update: &Update, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("rust-eq-max-update-{}", update.version));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(&update.asset_name);

    let resp = request(&agent(), &update.asset_url, "application/octet-stream")
        .call()
        .map_err(describe_error)?;
    let mut reader = resp.into_reader();
    let mut file = fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Download failed: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", path.display()))?;
        done += n as u64;
        progress(done, update.size);
    }
    file.sync_all().map_err(|e| e.to_string())?;
    if update.size > 0 && done != update.size {
        return Err(format!("Download incomplete ({done} of {} bytes).", update.size));
    }
    Ok(path)
}

/// Install a downloaded update.
pub fn apply(update: &Update, downloaded: &Path) -> Result<Applied, String> {
    #[cfg(windows)]
    if update.asset_name.contains("-Setup-") {
        // The installer stops running copies, installs, restarts the engine
        // and (because of /relaunch=1) reopens the settings window.
        Command::new(downloaded)
            .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/relaunch=1"])
            .spawn()
            .map_err(|e| format!("Could not start the installer: {e}"))?;
        return Ok(Applied::InstallerStarted);
    }

    #[cfg(windows)]
    let new_binary = downloaded.to_path_buf();
    #[cfg(not(windows))]
    let new_binary = extract_linux_binary(update, downloaded)?;

    replace_current_exe(&new_binary)?;
    // Direct mode has no engine process; the new window offers to reinstall
    // the audio filter (needs admin) when its version changed.
    if !cfg!(feature = "direct") {
        restart_engine()?;
    }
    Ok(Applied::Replaced)
}

#[cfg(not(windows))]
fn extract_linux_binary(update: &Update, archive: &Path) -> Result<PathBuf, String> {
    let dir = archive.parent().ok_or("bad download path")?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(dir)
        .status()
        .map_err(|e| format!("cannot run tar: {e}"))?;
    if !status.success() {
        return Err("Could not unpack the update.".into());
    }
    let folder = update.asset_name.trim_end_matches(".tar.gz");
    let bin = dir.join(folder).join("rust-eq-max");
    if !bin.is_file() {
        return Err(format!("The update package has no {}.", bin.display()));
    }
    Ok(bin)
}

/// The path of this executable (on Linux without a " (deleted)" suffix after
/// it was replaced on disk).
fn current_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let s = exe.to_string_lossy();
    Ok(match s.strip_suffix(" (deleted)") {
        Some(p) => PathBuf::from(p),
        None => exe,
    })
}

fn replace_current_exe(new_binary: &Path) -> Result<(), String> {
    let exe = current_exe()?;
    let denied = |e: std::io::Error| {
        format!(
            "Could not replace {}: {e}. Download the new version from the releases page instead.",
            exe.display()
        )
    };

    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        // Write next to the target, then atomically rename over it (allowed
        // while the old binary is running).
        let tmp = exe.with_file_name(".rust-eq-max.update");
        fs::copy(new_binary, &tmp).map_err(denied)?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).map_err(denied)?;
        fs::rename(&tmp, &exe).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            denied(e)
        })?;
    }

    #[cfg(windows)]
    {
        // A running .exe can't be overwritten, but it can be renamed.
        let old = exe.with_extension("exe.old");
        let _ = fs::remove_file(&old);
        fs::rename(&exe, &old).map_err(denied)?;
        if let Err(e) = fs::copy(new_binary, &exe) {
            let _ = fs::rename(&old, &exe);
            return Err(denied(e));
        }
    }
    Ok(())
}

/// Delete the previous executable left behind by an in-place update on
/// Windows (it may still be locked by an old engine; retried next start).
pub fn cleanup_after_update() {
    #[cfg(windows)]
    if let Ok(exe) = current_exe() {
        let _ = fs::remove_file(exe.with_extension("exe.old"));
    }
}

/// Stop the running engine and start the (new) executable's engine.
fn restart_engine() -> Result<(), String> {
    #[cfg(not(windows))]
    {
        // Installed with install.sh: let systemd restart it (it also stops
        // the engine's helper processes).
        let systemd_managed = Command::new("systemctl")
            .args(["--user", "is-enabled", "--quiet", "rust-eq-max.service"])
            .status()
            .is_ok_and(|s| s.success());
        if systemd_managed {
            let ok = Command::new("systemctl")
                .args(["--user", "restart", "rust-eq-max.service"])
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                return Ok(());
            }
        }
    }
    if !crate::ipc::stop_engine(Duration::from_secs(5)) {
        return Err("The old engine did not stop; restart your computer to finish the update.".into());
    }
    spawn_engine().map_err(|e| format!("Could not start the new engine: {e}"))
}

/// Start this executable in background-engine mode.
pub fn spawn_engine() -> std::io::Result<()> {
    let exe = current_exe().map_err(std::io::Error::other)?;
    // --from-app: started by the app itself, not by the sign-in autostart.
    Command::new(exe).args(["--engine", "--from-app"]).spawn()?;
    Ok(())
}

/// Start a new settings window from the (updated) executable.
pub fn relaunch_gui() -> std::io::Result<()> {
    let exe = current_exe().map_err(std::io::Error::other)?;
    Command::new(exe).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, assets: &[&str]) -> GhRelease {
        GhRelease {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            html_url: format!("https://example/{tag}"),
            body: None,
            assets: assets
                .iter()
                .map(|n| GhAsset { name: n.to_string(), url: format!("https://api/{n}"), size: 1 })
                .collect(),
        }
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.10.0-beta.1"), Some((0, 10, 0)));
        assert_eq!(parse_version("2"), Some((2, 0, 0)));
        assert_eq!(parse_version("x.1"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
    }

    #[test]
    fn picks_newest_release_for_this_platform_only() {
        let v = |ver: &str| asset_name_for(ver);
        let releases = vec![
            rel(&format!("{TAG_PREFIX}0.2.0"), &[&v("0.2.0")]),
            rel(&format!("{TAG_PREFIX}0.3.0"), &[&v("0.3.0")]),
            // The other platform's (newer) release must be ignored.
            rel(if TAG_PREFIX == "v" { "linux-v9.0.0" } else { "v9.0.0" }, &["whatever"]),
        ];
        let u = pick_update(releases, "0.2.0").unwrap().unwrap();
        assert_eq!(u.version, "0.3.0");
        assert_eq!(u.asset_name, v("0.3.0"));
        assert_eq!(u.asset_url, format!("https://api/{}", v("0.3.0")));
    }

    #[test]
    fn up_to_date_and_prereleases() {
        let mut pre = rel(&format!("{TAG_PREFIX}0.5.0"), &[&asset_name_for("0.5.0")]);
        pre.prerelease = true;
        let releases = vec![rel(&format!("{TAG_PREFIX}0.2.0"), &[&asset_name_for("0.2.0")]), pre];
        assert_eq!(pick_update(releases, "0.2.0").unwrap(), None);
    }

    #[test]
    fn releases_without_this_platform_are_skipped() {
        let releases = vec![
            rel("v0.4.0", &[&asset_name_for("0.4.0")]),
            rel("v0.5.0", &["unrelated.zip"]),
            rel("linux-v0.9.0", &[&asset_name_for("0.9.0")]),
        ];
        let u = pick_update(releases, "0.2.0").unwrap().unwrap();
        assert_eq!(u.version, "0.4.0");
        let only_other = vec![rel("v0.5.0", &["unrelated.zip"])];
        assert!(pick_update(only_other, "0.2.0").unwrap().is_none());
    }
}
