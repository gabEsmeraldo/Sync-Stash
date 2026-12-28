# Architecture

Stash is a single Rust binary (`stash`) with two halves that share nothing but a channel and a mutex:

- **`src/ui/`**: the GPUI window and the system tray, running on the main thread.
- **`src/core/`**: the sync engine, running on its own `stash-engine` thread, plus everything it talks to (Spotify, YouTube, yt-dlp/ffmpeg, SQLite, the music folder).

```mermaid
flowchart LR
    subgraph Main thread
        Tray[tray.rs<br/>tray-icon menu]
        UI[app.rs<br/>GPUI window<br/>Library · Queue · Review · Settings]
    end

    subgraph "stash-engine thread"
        Engine[engine.rs<br/>command loop]
        Workers[[N download workers<br/>std::thread::scope]]
    end

    UI -- "Command (mpsc)" --> Engine
    Tray -- TrayAction --> UI
    Engine -- "EngineState (Arc&lt;Mutex&gt;)<br/>polled every 250 ms" --> UI

    Engine --> Spotify[spotify.rs<br/>PKCE OAuth + Web API]
    Engine --> Library[library.rs<br/>scan folder · write .m3u8]
    Engine --> Workers
    Workers --> Matcher[matcher.rs<br/>YouTube Music / YouTube search + scoring]
    Workers --> Downloader[downloader.rs<br/>yt-dlp · ffmpeg · ID3 · LRCLIB]
    Engine --> Tools[tools.rs<br/>fetch yt-dlp / ffmpeg / deno]
    Engine & Workers --> DB[(db.rs<br/>SQLite stash.db)]
    Downloader --> Music[/Music folder<br/>Artist/Album/NN - Title.mp3/]
    Library --> Music
```

## Startup

`main.rs` loads `Settings` from `settings.json`, initialises the string table (`i18n.rs`), starts the engine (`core::engine::start`) and then runs the GPUI `Application`. Passing `--background` starts with the window hidden; this is the flag the launch-at-login entry (`autostart.rs`) uses.

## UI layer (`src/ui`)

- **`app.rs`** holds the `Stash` entity: the latest `EngineState` snapshot, the local copy of `Settings`, the active tab and per-row text inputs. A GPUI task ticks every 250 ms: it copies a fresh snapshot from the engine, polls the tray for clicks, updates the tray status line and fires the daily sync when the configured hour (`sync_hour`) arrives and `auto_sync` is on.
- Tabs: **Library** (sources with checkboxes and progress), **Queue** (active jobs with stage and progress), **Review** (low/medium-confidence tracks: accept, retry one or all, or paste a YouTube URL) and **Settings** (Client ID, music folder picker, format, bitrate, concurrency, daily sync, lyrics, launch at login, keep running when closed, auto-update).
- **`tray.rs`** builds the menu (status · Sync now · Open · Quit) with `tray-icon`; on macOS the icon is a template image so it follows the menu bar's light/dark appearance.
- **`text_input.rs`** is a small hand-written text field (GPUI 0.2 ships no input widget), and `theme.rs` holds the colour palette.
- Updates are checked on GPUI's background executor (`updater.rs`, using `self_update` against this repo's GitHub Releases), so network I/O never runs on the UI thread.

## Engine and threading (`src/core/engine.rs`)

The engine is deliberately synchronous: a plain thread blocking on `mpsc::Receiver<Command>`. Commands are `Login`, `Logout`, `RefreshSources`, `Sync`, `SetSelected`, `UseUrl`, `Accept`, `Retry`, `RetryAll` and `UpdateSettings`. Because commands are handled one at a time, two syncs can never overlap.

State flows back through `Arc<Mutex<EngineState>>` (running flag, phase text, current jobs, counters, sources, review list, a rolling log, last error). The UI only ever clones it; it never waits on the engine.

A **sync** runs these steps:

1. Make sure the helper tools exist (`tools.rs` downloads yt-dlp, ffmpeg and deno into `bin/` if they are not on `PATH`, and keeps yt-dlp updated).
2. Refresh sources and their track lists from Spotify.
3. `library::adopt_existing` scans the music folder and links files already present to tracks (by Spotify ID tag, ISRC, or normalised artist + title), so nothing is downloaded twice.
4. Put every still-wanted track in a shared `VecDeque` and start `concurrency` workers (clamped to 1–8) inside `std::thread::scope`. Each worker pops a track and runs `process`: match, download, tag, record the result.
5. Write one `.m3u8` per selected source into `Playlists/`, store `last_sync` and send a desktop notification with the totals.

