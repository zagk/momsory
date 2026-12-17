//! SQLite metadata index and scan context.
//!
//! Reading tags (lofty) is the expensive part of scanning a music library. The
//! index caches each file's parsed metadata keyed by path and validated by
//! `(mtime_ns, size_bytes)`; unchanged files are served from SQLite without
//! opening them. The index is disposable: a missing DB, corrupt row or schema
//! mismatch silently falls back to reading tags (and rebuilds the rows).
//!
//! The database lives next to `settings.json` as `library-index.sqlite3`.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use lofty::prelude::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

const SCHEMA_VERSION: i32 = 1;
const INDEX_FILE_NAME: &str = "library-index.sqlite3";

/// Parsed metadata of one audio file: everything that requires reading tags.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct TrackMeta {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: u64,
    pub track_number: Option<u32>,
    pub replaygain_track_gain: Option<f32>,
    pub replaygain_track_peak: Option<f32>,
    pub replaygain_album_gain: Option<f32>,
    pub replaygain_album_peak: Option<f32>,
}

impl TrackMeta {
    fn fallback(stem: &str) -> Self {
        Self {
            title: stem.to_string(),
            artist: None,
            album: None,
            duration_ms: 0,
            track_number: None,
            replaygain_track_gain: None,
            replaygain_track_peak: None,
            replaygain_album_gain: None,
            replaygain_album_peak: None,
        }
    }

    /// Reads tags with lofty. Only called on cache misses.
    fn read_from_file(path: &Path, stem: &str) -> Self {
        let mut meta = Self::fallback(stem);
        let Ok(tagged) = lofty::read_from_path(path) else {
            return meta;
        };
        meta.duration_ms = tagged.properties().duration().as_millis() as u64;
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            if let Some(value) = tag.title() {
                let value = value.to_string();
                if !value.trim().is_empty() {
                    meta.title = value;
                }
            }
            meta.artist = tag
                .artist()
                .map(|value| value.to_string())
                .filter(|value| !value.trim().is_empty());
            meta.album = tag
                .album()
                .map(|value| value.to_string())
                .filter(|value| !value.trim().is_empty());
            meta.track_number = tag.track();
            meta.replaygain_track_gain = tag
                .get_string(&ItemKey::ReplayGainTrackGain)
                .and_then(crate::parse_gain_db);
            meta.replaygain_track_peak = tag
                .get_string(&ItemKey::ReplayGainTrackPeak)
                .and_then(crate::parse_peak);
            meta.replaygain_album_gain = tag
                .get_string(&ItemKey::ReplayGainAlbumGain)
                .and_then(crate::parse_gain_db);
            meta.replaygain_album_peak = tag
                .get_string(&ItemKey::ReplayGainAlbumPeak)
                .and_then(crate::parse_peak);
        }
        meta
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    mtime_ns: i64,
    size_bytes: i64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let modified = metadata.modified().ok()?;
    let nanos = modified.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    Some(FileStamp {
        mtime_ns: i64::try_from(nanos).unwrap_or(i64::MAX),
        size_bytes: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
    })
}

/// SQLite metadata cache. All methods are best-effort: index errors never fail
/// a scan, they only cost a tag read.
pub(crate) struct LibraryIndex {
    conn: Connection,
}

impl LibraryIndex {
    /// Opens (or creates) `<config dir>/library-index.sqlite3`.
    pub(crate) fn open_default(config_path: &Path) -> Option<Self> {
        let dir = config_path.parent()?;
        fs::create_dir_all(dir).ok()?;
        Self::open(&dir.join(INDEX_FILE_NAME)).ok()
    }

    fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(500))?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            conn.execute_batch("DROP TABLE IF EXISTS tracks;")?;
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tracks (
                path_key TEXT PRIMARY KEY,
                mtime_ns INTEGER NOT NULL,
                size_bytes INTEGER NOT NULL,
                meta_json TEXT NOT NULL
            );",
        )?;
        Ok(Self { conn })
    }

    fn load(&self, path_key: &str, stamp: FileStamp) -> Option<TrackMeta> {
        let row: Option<(i64, i64, String)> = self
            .conn
            .query_row(
                "SELECT mtime_ns, size_bytes, meta_json FROM tracks WHERE path_key = ?1",
                params![path_key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (mtime_ns, size_bytes, meta_json) = row?;
        if mtime_ns != stamp.mtime_ns || size_bytes != stamp.size_bytes {
            return None;
        }
        serde_json::from_str(&meta_json).ok()
    }

    fn upsert_batch(&mut self, rows: &[(String, FileStamp, TrackMeta)]) -> rusqlite::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO tracks (path_key, mtime_ns, size_bytes, meta_json)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(path_key) DO UPDATE SET
                     mtime_ns = excluded.mtime_ns,
                     size_bytes = excluded.size_bytes,
                     meta_json = excluded.meta_json",
            )?;
            for (path_key, stamp, meta) in rows {
                let json = serde_json::to_string(meta).unwrap_or_default();
                stmt.execute(params![path_key, stamp.mtime_ns, stamp.size_bytes, json])?;
            }
        }
        tx.commit()
    }

    pub(crate) fn delete_exact(&mut self, path_key: &str) -> rusqlite::Result<usize> {
        self.conn
            .execute("DELETE FROM tracks WHERE path_key = ?1", params![path_key])
    }

    /// Deletes every row whose key starts with `prefix` (range scan on the PK).
    pub(crate) fn delete_prefix(&mut self, prefix: &str) -> rusqlite::Result<usize> {
        let upper = format!("{prefix}\u{10FFFF}");
        self.conn.execute(
            "DELETE FROM tracks WHERE path_key >= ?1 AND path_key < ?2",
            params![prefix, upper],
        )
    }

    /// Drops cache rows whose path is not in `keep` (used after full scans so
    /// deleted files / removed folders do not linger in the index).
    fn retain(&mut self, keep: &HashSet<String>) -> rusqlite::Result<()> {
        let mut stmt = self.conn.prepare("SELECT path_key FROM tracks")?;
        let keys: Vec<String> = stmt
            .query_map([], |row| row.get(0))?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);
        let stale: Vec<String> = keys.into_iter().filter(|key| !keep.contains(key)).collect();
        if stale.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut delete = tx.prepare("DELETE FROM tracks WHERE path_key = ?1")?;
            for key in &stale {
                delete.execute(params![key])?;
            }
        }
        tx.commit()
    }
}

/// Progress/cancel hooks for the background initial scan. The scanner ticks
/// once per audio file before its tag read and stops at file boundaries when
/// `cancel` is set.
pub(crate) struct ScanProgressControl<'a> {
    total: usize,
    scanned: usize,
    cancel: &'a AtomicBool,
    on_progress: &'a mut dyn FnMut(usize, usize),
}

/// Collects tag reads and cache writes during a scan, then flushes them in one
/// transaction. Without an index (no config path) it simply reads tags.
pub(crate) struct ScanContext<'a> {
    index: Option<&'a mut LibraryIndex>,
    pending: Vec<(String, FileStamp, TrackMeta)>,
    progress: Option<ScanProgressControl<'a>>,
}

impl<'a> ScanContext<'a> {
    pub(crate) fn new(index: Option<&'a mut LibraryIndex>) -> Self {
        Self {
            index,
            pending: Vec::new(),
            progress: None,
        }
    }

    /// Scan context that reports per-file progress and stops when `cancel` is set.
    pub(crate) fn with_progress(
        index: Option<&'a mut LibraryIndex>,
        total: usize,
        cancel: &'a AtomicBool,
        on_progress: &'a mut dyn FnMut(usize, usize),
    ) -> Self {
        Self {
            index,
            pending: Vec::new(),
            progress: Some(ScanProgressControl {
                total,
                scanned: 0,
                cancel,
                on_progress,
            }),
        }
    }

    /// True when a cancellation was requested (only possible with `with_progress`).
    pub(crate) fn cancelled(&self) -> bool {
        self.progress
            .as_ref()
            .is_some_and(|control| control.cancel.load(Ordering::Relaxed))
    }

    /// Number of files ticked so far.
    pub(crate) fn scanned(&self) -> usize {
        self.progress.as_ref().map_or(0, |control| control.scanned)
    }

    /// Returns metadata for `path`, reusing the SQLite index when the file's
    /// mtime and size are unchanged; otherwise reads tags and queues an upsert.
    pub(crate) fn meta_for(&mut self, path: &Path, stem: &str) -> TrackMeta {
        // Report progress before the (potentially slow) tag read. The scanner
        // loops stop calling this as soon as `cancelled()` turns true.
        if let Some(control) = self.progress.as_mut() {
            if control.cancel.load(Ordering::Relaxed) {
                return TrackMeta::fallback(stem);
            }
            control.scanned += 1;
            let scanned = control.scanned;
            let total = control.total;
            (control.on_progress)(scanned, total);
        }
        // Same normalization as the event-matching keys in lib.rs (`clean_lower`):
        // lowercase and backslash separators, so prefix deletes match on any OS.
        let path_key = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let stamp = file_stamp(path);
        if let (Some(index), Some(stamp)) = (self.index.as_deref(), stamp) {
            if let Some(meta) = index.load(&path_key, stamp) {
                return meta;
            }
        }
        let meta = TrackMeta::read_from_file(path, stem);
        if self.index.is_some() {
            if let Some(stamp) = stamp {
                self.pending.push((path_key, stamp, meta.clone()));
            }
        }
        meta
    }

    /// Writes queued cache rows in a single transaction.
    pub(crate) fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        if let Some(index) = self.index.as_deref_mut() {
            let _ = index.upsert_batch(&self.pending);
        }
        self.pending.clear();
    }

    pub(crate) fn retain(&mut self, keep: &HashSet<String>) {
        if let Some(index) = self.index.as_deref_mut() {
            let _ = index.retain(keep);
        }
    }
}
