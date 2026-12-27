//! Locating and installing the external helpers: yt-dlp, ffmpeg and ffprobe.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::config::bin_dir;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Tools {
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub deno: PathBuf,
}

const EXE: &str = if cfg!(windows) { ".exe" } else { "" };

/// A `Command` that never flashes a console window on Windows.
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    // GUI apps don't inherit the shell PATH; yt-dlp needs to find deno and ffmpeg.
    let mut dirs = vec![bin_dir(), "/opt/homebrew/bin".into(), "/usr/local/bin".into()];
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    if let Ok(joined) = std::env::join_paths(dirs) {
        cmd.env("PATH", joined);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

fn find(name: &str) -> Option<PathBuf> {
    let local = bin_dir().join(format!("{name}{EXE}"));
    if local.exists() {
        return Some(local);
    }
    let path_var = std::env::var_os("PATH")?;
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
    // GUI apps on macOS don't inherit the shell PATH.
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    dirs.into_iter()
        .map(|d| d.join(format!("{name}{EXE}")))
        .find(|p| p.exists())
}

impl Tools {
    pub fn locate() -> Option<Self> {
        Some(Self {
            ytdlp: find("yt-dlp")?,
            ffmpeg: find("ffmpeg")?,
            ffprobe: find("ffprobe")?,
            deno: find("deno")?,
        })
    }

    /// Find the helpers, downloading any that are missing into Stash's bin dir.
    pub fn ensure(log: &dyn Fn(String)) -> Result<Self> {
        if find("yt-dlp").is_none() {
            log("Downloading yt-dlp…".into());
            install_ytdlp()?;
        }
        // yt-dlp only enables deno by default, so an installed node or bun is no substitute.
        if find("deno").is_none() {
            log("Downloading deno (needed by yt-dlp)…".into());
            install_deno()?;
        }
        if find("ffmpeg").is_none() || find("ffprobe").is_none() {
            log("Downloading ffmpeg…".into());
            install_ffmpeg()?;
        }
        Self::locate().context("helpers missing after install")
    }

    /// A yt-dlp `Command` told exactly where deno is. Otherwise yt-dlp resolves
    /// every PATH entry looking for it, and one unreadable entry (such as an
    /// nvm-for-windows junction, WinError 448) aborts the whole download.
    pub fn ytdlp_command(&self) -> Command {
        let mut runtime = std::ffi::OsString::from("deno:");
        runtime.push(&self.deno);
        let mut cmd = command(&self.ytdlp);
        cmd.args(["--no-js-runtimes", "--js-runtimes"]).arg(runtime);
        cmd
    }

    /// Ask yt-dlp to update itself, but only if Stash owns the binary.
    pub fn update_ytdlp(&self) {
        if self.ytdlp.starts_with(bin_dir()) {
            let _ = command(&self.ytdlp).arg("-U").output();
        }
    }
}

fn download(url: &str) -> Result<Vec<u8>> {
    let resp = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(600))
        .user_agent("Stash")
        .build()?
        .get(url)
        .send()?
        .error_for_status()?;
    let mut buf = Vec::new();
    resp.take(500 * 1024 * 1024).read_to_end(&mut buf)?;
    Ok(buf)
}

fn write_exec(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn install_ytdlp() -> Result<()> {
    let asset = if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    let url = format!("https://github.com/yt-dlp/yt-dlp/releases/latest/download/{asset}");
    let bytes = download(&url)?;
    write_exec(&bin_dir().join(format!("yt-dlp{EXE}")), &bytes)
}

fn install_deno() -> Result<()> {
    let target = match (cfg!(target_os = "macos"), cfg!(windows), cfg!(target_arch = "aarch64")) {
        (true, _, true) => "aarch64-apple-darwin",
        (true, _, false) => "x86_64-apple-darwin",
        (_, true, _) => "x86_64-pc-windows-msvc",
        _ => "x86_64-unknown-linux-gnu",
    };
    let zip = download(&format!(
        "https://github.com/denoland/deno/releases/latest/download/deno-{target}.zip"
    ))?;
    let name = format!("deno{EXE}");
    write_exec(&bin_dir().join(&name), &extract(&zip, &name)?)
}

/// Extract the first zip entry whose file name equals `name`.
fn extract(zip_bytes: &[u8], name: &str) -> Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))?;
    for i in 0..archive.len() {
        let mut f = archive.by_index(i)?;
        let fname = f.name().map(|n| n.to_string()).unwrap_or_default();
        if Path::new(&fname).file_name().and_then(|n| n.to_str()) == Some(name) {
            let mut out = Vec::new();
            f.read_to_end(&mut out)?;
            return Ok(out);
        }
    }
    bail!("{name} not found in archive")
}

fn install_ffmpeg() -> Result<()> {
    if cfg!(windows) {
        let zip = download(
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
        )?;
        for name in ["ffmpeg.exe", "ffprobe.exe"] {
            write_exec(&bin_dir().join(name), &extract(&zip, name)?)?;
        }
    } else if cfg!(target_os = "macos") {
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
        for name in ["ffmpeg", "ffprobe"] {
            let zip = download(&format!(
                "https://ffmpeg.martin-riedl.de/redirect/latest/macos/{arch}/release/{name}.zip"
            ))?;
            write_exec(&bin_dir().join(name), &extract(&zip, name)?)?;
        }
    } else {
        bail!("Install ffmpeg with your package manager");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ytdlp_gets_explicit_deno_path() {
        let tools = Tools {
            ytdlp: "yt-dlp".into(),
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            deno: r"C:\Stash Data\bin\deno.exe".into(),
        };
        let cmd = tools.ytdlp_command();
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args, ["--no-js-runtimes", "--js-runtimes", r"deno:C:\Stash Data\bin\deno.exe"]);
    }
}
