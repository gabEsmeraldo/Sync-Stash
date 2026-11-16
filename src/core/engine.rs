//! The sync engine runs on its own thread. The UI sends `Command`s and reads
//! a shared `EngineState` snapshot on a timer.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use chrono::{DateTime, Local};

use super::config::{Settings, data_dir};
use super::db::Db;
use super::matcher::{self, HIGH_CONFIDENCE, MEDIUM_CONFIDENCE};
use super::model::{Source, SourceKind, Track, TrackStatus};
use super::spotify::{self, Spotify};
use super::tools::Tools;
use super::{downloader, library};

pub enum Command {
    Login,
    Logout,
    RefreshSources,
    Sync,
    SetSelected(String, bool),
    /// Download a review item from a user-supplied URL.
    UseUrl(String, String),
    /// Accept a medium-confidence download as correct.
    Accept(String),
    Retry(String),
    UpdateSettings(Settings),
}

#[derive(Clone)]
pub struct Job {
    pub id: String,
    pub label: String,
    pub progress: f32,
    pub stage: &'static str,
}

#[derive(Default, Clone)]
pub struct EngineState {
    pub running: bool,
    pub phase: String,
    pub user: Option<String>,
    pub error: Option<String>,
    pub last_sync: Option<DateTime<Local>>,
    pub jobs: Vec<Job>,
    pub queued: usize,
    pub finished: usize,
    pub sources: Vec<Source>,
    pub review: Vec<Track>,
    pub log: VecDeque<String>,
}

#[derive(Clone)]
pub struct Handle {
    pub tx: Sender<Command>,
    pub state: Arc<Mutex<EngineState>>,
}

impl Handle {
    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }
    pub fn snapshot(&self) -> EngineState {
        self.state.lock().unwrap().clone()
    }
}

pub fn start(settings: Settings) -> Result<Handle> {
    let db = Arc::new(Db::open(&data_dir().join("stash.db"))?);
    let (tx, rx) = channel();
    let state = Arc::new(Mutex::new(EngineState::default()));
    {
        let mut s = state.lock().unwrap();
        s.last_sync = db
            .get_meta("last_sync")
            .and_then(|v| DateTime::parse_from_rfc3339(&v).ok())
            .map(|d| d.with_timezone(&Local));
        s.user = db.get_meta("user");
    }
    let engine = Engine { db, state: state.clone(), settings, tools: None };
    engine.refresh_views();
    std::thread::Builder::new()
        .name("stash-engine".into())
        .spawn(move || engine.run(rx))?;
    Ok(Handle { tx, state })
}

struct Engine {
    db: Arc<Db>,
    state: Arc<Mutex<EngineState>>,
    settings: Settings,
    tools: Option<Tools>,
}

impl Engine {
    fn run(mut self, rx: Receiver<Command>) {
        while let Ok(cmd) = rx.recv() {
            let result = match cmd {
                Command::Login => self.login(),
                Command::Logout => {
                    spotify::clear_tokens();
                    let _ = self.db.set_meta("user", "");
                    self.state.lock().unwrap().user = None;
                    Ok(())
                }
                Command::RefreshSources => self.busy("Refreshing playlists", |e| e.refresh_sources(false)),
                Command::Sync => self.busy("Syncing", |e| e.sync()),
                Command::SetSelected(id, on) => {
                    let r = self.db.set_selected(&id, on).map_err(Into::into);
                    self.refresh_views();
                    r
                }
                Command::UseUrl(id, url) => self.busy("Downloading", |e| e.single(&id, Some(url))),
                Command::Retry(id) => self.busy("Searching", |e| e.single(&id, None)),
                Command::Accept(id) => {
                    let r = self.db.set_status(&id, TrackStatus::Done, Some(1.0), None, None, None);
                    self.refresh_views();
                    r
                }
                Command::UpdateSettings(s) => {
                    self.settings = s;
                    Ok(())
                }
            };
            if let Err(e) = result {
                let msg = format!("{e:#}");
                self.log(format!("Error: {msg}"));
                self.state.lock().unwrap().error = Some(msg);
            }
        }
    }

    fn busy(&mut self, phase: &str, f: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        {
            let mut s = self.state.lock().unwrap();
            s.running = true;
            s.phase = phase.to_string();
            s.error = None;
        }
        let r = f(self);
        {
            let mut s = self.state.lock().unwrap();
            s.running = false;
            s.phase.clear();
            s.jobs.clear();
        }
        self.refresh_views();
        r
    }

