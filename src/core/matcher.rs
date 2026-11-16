//! Finding the YouTube upload that best matches a Spotify track.
//!
//! Order: YouTube Music "songs" search (InnerTube API), then regular YouTube
//! search through yt-dlp. Each candidate gets a 0..1 confidence score.

use std::time::Duration;

use anyhow::Result;
use serde_json::{Value, json};

use super::model::Track;
use super::tools::{Tools, command};

pub const HIGH_CONFIDENCE: f32 = 0.80;
pub const MEDIUM_CONFIDENCE: f32 = 0.60;

#[derive(Debug, Clone)]
pub struct Candidate {
    pub url: String,
    pub title: String,
    pub artists: String,
    pub duration_s: Option<u64>,
    pub from_music: bool,
    pub score: f32,
}

pub fn best_match(track: &Track, tools: &Tools) -> Result<Option<Candidate>> {
    let query = format!("{} {}", track.artists.join(" "), track.title);
    let mut best: Option<Candidate> = None;

    match search_music(&query) {
        Ok(cands) => {
            for mut c in cands {
                c.score = score(track, &c);
                if best.as_ref().is_none_or(|b| c.score > b.score) {
                    best = Some(c);
                }
            }
        }
        Err(e) => tracing::warn!("YouTube Music search failed: {e:#}"),
    }
    if best.as_ref().is_some_and(|b| b.score >= HIGH_CONFIDENCE) {
        return Ok(best);
    }

    let yt_query = format!("{} - {}", track.main_artist(), track.title);
    for mut c in search_youtube(&yt_query, tools)? {
        c.score = score(track, &c);
        if best.as_ref().is_none_or(|b| c.score > b.score) {
            best = Some(c);
        }
    }
    Ok(best)
}

