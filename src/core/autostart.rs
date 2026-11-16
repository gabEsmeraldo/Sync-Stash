//! Launch-at-login: a LaunchAgent on macOS, the HKCU Run key on Windows.

use anyhow::Result;

#[cfg(target_os = "macos")]
pub fn set(enabled: bool) -> Result<()> {
    let plist = dirs::home_dir()
        .unwrap_or_default()
        .join("Library/LaunchAgents/io.github.syncstash.plist");
    if !enabled {
        let _ = std::fs::remove_file(&plist);
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    if let Some(parent) = plist.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(
        &plist,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>io.github.syncstash</string>
  <key>ProgramArguments</key><array><string>{}</string><string>--background</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#,
            exe.display()
        ),
    )?;
    Ok(())
}

#[cfg(windows)]
pub fn set(enabled: bool) -> Result<()> {
    use super::tools::command;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let reg = std::path::Path::new("reg");
    if enabled {
        let exe = std::env::current_exe()?;
        command(reg)
            .args(["add", key, "/v", "Stash", "/t", "REG_SZ", "/f", "/d"])
            .arg(format!("\"{}\" --background", exe.display()))
            .output()?;
    } else {
        command(reg).args(["delete", key, "/v", "Stash", "/f"]).output()?;
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn set(_enabled: bool) -> Result<()> {
    Ok(())
}