    fn log(&self, line: String) {
        tracing::info!("{line}");
        let mut s = self.state.lock().unwrap();
        s.log.push_back(format!("{} {line}", Local::now().format("%H:%M")));
        while s.log.len() > 200 {
            s.log.pop_front();
        }
    }

    fn set_phase(&self, p: impl Into<String>) {
        self.state.lock().unwrap().phase = p.into();
    }

    fn refresh_views(&self) {
        let sources = self.db.sources().unwrap_or_default();
        let review = self
            .db
            .tracks_with_status(&[TrackStatus::Review, TrackStatus::Verify, TrackStatus::Failed])
            .unwrap_or_default();
        let mut s = self.state.lock().unwrap();
        s.sources = sources;
        s.review = review;
    }

    fn login(&mut self) -> Result<()> {
        self.set_phase("Waiting for Spotify login in your browser…");
        spotify::login(&self.settings.client_id)?;
        let name = Spotify::new(&self.settings.client_id)?.me()?;
        self.db.set_meta("user", &name)?;
        self.state.lock().unwrap().user = Some(name);
        self.set_phase("");
        self.busy("Loading playlists", |e| e.refresh_sources(false))
    }

    fn tools(&mut self) -> Result<Tools> {
        if self.tools.is_none() {
            let state = self.state.clone();
            let tools = Tools::ensure(&|m| state.lock().unwrap().phase = m)?;
            let today = Local::now().format("%Y-%m-%d").to_string();
            if self.db.get_meta("ytdlp_updated").as_deref() != Some(&today) {
                tools.update_ytdlp();
                let _ = self.db.set_meta("ytdlp_updated", &today);
            }
            self.tools = Some(tools);
        }
        Ok(self.tools.clone().unwrap())
    }

    /// Refresh the list of sources. With `with_tracks`, also pull the track
    /// lists of every selected source.
    fn refresh_sources(&mut self, with_tracks: bool) -> Result<()> {
        let mut sp = Spotify::new(&self.settings.client_id).context("Log in to Spotify first")?;
        let existing: Vec<Source> = self.db.sources()?;
        let is_new = |id: &str| !existing.iter().any(|s| s.id == id);

        for (id, kind, name) in [
            ("liked_tracks", SourceKind::LikedTracks, "Liked Songs"),
            ("liked_albums", SourceKind::LikedAlbums, "Liked Albums"),
        ] {
            if is_new(id) {
                self.db.upsert_source(&Source {
                    id: id.into(),
                    kind,
                    name: name.into(),
                    owner: String::new(),
                    selected: true,
                    total: 0,
                    downloaded: 0,
                })?;
            }
        }

        self.set_phase("Fetching playlists");
        let playlists = sp.playlists()?;
        let ids: Vec<String> = playlists.iter().map(|p| p.id.clone()).collect();
        for p in &playlists {
            self.db.upsert_source(&Source {
                id: p.id.clone(),
                kind: SourceKind::Playlist,
                name: p.name.clone(),
                owner: p.owner.clone(),
                selected: false,
                total: p.total,
                downloaded: 0,
            })?;
        }
        self.db.remove_sources_not_in(SourceKind::Playlist, &ids)?;
        self.refresh_views();
        if !with_tracks {
            return Ok(());
        }

        for s in self.db.sources()?.into_iter().filter(|s| s.selected) {
            self.set_phase(format!("Reading “{}”", s.name));
            let tracks = match s.kind {
                SourceKind::LikedTracks => sp.liked_tracks()?,
                SourceKind::LikedAlbums => sp.liked_albums()?.into_iter().flat_map(|a| a.tracks).collect(),
                SourceKind::Playlist | SourceKind::Album => match sp.playlist_tracks(&s.id) {
                    Ok(t) => t,
                    Err(e) => {
                        self.log(format!("Skipping “{}”: {e:#}", s.name));
                        continue;
                    }
                },
            };
            for t in &tracks {
                self.db.upsert_track(t)?;
            }
            let ids: Vec<String> = tracks.into_iter().map(|t| t.spotify_id).collect();
            self.db.set_source_tracks(&s.id, &ids)?;
        }
        Ok(())
    }

