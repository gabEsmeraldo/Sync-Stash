<p align="center">
  <img src="assets/icon-256.png" width="128" height="128" alt="Stash icon">
</p>

<h1 align="center">Stash</h1>

<p align="center">Keep a local copy of the music you love on Spotify.</p>

<p align="center">
  <a href="../../releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/gabEsmeraldo/Sync-Stash?style=flat-square&color=6d5dfc"></a>
  <a href="../../actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/gabEsmeraldo/Sync-Stash/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <img alt="Platforms" src="https://img.shields.io/badge/macOS%20%7C%20Windows-3b2fb8?style=flat-square">
  <img alt="License" src="https://img.shields.io/badge/license-MIT-ffd166?style=flat-square">
</p>

Stash is a small desktop app (macOS and Windows) that lives in the menu bar / system tray. Pick the Spotify playlists you care about, plus your Liked Songs and Liked Albums, and Stash downloads whatever is missing into a plain folder of tagged MP3s, ready for an iPod, a phone, or any player. Run it by hand or let it check once a day.

> **Personal use only.** Stash finds each track on YouTube Music / YouTube and downloads the audio with [yt-dlp](https://github.com/yt-dlp/yt-dlp). Respect the terms of the services you use and the rights of artists in your country.

<p align="center">
  <img src="docs/screenshots/tray.png" alt="Stash tray icon in the macOS menu bar" width="420">
</p>

## Features

- **Menu bar / tray app** written in Rust with [GPUI](https://www.gpui.rs/) (the UI framework behind Zed) and `tray-icon`; template icon that follows light/dark mode on macOS.
- **Spotify login with PKCE**: no client secret, no backend server. Tokens are stored locally and refreshed automatically.
- **Pick what to keep**: any of your playlists, plus Liked Songs and Liked Albums.
- **Smart matching**: YouTube Music first, then YouTube, scored on title, artist and duration with confidence thresholds (≥ 0.80 auto, ≥ 0.60 flagged for review).
- **Fully tagged files**: title, artists, album, track/disc, year, ISRC, cover art and optional lyrics.
- **Never downloads twice**: existing files are adopted by Spotify ID, ISRC or artist + title.
- **Daily automatic sync**, launch at login, desktop notifications and self-updates from GitHub Releases.
- **Parallel downloads** (configurable concurrency) on a dedicated engine thread, so the UI never blocks.
- MP3, M4A (AAC) or Opus output at 128–320 kbps.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the pieces fit together.

## How it works

1. Reads your playlists, Liked Songs and Liked Albums from the Spotify Web API.
2. For every track not yet in your folder, searches **YouTube Music** first, then **regular YouTube**, and scores each result on title, artist and duration.
3. High-confidence matches are downloaded with yt-dlp, converted with ffmpeg and tagged from Spotify (title, artists, album, track/disc, year, ISRC, cover art; optional lyrics from LRCLIB).
4. Medium-confidence matches are downloaded but flagged in **Review** so you can double-check. Tracks with no usable match wait in **Review**, where you can paste a YouTube link or press **Retry all** to search again for everything that failed or had no match.
5. Each selected playlist is written as an `.m3u8` file in `Playlists/`, pointing at the songs instead of copying them.

Files are laid out as `Artist/Album/NN - Title.mp3`. Songs already in the folder are detected (by Spotify ID, ISRC or artist + title) and never downloaded twice. Nothing is ever deleted automatically.

Note that YouTube audio tops out around 160 kbps Opus / 128–256 kbps AAC, so choosing 320 kbps MP3 gives a bigger file, not better sound.

## Setup

1. Download the latest release for your OS from [Releases](../../releases).
   - **macOS:** open the `.dmg` and drag Stash to Applications. The build is not notarized, so the first time right-click the app → **Open**.
   - **Windows:** run the `-setup.exe` (installs per user, no admin needed). SmartScreen may warn about an unsigned app: **More info → Run anyway**.
2. Create a Spotify app at <https://developer.spotify.com/dashboard>:
   - Redirect URI: `http://127.0.0.1:8898/callback`
   - APIs: Web API
   - Copy the **Client ID** (no secret needed; Stash uses PKCE).
3. Paste the Client ID into Stash, log in, choose a music folder in Settings, tick the playlists you want, and press **Sync now**.

Stash downloads its own copies of `yt-dlp`, `ffmpeg` and `deno` the first time it needs them (or uses the ones on your PATH) and keeps yt-dlp up to date.

## Building from source

Requires Rust (stable, edition 2024) and, on macOS, the Xcode command line tools (`xcode-select --install`). The first build compiles GPUI and takes several minutes.

```bash
git clone https://github.com/gabEsmeraldo/Sync-Stash.git
cd Sync-Stash
cargo run              # debug build, opens the window
cargo run -- --background   # start hidden in the tray (what launch-at-login uses)
cargo build --release  # optimized binary in target/release/stash
```

There are no environment variables to set. The only configuration Stash needs is your Spotify **Client ID**, which you paste into the app (see Setup). It is saved with the rest of the settings in:

| OS | Data folder |
| --- | --- |
| macOS | `~/Library/Application Support/Stash/` |
| Windows | `%APPDATA%\Stash\` |

That folder holds `settings.json`, `spotify_tokens.json`, the SQLite database `stash.db` and a `bin/` folder with the downloaded `yt-dlp`, `ffmpeg` and `deno`. Delete it to reset Stash completely. Logging goes to stderr; it is filtered to `stash=info`.

`cargo test` runs the unit tests; `cargo test -- --ignored end_to_end` does a real search and download.

Releases are built by GitHub Actions when a `v*` tag is pushed.

## License

MIT
