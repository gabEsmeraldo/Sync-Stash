//! Self-update from GitHub Releases.

use anyhow::Result;

pub const REPO_OWNER: &str = "gabEsmeraldo";
pub const REPO_NAME: &str = "Sync-Stash";

/// Release asset names produced by CI contain this target string.
fn target() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos-update"
    } else if cfg!(windows) {
        "windows-update"
    } else {
        "linux-update"
    }
}

/// Returns the newer version string if one is published.
pub fn check() -> Result<Option<String>> {
    let releases = self_update::backends::github::ReleaseList::configure()
        .repo_owner(REPO_OWNER)
        .repo_name(REPO_NAME)
        .build()?
        .fetch()?;
    let current = env!("CARGO_PKG_VERSION");
    Ok(releases
        .into_iter()
        .find(|r| self_update::version::bump_is_greater(current, r.version()).unwrap_or(false))
        .map(|r| r.version().to_string()))
}

/// Download and swap in the latest binary. The caller restarts the app.
pub fn install() -> Result<()> {
    self_update::backends::github::Update::configure()
        .repo_owner(REPO_OWNER)
        .repo_name(REPO_NAME)
        .bin_name(if cfg!(windows) { "stash.exe" } else { "stash" })
        .target(target())
        .current_version(env!("CARGO_PKG_VERSION"))
        .show_output(false)
        .show_download_progress(false)
        .no_confirm(true)
        .build()?
        .update()?;
    Ok(())
}

pub fn restart() -> ! {
    super::instance::release();
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
    std::process::exit(0)
}
