use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const APP_NAME: &str = "Stash";
pub const REDIRECT_PORT: u16 = 8898;
pub const REDIRECT_URI: &str = "http://127.0.0.1:8898/callback";

/// Where Stash keeps its own state (settings, database, helper binaries).
pub fn data_dir() -> PathBuf {
    let dir = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_NAME);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn bin_dir() -> PathBuf {
    let dir = data_dir().join("bin");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioFormat {
    Mp3,
    M4a,
    Opus,
}

impl AudioFormat {
    pub const ALL: [AudioFormat; 3] = [AudioFormat::Mp3, AudioFormat::M4a, AudioFormat::Opus];

    pub fn ext(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::M4a => "m4a",
            AudioFormat::Opus => "opus",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "MP3",
            AudioFormat::M4a => "M4A (AAC)",
            AudioFormat::Opus => "Opus",
        }
    }
}

pub const BITRATES: [u32; 4] = [128, 192, 256, 320];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub music_dir: Option<PathBuf>,
    pub format: AudioFormat,
    /// kbps, used for MP3 (and as a target for M4A/Opus re-encodes).
    pub bitrate: u32,
    pub concurrency: usize,
    /// Hour of day (0-23) for the automatic daily sync.
    pub sync_hour: u32,
    pub auto_sync: bool,
    pub client_id: String,
    pub launch_at_login: bool,
    /// Closing the window leaves Stash running in the tray.
    pub close_to_tray: bool,
    pub fetch_lyrics: bool,
    pub auto_update: bool,
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            music_dir: dirs::audio_dir().map(|d| d.join("Stash")),
            format: AudioFormat::Mp3,
            bitrate: 320,
            concurrency: 3,
            sync_hour: 3,
            auto_sync: true,
            client_id: String::new(),
            launch_at_login: true,
            close_to_tray: true,
            fetch_lyrics: false,
            auto_update: true,
            language: "en".into(),
        }
    }
}

impl Settings {
    fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        std::fs::write(Self::path(), bytes).context("writing settings")
    }
}
