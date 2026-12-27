//! Download a matched YouTube URL, convert it and write tags.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::config::{AudioFormat, Settings};
use super::model::Track;
use super::tools::{Tools, command};

/// Download `url` for `track` into the music folder, retrying transient
/// YouTube errors (403s are common and usually pass on retry).
pub fn download(
    track: &Track,
    url: &str,
    settings: &Settings,
    tools: &Tools,
    progress: &dyn Fn(f32),
) -> Result<PathBuf> {
    let mut last = None;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(3 * attempt));
        }
        match download_once(track, url, settings, tools, progress) {
            Ok(p) => return Ok(p),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap())
}

fn download_once(
    track: &Track,
    url: &str,
    settings: &Settings,
    tools: &Tools,
    progress: &dyn Fn(f32),
) -> Result<PathBuf> {
    let music_dir = settings.music_dir.clone().context("music folder not set")?;
    let tmp = std::env::temp_dir().join("stash");
    std::fs::create_dir_all(&tmp)?;
    let stem = format!("{}", track.spotify_id);
    let ext = settings.format.ext();
    let ffmpeg_dir = tools.ffmpeg.parent().unwrap_or(Path::new("."));

    let mut child = tools
        .ytdlp_command()
        .args(["-f", "bestaudio/best", "-x", "--no-playlist", "--newline", "--no-warnings"])
        .args(["--audio-format", ext])
        .args(["--audio-quality", &format!("{}K", settings.bitrate)])
        .arg("--ffmpeg-location")
        .arg(ffmpeg_dir)
        .args(["--progress-template", "download:STASH %(progress._percent_str)s"])
        .arg("-o")
        .arg(tmp.join(format!("{stem}.%(ext)s")))
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting yt-dlp")?;

    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(p) = line.strip_prefix("STASH ") {
                if let Ok(v) = p.trim().trim_end_matches('%').parse::<f32>() {
                    progress(v / 100.0);
                }
            }
        }
    }
    let mut stderr = String::new();
    if let Some(mut e) = child.stderr.take() {
        use std::io::Read;
        let _ = e.read_to_string(&mut stderr);
    }
    let status = child.wait()?;
    let downloaded = tmp.join(format!("{stem}.{ext}"));
    if !status.success() || !downloaded.exists() {
        let msg = stderr.lines().rev().find(|l| l.contains("ERROR")).unwrap_or(stderr.trim());
        bail!("yt-dlp failed: {msg}");
    }

    let cover = track.cover_url.as_deref().and_then(|u| fetch(u).ok());
    let lyrics = if settings.fetch_lyrics { fetch_lyrics(track) } else { None };

    let dest = music_dir.join(track.relative_path(ext));
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }

    match settings.format {
        AudioFormat::Mp3 => {
            write_id3(&downloaded, track, cover.as_deref(), lyrics.as_ref())?;
            move_file(&downloaded, &dest)?;
        }
        AudioFormat::M4a | AudioFormat::Opus => {
            tag_with_ffmpeg(&downloaded, &dest, track, cover.as_deref(), settings.format, tools)?;
            let _ = std::fs::remove_file(&downloaded);
        }
    }
    if let Some(l) = lyrics {
        if let Some(synced) = l.synced {
            let _ = std::fs::write(dest.with_extension("lrc"), synced);
        }
    }
    Ok(dest)
}

fn move_file(from: &Path, to: &Path) -> Result<()> {
    if std::fs::rename(from, to).is_err() {
        // Different volume (e.g. external drive).
        std::fs::copy(from, to)?;
        std::fs::remove_file(from)?;
    }
    Ok(())
}

fn fetch(url: &str) -> Result<Vec<u8>> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?
        .get(url)
        .send()?
        .error_for_status()?
        .bytes()?
        .to_vec())
}

struct Lyrics {
    plain: Option<String>,
    synced: Option<String>,
}

