//! Spotify Web API: PKCE login and the few read endpoints Stash needs.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::config::{REDIRECT_PORT, REDIRECT_URI, data_dir};
use super::model::{Track, TrackStatus};

const SCOPES: &str = "playlist-read-private playlist-read-collaborative user-library-read";
const API: &str = "https://api.spotify.com/v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds.
    pub expires_at: u64,
}

fn tokens_path() -> PathBuf {
    data_dir().join("spotify_tokens.json")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

pub fn load_tokens() -> Option<Tokens> {
    let b = std::fs::read(tokens_path()).ok()?;
    serde_json::from_slice(&b).ok()
}

pub fn clear_tokens() {
    let _ = std::fs::remove_file(tokens_path());
}

fn save_tokens(t: &Tokens) -> Result<()> {
    std::fs::write(tokens_path(), serde_json::to_vec(t)?)?;
    Ok(())
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}

/// Run the full browser-based PKCE login. Blocks until the browser redirects
/// back or five minutes pass.
pub fn login(client_id: &str) -> Result<Tokens> {
    if client_id.trim().is_empty() {
        bail!("Set your Spotify Client ID in Settings first");
    }
    let mut raw = [0u8; 64];
    getrandom::fill(&mut raw).map_err(|e| anyhow!("rng: {e}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(raw);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut state_raw = [0u8; 16];
    getrandom::fill(&mut state_raw).map_err(|e| anyhow!("rng: {e}"))?;
    let state = URL_SAFE_NO_PAD.encode(state_raw);

    let mut url = url::Url::parse("https://accounts.spotify.com/authorize")?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id.trim())
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge)
        .append_pair("state", &state)
        .append_pair("scope", SCOPES);

    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT))
        .with_context(|| format!("port {REDIRECT_PORT} is busy"))?;
    open::that(url.as_str()).context("opening browser")?;

    listener.set_nonblocking(true)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    let code = loop {
        if std::time::Instant::now() > deadline {
            bail!("Login timed out");
        }
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let path = line.split_whitespace().nth(1).unwrap_or("/");
        let parsed = url::Url::parse(&format!("http://127.0.0.1{path}"))?;
        if parsed.path() != "/callback" {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            continue;
        }
        let q: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        let (status, body, result) = match (q.get("code"), q.get("state"), q.get("error")) {
            (Some(c), Some(s), _) if *s == state => ("200 OK", "Stash is connected. You can close this tab.", Ok(c.clone())),
            (_, _, Some(e)) => ("400 Bad Request", "Login was cancelled.", Err(anyhow!("Spotify: {e}"))),
            _ => ("400 Bad Request", "Unexpected response.", Err(anyhow!("state mismatch"))),
        };
        let html = format!(
            "<html><body style=\"font-family:system-ui;padding:40px\"><h3>{body}</h3></body></html>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        break result?;
    };

    let resp: TokenResponse = http()
        .post("https://accounts.spotify.com/api/token")
        .form(&[
            ("client_id", client_id.trim()),
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT_URI),
            ("code_verifier", verifier.as_str()),
        ])
        .send()?
        .error_for_status()?
        .json()?;
    let tokens = Tokens {
        access_token: resp.access_token,
        refresh_token: resp.refresh_token.context("no refresh token")?,
        expires_at: now() + resp.expires_in,
    };
    save_tokens(&tokens)?;
    Ok(tokens)
}

fn http() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("Stash/0.1")
        .build()
        .expect("http client")
}

pub struct Spotify {
    client_id: String,
    tokens: Tokens,
    http: reqwest::blocking::Client,
}

pub struct PlaylistInfo {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub total: usize,
}

#[allow(dead_code)]
pub struct AlbumInfo {
    pub id: String,
    pub name: String,
    pub artist: String,
    pub tracks: Vec<Track>,
}

impl Spotify {
    pub fn new(client_id: &str) -> Result<Self> {
        let tokens = load_tokens().context("not logged in")?;
        Ok(Self {
            client_id: client_id.trim().to_string(),
            tokens,
            http: http(),
        })
    }

    fn token(&mut self) -> Result<String> {
        if now() + 60 >= self.tokens.expires_at {
            let resp: TokenResponse = self
                .http
                .post("https://accounts.spotify.com/api/token")
                .form(&[
                    ("client_id", self.client_id.as_str()),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", self.tokens.refresh_token.as_str()),
                ])
                .send()?
                .error_for_status()
                .context("refreshing Spotify token (try logging in again)")?
                .json()?;
            self.tokens.access_token = resp.access_token;
            if let Some(r) = resp.refresh_token {
                self.tokens.refresh_token = r;
            }
            self.tokens.expires_at = now() + resp.expires_in;
            save_tokens(&self.tokens)?;
        }
        Ok(self.tokens.access_token.clone())
    }

