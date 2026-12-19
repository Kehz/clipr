//! Update check against GitHub Releases, and installing an update with the setup program.
//!
//! Release builds get their version from the `CLIPR_VERSION` env var set by the release
//! workflow (the git tag without the "v"); local builds use Cargo's version.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

pub const REPO: &str = "Kehz/clipr";

pub fn current_version() -> &'static str {
    option_env!("CLIPR_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// Built by the release workflow (not a local `cargo run`).
pub fn is_release_build() -> bool {
    option_env!("CLIPR_VERSION").is_some()
}

/// Installed with the setup program (its uninstaller sits next to the exe), so an update can
/// be installed in place. The portable zip can only point you to the download page.
pub fn is_installed() -> bool {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("unins000.exe").exists())).unwrap_or(false)
}

#[derive(Clone, Debug)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub page: String,
    /// Download URL and size of `Clipr-vX.Y.Z-setup.exe`, if the release has one.
    pub setup: Option<(String, u64)>,
}

fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let v = v.split(['-', '+']).next()?;
    let mut it = v.split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse(candidate), parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn agent(timeout: Option<Duration>) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .timeout_global(timeout)
        .user_agent(format!("Clipr/{}", current_version()))
        .build()
        .into()
}

#[derive(serde::Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(serde::Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// The newest published release, if it's newer than this copy of Clipr.
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut resp =
        agent(Some(Duration::from_secs(20))).get(&url).header("Accept", "application/vnd.github+json").call().map_err(|e| match e {
            ureq::Error::StatusCode(404) => "No public release found (is the GitHub repository private?)".to_string(),
            e => format!("Couldn't reach GitHub: {e}"),
        })?;
    let r: GhRelease = resp.body_mut().read_json().map_err(|e| format!("Unexpected reply from GitHub: {e}"))?;
    if r.draft || r.prerelease || !is_newer(&r.tag_name, current_version()) {
        return Ok(None);
    }
    let setup = r.assets.iter().find(|a| a.name.to_lowercase().ends_with("-setup.exe")).map(|a| (a.browser_download_url.clone(), a.size));
    Ok(Some(Release { version: r.tag_name.trim_start_matches(['v', 'V']).to_string(), tag: r.tag_name, page: r.html_url, setup }))
}

/// Download the setup program to %TEMP%, reporting bytes received in `done`.
pub fn download(rel: &Release, done: Arc<AtomicU64>, cancel: Arc<AtomicBool>) -> Result<PathBuf, String> {
    let (url, _) = rel.setup.clone().ok_or("This release has no installer to download.")?;
    let dir = std::env::temp_dir().join("clipr-update");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("Clipr-{}-setup.exe", rel.tag));
    let part = path.with_extension("part");
    let mut resp = agent(None).get(&url).call().map_err(|e| format!("Download failed: {e}"))?;
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(&part).map_err(|e| format!("Can't save the update: {e}"))?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err("Update cancelled.".into());
        }
        let n = reader.read(&mut buf).map_err(|e| format!("Download failed: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Can't save the update: {e}"))?;
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    drop(file);
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&part, &path).map_err(|e| format!("Can't save the update: {e}"))?;
    Ok(path)
}

/// Start the installer quietly. It waits for Clipr to quit and installs over it, so the caller
/// should quit right after this returns Ok.
///
/// Clipr is opened again once the installer is done: a hidden `cmd` runs the installer, waits
/// for it to finish and then starts the installed exe. (The installer's own "open Clipr after
/// an update" step didn't reliably bring it back.) If Clipr is already open by then, the second
/// copy just brings the running one to the front. The installer writes a log next to itself.
pub fn launch_installer(path: &std::path::Path) -> Result<(), String> {
    let args = ["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE=1"];
    let log = path.with_extension("log");
    #[cfg(windows)]
    if let Some(mut cmd) = installer_then_relaunch(path, &args, &log) {
        match cmd.spawn() {
            Ok(_) => {
                crate::logfile::write(&format!("Installing update from {} (Clipr reopens when it's done)", path.display()), false);
                return Ok(());
            }
            Err(e) => crate::logfile::write(&format!("Couldn't start the update helper ({e}); running the installer directly"), true),
        }
    }
    let mut cmd = std::process::Command::new(path);
    cmd.args(args).arg(format!("/LOG={}", log.display()));
    cmd.spawn().map(|_| ()).map_err(|e| format!("Couldn't start the installer: {e}"))?;
    crate::logfile::write(&format!("Installing update from {}", path.display()), false);
    Ok(())
}

/// `cmd /C start /wait <installer> & start <this exe>`, with no console window. None if a path
/// has a character cmd would treat specially (then the installer is run on its own).
#[cfg(windows)]
fn installer_then_relaunch(installer: &std::path::Path, args: &[&str], log: &std::path::Path) -> Option<std::process::Command> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    let paths = [installer.display().to_string(), log.display().to_string(), exe.display().to_string()];
    if paths.iter().any(|p| p.contains(['"', '%', '^', '&', '|', '<', '>', '!'])) {
        return None;
    }
    let [installer, log, exe] = paths;
    // /S: cmd drops just the outer pair of quotes. `start "" /wait` waits for the installer
    // (setup.exe itself waits for the real install to finish); `&` reopens Clipr either way, so a
    // failed or cancelled update still leaves you with Clipr running.
    let line = format!("/D /S /C \"start \"\" /wait \"{installer}\" {} /LOG=\"{log}\" & start \"\" \"{exe}\"\"", args.join(" "));
    let comspec = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
    let mut cmd = std::process::Command::new(comspec);
    cmd.raw_arg(line).current_dir(dir).creation_flags(CREATE_NO_WINDOW);
    Some(cmd)
}

pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(is_newer("0.2.10", "0.2.9"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert!(!is_newer("garbage", "0.2.0"));
    }

    /// Live check against GitHub (needs network).
    #[test]
    #[ignore]
    fn live_check() {
        println!("{:?}", check());
    }
}