fn search_music(query: &str) -> Result<Vec<Candidate>> {
    let body = json!({
        "context": {"client": {"clientName": "WEB_REMIX", "clientVersion": "1.20241111.01.00", "hl": "en"}},
        "query": query,
        // "Songs" filter.
        "params": "EgWKAQIIAWoMEA4QChADEAQQCRAF",
    });
    let v: Value = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?
        .post("https://music.youtube.com/youtubei/v1/search?prettyPrint=false")
        .header("Origin", "https://music.youtube.com")
        .header("User-Agent", "Mozilla/5.0")
        .json(&body)
        .send()?
        .error_for_status()?
        .json()?;

    let mut out = Vec::new();
    let sections = &v["contents"]["tabbedSearchResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]
        ["sectionListRenderer"]["contents"];
    for section in sections.as_array().into_iter().flatten() {
        for item in section["musicShelfRenderer"]["contents"].as_array().into_iter().flatten() {
            let r = &item["musicResponsiveListItemRenderer"];
            let Some(video_id) = r["playlistItemData"]["videoId"].as_str() else { continue };
            let cols: Vec<Vec<String>> = r["flexColumns"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    c["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|run| run["text"].as_str().map(str::to_string))
                        .collect()
                })
                .collect();
            let title = cols.first().map(|c| c.concat()).unwrap_or_default();
            let meta = cols.get(1).map(|c| c.concat()).unwrap_or_default();
            let parts: Vec<&str> = meta.split(" • ").collect();
            let duration_s = parts.last().and_then(|d| parse_duration(d));
            let artists = parts.first().copied().unwrap_or("").to_string();
            out.push(Candidate {
                url: format!("https://music.youtube.com/watch?v={video_id}"),
                title,
                artists,
                duration_s,
                from_music: true,
                score: 0.0,
            });
            if out.len() >= 5 {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

fn search_youtube(query: &str, tools: &Tools) -> Result<Vec<Candidate>> {
    let out = command(&tools.ytdlp)
        .args(["--flat-playlist", "-J", "--no-warnings"])
        .arg(format!("ytsearch5:{query}"))
        .output()?;
    if !out.status.success() {
        anyhow::bail!("yt-dlp search: {}", String::from_utf8_lossy(&out.stderr));
    }
    let v: Value = serde_json::from_slice(&out.stdout)?;
    Ok(v["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let id = e["id"].as_str()?;
            Some(Candidate {
                url: format!("https://www.youtube.com/watch?v={id}"),
                title: e["title"].as_str().unwrap_or("").to_string(),
                artists: e["channel"].as_str().unwrap_or("").to_string(),
                duration_s: e["duration"].as_f64().map(|d| d as u64),
                from_music: false,
                score: 0.0,
            })
        })
        .collect())
}

fn parse_duration(s: &str) -> Option<u64> {
    let mut total = 0u64;
    for part in s.trim().split(':') {
        total = total * 60 + part.parse::<u64>().ok()?;
    }
    Some(total)
}

/// Lowercase, drop bracketed suffixes like "(feat. X)" / "- Remastered 2011", keep alphanumerics.
fn normalize(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut cut = lower.as_str();
    for marker in [" - remaster", " - live", " - mono", " - stereo", " - radio edit", " (feat", " [feat", " (with ", " feat."] {
        if let Some(i) = cut.find(marker) {
            cut = &cut[..i];
        }
    }
    cut.chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const BAD_WORDS: [&str; 12] = [
    "live", "cover", "remix", "karaoke", "instrumental", "sped up", "slowed", "nightcore", "8d",
    "reverb", "acoustic", "tutorial",
];

pub fn score(track: &Track, c: &Candidate) -> f32 {
    let want_title = normalize(&track.title);
    let mut got_title = normalize(&c.title);
    // Regular YouTube titles are often "Artist - Title (Official Video)".
    for a in &track.artists {
        let na = normalize(a);
        if !na.is_empty() {
            got_title = got_title.replace(&na, " ");
        }
    }
    for noise in ["official music video", "official video", "official audio", "lyric video", "lyrics", "audio", "hd", "hq", "video"] {
        got_title = got_title.replace(noise, " ");
    }
    let got_title = got_title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut title_score = strsim::jaro_winkler(&want_title, &got_title) as f32;
    if !want_title.is_empty() && got_title.contains(&want_title) {
        title_score = title_score.max(0.95);
    }

    let haystack = normalize(&format!("{} {}", c.artists, c.title));
    let artist_score = if track
        .artists
        .iter()
        .any(|a| !normalize(a).is_empty() && haystack.contains(&normalize(a)))
    {
        1.0
    } else {
        0.0
    };

    let dur_score = match c.duration_s {
        Some(d) => {
            let diff = (d as i64 - (track.duration_ms / 1000) as i64).abs();
            match diff {
                0..=3 => 1.0,
                4..=10 => 0.7,
                11..=30 => 0.3,
                _ => 0.0,
            }
        }
        None => 0.5,
    };

    let mut s = 0.45 * title_score + 0.25 * artist_score + 0.30 * dur_score;
    let want_full = track.title.to_lowercase();
    let got_full = c.title.to_lowercase();
    if BAD_WORDS
        .iter()
        .any(|w| got_full.contains(w) && !want_full.contains(w))
    {
        s -= 0.3;
    }
    if c.from_music {
        s += 0.05;
    }
    s.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::TrackStatus;

    fn track(title: &str, artist: &str, secs: u64) -> Track {
        Track {
            spotify_id: "x".into(),
            title: title.into(),
            artists: vec![artist.into()],
            album: String::new(),
            album_artist: String::new(),
            track_no: 1,
            disc_no: 1,
            year: String::new(),
            duration_ms: secs * 1000,
            isrc: None,
            cover_url: None,
            status: TrackStatus::Pending,
            confidence: None,
            source_url: None,
            path: None,
            error: None,
        }
    }

    fn cand(title: &str, artists: &str, secs: u64, music: bool) -> Candidate {
        Candidate {
            url: String::new(),
            title: title.into(),
            artists: artists.into(),
            duration_s: Some(secs),
            from_music: music,
            score: 0.0,
        }
    }

    #[test]
    fn exact_music_match_is_high() {
        let t = track("Karma Police", "Radiohead", 264);
        assert!(score(&t, &cand("Karma Police", "Radiohead", 265, true)) >= HIGH_CONFIDENCE);
    }

    #[test]
    fn youtube_video_title_is_cleaned() {
        let t = track("Karma Police", "Radiohead", 264);
        let s = score(&t, &cand("Radiohead - Karma Police (Official Video)", "Radiohead", 263, false));
        assert!(s >= HIGH_CONFIDENCE, "{s}");
    }

    #[test]
    fn live_version_is_penalised() {
        let t = track("Karma Police", "Radiohead", 264);
        let s = score(&t, &cand("Karma Police (Live at Glastonbury)", "Radiohead", 300, false));
        assert!(s < MEDIUM_CONFIDENCE, "{s}");
    }

    #[test]
    fn durations_parse() {
        assert_eq!(parse_duration("4:22"), Some(262));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
    }
}
