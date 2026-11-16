use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::model::{Source, SourceKind, Track, TrackStatus};

pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS tracks (
                spotify_id   TEXT PRIMARY KEY,
                title        TEXT NOT NULL,
                artists      TEXT NOT NULL,
                album        TEXT NOT NULL,
                album_artist TEXT NOT NULL,
                track_no     INTEGER NOT NULL,
                disc_no      INTEGER NOT NULL,
                year         TEXT NOT NULL,
                duration_ms  INTEGER NOT NULL,
                isrc         TEXT,
                cover_url    TEXT,
                status       TEXT NOT NULL DEFAULT 'pending',
                confidence   REAL,
                source_url   TEXT,
                path         TEXT,
                error        TEXT
            );
            CREATE TABLE IF NOT EXISTS sources (
                id       TEXT PRIMARY KEY,
                kind     TEXT NOT NULL,
                name     TEXT NOT NULL,
                owner    TEXT NOT NULL DEFAULT '',
                selected INTEGER NOT NULL DEFAULT 0,
                total    INTEGER NOT NULL DEFAULT 0,
                snapshot TEXT
            );
            CREATE TABLE IF NOT EXISTS source_tracks (
                source_id  TEXT NOT NULL,
                spotify_id TEXT NOT NULL,
                position   INTEGER NOT NULL,
                PRIMARY KEY (source_id, spotify_id)
            );
            CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            "#,
        )?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    pub fn get_meta(&self, key: &str) -> Option<String> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---- sources ----

    /// Insert or refresh a source, keeping the user's `selected` flag.
    pub fn upsert_source(&self, s: &Source) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO sources(id,kind,name,owner,selected,total) VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name, owner=excluded.owner, total=excluded.total",
            params![s.id, s.kind.as_str(), s.name, s.owner, s.selected as i64, s.total as i64],
        )?;
        Ok(())
    }

    pub fn remove_sources_not_in(&self, kind: SourceKind, keep: &[String]) -> Result<()> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare("SELECT id FROM sources WHERE kind=?1")?;
        let ids: Vec<String> = stmt
            .query_map([kind.as_str()], |r| r.get(0))?
            .filter_map(Result::ok)
            .collect();
        for id in ids.into_iter().filter(|id| !keep.contains(id)) {
            c.execute("DELETE FROM sources WHERE id=?1", [&id])?;
            c.execute("DELETE FROM source_tracks WHERE source_id=?1", [&id])?;
        }
        Ok(())
    }

    pub fn set_selected(&self, id: &str, selected: bool) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute("UPDATE sources SET selected=?2 WHERE id=?1", params![id, selected as i64])?;
        Ok(())
    }

    pub fn sources(&self) -> Result<Vec<Source>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(
            "SELECT s.id, s.kind, s.name, s.owner, s.selected, s.total,
                    (SELECT COUNT(*) FROM source_tracks st JOIN tracks t ON t.spotify_id=st.spotify_id
                     WHERE st.source_id=s.id AND t.status IN ('done','verify'))
             FROM sources s
             ORDER BY CASE s.kind WHEN 'liked_tracks' THEN 0 WHEN 'liked_albums' THEN 1 WHEN 'playlist' THEN 2 ELSE 3 END,
                      s.name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Source {
                id: r.get(0)?,
                kind: SourceKind::parse(&r.get::<_, String>(1)?),
                name: r.get(2)?,
                owner: r.get(3)?,
                selected: r.get::<_, i64>(4)? != 0,
                total: r.get::<_, i64>(5)? as usize,
                downloaded: r.get::<_, i64>(6)? as usize,
            })
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn set_source_tracks(&self, source_id: &str, ids: &[String]) -> Result<()> {
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM source_tracks WHERE source_id=?1", [source_id])?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO source_tracks(source_id,spotify_id,position) VALUES(?1,?2,?3)",
                params![source_id, id, i as i64],
            )?;
        }
        tx.execute(
            "UPDATE sources SET total=?2 WHERE id=?1",
            params![source_id, ids.len() as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Paths of downloaded tracks for a source, in playlist order.
    pub fn source_paths(&self, source_id: &str) -> Result<Vec<(Track, PathBuf)>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(&format!(
            "SELECT {TRACK_COLS} FROM source_tracks st JOIN tracks t ON t.spotify_id=st.spotify_id
             WHERE st.source_id=?1 AND t.status IN ('done','verify') AND t.path IS NOT NULL ORDER BY st.position"
        ))?;
        let rows = stmt.query_map([source_id], row_to_track)?;
        Ok(rows
            .filter_map(Result::ok)
            .filter_map(|t| t.path.clone().map(|p| (t, PathBuf::from(p))))
            .collect())
    }

    // ---- tracks ----

    /// Insert a track's metadata. Existing download state is never overwritten.
    pub fn upsert_track(&self, t: &Track) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO tracks(spotify_id,title,artists,album,album_artist,track_no,disc_no,year,duration_ms,isrc,cover_url)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(spotify_id) DO UPDATE SET title=excluded.title, artists=excluded.artists,
               album=excluded.album, album_artist=excluded.album_artist, track_no=excluded.track_no,
               disc_no=excluded.disc_no, year=excluded.year, duration_ms=excluded.duration_ms,
               isrc=excluded.isrc, cover_url=excluded.cover_url",
            params![
                t.spotify_id,
                t.title,
                t.artists.join("; "),
                t.album,
                t.album_artist,
                t.track_no,
                t.disc_no,
                t.year,
                t.duration_ms as i64,
                t.isrc,
                t.cover_url
            ],
        )?;
        Ok(())
    }

    pub fn track(&self, id: &str) -> Result<Option<Track>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            &format!("SELECT {TRACK_COLS} FROM tracks t WHERE t.spotify_id=?1"),
            [id],
            row_to_track,
        )
        .optional()?)
    }

    /// Tracks that belong to a selected source and still need downloading.
    pub fn wanted_tracks(&self) -> Result<Vec<Track>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(&format!(
            "SELECT DISTINCT {TRACK_COLS} FROM tracks t
             JOIN source_tracks st ON st.spotify_id=t.spotify_id
             JOIN sources s ON s.id=st.source_id
             WHERE s.selected=1 AND t.status IN ('pending','failed')"
        ))?;
        let rows = stmt.query_map([], row_to_track)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn tracks_with_status(&self, statuses: &[TrackStatus]) -> Result<Vec<Track>> {
        let c = self.conn.lock().unwrap();
        let list = statuses
            .iter()
            .map(|s| format!("'{}'", s.as_str()))
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = c.prepare(&format!(
            "SELECT {TRACK_COLS} FROM tracks t WHERE t.status IN ({list}) ORDER BY t.artists, t.title"
        ))?;
        let rows = stmt.query_map([], row_to_track)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn all_tracks(&self) -> Result<Vec<Track>> {
        let c = self.conn.lock().unwrap();
        let mut stmt = c.prepare(&format!("SELECT {TRACK_COLS} FROM tracks t"))?;
        let rows = stmt.query_map([], row_to_track)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn set_status(
        &self,
        id: &str,
        status: TrackStatus,
        confidence: Option<f32>,
        source_url: Option<&str>,
        path: Option<&Path>,
        error: Option<&str>,
    ) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE tracks SET status=?2,
                confidence=COALESCE(?3, confidence),
                source_url=COALESCE(?4, source_url),
                path=COALESCE(?5, path),
                error=?6
             WHERE spotify_id=?1",
            params![
                id,
                status.as_str(),
                confidence,
                source_url,
                path.map(|p| p.to_string_lossy().to_string()),
                error
            ],
        )?;
        Ok(())
    }
}

const TRACK_COLS: &str = "t.spotify_id, t.title, t.artists, t.album, t.album_artist, t.track_no, t.disc_no, \
     t.year, t.duration_ms, t.isrc, t.cover_url, t.status, t.confidence, t.source_url, t.path, t.error";

fn row_to_track(r: &rusqlite::Row) -> rusqlite::Result<Track> {
    Ok(Track {
        spotify_id: r.get(0)?,
        title: r.get(1)?,
        artists: r
            .get::<_, String>(2)?
            .split("; ")
            .map(str::to_string)
            .collect(),
        album: r.get(3)?,
        album_artist: r.get(4)?,
        track_no: r.get(5)?,
        disc_no: r.get(6)?,
        year: r.get(7)?,
        duration_ms: r.get::<_, i64>(8)? as u64,
        isrc: r.get(9)?,
        cover_url: r.get(10)?,
        status: TrackStatus::parse(&r.get::<_, String>(11)?),
        confidence: r.get(12)?,
        source_url: r.get(13)?,
        path: r.get(14)?,
        error: r.get(15)?,
    })
}