Blocking HTTP (`reqwest::blocking`) is used throughout the engine; there is no async runtime outside GPUI's own executor.

## Spotify client (`src/core/spotify.rs`)

- **OAuth 2.0 Authorization Code with PKCE.** `login` generates a 64-byte verifier and an S256 challenge plus a random `state`, opens the browser at `accounts.spotify.com/authorize`, and listens on `127.0.0.1:8898` for the `/callback` redirect (5-minute timeout). The code is exchanged for tokens, which are saved in the data folder. No client secret exists anywhere.
- Scopes: `playlist-read-private playlist-read-collaborative user-library-read` (read-only).
- `Spotify::token` refreshes the access token when it is within 60 s of expiring. `get` retries on HTTP 429, sleeping for the `Retry-After` value (capped at 60 s). `paged` follows `next` links to read whole collections.
- Endpoints used: `/me`, `/me/playlists`, `/playlists/{id}/items` (falling back to `/playlists/{id}/tracks`), `/me/tracks`, `/me/albums`. `parse_track` maps the JSON into the `Track` model, including ISRC and the largest cover image.

## Matching and downloading

- **`matcher.rs`** searches YouTube Music first and then plain YouTube (via yt-dlp), normalises titles (strips "official video", brackets, feat. credits), and scores each candidate on title similarity (Jaro-Winkler via `strsim`), artist overlap and duration difference, penalising words like *live*, *cover* or *remix* when the Spotify title lacks them. `HIGH_CONFIDENCE = 0.80` downloads as `done`; `MEDIUM_CONFIDENCE = 0.60` downloads as `verify`; anything lower becomes `review`.
- **`downloader.rs`** runs yt-dlp (with retries and backoff), converts with ffmpeg to the chosen format and bitrate, and tags the file: ID3 via the `id3` crate for MP3, ffmpeg metadata for M4A/Opus. Cover art comes from Spotify; synced/plain lyrics optionally from LRCLIB.

## Local storage

**Music folder** (chosen by the user, default `~/Music/Stash`):

```
Stash/
├── Artist/
│   └── Album/
│       └── 01 - Title.mp3
└── Playlists/
    └── My Playlist.m3u8    # #EXTM3U with relative paths, no copies
```

File and folder names are sanitised so they are valid on both macOS and Windows (`model::sanitize`). Stash never deletes music files.

**App data folder** (`dirs::data_dir()/Stash`):

| File | Contents |
| --- | --- |
| `settings.json` | `Settings` serialised with serde (Client ID, music folder, format, bitrate, concurrency, sync hour, toggles, language) |
| `stash.db` | SQLite in WAL mode (bundled `rusqlite`) |
| `spotify_tokens.json` | access/refresh token and expiry |
| `bin/` | yt-dlp, ffmpeg, deno |

`stash.db` schema:

| Table | Purpose |
| --- | --- |
| `tracks` | One row per Spotify track: metadata, `status` (`pending`, `done`, `verify`, `review`, `failed`), match `confidence`, `source_url`, local `path`, last `error` |
| `sources` | Playlists, Liked Songs, Liked Albums and albums, with `selected` flag and track total |
| `source_tracks` | Ordered membership (`source_id`, `spotify_id`, `position`), used to build playlists |
| `meta` | Key/value pairs such as `last_sync` and the logged-in `user` |

## Platform glue

- `instance.rs`: one running copy per user on Windows; a second launch shows the first one's window and exits.
- `native_window.rs`: hides the window on Windows instead of closing it, because GPUI quits there when the last window closes.
- `autostart.rs`: a LaunchAgent on macOS, a `HKCU\...\Run` registry value on Windows.
- `build.rs` + `packaging/`: Windows resources via `winresource`, macOS `Info.plist` (LSUIElement menu-bar app), Inno Setup script for the Windows installer.
- `.github/workflows/ci.yml` runs `cargo test` and a release build on macOS and Windows; `release.yml` builds the `.dmg` and installer when a `v*` tag is pushed.