    fn get(&mut self, url: &str) -> Result<Value> {
        let url = if url.starts_with("http") { url.to_string() } else { format!("{API}{url}") };
        for _ in 0..5 {
            let token = self.token()?;
            let resp = self.http.get(&url).bearer_auth(token).send()?;
            if resp.status().as_u16() == 429 {
                let wait = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(5u64);
                std::thread::sleep(Duration::from_secs(wait.min(60)));
                continue;
            }
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().unwrap_or_default();
                bail!("Spotify {status} for {url}: {body}");
            }
            return Ok(resp.json()?);
        }
        bail!("Spotify rate limit persisted")
    }

    /// Follow `next` links and collect every `items[]` entry.
    fn paged(&mut self, first: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = Some(first.to_string());
        while let Some(url) = next {
            let page = self.get(&url)?;
            if let Some(items) = page["items"].as_array() {
                out.extend(items.iter().cloned());
            }
            next = page["next"].as_str().map(str::to_string);
        }
        Ok(out)
    }

    pub fn me(&mut self) -> Result<String> {
        let v = self.get("/me")?;
        Ok(v["display_name"].as_str().or(v["id"].as_str()).unwrap_or("").to_string())
    }

    pub fn playlists(&mut self) -> Result<Vec<PlaylistInfo>> {
        let items = self.paged("/me/playlists?limit=50")?;
        Ok(items
            .iter()
            .filter_map(|p| {
                Some(PlaylistInfo {
                    id: p["id"].as_str()?.to_string(),
                    name: p["name"].as_str().unwrap_or("Untitled").to_string(),
                    owner: p["owner"]["display_name"].as_str().unwrap_or("").to_string(),
                    total: p["items"]["total"]
                        .as_u64()
                        .or(p["tracks"]["total"].as_u64())
                        .unwrap_or(0) as usize,
                })
            })
            .collect())
    }

    pub fn playlist_tracks(&mut self, id: &str) -> Result<Vec<Track>> {
        // Newer API exposes `/items`; older apps still get `/tracks`.
        let items = match self.paged(&format!("/playlists/{id}/items?limit=100")) {
            Ok(v) => v,
            Err(_) => self.paged(&format!("/playlists/{id}/tracks?limit=100"))?,
        };
        Ok(items
            .iter()
            .filter_map(|it| {
                let t = if it["item"].is_object() { &it["item"] } else { &it["track"] };
                parse_track(t, None)
            })
            .collect())
    }

    pub fn liked_tracks(&mut self) -> Result<Vec<Track>> {
        let items = self.paged("/me/tracks?limit=50")?;
        Ok(items.iter().filter_map(|it| parse_track(&it["track"], None)).collect())
    }

    pub fn liked_albums(&mut self) -> Result<Vec<AlbumInfo>> {
        let items = self.paged("/me/albums?limit=50")?;
        let mut out = Vec::new();
        for it in items {
            let album = &it["album"];
            let Some(id) = album["id"].as_str() else { continue };
            let mut tracks: Vec<Track> = album["tracks"]["items"]
                .as_array()
                .map(|a| a.iter().filter_map(|t| parse_track(t, Some(album))).collect())
                .unwrap_or_default();
            if let Some(next) = album["tracks"]["next"].as_str() {
                for t in self.paged(next)? {
                    if let Some(t) = parse_track(&t, Some(album)) {
                        tracks.push(t);
                    }
                }
            }
            out.push(AlbumInfo {
                id: id.to_string(),
                name: album["name"].as_str().unwrap_or("").to_string(),
                artist: album["artists"][0]["name"].as_str().unwrap_or("").to_string(),
                tracks,
            });
        }
        Ok(out)
    }
}

/// Parse a track object. Album tracks don't embed their album, so it can be passed in.
fn parse_track(t: &Value, album_override: Option<&Value>) -> Option<Track> {
    if t["type"].as_str() == Some("episode") || t["is_local"].as_bool() == Some(true) {
        return None;
    }
    let id = t["id"].as_str()?.to_string();
    let album = album_override.unwrap_or(&t["album"]);
    let artists: Vec<String> = t["artists"]
        .as_array()?
        .iter()
        .filter_map(|a| a["name"].as_str().map(str::to_string))
        .collect();
    let album_artist = album["artists"][0]["name"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| artists.first().cloned().unwrap_or_default());
    let cover = album["images"]
        .as_array()
        .and_then(|imgs| {
            imgs.iter()
                .max_by_key(|i| i["width"].as_u64().unwrap_or(0))
                .and_then(|i| i["url"].as_str())
        })
        .map(str::to_string);
    Some(Track {
        spotify_id: id,
        title: t["name"].as_str()?.to_string(),
        artists,
        album: album["name"].as_str().unwrap_or("").to_string(),
        album_artist,
        track_no: t["track_number"].as_u64().unwrap_or(0) as u32,
        disc_no: t["disc_number"].as_u64().unwrap_or(1) as u32,
        year: album["release_date"]
            .as_str()
            .map(|d| d.chars().take(4).collect())
            .unwrap_or_default(),
        duration_ms: t["duration_ms"].as_u64().unwrap_or(0),
        isrc: t["external_ids"]["isrc"].as_str().map(str::to_string),
        cover_url: cover,
        status: TrackStatus::Pending,
        confidence: None,
        source_url: None,
        path: None,
        error: None,
    })
}