fn fetch_lyrics(track: &Track) -> Option<Lyrics> {
    let mut url = url::Url::parse("https://lrclib.net/api/get").ok()?;
    url.query_pairs_mut()
        .append_pair("artist_name", track.main_artist())
        .append_pair("track_name", &track.title)
        .append_pair("album_name", &track.album)
        .append_pair("duration", &(track.duration_ms / 1000).to_string());
    let v: serde_json::Value = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Stash (https://github.com/gabEsmeraldo/Sync-Stash)")
        .build()
        .ok()?
        .get(url)
        .send()
        .ok()?
        .json()
        .ok()?;
    Some(Lyrics {
        plain: v["plainLyrics"].as_str().map(str::to_string),
        synced: v["syncedLyrics"].as_str().map(str::to_string),
    })
}

fn write_id3(path: &Path, t: &Track, cover: Option<&[u8]>, lyrics: Option<&Lyrics>) -> Result<()> {
    use id3::frame::{Lyrics as Uslt, Picture, PictureType};
    use id3::{Frame, Tag, TagLike, Version};

    let mut tag = Tag::new();
    tag.set_title(&t.title);
    tag.set_artist(t.artists.join("; "));
    tag.set_album(&t.album);
    tag.set_album_artist(&t.album_artist);
    if t.track_no > 0 {
        tag.set_track(t.track_no);
    }
    tag.set_disc(t.disc_no.max(1));
    if let Ok(y) = t.year.parse() {
        tag.set_year(y);
    }
    if let Some(isrc) = &t.isrc {
        tag.add_frame(Frame::text("TSRC", isrc.clone()));
    }
    tag.add_frame(Frame::text("TXXX", format!("SPOTIFY_ID\u{0}{}", t.spotify_id)));
    if let Some(data) = cover {
        tag.add_frame(Picture {
            mime_type: "image/jpeg".into(),
            picture_type: PictureType::CoverFront,
            description: String::new(),
            data: data.to_vec(),
        });
    }
    if let Some(text) = lyrics.and_then(|l| l.plain.clone()) {
        tag.add_frame(Uslt { lang: "eng".into(), description: String::new(), text });
    }
    tag.write_to_path(path, Version::Id3v24)?;
    Ok(())
}

fn tag_with_ffmpeg(
    input: &Path,
    output: &Path,
    t: &Track,
    cover: Option<&[u8]>,
    format: AudioFormat,
    tools: &Tools,
) -> Result<()> {
    let mut cmd = command(&tools.ffmpeg);
    cmd.args(["-y", "-loglevel", "error", "-i"]).arg(input);
    let cover_path = std::env::temp_dir().join(format!("stash-{}.jpg", t.spotify_id));
    let with_cover = format == AudioFormat::M4a && cover.is_some();
    if with_cover {
        std::fs::write(&cover_path, cover.unwrap())?;
        cmd.arg("-i").arg(&cover_path);
        cmd.args(["-map", "0:a", "-map", "1", "-disposition:v", "attached_pic"]);
    }
    cmd.args(["-c", "copy"]);
    let meta = [
        ("title", t.title.clone()),
        ("artist", t.artists.join("; ")),
        ("album", t.album.clone()),
        ("album_artist", t.album_artist.clone()),
        ("track", t.track_no.to_string()),
        ("disc", t.disc_no.to_string()),
        ("date", t.year.clone()),
        ("isrc", t.isrc.clone().unwrap_or_default()),
    ];
    for (k, v) in meta {
        cmd.arg("-metadata").arg(format!("{k}={v}"));
    }
    let out = cmd.arg(output).output()?;
    let _ = std::fs::remove_file(&cover_path);
    if !out.status.success() {
        bail!("ffmpeg tagging failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::TrackStatus;

    /// Network test: `cargo test -- --ignored end_to_end`
    #[test]
    #[ignore]
    fn end_to_end() {
        let tools = Tools::locate().expect("yt-dlp/ffmpeg on PATH");
        let track = Track {
            spotify_id: "63OQupATfueTdZMWTxW03A".into(),
            title: "Karma Police".into(),
            artists: vec!["Radiohead".into()],
            album: "OK Computer".into(),
            album_artist: "Radiohead".into(),
            track_no: 6,
            disc_no: 1,
            year: "1997".into(),
            duration_ms: 264_066,
            isrc: Some("GBAYE9700378".into()),
            cover_url: Some("https://i.scdn.co/image/ab67616d0000b273c8b444df094279e70d0ed856".into()),
            status: TrackStatus::Pending,
            confidence: None,
            source_url: None,
            path: None,
            error: None,
        };
        let best = crate::core::matcher::best_match(&track, &tools).unwrap().unwrap();
        println!("match {} score {:.2}", best.url, best.score);
        let dir = std::env::temp_dir().join("stash-e2e");
        let settings = Settings { music_dir: Some(dir), ..Settings::default() };
        let path = download(&track, &best.url, &settings, &tools, &|_| {}).unwrap();
        println!("saved {}", path.display());
        assert!(path.exists());
    }
}
