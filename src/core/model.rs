use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    LikedTracks,
    LikedAlbums,
    Playlist,
    Album,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::LikedTracks => "liked_tracks",
            SourceKind::LikedAlbums => "liked_albums",
            SourceKind::Playlist => "playlist",
            SourceKind::Album => "album",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "liked_tracks" => SourceKind::LikedTracks,
            "liked_albums" => SourceKind::LikedAlbums,
            "album" => SourceKind::Album,
            _ => SourceKind::Playlist,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Source {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    pub owner: String,
    pub selected: bool,
    pub total: usize,
    pub downloaded: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackStatus {
    Pending,
    Done,
    /// Downloaded, but the match had only medium confidence.
    Verify,
    /// No acceptable match was found; waiting for the user.
    Review,
    Failed,
}

impl TrackStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TrackStatus::Pending => "pending",
            TrackStatus::Done => "done",
            TrackStatus::Verify => "verify",
            TrackStatus::Review => "review",
            TrackStatus::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "done" => TrackStatus::Done,
            "verify" => TrackStatus::Verify,
            "review" => TrackStatus::Review,
            "failed" => TrackStatus::Failed,
            _ => TrackStatus::Pending,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Track {
    pub spotify_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub album_artist: String,
    pub track_no: u32,
    pub disc_no: u32,
    pub year: String,
    pub duration_ms: u64,
    pub isrc: Option<String>,
    pub cover_url: Option<String>,
    pub status: TrackStatus,
    pub confidence: Option<f32>,
    pub source_url: Option<String>,
    pub path: Option<String>,
    pub error: Option<String>,
}

impl Track {
    pub fn main_artist(&self) -> &str {
        self.artists.first().map(String::as_str).unwrap_or("Unknown Artist")
    }

    pub fn display(&self) -> String {
        format!("{} — {}", self.artists.join(", "), self.title)
    }

    /// `Artist/Album/NN - Title.ext`, relative to the music folder.
    pub fn relative_path(&self, ext: &str) -> PathBuf {
        let artist = sanitize(if self.album_artist.is_empty() {
            self.main_artist()
        } else {
            &self.album_artist
        });
        let album = sanitize(&self.album);
        let file = format!("{:02} - {}.{}", self.track_no, sanitize(&self.title), ext);
        PathBuf::from(artist).join(album).join(file)
    }
}

/// Make a string safe as a single path component on macOS and Windows.
pub fn sanitize(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    let mut out: String = trimmed.chars().take(120).collect();
    if out.is_empty() {
        out = "_".into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_reserved() {
        assert_eq!(sanitize("AC/DC: Live?"), "AC_DC_ Live_");
        assert_eq!(sanitize("  ...  "), "_");
        assert_eq!(sanitize("Mr. "), "Mr");
    }
}