    fn sync(&mut self) -> Result<()> {
        let music_dir = self.settings.music_dir.clone().context("Choose a music folder in Settings")?;
        std::fs::create_dir_all(&music_dir)?;
        let tools = self.tools()?;
        self.refresh_sources(true)?;

        self.set_phase("Scanning music folder");
        let adopted = library::adopt_existing(&self.db, &music_dir)?;
        if adopted > 0 {
            self.log(format!("Found {adopted} songs already in the folder"));
        }
        self.refresh_views();

        let wanted = self.db.wanted_tracks()?;
        {
            let mut s = self.state.lock().unwrap();
            s.queued = wanted.len();
            s.finished = 0;
            s.phase = format!("Downloading {} songs", wanted.len());
        }
        let queue = Mutex::new(VecDeque::from(wanted));
        let counts = Mutex::new((0usize, 0usize, 0usize)); // done, review, failed
        let workers = self.settings.concurrency.clamp(1, 8);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let Some(track) = queue.lock().unwrap().pop_front() else { break };
                        let outcome = self.process(&track, None, &tools);
                        let mut c = counts.lock().unwrap();
                        match outcome {
                            TrackStatus::Done | TrackStatus::Verify => c.0 += 1,
                            TrackStatus::Review => c.1 += 1,
                            _ => c.2 += 1,
                        }
                        self.state.lock().unwrap().finished += 1;
                    }
                });
            }
        });

        library::write_playlists(&self.db, &music_dir)?;
        let now = Local::now();
        self.db.set_meta("last_sync", &now.to_rfc3339())?;
        let (done, review, failed) = *counts.lock().unwrap();
        {
            let mut s = self.state.lock().unwrap();
            s.last_sync = Some(now);
            s.queued = 0;
        }
        self.log(format!("Sync finished: {done} new, {review} to review, {failed} failed"));
        if done + review + failed > 0 {
            notify(&format!(
                "{done} new song{}{}{}",
                if done == 1 { "" } else { "s" },
                if review > 0 { format!(", {review} to review") } else { String::new() },
                if failed > 0 { format!(", {failed} failed") } else { String::new() },
            ));
        }
        Ok(())
    }

    fn single(&mut self, id: &str, url: Option<String>) -> Result<()> {
        let tools = self.tools()?;
        let track = self.db.track(id)?.context("unknown track")?;
        self.process(&track, url, &tools);
        if let Some(dir) = &self.settings.music_dir {
            library::write_playlists(&self.db, dir)?;
        }
        Ok(())
    }

    /// Match (unless a URL is forced) and download one track. Never fails:
    /// errors are recorded on the track.
    fn process(&self, track: &Track, forced_url: Option<String>, tools: &Tools) -> TrackStatus {
        let label = track.display();
        let id = track.spotify_id.clone();
        self.state.lock().unwrap().jobs.push(Job {
            id: id.clone(),
            label: label.clone(),
            progress: 0.0,
            stage: "searching",
        });
        let set_job = |stage: &'static str, p: f32| {
            let mut s = self.state.lock().unwrap();
            if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) {
                j.stage = stage;
                j.progress = p;
            }
        };

        let result: Result<TrackStatus> = (|| {
            let (url, confidence) = match forced_url {
                Some(u) => (u, 1.0),
                None => match matcher::best_match(track, tools)? {
                    Some(c) if c.score >= MEDIUM_CONFIDENCE => (c.url, c.score),
                    Some(c) => {
                        self.db.set_status(&id, TrackStatus::Review, Some(c.score), Some(&c.url), None, Some("Low-confidence match"))?;
                        return Ok(TrackStatus::Review);
                    }
                    None => {
                        self.db.set_status(&id, TrackStatus::Review, None, None, None, Some("Not found on YouTube"))?;
                        return Ok(TrackStatus::Review);
                    }
                },
            };
            set_job("downloading", 0.0);
            let path = downloader::download(track, &url, &self.settings, tools, &|p| set_job("downloading", p))?;
            let status = if confidence >= HIGH_CONFIDENCE { TrackStatus::Done } else { TrackStatus::Verify };
            self.db.set_status(&id, status, Some(confidence), Some(&url), Some(&path), None)?;
            Ok(status)
        })();

        let status = match result {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("{e:#}");
                self.log(format!("{label}: {msg}"));
                let _ = self.db.set_status(&id, TrackStatus::Failed, None, None, None, Some(&msg));
                TrackStatus::Failed
            }
        };
        self.state.lock().unwrap().jobs.retain(|j| j.id != id);
        status
    }
}

pub fn notify(body: &str) {
    let _ = notify_rust::Notification::new()
        .summary("Stash")
        .body(body)
        .show();
}
