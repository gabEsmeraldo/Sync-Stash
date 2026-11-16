//! Adopting an existing music folder and writing playlist files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::db::Db;
use super::model::{SourceKind, TrackStatus, sanitize};

const AUDIO_EXTS: [&str; 6] = ["mp3", "m4a", "opus", "ogg", "flac", "aac"];

#[derive(Default)]
struct Index {
    by_spotify: HashMap<String, PathBuf>,
    by_isrc: HashMap<String, PathBuf>,
    by_name: HashMap<String, PathBuf>,
}

fn key(artist: &str, title: &str) -> String {
    let norm = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    format!("{}|{}", norm(artist), norm(title))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| AUDIO_EXTS.contains(&x.to_lowercase().as_str()))
        {
            out.push(p);
        }
    }
}

fn build_index(dir: &Path) -> Index {
    use id3::TagLike;
    let mut files = Vec::new();
    walk(dir, &mut files);
    let mut idx = Index::default();
    for f in files {
        let is_mp3 = f.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("mp3"));
        if is_mp3 {
            if let Ok(tag) = id3::Tag::read_from_path(&f) {
                for x in tag.extended_texts() {
                    if x.description == "SPOTIFY_ID" {
                        idx.by_spotify.insert(x.value.clone(), f.clone());
                    }
                }
                if let Some(isrc) = tag.get("TSRC").and_then(|fr| fr.content().text()) {
                    idx.by_isrc.insert(isrc.to_uppercase(), f.clone());
                }
                if let (Some(a), Some(t)) = (tag.artist(), tag.title()) {
                    let first = a.split([';', ',', '/']).next().unwrap_or(a).trim();
                    idx.by_name.insert(key(first, t), f.clone());
                    continue;
                }
            }
        }
        // Fallback: ".../Artist/Album/NN - Title.ext" or "Artist - Title.ext".
        let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if let Some((a, t)) = stem.split_once(" - ") {
            if a.chars().all(|c| c.is_ascii_digit()) {
                if let Some(artist) = f.parent().and_then(|p| p.parent()).and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
                    idx.by_name.insert(key(artist, t), f.clone());
                }
            } else {
                idx.by_name.insert(key(a, t), f.clone());
            }
        }
    }
    idx
}

/// Mark every not-yet-downloaded track that already exists on disk as done.
/// Returns how many were adopted.
pub fn adopt_existing(db: &Db, dir: &Path) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }
    let idx = build_index(dir);
    let mut adopted = 0;
    for t in db.all_tracks()? {
        if matches!(t.status, TrackStatus::Done | TrackStatus::Verify) {
            if t.path.as_ref().is_some_and(|p| Path::new(p).exists()) {
                continue;
            }
        }
        let hit = idx
            .by_spotify
            .get(&t.spotify_id)
            .or_else(|| t.isrc.as_ref().and_then(|i| idx.by_isrc.get(&i.to_uppercase())))
            .or_else(|| {
                t.artists
                    .iter()
                    .find_map(|a| idx.by_name.get(&key(a, &t.title)))
            });
        match hit {
            Some(path) => {
                db.set_status(&t.spotify_id, TrackStatus::Done, None, None, Some(path), None)?;
                adopted += 1;
            }
            None if matches!(t.status, TrackStatus::Done | TrackStatus::Verify) => {
                // File vanished from disk: download it again.
                db.set_status(&t.spotify_id, TrackStatus::Pending, None, None, None, None)?;
            }
            None => {}
        }
    }
    Ok(adopted)
}

/// Write one `.m3u8` per selected source into `<music>/Playlists`.
pub fn write_playlists(db: &Db, music_dir: &Path) -> Result<()> {
    let pl_dir = music_dir.join("Playlists");
    std::fs::create_dir_all(&pl_dir)?;
    for s in db.sources()?.into_iter().filter(|s| s.selected) {
        if s.kind == SourceKind::LikedAlbums {
            continue; // albums live in their own folders already
        }
        let mut body = String::from("#EXTM3U\n");
        for (t, path) in db.source_paths(&s.id)? {
            let rel = path
                .strip_prefix(music_dir)
                .map(|r| Path::new("..").join(r))
                .unwrap_or(path.clone());
            body.push_str(&format!(
                "#EXTINF:{},{}\n{}\n",
                t.duration_ms / 1000,
                t.display(),
                rel.to_string_lossy().replace('\\', "/")
            ));
        }
        std::fs::write(pl_dir.join(format!("{}.m3u8", sanitize(&s.name))), body)?;
    }
    Ok(())
}
