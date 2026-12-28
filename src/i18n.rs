//! Minimal string table. Only English ships today; add a locale by adding a
//! `match` arm in `lookup` and a language option in Settings.

use std::sync::OnceLock;

static LANG: OnceLock<String> = OnceLock::new();

pub fn init(lang: &str) {
    let _ = LANG.set(lang.to_string());
}

/// Translate a key. Unknown keys fall back to English, then to the key itself.
pub fn t(key: &'static str) -> &'static str {
    let lang = LANG.get().map(String::as_str).unwrap_or("en");
    lookup(lang, key).or_else(|| lookup("en", key)).unwrap_or(key)
}

fn lookup(lang: &str, key: &str) -> Option<&'static str> {
    match lang {
        "en" => en(key),
        _ => None,
    }
}

fn en(key: &str) -> Option<&'static str> {
    Some(match key {
        "tab.library" => "Library",
        "tab.queue" => "Queue",
        "tab.review" => "Review",
        "tab.settings" => "Settings",
        "sync.now" => "Sync now",
        "sync.idle" => "Idle",
        "sync.running" => "Syncing…",
        "sync.last" => "Last sync",
        "sync.never" => "never",
        "tray.open" => "Open Stash",
        "tray.quit" => "Quit",
        "login.title" => "Connect Spotify",
        "login.button" => "Log in with Spotify",
        "login.help" => "Create an app at developer.spotify.com/dashboard, add the redirect URI below, then paste its Client ID here.",
        "login.connected" => "Connected as",
        "login.logout" => "Log out",
        "library.empty" => "No playlists yet. Connect Spotify and press Sync now.",
        "library.refresh" => "Refresh list",
        "queue.empty" => "Nothing downloading.",
        "review.empty" => "Nothing to review.",
        "review.paste" => "Paste a YouTube link…",
        "review.use" => "Use link",
        "review.retry" => "Retry search",
        "review.retry_all" => "Retry all",
        "review.accept" => "Looks right",
        "settings.folder" => "Music folder",
        "settings.choose" => "Choose…",
        "settings.format" => "Format",
        "settings.bitrate" => "Bitrate",
        "settings.parallel" => "Parallel downloads",
        "settings.daily" => "Daily sync",
        "settings.hour" => "Sync hour",
        "settings.login" => "Launch at login",
        "settings.close_to_tray" => "Keep running when window is closed",
        "settings.lyrics" => "Fetch lyrics (LRCLIB)",
        "settings.autoupdate" => "Check for updates",
        "settings.client_id" => "Spotify Client ID",
        "settings.save" => "Save",
        "update.available" => "Update available",
        "update.install" => "Update & restart",
        _ => return None,
    })
}
