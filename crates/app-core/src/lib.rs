//! momsory application core.
//!
//! Single source of truth for playback state, the queue, folder scanning,
//! repeat/shuffle, equalizer settings, playlist view and settings persistence.
//! The Tauri layer is a thin adapter over this crate.

use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use audio_core::{
    replaygain, AudioEngine, AudioEvent, NextTrack, EQ_BANDS, EQ_GAIN_LIMIT_DB, SPECTRUM_BANDS,
};
use plugin_host::PluginHost;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

mod index;
use index::{LibraryIndex, ScanContext, TrackMeta};
mod layout;
pub use layout::{
    LayoutConfig, LayoutDirection, LayoutNode, LayoutSize, PanelId, LAYOUT_VERSION,
};
mod recycle;
mod search;
mod plugins;
pub use plugins::{builtin_plugin_ids, PluginInfo, PluginManifest, PluginMay, PluginPlace};
pub mod cover_finder;
pub use cover_finder::{CoverQuery, CoverResult, DownloadedCover};
mod vumeter;
pub use vumeter::{
    VuMeterSkinBundle, VuMeterSkinInfo, VuMeterSkinsResponse, VuPanelBundle, VuPanelConfig,
};
mod skins;
pub use skins::{SkinBundle, SkinInfo};

const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "wav", "ogg", "oga", "m4a", "aac"];
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "gif"];
const MAX_COVER_BYTES: u64 = 12 * 1024 * 1024;
/// Longest edge (px) of cover thumbnails sent to the WebView.
pub const COVER_THUMB_MAX_SIDE: u32 = 512;
const COVER_THUMB_QUALITY: u8 = 82;
/// At most this many thumbnails are read/decoded at once so a fast scroll
/// through cover-heavy folders cannot spike memory with parallel decodes.
const COVER_THUMB_CONCURRENCY: usize = 2;
static COVER_THUMB_SLOTS: OnceLock<(Mutex<usize>, Condvar)> = OnceLock::new();

struct CoverThumbSlot;

impl CoverThumbSlot {
    fn acquire() -> Self {
        let (lock, ready) = COVER_THUMB_SLOTS.get_or_init(|| (Mutex::new(0), Condvar::new()));
        let mut active = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while *active >= COVER_THUMB_CONCURRENCY {
            active = ready
                .wait(active)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        *active += 1;
        CoverThumbSlot
    }
}

impl Drop for CoverThumbSlot {
    fn drop(&mut self) {
        if let Some((lock, ready)) = COVER_THUMB_SLOTS.get() {
            let mut active = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            *active = active.saturating_sub(1);
            ready.notify_one();
        }
    }
}
/// Left library pane width limits (px); the pane is resizable by dragging its edge.
pub const MIN_LIBRARY_WIDTH: f32 = 220.0;
pub const MAX_LIBRARY_WIDTH: f32 = 560.0;
pub const DEFAULT_LIBRARY_WIDTH: f32 = 310.0;

fn clamp_library_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(MIN_LIBRARY_WIDTH, MAX_LIBRARY_WIDTH)
    } else {
        DEFAULT_LIBRARY_WIDTH
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub path: String,
    pub file_name: String,
    /// Path relative to the source folder it was added from, using `/` separators.
    pub relative_path: String,
    /// Absolute containing folder, used as the gallery grouping key.
    pub folder_key: String,
    /// Folder relative to its source root (`.` for the source root itself).
    pub folder_label: String,
    /// Auto-detected folder artwork (cover/folder/front/album/artwork or first image).
    pub cover_path: Option<String>,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: u64,
    pub track_number: Option<u32>,
    /// ReplayGain track values from tags (gain in dB, peak as a linear ratio).
    pub replaygain_track_gain: Option<f32>,
    pub replaygain_track_peak: Option<f32>,
    /// ReplayGain album values from tags (fallback to track values when absent).
    pub replaygain_album_gain: Option<f32>,
    pub replaygain_album_peak: Option<f32>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackStatus {
    Stopped,
    Playing,
    Paused,
}

/// Sort key for the playlist queue.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SortKey {
    Title,
    Artist,
    Album,
    Duration,
    FileName,
    Folder,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum PlaylistView {
    /// Classic table rows with sorting/search and drag reordering.
    #[default]
    List,
    /// Square folder cover cards in a uniform responsive grid.
    Gallery,
    /// Wide horizontal track rows with the cover as the row background.
    Thumbnail,
    /// Folder cards (cover + meta + full track list) packed into the shortest column.
    Masonry,
}

/// Presentation of the left library pane.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum LibraryView {
    /// Folder tree with expandable track rows.
    #[default]
    List,
    /// Square folder cover tiles.
    Grid,
    /// Wide folder thumbnail cards with a collapsible track list below each one.
    /// Legacy settings saved as `"thumbnail"` are migrated to this view.
    #[serde(alias = "thumbnail")]
    ThumbnailTracks,
}

/// A named search query saved as a reusable "smart playlist".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SmartPlaylist {
    pub name: String,
    pub query: String,
}

/// User-defined container template ("symbol"): a reusable `Container` subtree
/// saved from the skin maker and persisted in settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CustomTemplate {
    pub name: String,
    /// Normalized skin-core `Element` JSON (always a Container).
    pub element: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum ReplayGainMode {
    #[default]
    Off,
    Track,
    Album,
}

/// Which part of the UI an [`AppearanceSettings`] block styles.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AppearanceScope {
    /// Left library pane (folder/album titles, track rows, thumbnails).
    Library,
    /// Right playlist pane (album titles, track rows, thumbnails).
    Playlist,
}

pub const DEFAULT_TITLE_SIZE: f32 = 13.0;
pub const DEFAULT_TITLE_COLOR: &str = "#e3eaf2";
pub const DEFAULT_TRACK_SIZE: f32 = 12.5;
pub const DEFAULT_TRACK_COLOR: &str = "#c6d2e0";
pub const DEFAULT_THUMBNAIL_SCALE: f32 = 100.0;
pub const MIN_TITLE_SIZE: f32 = 10.0;
pub const MAX_TITLE_SIZE: f32 = 24.0;
pub const MIN_TRACK_SIZE: f32 = 9.0;
pub const MAX_TRACK_SIZE: f32 = 22.0;
pub const MIN_THUMBNAIL_SCALE: f32 = 60.0;
pub const MAX_THUMBNAIL_SCALE: f32 = 160.0;

/// User-adjustable text and thumbnail appearance for one UI pane.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceSettings {
    /// Folder / album title font size in CSS pixels (10..=24).
    pub title_size: f32,
    /// Folder / album title color as `#rrggbb`.
    pub title_color: String,
    /// Track list font size in CSS pixels (9..=22).
    pub track_size: f32,
    /// Track list color as `#rrggbb`.
    pub track_color: String,
    /// Thumbnail size percentage (60..=160; 100 = default layout scale).
    pub thumbnail_scale: f32,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            title_size: DEFAULT_TITLE_SIZE,
            title_color: DEFAULT_TITLE_COLOR.to_string(),
            track_size: DEFAULT_TRACK_SIZE,
            track_color: DEFAULT_TRACK_COLOR.to_string(),
            thumbnail_scale: DEFAULT_THUMBNAIL_SCALE,
        }
    }
}

impl AppearanceSettings {
    /// Clamps ranges, replaces non-finite values and rejects invalid colors
    /// (keeping the previous value semantics at the caller by normalizing here).
    pub fn sanitized(self) -> Self {
        let defaults = Self::default();
        let clamp = |value: f32, min: f32, max: f32, fallback: f32| {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            }
        };
        Self {
            title_size: clamp(self.title_size, MIN_TITLE_SIZE, MAX_TITLE_SIZE, defaults.title_size),
            title_color: normalize_hex_color(&self.title_color)
                .unwrap_or(defaults.title_color),
            track_size: clamp(self.track_size, MIN_TRACK_SIZE, MAX_TRACK_SIZE, defaults.track_size),
            track_color: normalize_hex_color(&self.track_color)
                .unwrap_or(defaults.track_color),
            thumbnail_scale: clamp(
                self.thumbnail_scale,
                MIN_THUMBNAIL_SCALE,
                MAX_THUMBNAIL_SCALE,
                defaults.thumbnail_scale,
            ),
        }
    }
}

/// `#rrggbb` (lower-cased) or `None` for anything else.
fn normalize_hex_color(value: &str) -> Option<String> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some(format!("#{}", hex.to_ascii_lowercase()))
    } else {
        None
    }
}

/// Drops entries whose value is not a `#rrggbb` color and normalizes the rest.
fn sanitize_track_colors(
    colors: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    colors
        .into_iter()
        .filter_map(|(track_id, color)| {
            normalize_hex_color(&color).map(|normalized| (track_id, normalized))
        })
        .collect()
}

/// Appearance settings for both UI panes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Appearance {
    pub library: AppearanceSettings,
    pub playlist: AppearanceSettings,
}

impl Appearance {
    pub fn sanitized(self) -> Self {
        Self {
            library: self.library.sanitized(),
            playlist: self.playlist.sanitized(),
        }
    }

    pub fn for_scope(&self, scope: AppearanceScope) -> &AppearanceSettings {
        match scope {
            AppearanceScope::Library => &self.library,
            AppearanceScope::Playlist => &self.playlist,
        }
    }

    pub fn set_scope(&mut self, scope: AppearanceScope, settings: AppearanceSettings) {
        match scope {
            AppearanceScope::Library => self.library = settings,
            AppearanceScope::Playlist => self.playlist = settings,
        }
    }
}

/// Files ticked so far by the background initial scan (`scanned` / `total`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub scanned: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    /// Monotonic snapshot sequence; the UI ignores snapshots older than the last applied one.
    pub state_seq: u64,
    /// True while the initial background library scan is still running.
    pub scanning: bool,
    /// Progress of the running background scan (`None` outside the initial scan).
    pub scan_progress: Option<ScanProgress>,
    pub status: PlaybackStatus,
    pub current_track: Option<Track>,
    pub current_index: Option<usize>,
    pub queue: Vec<Track>,
    /// All tracks scanned from configured library sources (independent of the playlist queue).
    pub library_tracks: Vec<Track>,
    pub volume: f32,
    pub sources: Vec<String>,
    pub error: Option<String>,
    pub repeat_mode: RepeatMode,
    pub shuffle: bool,
    pub eq_enabled: bool,
    pub eq_gains: [f32; EQ_BANDS],
    pub playlist_view: PlaylistView,
    /// Left library pane presentation: list | grid | thumbnailTracks.
    pub library_view: LibraryView,
    /// Left library pane width in CSS pixels (resizable by dragging the pane edge).
    pub library_width: f32,
    /// Saved smart playlists (named search queries); not active until applied in the UI.
    pub smart_playlists: Vec<SmartPlaylist>,
    /// Remembered M3U playlist files (most recent first; saved/opened files are
    /// registered, missing files are removed when the list is refreshed).
    pub m3u_paths: Vec<String>,
    /// User-defined container templates ("symbols") saved from the skin maker.
    pub custom_templates: Vec<CustomTemplate>,
    /// Active skin id: "default" (Modern UI) or a skin id such as "odyssey".
    pub active_skin: String,
    /// All available skins (built-in + valid user skins).
    pub skins: Vec<SkinInfo>,
    /// Available plugins (DSP + visualizer, built-in + user) with enabled flags/params.
    pub plugins: Vec<PluginInfo>,
    /// Id of the active visualizer plugin, or None for the built-in spectrum bars.
    pub active_visualizer: Option<String>,
    /// ReplayGain loudness normalization mode.
    pub replay_gain: ReplayGainMode,
    /// Whether configured source folders are watched for filesystem changes.
    pub watch_folders: bool,
    /// Text sizes/colors and thumbnail scale for the library and playlist panes.
    pub appearance: Appearance,
    /// Closing the window hides it to the system tray instead of exiting.
    pub close_to_tray: bool,
    /// Per-track custom row background colors keyed by `Track.id` (`#rrggbb`).
    pub track_colors: BTreeMap<String, String>,
    /// True when settings + library index live next to the executable.
    pub portable: bool,
    /// Active settings/library folder (next to the exe or the app data folder).
    pub storage_dir: Option<String>,
    /// Ask before deleting songs/folders (default on).
    pub confirm_delete: bool,
    /// Move deleted song/folder files to the Recycle Bin (default off: only
    /// remove them from the playlist/library).
    pub delete_to_trash: bool,
    /// Hide the left library sidebar (panel dock toggle; default off).
    pub library_hidden: bool,
    /// Hide the playlist panel below the player (panel dock toggle; default off).
    pub playlist_hidden: bool,
    /// Versioned in-window layout tree (library / player / playlist).
    pub layout: LayoutConfig,
    /// Independent folder display order for the library sidebar.
    pub library_folder_order: Vec<String>,
}

/// Result of reconciling the queue with the configured sources on disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RescanSummary {
    pub added: usize,
    pub removed: usize,
    pub updated: usize,
    pub changed: bool,
}

/// Snapshot of the configured library needed to scan it off the core lock.
#[derive(Debug, Clone)]
pub struct ScanRequest {
    config_path: Option<PathBuf>,
    sources: Vec<String>,
    excluded: HashSet<String>,
    saved_order: Vec<String>,
}

/// Result of an off-lock background scan (`run_background_scan`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackgroundScan {
    /// Tracks read so far (complete list, or partial when `cancelled`).
    pub tracks: Vec<Track>,
    /// True when the scan stopped early because the cancel flag was set.
    pub cancelled: bool,
    pub scanned: usize,
    pub total: usize,
}

impl BackgroundScan {
    /// Completed result with no cancellation and no progress metadata.
    pub fn complete(tracks: Vec<Track>) -> Self {
        let count = tracks.len();
        Self {
            tracks,
            cancelled: false,
            scanned: count,
            total: count,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddScanTarget {
    /// Scan into the library catalog only (do not append to the playlist).
    Library,
    /// Append to the playlist only (never register library sources).
    Playlist,
    /// Legacy: register sources and append to both library and playlist.
    Both,
}

/// Request for an incremental background scan of newly added paths. Created by
/// [`AppCore::begin_add_scan`]; applied by [`AppCore::finish_add_paths_scan`].
#[derive(Debug, Clone)]
pub struct AddScanRequest {
    config_path: Option<PathBuf>,
    /// Canonical folder/file paths to scan (existing sources are untouched).
    paths: Vec<String>,
    /// Where the scanned tracks are applied.
    target: AddScanTarget,
    /// Path validation errors collected when the scan started.
    errors: Vec<String>,
}

/// Result of an off-lock background scan for newly added paths.
#[derive(Debug, Clone, Default)]
pub struct AddScanOutcome {
    /// Tracks read from the added paths (partial when `cancelled`).
    pub tracks: Vec<Track>,
    pub cancelled: bool,
    pub scanned: usize,
    pub total: usize,
}

/// Scans the library described by `request` on the current thread, using its own
/// SQLite index connection. `on_progress` is called as files are ticked
/// (starting with `0/total`) and `cancel` stops the scan at the next file
/// boundary. A complete scan prunes stale index rows; a cancelled scan keeps
/// index rows for unscanned files. Apply the result with
/// `AppCore::finish_background_scan`.
pub fn run_background_scan(
    request: ScanRequest,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(usize, usize),
) -> BackgroundScan {
    let mut index = request
        .config_path
        .as_ref()
        .and_then(|path| LibraryIndex::open_default(path));
    let total = count_audio_files(&request.sources);
    on_progress(0, total);

    let mut ctx = ScanContext::with_progress(index.as_mut(), total, cancel, on_progress);
    let tracks = scan_sources(&request.sources, &mut ctx);
    let cancelled = ctx.cancelled();
    let scanned = ctx.scanned();
    ctx.flush();
    if !cancelled {
        let keep: HashSet<String> = tracks
            .iter()
            .map(|track| track.path.to_lowercase())
            .collect();
        ctx.retain(&keep);
    }
    BackgroundScan {
        tracks,
        cancelled,
        scanned,
        total,
    }
}

/// Scans only newly added folders/files off the core lock. Unlike the initial
/// full scan it never prunes index rows outside the added paths, reports
/// progress per audio file, and honors `cancel` at file boundaries.
pub fn run_add_paths_scan(
    request: AddScanRequest,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(usize, usize),
) -> AddScanOutcome {
    let mut index = request
        .config_path
        .as_ref()
        .and_then(|path| LibraryIndex::open_default(path));
    // Count the audio files of the added paths so progress is determinate even
    // with a huge existing library. Check cancellation during the walk too.
    let mut total = 0usize;
    for raw in &request.paths {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let Ok(canonical) = fs::canonicalize(raw) else {
            continue;
        };
        if canonical.is_dir() {
            for entry in WalkDir::new(&canonical)
                .follow_links(false)
                .into_iter()
                .filter_map(Result::ok)
            {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                if entry.file_type().is_file() && is_audio_file(entry.path()) {
                    total += 1;
                }
            }
        } else if is_audio_file(&canonical) {
            total += 1;
        }
    }
    on_progress(0, total);
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return AddScanOutcome {
            tracks: Vec::new(),
            cancelled: true,
            scanned: 0,
            total,
        };
    }

    let mut ctx = ScanContext::with_progress(index.as_mut(), total, cancel, on_progress);
    let mut tracks: Vec<Track> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in &request.paths {
        if ctx.cancelled() {
            break;
        }
        let Ok(canonical) = fs::canonicalize(raw) else {
            continue;
        };
        let candidates = if canonical.is_dir() {
            scan_source(&canonical, &mut ctx)
        } else if is_audio_file(&canonical) {
            if ctx.cancelled() {
                Vec::new()
            } else {
                vec![scan_single_file(&canonical, &mut ctx)]
            }
        } else {
            Vec::new()
        };
        for track in candidates {
            let lower = track.path.to_lowercase();
            if seen.insert(lower) {
                tracks.push(track);
            }
        }
    }
    let cancelled = ctx.cancelled();
    let scanned = ctx.scanned();
    ctx.flush();
    AddScanOutcome {
        tracks,
        cancelled,
        scanned,
        total,
    }
}

/// Counts the audio files a full scan will tick (sources are walked the same
/// way as `scan_sources`, so excluded/duplicate sources count the same).
fn count_audio_files(sources: &[String]) -> usize {
    let mut total = 0usize;
    for source in sources {
        let Ok(canonical) = fs::canonicalize(source) else {
            continue;
        };
        if canonical.is_dir() {
            total += WalkDir::new(&canonical)
                .follow_links(false)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_file() && is_audio_file(entry.path()))
                .count();
        } else if is_audio_file(&canonical) {
            total += 1;
        }
    }
    total
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PositionUpdate {
    pub position_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TickResult {
    /// Present when something other than playback position/spectrum changed.
    pub state: Option<PlayerState>,
    /// Present when the UI should re-anchor its position clock.
    pub position: Option<PositionUpdate>,
    /// Present while the visualizer is active and audio is playing.
    pub spectrum: Option<[f32; SPECTRUM_BANDS]>,
    /// Present while the visualizer is active and audio is playing:
    /// `[left, right]` RMS meter levels (0..=1) for LED VU widgets.
    pub levels: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    volume: Option<f32>,
    sources: Vec<String>,
    /// Library-only sources (dropped on the library pane / added via Options):
    /// scanned into the library sidebar but never auto-added to the playlist.
    #[serde(default)]
    library_only_sources: Vec<String>,
    /// Explicit playlist-only track paths (dropped on playlist / played from
    /// library-only sources); persisted separately from library sources.
    #[serde(default)]
    playlist_extras: Vec<String>,
    /// Lower-cased library track paths removed from the library sidebar via
    /// list-only deletion (files stay on disk, playlist is unaffected).
    #[serde(default)]
    excluded_library_tracks: Vec<String>,
    /// Lower-cased library folder keys removed from the library sidebar via
    /// list-only folder deletion (files stay on disk, playlist is unaffected).
    #[serde(default)]
    excluded_library_folders: Vec<String>,
    /// Lower-cased track paths removed from the playlist; skipped on restore.
    excluded_tracks: Vec<String>,
    /// Saved queue order (absolute paths) so manual reordering survives restarts.
    track_order: Vec<String>,
    repeat_mode: RepeatMode,
    shuffle: bool,
    eq_enabled: bool,
    eq_gains: [f32; EQ_BANDS],
    playlist_view: PlaylistView,
    /// Left library pane presentation: list | grid | thumbnailTracks.
    library_view: LibraryView,
    /// Left library pane width in CSS pixels (MIN_LIBRARY_WIDTH..=MAX_LIBRARY_WIDTH).
    library_width: f32,
    /// Reusable named search queries ("smart playlists").
    smart_playlists: Vec<SmartPlaylist>,
    /// Remembered M3U playlist files (most recent first; missing files pruned).
    #[serde(default)]
    m3u_paths: Vec<String>,
    /// User-defined container templates saved from the skin maker.
    custom_templates: Vec<CustomTemplate>,
    skin: String,
    /// Enabled DSP plugin ids in processing order.
    plugins_enabled: Vec<String>,
    /// Active visualizer plugin id (None = built-in spectrum bars).
    active_visualizer: Option<String>,
    /// Enabled declarative "action" plugins (e.g. album-cover-finder).
    action_plugins_enabled: Vec<String>,
    /// Last selected AIMP analog VU meter skin id (for the vumeter plugin).
    vumeter_skin: Option<String>,
    /// Stored DSP parameter values: plugin id -> param id -> value.
    plugin_params: BTreeMap<String, BTreeMap<String, f32>>,
    /// ReplayGain mode: off | track | album.
    replay_gain: ReplayGainMode,
    /// Watch configured source folders and rescan on changes (default on).
    watch_folders: bool,
    /// Appearance of the library and playlist panes (sizes, colors, thumbnail scale).
    appearance: Appearance,
    /// Closing the window keeps the app alive in the tray (default on).
    close_to_tray: bool,
    /// Per-track custom row background colors keyed by `Track.id` (`#rrggbb`).
    track_colors: BTreeMap<String, String>,
    /// Confirm before deleting a song/folder (default on).
    confirm_delete: bool,
    /// Move deleted files to the Windows Recycle Bin (default off = list-only).
    delete_to_trash: bool,
    /// Hide the library sidebar / playlist panel (legacy fields kept in sync
    /// with the `layout` tree for older settings and snapshots).
    library_hidden: bool,
    playlist_hidden: bool,
    /// Versioned panel layout tree; `None` in settings written before layouts.
    layout: Option<LayoutConfig>,
    /// Independent folder order for the library sidebar (not synced with the
    /// playlist queue / `track_order`).
    library_folder_order: Vec<String>,
    /// Independent per-folder track order for the library sidebar (canonical
    /// paths, not synced with the playlist queue / `track_order`).
    library_track_order: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: None,
            sources: Vec::new(),
            library_only_sources: Vec::new(),
            playlist_extras: Vec::new(),
            excluded_library_tracks: Vec::new(),
            excluded_library_folders: Vec::new(),
            excluded_tracks: Vec::new(),
            track_order: Vec::new(),
            repeat_mode: RepeatMode::Off,
            shuffle: false,
            eq_enabled: false,
            eq_gains: [0.0; EQ_BANDS],
            playlist_view: PlaylistView::List,
            library_view: LibraryView::List,
            library_width: DEFAULT_LIBRARY_WIDTH,
            smart_playlists: Vec::new(),
            m3u_paths: Vec::new(),
            custom_templates: Vec::new(),
            skin: skins::DEFAULT_SKIN_ID.to_string(),
            plugins_enabled: Vec::new(),
            active_visualizer: None,
            action_plugins_enabled: Vec::new(),
            vumeter_skin: None,
            plugin_params: BTreeMap::new(),
            replay_gain: ReplayGainMode::Off,
            watch_folders: true,
            appearance: Appearance::default(),
            close_to_tray: true,
            track_colors: BTreeMap::new(),
            confirm_delete: true,
            delete_to_trash: false,
            library_hidden: false,
            playlist_hidden: false,
            layout: None,
            library_folder_order: Vec::new(),
            library_track_order: Vec::new(),
        }
    }
}

/// Chooses ReplayGain tags according to the active mode and converts them into
/// a safe linear gain (channel math lives in `audio_core::replaygain`).
pub fn replaygain_gain_for_mode(
    mode: ReplayGainMode,
    track_gain: Option<f32>,
    track_peak: Option<f32>,
    album_gain: Option<f32>,
    album_peak: Option<f32>,
) -> f32 {
    match mode {
        ReplayGainMode::Off => 1.0,
        ReplayGainMode::Track => replaygain::linear_gain(track_gain, track_peak),
        ReplayGainMode::Album => {
            if album_gain.is_some() {
                replaygain::linear_gain(album_gain, album_peak)
            } else {
                replaygain::linear_gain(track_gain, track_peak)
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingAdvance {
    from_serial: u64,
    next_serial: u64,
    next_index: usize,
    boundary_frames: Option<u64>,
}

pub struct AppCore {
    engine: AudioEngine,
    config_path: Option<PathBuf>,
    /// App data folder holding user plugins (stays in AppData in portable mode).
    data_dir: Option<PathBuf>,
    /// Folder holding user skins (`<id>/skin.json`). The Tauri host points this
    /// at `<exe dir>/skins` so skin makers can find/edit files next to the app.
    skins_dir: Option<PathBuf>,
    /// True when config_path/index live next to the executable.
    portable: bool,
    /// SQLite metadata cache next to settings.json (best-effort; None if unavailable).
    index: Option<LibraryIndex>,
    settings: Settings,
    /// Library catalog scanned from `settings.sources` (library pane data).
    library: Vec<Track>,
    /// Playlist queue (independent persistence and ordering from the library).
    queue: Vec<Track>,
    current_index: Option<usize>,
    status: PlaybackStatus,
    serial: u64,
    error: Option<String>,
    state_dirty: bool,
    last_position: Option<PositionUpdate>,
    repeat_mode: RepeatMode,
    shuffle: bool,
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
    eq_enabled: bool,
    eq_gains: [f32; EQ_BANDS],
    spectrum_active: bool,
    playlist_view: PlaylistView,
    library_view: LibraryView,
    library_width: f32,
    layout: LayoutConfig,
    appearance: Appearance,
    close_to_tray: bool,
    track_colors: BTreeMap<String, String>,
    confirm_delete: bool,
    delete_to_trash: bool,
    active_skin: String,
    plugin_host: PluginHost,
    replay_gain: ReplayGainMode,
    pending_advance: Option<PendingAdvance>,
    serial_seq: u64,
    /// Incremented on every `state()` snapshot (guards the UI against stale events).
    state_seq: Cell<u64>,
    /// True until the deferred initial library scan has been applied.
    scanning: bool,
    /// Progress of the running background scan (None when not scanning).
    scan_progress: Option<ScanProgress>,
}

impl AppCore {
    /// Creates the core and restores the library immediately (blocking; used by
    /// tests and tools that need a ready queue).
    pub fn new(config_path: Option<PathBuf>) -> Result<Self, String> {
        Self::create(config_path, false, false, None, None)
    }

    /// Creates the core without scanning sources: the queue starts empty and
    /// `PlayerState.scanning` is true. Call [`Self::begin_scan`],
    /// [`run_background_scan`] on a worker thread, then
    /// [`Self::finish_background_scan`] to populate the queue while keeping the
    /// UI responsive (used by the Tauri host).
    pub fn new_deferred(config_path: Option<PathBuf>) -> Result<Self, String> {
        Self::create(config_path, true, false, None, None)
    }

    /// Creates the core with an explicit app-data folder (user skins/plugins)
    /// and portable-storage flag (settings + library index next to the exe).
    pub fn new_with_storage(
        config_path: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        portable: bool,
    ) -> Result<Self, String> {
        Self::create(config_path, false, portable, data_dir, None)
    }

    /// Deferred variant of [`Self::new_with_storage`] used by the Tauri host.
    pub fn new_deferred_with_storage(
        config_path: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        portable: bool,
    ) -> Result<Self, String> {
        Self::create(config_path, true, portable, data_dir, None)
    }

    /// Deferred host variant with an explicit user-skin folder (the Tauri app
    /// passes `<executable dir>/skins`). Plugins still live in `data_dir`.
    pub fn new_deferred_with_storage_and_skins(
        config_path: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        portable: bool,
        skins_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        Self::create(config_path, true, portable, data_dir, skins_dir)
    }

    fn create(
        config_path: Option<PathBuf>,
        defer_scan: bool,
        portable: bool,
        data_dir: Option<PathBuf>,
        skins_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let data_dir = data_dir
            .or_else(|| config_path.as_ref().and_then(|path| path.parent().map(Path::to_path_buf)));
        let skins_dir = skins_dir.or_else(|| data_dir.as_ref().map(|dir| dir.join("skins")));
        let mut settings = config_path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| {
                // Tolerate a UTF-8 BOM from hand-edited (Notepad/PowerShell)
                // settings files; serde_json rejects it as a syntax error.
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                serde_json::from_str::<Settings>(text).ok()
            })
            .unwrap_or_default();
        settings.appearance = settings.appearance.sanitized();
        settings.track_colors = sanitize_track_colors(settings.track_colors);

        // Resolve the versioned layout tree before the audio engine starts.
        // Settings written before layouts existed migrate from the legacy
        // libraryWidth / libraryHidden / playlistHidden fields.
        let legacy_before = (
            settings.library_width,
            settings.library_hidden,
            settings.playlist_hidden,
        );
        let legacy_layout = LayoutConfig::default_layout(
            settings.library_width,
            settings.library_hidden,
            settings.playlist_hidden,
        );
        let (layout, layout_dirty) = match settings.layout.take() {
            Some(stored) => {
                let original = stored.clone();
                match stored.normalized() {
                    Ok(normalized) => {
                        let changed = normalized != original;
                        (normalized, changed)
                    }
                    Err(_) => (legacy_layout, true),
                }
            }
            None => (legacy_layout, true),
        };
        settings.layout = Some(layout.clone());
        if let Some(width) = layout.library_width() {
            settings.library_width = width;
        }
        settings.library_hidden = layout.panel_hidden(PanelId::Library);
        settings.playlist_hidden = layout.panel_hidden(PanelId::Playlist);
        let layout_migrated = layout_dirty
            || legacy_before
                != (
                    settings.library_width,
                    settings.library_hidden,
                    settings.playlist_hidden,
                );

        let engine = AudioEngine::new().map_err(|e| e.to_string())?;
        let plugin_host = PluginHost::new()
            .map_err(|error| format!("플러그인 호스트 초기화 실패: {}", error.0))?;
        let index = config_path
            .as_ref()
            .and_then(|path| LibraryIndex::open_default(path));
        let volume = settings.volume.unwrap_or(0.7).clamp(0.0, 1.0);
        let eq_enabled = settings.eq_enabled;
        let eq_gains = settings
            .eq_gains
            .map(|gain| gain.clamp(-EQ_GAIN_LIMIT_DB, EQ_GAIN_LIMIT_DB));
        let repeat_mode = settings.repeat_mode;
        let shuffle = settings.shuffle;
        let playlist_view = settings.playlist_view;
        let library_view = settings.library_view;
        let library_width = clamp_library_width(settings.library_width);
        let appearance = settings.appearance.clone();
        let close_to_tray = settings.close_to_tray;
        let track_colors = settings.track_colors.clone();
        let confirm_delete = settings.confirm_delete;
        let delete_to_trash = settings.delete_to_trash;
        let replay_gain = settings.replay_gain;
        let mut active_skin = settings.skin.clone();
        if active_skin != skins::DEFAULT_SKIN_ID
            && skins::load_bundle(skins_dir.as_deref(), &active_skin).is_err()
        {
            // Stored skin was removed or became invalid: fall back to the Modern UI.
            active_skin = skins::DEFAULT_SKIN_ID.to_string();
        }

        engine.set_volume(volume);
        engine.set_eq_enabled(eq_enabled);
        engine.set_eq_gains(eq_gains);
        engine.set_spectrum_active(false);

        let mut core = Self {
            engine,
            config_path,
            data_dir,
            skins_dir,
            portable,
            index,
            settings,
            library: Vec::new(),
            queue: Vec::new(),
            current_index: None,
            status: PlaybackStatus::Stopped,
            serial: 0,
            error: None,
            state_dirty: true,
            last_position: None,
            repeat_mode,
            shuffle,
            shuffle_order: Vec::new(),
            shuffle_pos: 0,
            eq_enabled,
            eq_gains,
            spectrum_active: false,
            playlist_view,
            library_view,
            library_width,
            layout: layout.clone(),
            appearance,
            close_to_tray,
            track_colors,
            confirm_delete,
            delete_to_trash,
            active_skin,
            plugin_host,
            replay_gain,
            pending_advance: None,
            serial_seq: 0,
            state_seq: Cell::new(0),
            scanning: defer_scan,
            scan_progress: None,
        };
        core.settings.volume = Some(volume);
        core.settings.replay_gain = replay_gain;
        core.settings.eq_enabled = eq_enabled;
        core.settings.eq_gains = eq_gains;
        core.settings.skin = core.active_skin.clone();

        // Forget remembered M3U files that no longer exist on disk.
        let existing_m3u = core.existing_m3u_paths();
        let m3u_pruned = existing_m3u != core.settings.m3u_paths;
        core.settings.m3u_paths = existing_m3u;

        // Restore previously added folders / files, honoring removed tracks and
        // the saved manual queue order. (No settings writes during restore.)
        // Deferred cores leave the queue empty; the host fills it via
        // `begin_scan` / `run_background_scan` / `finish_background_scan`.
        if !defer_scan {
            let excluded: HashSet<String> = core
                .settings
                .excluded_tracks
                .iter()
                .map(|path| path.to_lowercase())
                .collect();
            let library = {
                let mut ctx = ScanContext::new(core.index.as_mut());
                let tracks = scan_sources(&core.settings.sources, &mut ctx);
                ctx.flush();
                let keep: HashSet<String> = tracks
                    .iter()
                    .map(|track| track.path.to_lowercase())
                    .collect();
                ctx.retain(&keep);
                tracks
            };
            let library = core.filter_library_exclusions(library);
            let library = Self::sort_library_tracks(&library, &core.settings.library_track_order);
            core.queue = build_queue_tracks(
                &library,
                &core.settings.library_only_sources,
                &core.settings.playlist_extras,
                &core.settings.sources,
                &excluded,
                &core.settings.track_order,
                core.index.as_mut(),
            );
            core.library = library;
        }
        core.error = None;
        if core.shuffle && core.shuffle_order.len() != core.queue.len() {
            core.shuffle_order = shuffled_order(core.queue.len(), core.current_index);
            core.shuffle_pos = 0;
        }

        // Prune plugin ids that no longer exist (by kind), then build the DSP chain.
        let discovered = plugins::discover_plugins(core.plugins_dir().as_deref());
        let dsp_ids: HashSet<&str> = discovered
            .iter()
            .filter(|plugin| plugin.manifest.kind == "dsp")
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        let visualizer_ids: HashSet<&str> = discovered
            .iter()
            .filter(|plugin| {
                plugin.manifest.kind == "visualizer" || plugin.manifest.kind == "vumeter"
            })
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        let action_ids: HashSet<&str> = discovered
            .iter()
            .filter(|plugin| {
                plugin.manifest.kind == "action" || plugin.manifest.kind == "tool"
            })
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        core.settings
            .plugins_enabled
            .retain(|id| dsp_ids.contains(id.as_str()));
        if core
            .settings
            .active_visualizer
            .as_deref()
            .is_some_and(|id| !visualizer_ids.contains(id))
        {
            core.settings.active_visualizer = None;
        }
        core.settings
            .action_plugins_enabled
            .retain(|id| action_ids.contains(id.as_str()));
        if let Err(error) = core.rebuild_plugins() {
            core.error = Some(error);
        }
        // Snapshot the initial library folder order independently from the
        // playlist queue so later playlist reorders never move library folders.
        if !core.queue.is_empty() {
            let effective = core.effective_library_folder_order();
            if core.settings.library_folder_order != effective {
                core.settings.library_folder_order = effective;
                core.save_settings();
            }
        }
        // Snapshot the effective per-folder library track order independently
        // from the playlist queue's track_order.
        if !core.library.is_empty() {
            let effective: Vec<String> = core
                .library
                .iter()
                .map(|track| track.path.clone())
                .collect();
            if core.settings.library_track_order != effective {
                core.settings.library_track_order = effective;
                core.save_settings();
            }
        }
        if layout_migrated || m3u_pruned {
            // Persist migrated/normalized settings (layout, pruned M3U list) right away.
            core.save_settings();
        }
        core.state_dirty = true;

        Ok(core)
    }

    pub fn state(&self) -> PlayerState {
        let state_seq = self.state_seq.get() + 1;
        self.state_seq.set(state_seq);
        PlayerState {
            state_seq,
            scanning: self.scanning,
            scan_progress: self.scan_progress,
            status: self.status,
            current_track: self.current_index.and_then(|i| self.queue.get(i).cloned()),
            current_index: self.current_index,
            queue: self.queue.clone(),
            library_tracks: self.library.clone(),
            volume: self.engine.volume(),
            sources: self.settings.sources.clone(),
            error: self.error.clone(),
            repeat_mode: self.repeat_mode,
            shuffle: self.shuffle,
            eq_enabled: self.eq_enabled,
            eq_gains: self.eq_gains,
            playlist_view: self.playlist_view,
            library_view: self.library_view,
            library_width: self.library_width,
            smart_playlists: self.settings.smart_playlists.clone(),
            m3u_paths: self.settings.m3u_paths.clone(),
            custom_templates: self.settings.custom_templates.clone(),
            active_skin: self.active_skin.clone(),
            skins: skins::list_skins(self.skins_dir().as_deref()),
            plugins: self.list_plugins(),
            active_visualizer: self.settings.active_visualizer.clone(),
            replay_gain: self.replay_gain,
            watch_folders: self.settings.watch_folders,
            appearance: self.appearance.clone(),
            close_to_tray: self.close_to_tray,
            track_colors: self.track_colors.clone(),
            portable: self.portable,
            storage_dir: self
                .config_path
                .as_ref()
                .and_then(|path| path.parent())
                .map(|dir| dir.to_string_lossy().to_string()),
            confirm_delete: self.confirm_delete,
            delete_to_trash: self.delete_to_trash,
            library_hidden: self.layout.panel_hidden(PanelId::Library),
            playlist_hidden: self.layout.panel_hidden(PanelId::Playlist),
            layout: self.layout.clone(),
            library_folder_order: self.effective_library_folder_order(),
        }
    }

    /// True when `track` is hidden from the library by a persisted list-only
    /// library deletion (exact track path or its folder group key).
    fn library_track_excluded(
        &self,
        track: &Track,
        excluded_tracks: &HashSet<String>,
        excluded_folders: &HashSet<String>,
    ) -> bool {
        track_in_library_exclusions(track, excluded_tracks, excluded_folders)
    }

    /// Removes tracks hidden by persisted list-only library deletions.
    fn filter_library_exclusions(&self, tracks: Vec<Track>) -> Vec<Track> {
        if self.settings.excluded_library_tracks.is_empty()
            && self.settings.excluded_library_folders.is_empty()
        {
            return tracks;
        }
        let excluded_tracks: HashSet<String> = self
            .settings
            .excluded_library_tracks
            .iter()
            .map(|path| comparable_path(path))
            .collect();
        let excluded_folders: HashSet<String> = self
            .settings
            .excluded_library_folders
            .iter()
            .map(|path| comparable_path(path))
            .collect();
        tracks
            .into_iter()
            .filter(|track| {
                !self.library_track_excluded(track, &excluded_tracks, &excluded_folders)
            })
            .collect()
    }

    fn skins_dir(&self) -> Option<PathBuf> {
        self.skins_dir.clone()
    }

    fn plugins_dir(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|dir| dir.join("plugins"))
    }

    pub fn list_plugins(&self) -> Vec<PluginInfo> {
        plugins::discover_plugins(self.plugins_dir().as_deref())
            .into_iter()
            .map(|plugin| {
                let enabled = match plugin.manifest.kind.as_str() {
                    "dsp" => self
                        .settings
                        .plugins_enabled
                        .iter()
                        .any(|id| id == &plugin.manifest.id),
                    "visualizer" | "vumeter" => {
                        self.settings.active_visualizer.as_deref()
                            == Some(plugin.manifest.id.as_str())
                    }
                    "action" | "tool" => self
                        .settings
                        .action_plugins_enabled
                        .iter()
                        .any(|id| id == &plugin.manifest.id),
                    _ => false,
                };
                let stored = self.settings.plugin_params.get(&plugin.manifest.id);
                plugins::plugin_info(&plugin, enabled, stored)
            })
            .collect()
    }

    /// JS entry source of an installed `tool` plugin (used to run its
    /// declarative pages). Hidden/built-in tools are not supported yet.
    pub fn plugin_script(&self, id: &str) -> Result<String, String> {
        let discovered = plugins::discover_plugins(self.plugins_dir().as_deref());
        let plugin = discovered
            .iter()
            .find(|plugin| plugin.manifest.id == id)
            .ok_or_else(|| format!("플러그인을 찾을 수 없습니다: {id}"))?;
        if plugin.manifest.kind != "tool" {
            return Err(format!("tool 플러그인이 아닙니다: {id}"));
        }
        plugin.js_source()
    }

    /// Installs a downloaded user plugin package (`relative path -> bytes`)
    /// into `<data>/plugins/<id>/`, replacing an existing user plugin with the
    /// same id. Requires `expected_id` (the gallery index id) to match the
    /// package's `plugin.json` id; built-in ids and unsafe paths are rejected.
    pub fn install_user_plugin(
        &mut self,
        expected_id: &str,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<PluginManifest, String> {
        let dir = self
            .plugins_dir()
            .ok_or_else(|| "플러그인 폴더를 찾을 수 없습니다".to_string())?;
        let manifest = plugins::install_user_plugin_files(&dir, expected_id, files)?;
        // An updated DSP plugin may already be enabled: rebuild the chain so
        // the engine runs the new module instead of the replaced bytes.
        if self
            .settings
            .plugins_enabled
            .iter()
            .any(|id| id == &manifest.id)
        {
            if let Err(error) = self.rebuild_plugins() {
                self.error = Some(error);
            }
        }
        Ok(manifest)
    }

    /// Removes an installed user plugin folder and prunes its persisted state
    /// (DSP enabled list, active visualizer, action enable list, parameters),
    /// rebuilding the DSP chain. Built-in plugins cannot be removed.
    pub fn remove_user_plugin(&mut self, id: &str) -> Result<(), String> {
        let dir = self
            .plugins_dir()
            .ok_or_else(|| "플러그인 폴더를 찾을 수 없습니다".to_string())?;
        plugins::remove_user_plugin_dir(&dir, id)?;
        self.settings.plugins_enabled.retain(|item| item != id);
        if self.settings.active_visualizer.as_deref() == Some(id) {
            self.settings.active_visualizer = None;
        }
        self.settings.action_plugins_enabled.retain(|item| item != id);
        self.settings.plugin_params.remove(id);
        if let Err(error) = self.rebuild_plugins() {
            self.error = Some(error);
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    fn rebuild_plugins(&mut self) -> Result<(), String> {
        let discovered = plugins::discover_plugins(self.plugins_dir().as_deref());
        let mut instances = Vec::new();
        let mut errors = Vec::new();
        for id in self.settings.plugins_enabled.clone() {
            let Some(plugin) = discovered
                .iter()
                .find(|plugin| plugin.manifest.id == id)
            else {
                errors.push(format!("플러그인을 찾을 수 없습니다: {id}"));
                continue;
            };
            match plugins::load_instance(&self.plugin_host, plugin) {
                Ok(mut instance) => {
                    let values =
                        plugins::param_values(plugin, self.settings.plugin_params.get(&id));
                    match instance.apply_params(&values) {
                        Ok(()) => instances.push(instance),
                        Err(error) => errors.push(format!(
                            "{}: 파라미터 초기화 실패: {}",
                            plugin.manifest.name, error.0
                        )),
                    }
                }
                Err(error) => errors.push(error),
            }
        }
        self.engine.set_plugins(instances);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join(" / "))
        }
    }

    /// Enables/disables a DSP plugin (validates load + ABI + params first) or
    /// activates/deactivates a visualizer plugin (at most one active).
    pub fn set_plugin_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        let discovered = plugins::discover_plugins(self.plugins_dir().as_deref());
        let Some(plugin) = discovered
            .iter()
            .find(|plugin| plugin.manifest.id == id)
        else {
            return Err(format!("플러그인을 찾을 수 없습니다: {id}"));
        };

        if plugin.manifest.kind == "visualizer" || plugin.manifest.kind == "vumeter" {
            if enabled {
                self.settings.active_visualizer = Some(id.to_string());
            } else if self.settings.active_visualizer.as_deref() == Some(id) {
                self.settings.active_visualizer = None;
            }
            self.state_dirty = true;
            self.save_settings();
            return Ok(());
        }
        if plugin.manifest.kind == "action" || plugin.manifest.kind == "tool" {
            if enabled {
                if !self
                    .settings
                    .action_plugins_enabled
                    .iter()
                    .any(|item| item == id)
                {
                    self.settings.action_plugins_enabled.push(id.to_string());
                }
            } else {
                self.settings
                    .action_plugins_enabled
                    .retain(|item| item != id);
            }
            self.state_dirty = true;
            self.save_settings();
            return Ok(());
        }

        if enabled {
            let mut instance = plugins::load_instance(&self.plugin_host, plugin)?;
            let values = plugins::param_values(plugin, self.settings.plugin_params.get(id));
            instance.apply_params(&values).map_err(|error| {
                format!(
                    "플러그인 '{}' 파라미터 초기화 실패: {}",
                    plugin.manifest.name, error.0
                )
            })?;
            if !self.settings.plugins_enabled.iter().any(|item| item == id) {
                self.settings.plugins_enabled.push(id.to_string());
            }
        } else {
            self.settings.plugins_enabled.retain(|item| item != id);
        }

        let result = self.rebuild_plugins();
        self.state_dirty = true;
        self.save_settings();
        result
    }

    /// Updates one DSP parameter: clamps to the manifest range, persists it and
    /// pushes it into the live plugin chain when the plugin is enabled.
    pub fn set_plugin_param(
        &mut self,
        plugin_id: &str,
        param_id: &str,
        value: f32,
    ) -> Result<(), String> {
        let discovered = plugins::discover_plugins(self.plugins_dir().as_deref());
        let Some(plugin) = discovered.iter().find(|plugin| plugin.manifest.id == plugin_id)
        else {
            return Err(format!("플러그인을 찾을 수 없습니다: {plugin_id}"));
        };
        if plugin.manifest.kind != "dsp" {
            return Err("시각화 플러그인에는 파라미터가 없습니다".to_string());
        }
        let Some(param_index) = plugin.manifest.params.iter().position(|spec| spec.id == param_id)
        else {
            return Err(format!("파라미터를 찾을 수 없습니다: {param_id}"));
        };
        let spec = &plugin.manifest.params[param_index];
        let clamped = if value.is_finite() {
            value.clamp(spec.min, spec.max)
        } else {
            spec.default
        };

        self.settings
            .plugin_params
            .entry(plugin_id.to_string())
            .or_default()
            .insert(param_id.to_string(), clamped);

        let mut apply_error = None;
        if let Some(chain_index) = self
            .settings
            .plugins_enabled
            .iter()
            .position(|id| id == plugin_id)
        {
            if let Err(error) = self.engine.set_plugin_param(chain_index, param_index, clamped) {
                apply_error = Some(error);
            }
        }

        self.state_dirty = true;
        self.save_settings();
        if let Some(error) = apply_error {
            self.error = Some(format!("파라미터 적용 실패: {error}"));
            return Err(error);
        }
        Ok(())
    }

    /// Returns the JS source of a visualizer plugin (executed in a Web Worker).
    pub fn get_visualizer_script(&self, id: &str) -> Result<String, String> {
        let discovered = plugins::discover_plugins(self.plugins_dir().as_deref());
        let plugin = discovered
            .iter()
            .find(|plugin| plugin.manifest.id == id && plugin.manifest.kind == "visualizer")
            .ok_or_else(|| format!("시각화 플러그인을 찾을 수 없습니다: {id}"))?;
        plugin.js_source()
    }

    /// True when an enabled action plugin provides the album cover finder.
    pub fn cover_finder_enabled(&self) -> bool {
        plugins::discover_plugins(self.plugins_dir().as_deref())
            .iter()
            .any(|plugin| {
                plugin.manifest.kind == "action"
                    && plugin.manifest.action.as_deref() == Some(plugins::ACTION_COVER_FINDER)
                    && self
                        .settings
                        .action_plugins_enabled
                        .iter()
                        .any(|id| id == &plugin.manifest.id)
            })
    }

    /// Builds the network query for one queued track. Call off-lock network
    /// work separately via [`cover_finder::fetch_cover`], then apply the result
    /// with [`Self::apply_downloaded_cover`].
    pub fn cover_query_for_track(&self, track_id: &str) -> Result<CoverQuery, String> {
        if !self.cover_finder_enabled() {
            return Err(
                "앨범 커버 찾기 플러그인이 꺼져 있습니다. 플러그인에서 '앨범 커버 찾기'를 켜세요."
                    .to_string(),
            );
        }
        let track = self
            .queue
            .iter()
            .chain(self.library.iter())
            .find(|track| track.id == track_id)
            .ok_or_else(|| "재생목록 또는 라이브러리에서 곡을 찾을 수 없습니다.".to_string())?;
        let folder = if track.folder_key.trim().is_empty() {
            Path::new(&track.path)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(&track.folder_key))
        } else {
            PathBuf::from(&track.folder_key)
        };
        let folder_name = folder
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_string();
        Ok(CoverQuery {
            track_id: track.id.clone(),
            folder,
            title: track.title.clone(),
            artist: track.artist.clone().unwrap_or_default(),
            album: track.album.clone().unwrap_or_default(),
            folder_name,
        })
    }

    /// Saves downloaded cover art into the track's folder, refreshes cover
    /// paths for affected queue tracks (nearest-cover rules preserved) and marks
    /// state dirty so the UI updates immediately.
    pub fn apply_downloaded_cover(
        &mut self,
        query: &CoverQuery,
        downloaded: DownloadedCover,
    ) -> Result<CoverResult, String> {
        if !self.cover_finder_enabled() {
            return Err(
                "앨범 커버 찾기 플러그인이 꺼져 있습니다. 플러그인에서 '앨범 커버 찾기'를 켜세요."
                    .to_string(),
            );
        }
        if !self.queue.iter().any(|track| track.id == query.track_id)
            && !self.library.iter().any(|track| track.id == query.track_id)
        {
            return Err("곡이 재생목록과 라이브러리에서 사라졌습니다.".to_string());
        }
        let saved_path = cover_finder::save_cover_bytes(&query.folder, &downloaded.bytes)?;
        let saved_string = saved_path.to_string_lossy().to_string();
        let target_lower = clean_lower(&query.folder);
        let sources = SourceEntry::collect(&self.settings.sources);
        let mut cover_dirs = HashSet::new();
        cover_dirs.insert(target_lower.clone());
        let _ = refresh_affected_covers(&mut self.queue, &cover_dirs, &sources);
        let _ = refresh_affected_covers(&mut self.library, &cover_dirs, &sources);

        let saved_lower = saved_string.to_lowercase();
        let mut applied_ids: HashSet<String> = HashSet::new();
        for track in &mut self.queue {
            let folder_lower = clean_lower(Path::new(&track.folder_key));
            if is_within(&folder_lower, &target_lower)
                && track
                    .cover_path
                    .as_deref()
                    .is_some_and(|path| path.to_lowercase() == saved_lower)
            {
                applied_ids.insert(track.id.clone());
            }
        }
        for track in &mut self.library {
            let folder_lower = clean_lower(Path::new(&track.folder_key));
            if is_within(&folder_lower, &target_lower)
                && track
                    .cover_path
                    .as_deref()
                    .is_some_and(|path| path.to_lowercase() == saved_lower)
            {
                applied_ids.insert(track.id.clone());
            }
        }
        if applied_ids.is_empty() {
            for track in &mut self.queue {
                if clean_lower(Path::new(&track.folder_key)) == target_lower {
                    track.cover_path = Some(saved_string.clone());
                    applied_ids.insert(track.id.clone());
                }
            }
            for track in &mut self.library {
                if clean_lower(Path::new(&track.folder_key)) == target_lower {
                    track.cover_path = Some(saved_string.clone());
                    applied_ids.insert(track.id.clone());
                }
            }
        }
        let applied = applied_ids.len();

        self.state_dirty = true;
        self.error = None;
        Ok(CoverResult {
            track_id: query.track_id.clone(),
            cover_path: saved_string,
            matched_album: downloaded.matched_album,
            matched_artist: downloaded.matched_artist,
            provider: downloaded.provider,
            updated_tracks: applied,
        })
    }

    fn ensure_vumeter_plugin(&self, plugin_id: &str) -> Result<(), String> {
        let found = plugins::discover_plugins(self.plugins_dir().as_deref())
            .into_iter()
            .any(|plugin| plugin.manifest.id == plugin_id && plugin.manifest.kind == "vumeter");
        if found {
            Ok(())
        } else {
            Err(format!("VU 미터 플러그인을 찾을 수 없습니다: {plugin_id}"))
        }
    }

    /// Lists analog VU meter skins (built-in meter1/meter2 plus `.zip`/folder
    /// skins in `<plugins>/vumeter/`) and returns the saved/first skin bundle.
    pub fn get_vumeter_skins(&self, plugin_id: &str) -> Result<VuMeterSkinsResponse, String> {
        self.ensure_vumeter_plugin(plugin_id)?;
        let plugins_dir = self.plugins_dir();
        let skins = vumeter::list_skins(plugins_dir.as_deref());
        if skins.is_empty() {
            return Err(
                "VU 미터 스킨이 없습니다. plugins/vumeter 폴더에 AIMP VU 스킨(.zip 또는 폴더)을 넣으세요."
                    .to_string(),
            );
        }
        let saved = self.settings.vumeter_skin.as_deref();
        let mut candidates: Vec<&VuMeterSkinInfo> = skins.iter().collect();
        if let Some(saved) = saved {
            let saved_lower = saved.to_ascii_lowercase();
            if let Some(index) = candidates
                .iter()
                .position(|info| info.id.eq_ignore_ascii_case(&saved_lower))
            {
                let chosen = candidates.remove(index);
                candidates.insert(0, chosen);
            }
        }
        let mut last_error: Option<String> = None;
        for info in candidates {
            match vumeter::load_skin(plugins_dir.as_deref(), &info.id) {
                Ok(bundle) => {
                    return Ok(VuMeterSkinsResponse {
                        active_skin: bundle.id.clone(),
                        bundle,
                        skins,
                    });
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| "VU 미터 스킨을 불러오지 못했습니다.".to_string()))
    }

    /// Validates and selects an analog VU meter skin, persists the choice, and
    /// returns its image/config bundle.
    pub fn set_vumeter_skin(
        &mut self,
        plugin_id: &str,
        skin_id: &str,
    ) -> Result<VuMeterSkinBundle, String> {
        self.ensure_vumeter_plugin(plugin_id)?;
        let plugins_dir = self.plugins_dir();
        let wanted = skin_id.to_ascii_lowercase();
        let skins = vumeter::list_skins(plugins_dir.as_deref());
        if !skins.iter().any(|info| info.id == wanted) {
            return Err(format!("VU 미터 스킨을 찾을 수 없습니다: {skin_id}"));
        }
        let bundle = vumeter::load_skin(plugins_dir.as_deref(), &wanted)?;
        self.settings.vumeter_skin = Some(bundle.id.clone());
        self.save_settings();
        Ok(bundle)
    }

    /// Validates the skin (existence, schema, assets) and activates it.
    pub fn set_skin(&mut self, id: &str) -> Result<(), String> {        if id != skins::DEFAULT_SKIN_ID {
            skins::load_bundle(self.skins_dir().as_deref(), id)?;
        }
        self.active_skin = id.to_string();
        self.settings.skin = id.to_string();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Returns the active skin with all assets as data URLs (None for "default").
    pub fn get_skin_bundle(&self) -> Result<Option<SkinBundle>, String> {
        self.get_skin_bundle_for(&self.active_skin)
    }

    /// Loads any known skin by id (built-in or user) for preview / editing.
    pub fn get_skin_bundle_for(&self, id: &str) -> Result<Option<SkinBundle>, String> {
        skins::load_bundle(self.skins_dir().as_deref(), id)
    }

    /// Validates and saves a user skin written by the skin maker:
    /// `<config>/skins/<id>/skin.json` (canonical JSON) plus the referenced
    /// assets decoded from their base64 data URLs. Built-in ids are reserved.
    pub fn save_user_skin(
        &mut self,
        skin_json: &str,
        assets: &HashMap<String, String>,
    ) -> Result<SkinInfo, String> {
        let skin = skin_core::validate_skin(skin_json, None)
            .map_err(|diagnostics| skins::format_diagnostics(&diagnostics))?;

        if skin.id == skins::DEFAULT_SKIN_ID {
            return Err("'default'는 스킨 id로 사용할 수 없습니다".to_string());
        }
        if skin_core::builtin::all_builtins()
            .iter()
            .any(|(builtin_id, _)| *builtin_id == skin.id)
        {
            return Err(format!(
                "내장 스킨 id '{}'는 사용할 수 없습니다. 새 id를 입력하세요",
                skin.id
            ));
        }

        let skins_dir = self
            .skins_dir()
            .ok_or_else(|| "스킨 폴더를 찾을 수 없습니다".to_string())?;

        // Decode & validate every referenced asset before touching the disk.
        let mut decoded: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        for resource in skin.resources.values() {
            let data_url = assets
                .get(&resource.src)
                .ok_or_else(|| format!("에셋 데이터가 없습니다: {}", resource.src))?;
            let bytes = skin_core::decode_data_url(data_url)
                .map_err(|error| format!("{}: {error}", resource.src))?;
            let relative = Path::new(&resource.src);
            let unsafe_path = relative.is_absolute()
                || relative.components().any(|component| {
                    matches!(
                        component,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                });
            if unsafe_path {
                return Err(format!("안전하지 않은 에셋 경로: {}", resource.src));
            }
            decoded.push((PathBuf::from(&resource.src), bytes));
        }

        let skin_dir = skins_dir.join(&skin.id);
        let existed = skin_dir.exists();
        let write_result = (|| -> Result<(), String> {
            fs::create_dir_all(&skin_dir)
                .map_err(|error| format!("스킨 폴더를 만들 수 없습니다: {error}"))?;
            for (relative, bytes) in &decoded {
                let target = skin_dir.join(relative);
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| format!("에셋 폴더를 만들 수 없습니다: {error}"))?;
                }
                fs::write(&target, bytes)
                    .map_err(|error| format!("에셋을 저장할 수 없습니다: {error}"))?;
            }
            fs::write(skin_dir.join("skin.json"), skin_core::format_skin(&skin))
                .map_err(|error| format!("skin.json을 저장할 수 없습니다: {error}"))?;
            Ok(())
        })();

        if let Err(error) = write_result {
            if !existed {
                let _ = fs::remove_dir_all(&skin_dir);
            }
            return Err(error);
        }

        // Round-trip check: the freshly written skin must load cleanly.
        if let Err(error) = skins::load_bundle(Some(&skins_dir), &skin.id) {
            if !existed {
                let _ = fs::remove_dir_all(&skin_dir);
            }
            return Err(error);
        }

        self.state_dirty = true;
        Ok(SkinInfo {
            id: skin.id.clone(),
            name: skin.name,
            author: skin.author,
            description: skin.description,
            built_in: false,
        })
    }

    /// Deletes a user skin folder by moving it to the Recycle Bin. Built-in
    /// skins are rejected; if the active skin was deleted, the Modern UI
    /// becomes active and settings are persisted.
    pub fn delete_user_skin(&mut self, id: &str) -> Result<bool, String> {
        let id = id.trim();
        if id == skins::DEFAULT_SKIN_ID
            || skin_core::builtin::all_builtins()
                .iter()
                .any(|(builtin_id, _)| *builtin_id == id)
        {
            return Err("내장 스킨은 삭제할 수 없습니다".to_string());
        }
        let safe = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !id.starts_with('-')
            && !id.ends_with('-');
        if !safe {
            return Err(format!("올바르지 않은 스킨 id입니다: {id}"));
        }
        let skins_dir = self
            .skins_dir()
            .ok_or_else(|| "스킨 폴더를 찾을 수 없습니다".to_string())?;
        let skin_dir = skins_dir.join(id);
        if !skin_dir.is_dir() {
            return Err(format!("스킨을 찾을 수 없습니다: {id}"));
        }
        recycle::move_to_recycle_bin(&[skin_dir])?;
        if self.active_skin == id {
            self.active_skin = skins::DEFAULT_SKIN_ID.to_string();
            self.settings.skin = skins::DEFAULT_SKIN_ID.to_string();
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(true)
    }

    /// Adds folders (recursively) and/or supported audio files to the queue.
    /// Already present tracks are skipped; playback state is left untouched.
    /// Re-adding a path also restores tracks that were previously removed from it.
    pub fn add_paths(&mut self, paths: &[String]) -> Result<Vec<Track>, String> {
        self.add_paths_inner(paths, true)
    }

    fn add_paths_inner(
        &mut self,
        paths: &[String],
        clear_excluded: bool,
    ) -> Result<Vec<Track>, String> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }

        let mut scanned: Vec<Track> = Vec::new();
        let mut seen_scanned: HashSet<String> = HashSet::new();
        let mut new_sources = self.settings.sources.clone();
        let mut touched_sources: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut exclusions_changed = false;

        {
            let mut ctx = ScanContext::new(self.index.as_mut());
            for raw in paths {
                let canonical = match fs::canonicalize(raw) {
                    Ok(path) => path,
                    Err(error) => {
                        errors.push(format!("{raw}: {error}"));
                        continue;
                    }
                };
                let is_dir = canonical.is_dir();
                let is_audio = canonical.is_file() && is_audio_file(&canonical);
                if !is_dir && !is_audio {
                    errors.push(format!("{raw}: 폴더 또는 지원되는 오디오 파일이 아닙니다"));
                    continue;
                }

                // Explicitly adding a folder/file clears earlier removals underneath it,
                // so drop/re-adding a folder brings its removed tracks back.
                if clear_excluded {
                    let canonical_lower = canonical.to_string_lossy().to_lowercase();
                    let prefix = format!("{}{}", canonical_lower, std::path::MAIN_SEPARATOR);
                    let before = self.settings.excluded_tracks.len();
                    self.settings.excluded_tracks.retain(|entry| {
                        let lower = entry.to_lowercase();
                        !(lower == canonical_lower || (is_dir && lower.starts_with(&prefix)))
                    });
                    exclusions_changed |= self.settings.excluded_tracks.len() != before;
                    let target_path = comparable_path(&canonical.to_string_lossy());
                    let before_tracks = self.settings.excluded_library_tracks.len();
                    self.settings.excluded_library_tracks.retain(|entry| {
                        !is_within(&comparable_path(entry), &target_path)
                    });
                    let before_folders = self.settings.excluded_library_folders.len();
                    self.settings.excluded_library_folders.retain(|entry| {
                        !is_within(&comparable_path(entry), &target_path)
                    });
                    exclusions_changed |= self.settings.excluded_library_tracks.len() != before_tracks
                        || self.settings.excluded_library_folders.len() != before_folders;
                }

                let candidates: Vec<Track> = if is_dir {
                    scan_source(&canonical, &mut ctx)
                } else {
                    vec![scan_single_file(&canonical, &mut ctx)]
                };
                for track in candidates {
                    if seen_scanned.insert(track.path.to_lowercase()) {
                        scanned.push(track);
                    }
                }

                let source_string = canonical.to_string_lossy().to_string();
                if !new_sources
                    .iter()
                    .any(|source| source.eq_ignore_ascii_case(&source_string))
                {
                    new_sources.push(source_string.clone());
                }
                if !touched_sources
                    .iter()
                    .any(|source| source.eq_ignore_ascii_case(&source_string))
                {
                    touched_sources.push(source_string);
                }
            }
            ctx.flush();
        }

        if scanned.is_empty() && !errors.is_empty() {
            let message = errors.join(" / ");
            self.error = Some(message.clone());
            self.state_dirty = true;
            return Err(message);
        }

        // Legacy combined add (add_paths / M3U): scanned tracks populate the
        // library catalog and are appended to the playlist.
        let mut library_changed = false;
        let mut existing_library: HashSet<String> = self
            .library
            .iter()
            .map(|track| track.path.to_lowercase())
            .collect();
        for track in &scanned {
            if existing_library.insert(track.path.to_lowercase()) {
                self.library.push(track.clone());
                library_changed = true;
            }
        }

        let excluded: HashSet<String> = self
            .settings
            .excluded_tracks
            .iter()
            .map(|path| path.to_lowercase())
            .collect();
        let mut existing_queue: HashSet<String> = self
            .queue
            .iter()
            .map(|track| track.path.to_lowercase())
            .collect();
        let mut added: Vec<Track> = Vec::new();
        for track in &scanned {
            let lower = track.path.to_lowercase();
            if excluded.contains(&lower) {
                continue;
            }
            if existing_queue.insert(lower) {
                added.push(track.clone());
            }
        }

        let sources_changed = new_sources.len() != self.settings.sources.len()
            || new_sources
                .iter()
                .zip(&self.settings.sources)
                .any(|(left, right)| !left.eq_ignore_ascii_case(right));
        let library_only_before = self.settings.library_only_sources.len();
        for source in &touched_sources {
            self.settings
                .library_only_sources
                .retain(|existing| !existing.eq_ignore_ascii_case(source));
        }
        let library_only_changed =
            self.settings.library_only_sources.len() != library_only_before;
        self.settings.sources = new_sources;
        self.error = None;
        self.state_dirty = true;

        if added.is_empty() {
            if exclusions_changed || sources_changed || library_changed || library_only_changed {
                self.save_settings();
            }
            return Ok(added);
        }

        self.queue.extend(added.iter().cloned());
        self.persist_order();
        if self.shuffle {
            self.shuffle_order = shuffled_order(self.queue.len(), self.current_index);
            self.shuffle_pos = 0;
        }
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.save_settings();

        Ok(added)
    }

    /// Plays a track clicked in the library sidebar. If it is not in the
    /// playlist queue yet, it is appended to the playlist first (which keeps
    /// playback/next/previous behavior consistent), without registering a new
    /// library source.
    pub fn play_library_path(&mut self, path: &str) -> Result<(), String> {
        let track = self
            .library
            .iter()
            .find(|track| track.path.eq_ignore_ascii_case(path))
            .cloned()
            .ok_or_else(|| format!("라이브러리에서 곡을 찾을 수 없습니다: {path}"))?;
        if let Some(index) = self
            .queue
            .iter()
            .position(|item| item.path.eq_ignore_ascii_case(&track.path))
        {
            return self.play_index(index);
        }
        let lower = track.path.to_lowercase();
        self.settings
            .excluded_tracks
            .retain(|entry| !entry.eq_ignore_ascii_case(&lower));
        if !self
            .settings
            .playlist_extras
            .iter()
            .any(|extra| extra.eq_ignore_ascii_case(&track.path))
        {
            self.settings.playlist_extras.push(track.path.clone());
        }
        self.queue.push(track);
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();
        if self.shuffle {
            let len = self.queue.len();
            self.shuffle_order = shuffled_order(len, self.current_index);
            self.shuffle_pos = 0;
        }
        let index = self.queue.len() - 1;
        self.play_index(index)
    }

    /// Appends library tracks (resolved by path) to the playlist queue only.
    /// Library catalog/sources are untouched; selected tracks are persisted as
    /// explicit playlist extras so playlist membership survives restart, library
    /// rescans and later library-side deletion. Removed-playlist exclusions for
    /// them are cleared. Returns how many tracks were newly appended.
    pub fn add_library_paths_to_playlist(&mut self, paths: &[String]) -> Result<usize, String> {
        if paths.is_empty() {
            return Ok(0);
        }
        let mut selected: Vec<Track> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for raw in paths {
            if let Some(track) = self
                .library
                .iter()
                .find(|track| track.path.eq_ignore_ascii_case(raw))
            {
                if seen.insert(track.path.to_lowercase()) {
                    selected.push(track.clone());
                }
            }
        }
        if selected.is_empty() {
            return Err("라이브러리에서 곡을 찾을 수 없습니다.".to_string());
        }
        let mut added = 0usize;
        let mut changed = false;
        for track in selected {
            let lower = track.path.to_lowercase();
            let before = self.settings.excluded_tracks.len();
            self.settings
                .excluded_tracks
                .retain(|entry| !entry.eq_ignore_ascii_case(&lower));
            changed |= self.settings.excluded_tracks.len() != before;
            if !self
                .settings
                .playlist_extras
                .iter()
                .any(|extra| extra.eq_ignore_ascii_case(&track.path))
            {
                self.settings.playlist_extras.push(track.path.clone());
                changed = true;
            }
            if !self
                .queue
                .iter()
                .any(|item| item.path.eq_ignore_ascii_case(&track.path))
            {
                self.queue.push(track);
                added += 1;
                changed = true;
            }
        }
        if changed {
            self.error = None;
            if self.shuffle {
                let len = self.queue.len();
                self.shuffle_order = shuffled_order(len, self.current_index);
                self.shuffle_pos = 0;
            }
            if self.status != PlaybackStatus::Stopped {
                self.schedule_gapless();
            }
            self.persist_order();
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(added)
    }

    pub fn play_index(&mut self, index: usize) -> Result<(), String> {
        let track = self
            .queue
            .get(index)
            .cloned()
            .ok_or_else(|| format!("invalid queue index: {index}"))?;

        let gain = self.replaygain_gain_for(&track);
        self.serial = self.allocate_serial();
        let serial = self.serial;
        if let Err(error) = self.engine.play_with_gain(&track.path, serial, gain) {
            let message = error.to_string();
            self.error = Some(message.clone());
            self.status = PlaybackStatus::Stopped;
            self.pending_advance = None;
            self.state_dirty = true;
            return Err(message);
        }

        self.current_index = Some(index);
        if self.shuffle {
            if let Some(pos) = self.shuffle_order.iter().position(|&i| i == index) {
                self.shuffle_pos = pos;
            }
        }
        self.status = PlaybackStatus::Playing;
        self.error = None;
        self.last_position = None;
        self.state_dirty = true;
        self.schedule_gapless();
        Ok(())
    }

    /// Current playback status without cloning the whole player state.
    pub fn playback_status(&self) -> PlaybackStatus {
        self.status
    }

    /// Current track position in milliseconds, or `None` when stopped or idle.
    pub fn current_position_ms(&self) -> Option<u64> {
        if self.status == PlaybackStatus::Stopped {
            return None;
        }
        self.current_index?;
        Some(self.engine.position_ms())
    }

    pub fn toggle_pause(&mut self) -> Result<(), String> {
        match self.status {
            PlaybackStatus::Playing => {
                self.engine.pause();
                self.status = PlaybackStatus::Paused;
            }
            PlaybackStatus::Paused => {
                self.engine.resume();
                self.status = PlaybackStatus::Playing;
            }
            PlaybackStatus::Stopped => {
                if self.queue.is_empty() {
                    return Ok(());
                }
                let index = self
                    .current_index
                    .filter(|i| *i < self.queue.len())
                    .unwrap_or(0);
                self.play_index(index)?;
            }
        }
        self.state_dirty = true;
        Ok(())
    }

    pub fn next_track(&mut self) -> Result<(), String> {
        let Some(index) = self.current_index else {
            return Ok(());
        };
        let wrap = self.repeat_mode == RepeatMode::All;
        if let Some(next) = self.next_index_after(index, wrap) {
            self.play_index(next)?;
        }
        Ok(())
    }

    pub fn prev_track(&mut self) -> Result<(), String> {
        if self.queue.is_empty() {
            return Ok(());
        }
        if self.status != PlaybackStatus::Stopped && self.engine.position_ms() > 3000 {
            return self.seek(0);
        }
        let Some(index) = self.current_index else {
            return self.play_index(0);
        };
        let len = self.queue.len();
        let target = if self.shuffle && self.shuffle_order.len() == len {
            if self.shuffle_pos > 0 {
                self.shuffle_order[self.shuffle_pos - 1]
            } else if self.repeat_mode == RepeatMode::All {
                self.shuffle_order[len - 1]
            } else {
                self.shuffle_order[0]
            }
        } else if index > 0 {
            index - 1
        } else if self.repeat_mode == RepeatMode::All {
            len - 1
        } else {
            0
        };
        self.play_index(target)
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.engine.stop();
        self.status = PlaybackStatus::Stopped;
        self.pending_advance = None;
        self.last_position = None;
        self.state_dirty = true;
        Ok(())
    }

    pub fn seek(&mut self, position_ms: u64) -> Result<(), String> {
        let Some(index) = self.current_index else {
            return Ok(());
        };
        let Some(track) = self.queue.get(index) else {
            return Ok(());
        };
        if self.status == PlaybackStatus::Stopped {
            return Ok(());
        }

        // Leave a little room before the end so the decoder does not hit EOF
        // immediately after seeking.
        let target = if track.duration_ms > 0 {
            position_ms.min(track.duration_ms.saturating_sub(100))
        } else {
            position_ms
        };

        if let Err(error) = self.engine.seek(target, self.serial) {
            let message = error.to_string();
            self.error = Some(message.clone());
            self.state_dirty = true;
            return Err(message);
        }
        // The pre-scheduled next track stays valid; its ring boundary will be
        // re-announced by the worker. Drop the stale boundary until then.
        if let Some(pending) = self.pending_advance.as_mut() {
            pending.boundary_frames = None;
        }
        self.last_position = None;
        Ok(())
    }

    pub fn set_volume(&mut self, volume: f32) -> Result<(), String> {
        let volume = volume.clamp(0.0, 1.0);
        self.engine.set_volume(volume);
        self.settings.volume = Some(volume);
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    pub fn set_repeat_mode(&mut self, mode: RepeatMode) -> Result<(), String> {
        self.repeat_mode = mode;
        self.settings.repeat_mode = mode;
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    pub fn set_replay_gain_mode(&mut self, mode: ReplayGainMode) -> Result<(), String> {
        self.replay_gain = mode;
        self.settings.replay_gain = mode;
        if self.status != PlaybackStatus::Stopped {
            if let Some(track) = self
                .current_index
                .and_then(|index| self.queue.get(index))
                .cloned()
            {
                let gain = self.replaygain_gain_for(&track);
                self.engine.set_stream_gain(gain);
            }
            self.schedule_gapless();
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    fn allocate_serial(&mut self) -> u64 {
        self.serial_seq = self.serial_seq.wrapping_add(1);
        self.serial_seq
    }

    fn replaygain_gain_for(&self, track: &Track) -> f32 {
        replaygain_gain_for_mode(
            self.replay_gain,
            track.replaygain_track_gain,
            track.replaygain_track_peak,
            track.replaygain_album_gain,
            track.replaygain_album_peak,
        )
    }

    fn next_gapless_index(&self, index: usize) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        match self.repeat_mode {
            RepeatMode::One => Some(index),
            _ => self.next_index_after(index, self.repeat_mode == RepeatMode::All),
        }
    }

    /// Schedules (or clears) the next track in the audio worker for gapless
    /// playback and remembers the expected handoff for UI position tracking.
    fn schedule_gapless(&mut self) {
        self.pending_advance = None;
        let Some(current) = self.current_index else {
            return;
        };
        let Some(next_index) = self.next_gapless_index(current) else {
            let _ = self.engine.set_next_track(None);
            return;
        };
        let Some(track) = self.queue.get(next_index).cloned() else {
            return;
        };
        let next_serial = self.allocate_serial();
        let gain = self.replaygain_gain_for(&track);
        match self.engine.set_next_track(Some(NextTrack {
            path: PathBuf::from(&track.path),
            serial: next_serial,
            gain,
        })) {
            Ok(()) => {
                self.pending_advance = Some(PendingAdvance {
                    from_serial: self.serial,
                    next_serial,
                    next_index,
                    boundary_frames: None,
                });
            }
            Err(error) => {
                self.error = Some(format!("다음 곡 예약 실패: {error}"));
                self.state_dirty = true;
            }
        }
    }

    pub fn set_shuffle(&mut self, enabled: bool) -> Result<(), String> {
        self.shuffle = enabled;
        if enabled {
            self.shuffle_order = shuffled_order(self.queue.len(), self.current_index);
            self.shuffle_pos = 0;
        } else {
            self.shuffle_order.clear();
            self.shuffle_pos = 0;
        }
        self.settings.shuffle = enabled;
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    pub fn set_eq_enabled(&mut self, enabled: bool) -> Result<(), String> {
        self.eq_enabled = enabled;
        self.engine.set_eq_enabled(enabled);
        self.settings.eq_enabled = enabled;
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    pub fn set_eq_gains(&mut self, gains: [f32; EQ_BANDS]) -> Result<(), String> {
        let clamped = gains.map(|gain| gain.clamp(-EQ_GAIN_LIMIT_DB, EQ_GAIN_LIMIT_DB));
        self.eq_gains = clamped;
        self.engine.set_eq_gains(clamped);
        self.settings.eq_gains = clamped;
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    pub fn set_playlist_view(&mut self, view: PlaylistView) -> Result<(), String> {
        self.playlist_view = view;
        self.settings.playlist_view = view;
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    pub fn set_library_view(&mut self, view: LibraryView) -> Result<(), String> {
        self.library_view = view;
        self.settings.library_view = view;
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Keeps the legacy settings/snapshot fields and the layout tree in sync
    /// after a layout mutation.
    fn sync_layout_fields(&mut self) {
        if let Some(width) = self.layout.library_width() {
            self.library_width = width;
        }
        self.settings.library_width = self.library_width;
        self.settings.library_hidden = self.layout.panel_hidden(PanelId::Library);
        self.settings.playlist_hidden = self.layout.panel_hidden(PanelId::Playlist);
        self.settings.layout = Some(self.layout.clone());
    }

    /// Applies a versioned layout tree from the UI (validated and clamped).
    pub fn set_layout(&mut self, layout: LayoutConfig) -> Result<(), String> {
        let layout = layout.normalized()?;
        if layout == self.layout {
            return Ok(());
        }
        self.layout = layout;
        self.sync_layout_fields();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Sets the resizable library pane width (clamped to 220..=560 px, persisted).
    pub fn set_library_width(&mut self, width: f32) -> Result<(), String> {
        if !width.is_finite() {
            return Err("라이브러리 너비가 올바르지 않습니다".to_string());
        }
        let width = width.clamp(MIN_LIBRARY_WIDTH, MAX_LIBRARY_WIDTH);
        if (self.library_width - width).abs() < f32::EPSILON && self.layout.panel_size(PanelId::Library) == Some(LayoutSize::Px(width)) {
            return Ok(());
        }
        self.library_width = width;
        self.layout
            .set_panel_size(PanelId::Library, LayoutSize::Px(width));
        self.sync_layout_fields();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Shows or hides the library sidebar (toggled by the panel dock). The
    /// flag is stored on the layout's library leaf.
    pub fn set_library_hidden(&mut self, hidden: bool) -> Result<(), String> {
        if self.layout.panel_hidden(PanelId::Library) == hidden {
            return Ok(());
        }
        self.layout.set_panel_hidden(PanelId::Library, hidden);
        self.sync_layout_fields();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Shows or hides the playlist panel (toggled by the panel dock). The flag
    /// is stored on the layout's playlist leaf.
    pub fn set_playlist_hidden(&mut self, hidden: bool) -> Result<(), String> {
        if self.layout.panel_hidden(PanelId::Playlist) == hidden {
            return Ok(());
        }
        self.layout.set_panel_hidden(PanelId::Playlist, hidden);
        self.sync_layout_fields();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Distinct folder keys in playlist queue order.
    fn queue_folder_order(queue: &[Track]) -> Vec<String> {
        let mut order: Vec<String> = Vec::new();
        for track in queue {
            if !order
                .iter()
                .any(|key| key.eq_ignore_ascii_case(&track.folder_key))
            {
                order.push(track.folder_key.clone());
            }
        }
        order
    }

    /// Effective library folder order: saved library order (filtered to folders
    /// currently in the library catalog) followed by unseen folders in catalog
    /// order.
    fn effective_library_folder_order(&self) -> Vec<String> {
        let library_order = Self::queue_folder_order(&self.library);
        let mut result: Vec<String> = Vec::with_capacity(library_order.len());
        for saved in &self.settings.library_folder_order {
            if let Some(canonical) = library_order
                .iter()
                .find(|key| key.eq_ignore_ascii_case(saved))
            {
                if !result
                    .iter()
                    .any(|key| key.eq_ignore_ascii_case(canonical))
                {
                    result.push(canonical.clone());
                }
            }
        }
        for key in library_order {
            if !result.iter().any(|existing| existing.eq_ignore_ascii_case(&key)) {
                result.push(key);
            }
        }
        result
    }

    /// Replaces the library sidebar's folder order without touching the
    /// playlist queue or `trackOrder`. Unknown/duplicate keys are dropped and
    /// any missing current folder is appended in library order.
    pub fn set_library_folder_order(&mut self, order: Vec<String>) -> Result<(), String> {
        let library_order = Self::queue_folder_order(&self.library);
        let previous = self.effective_library_folder_order();
        let mut next: Vec<String> = Vec::with_capacity(library_order.len());
        for requested in order {
            let trimmed = requested.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(canonical) = library_order
                .iter()
                .find(|key| key.eq_ignore_ascii_case(trimmed))
            {
                if !next
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(canonical))
                {
                    next.push(canonical.clone());
                }
            }
        }
        // Missing current folders keep their previous effective library order
        // (never the playlist queue order).
        for key in previous {
            if !next.iter().any(|existing| existing.eq_ignore_ascii_case(&key)) {
                next.push(key);
            }
        }
        if next == self.settings.library_folder_order {
            return Ok(());
        }
        self.settings.library_folder_order = next;
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Orders `library` per folder using the persisted flat `saved_order`
    /// (canonical paths). Folder groups keep their first-seen order; tracks
    /// listed in `saved_order` follow its positions and unseen tracks keep
    /// their relative order after them.
    fn sort_library_tracks(library: &[Track], saved_order: &[String]) -> Vec<Track> {
        let positions: HashMap<String, usize> = saved_order
            .iter()
            .enumerate()
            .map(|(index, path)| (path.to_lowercase(), index))
            .collect();
        let mut folder_order: Vec<String> = Vec::new();
        let mut buckets: HashMap<String, Vec<Track>> = HashMap::new();
        for track in library {
            let key = track.folder_key.to_lowercase();
            if !buckets.contains_key(&key) {
                folder_order.push(key.clone());
            }
            buckets.entry(key).or_default().push(track.clone());
        }
        let mut sorted = Vec::with_capacity(library.len());
        for key in folder_order {
            let mut tracks = buckets.remove(&key).unwrap_or_default();
            if !positions.is_empty() {
                tracks.sort_by_key(|track| {
                    positions
                        .get(&track.path.to_lowercase())
                        .copied()
                        .unwrap_or(usize::MAX)
                });
            }
            sorted.extend(tracks);
        }
        sorted
    }

    /// Effective library track order: canonical paths of all library tracks
    /// after applying the persisted per-folder order (folder groups in catalog
    /// order, unseen tracks appended at the end of their folder).
    fn effective_library_track_order(&self) -> Vec<String> {
        Self::sort_library_tracks(&self.library, &self.settings.library_track_order)
            .into_iter()
            .map(|track| track.path)
            .collect()
    }

    /// Replaces the per-folder library track order without touching the
    /// playlist queue or `trackOrder`. The order is a flat list of track paths
    /// (only relative positions within one folder matter). Unknown or duplicate
    /// paths are dropped and missing library tracks are appended at the end of
    /// their folder in current library order.
    pub fn set_library_track_order(&mut self, order: Vec<String>) -> Result<(), String> {
        let previous = self.effective_library_track_order();
        let mut next: Vec<String> = Vec::with_capacity(self.library.len());
        for requested in order {
            let trimmed = requested.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(track) = self
                .library
                .iter()
                .find(|track| track.path.eq_ignore_ascii_case(trimmed))
            {
                if !next
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&track.path))
                {
                    next.push(track.path.clone());
                }
            }
        }
        for path in previous {
            if !next.iter().any(|existing| existing.eq_ignore_ascii_case(&path)) {
                next.push(path);
            }
        }
        if next == self.settings.library_track_order {
            return Ok(());
        }
        self.settings.library_track_order = next;
        let sorted = Self::sort_library_tracks(&self.library, &self.settings.library_track_order);
        self.library = sorted;
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Sets text sizes/colors and thumbnail scale for the library or playlist
    /// pane. Out-of-range values and invalid colors are normalized.
    pub fn set_appearance(
        &mut self,
        scope: AppearanceScope,
        settings: AppearanceSettings,
    ) -> Result<(), String> {
        let clean = settings.sanitized();
        if *self.appearance.for_scope(scope) == clean {
            return Ok(());
        }
        self.appearance.set_scope(scope, clean.clone());
        self.settings.appearance.set_scope(scope, clean);
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Turns "closing the window hides to tray" on/off (persisted).
    pub fn set_close_to_tray(&mut self, enabled: bool) -> Result<(), String> {
        if self.close_to_tray == enabled {
            return Ok(());
        }
        self.close_to_tray = enabled;
        self.settings.close_to_tray = enabled;
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Current close-to-tray preference (read by the window close handler).
    pub fn close_to_tray(&self) -> bool {
        self.close_to_tray
    }

    /// Sets (`Some("#rrggbb")`) or clears (`None`) the custom background color
    /// of one queued track. The color is persisted by `Track.id`.
    pub fn set_track_color(
        &mut self,
        track_id: &str,
        color: Option<&str>,
    ) -> Result<(), String> {
        if !self.queue.iter().any(|track| track.id == track_id)
            && !self.library.iter().any(|track| track.id == track_id)
        {
            return Err("재생목록 또는 라이브러리에서 곡을 찾을 수 없습니다".to_string());
        }
        match color {
            Some(value) if !value.trim().is_empty() => {
                let normalized = normalize_hex_color(value)
                    .ok_or_else(|| "색상 값이 올바르지 않습니다 (#rrggbb)".to_string())?;
                if self.track_colors.get(track_id) == Some(&normalized) {
                    return Ok(());
                }
                self.track_colors
                    .insert(track_id.to_string(), normalized.clone());
                self.settings
                    .track_colors
                    .insert(track_id.to_string(), normalized);
            }
            _ => {
                if self.track_colors.remove(track_id).is_none() {
                    return Ok(());
                }
                self.settings.track_colors.remove(track_id);
            }
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Confirm-before-delete preference (default on, persisted).
    pub fn set_confirm_delete(&mut self, enabled: bool) -> Result<(), String> {
        if self.confirm_delete != enabled {
            self.confirm_delete = enabled;
            self.settings.confirm_delete = enabled;
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(())
    }

    /// Whether deleting actually moves files to the Windows Recycle Bin
    /// (default off = remove from the playlist/library only, persisted).
    pub fn set_delete_to_trash(&mut self, enabled: bool) -> Result<(), String> {
        if self.delete_to_trash != enabled {
            self.delete_to_trash = enabled;
            self.settings.delete_to_trash = enabled;
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(())
    }

    /// Enables portable storage (settings.json + library-index.sqlite3 next to
    /// the executable) or switches back to the app-data folder. The current
    /// settings and SQLite index are copied so nothing is lost, and user
    /// skins/plugins stay in `data_dir` either way.
    pub fn set_portable_storage(
        &mut self,
        enabled: bool,
        portable_dir: &Path,
        default_dir: &Path,
    ) -> Result<(), String> {
        if self.portable == enabled {
            return Ok(());
        }
        let target_dir = if enabled { portable_dir } else { default_dir };
        fs::create_dir_all(target_dir)
            .map_err(|error| format!("저장 폴더를 만들 수 없습니다: {error}"))?;
        let target_config = target_dir.join("settings.json");
        self.save_settings();
        let source_config = self.config_path.clone();
        let source_dir = source_config
            .as_ref()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let index_files = [
            "library-index.sqlite3",
            "library-index.sqlite3-wal",
            "library-index.sqlite3-shm",
            "library-index.sqlite3-journal",
        ];

        // Close the live SQLite connection before copying its files.
        self.index = None;
        let mut error: Option<String> = None;
        if let Some(src_dir) = source_dir.as_ref().filter(|dir| *dir != target_dir) {
            for name in index_files {
                let src = src_dir.join(name);
                if src.is_file() {
                    let dst = target_dir.join(name);
                    let _ = fs::remove_file(&dst);
                    if let Err(copy_error) = fs::copy(&src, &dst) {
                        error = Some(format!(
                            "라이브러리 인덱스를 복사할 수 없습니다: {copy_error}"
                        ));
                        break;
                    }
                }
            }
        }
        if error.is_none() {
            if let Some(src) = source_config
                .as_ref()
                .filter(|path| *path != &target_config && path.is_file())
            {
                if let Err(copy_error) = fs::copy(src, &target_config) {
                    error = Some(format!("설정 파일을 복사할 수 없습니다: {copy_error}"));
                }
            }
            if error.is_none() && !target_config.is_file() {
                match serde_json::to_string_pretty(&self.settings) {
                    Ok(json) => {
                        if let Err(write_error) = fs::write(&target_config, json) {
                            error =
                                Some(format!("설정 파일을 저장할 수 없습니다: {write_error}"));
                        }
                    }
                    Err(serialize_error) => error = Some(serialize_error.to_string()),
                }
            }
        }
        if let Some(message) = error {
            // Reopen the index at the original location and keep the old mode.
            self.index = source_config
                .as_ref()
                .and_then(|path| LibraryIndex::open_default(path));
            return Err(message);
        }

        let index = LibraryIndex::open_default(&target_config);
        self.config_path = Some(target_config);
        self.index = index;
        self.portable = enabled;
        self.save_settings();

        if !enabled {
            // Leaving portable mode: remove the executable-folder copies so the
            // next launch resolves back to the app-data folder.
            for name in std::iter::once("settings.json").chain(index_files) {
                let path = portable_dir.join(name);
                if path.is_file() {
                    let _ = fs::remove_file(path);
                }
            }
        }
        self.state_dirty = true;
        Ok(())
    }

    /// Moves one queued track's audio file to the Recycle Bin and removes it
    /// from the queue (without adding it to `excludedTracks`, so restoring the
    /// file from the Recycle Bin lets the next scan pick it up again).
    pub fn delete_track_to_trash(&mut self, index: usize) -> Result<(), String> {
        let track = self
            .queue
            .get(index)
            .cloned()
            .ok_or_else(|| format!("invalid queue index: {index}"))?;
        // A single-file source equal to this track is dropped as well.
        let track_key = comparable_path(&track.path);
        self.settings
            .sources
            .retain(|source| comparable_path(source) != track_key);
        self.settings
            .library_only_sources
            .retain(|source| comparable_path(source) != track_key);
        self.settings
            .playlist_extras
            .retain(|path| !path.eq_ignore_ascii_case(&track.path));
        self.prepare_paths_for_trash(&[index]);
        let path = PathBuf::from(&track.path);
        if path.is_file() {
            recycle::move_to_recycle_bin(&[path])?;
        }
        self.library
            .retain(|item| !item.path.eq_ignore_ascii_case(&track.path));
        self.remove_indices(&[index], false);
        let mut colors_changed = self.track_colors.remove(&track.id).is_some();
        colors_changed |= self.settings.track_colors.remove(&track.id).is_some();
        if colors_changed {
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(())
    }

    /// Moves every queued audio file of `folder_key` to the Recycle Bin and
    /// removes those tracks. Returns how many tracks were removed.
    pub fn delete_folder_to_trash(&mut self, folder_key: &str) -> Result<usize, String> {
        let indices: Vec<usize> = self
            .queue
            .iter()
            .enumerate()
            .filter(|(_, track)| track.folder_key.eq_ignore_ascii_case(folder_key))
            .map(|(index, _)| index)
            .collect();
        if indices.is_empty() {
            return Ok(0);
        }
        let ids: Vec<String> = indices
            .iter()
            .filter_map(|&index| self.queue.get(index).map(|track| track.id.clone()))
            .collect();
        self.prepare_paths_for_trash(&indices);
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for &index in &indices {
            if let Some(track) = self.queue.get(index) {
                let path = PathBuf::from(&track.path);
                let key = path.to_string_lossy().to_lowercase();
                if path.is_file() && seen.insert(key) {
                    paths.push(path);
                }
            }
        }
        if !paths.is_empty() {
            recycle::move_to_recycle_bin(&paths)?;
            let deleted_keys: HashSet<String> = paths
                .iter()
                .map(|path| comparable_path(&path.to_string_lossy()))
                .collect();
            self.settings
                .sources
                .retain(|source| !deleted_keys.contains(&comparable_path(source)));
            self.settings
                .library_only_sources
                .retain(|source| !deleted_keys.contains(&comparable_path(source)));
            self.settings
                .playlist_extras
                .retain(|path| !deleted_keys.contains(&comparable_path(path)));
            self.library
                .retain(|track| !deleted_keys.contains(&comparable_path(&track.path)));
        }
        self.remove_indices(&indices, false);
        let mut colors_changed = false;
        for id in ids {
            colors_changed |= self.track_colors.remove(&id).is_some();
            colors_changed |= self.settings.track_colors.remove(&id).is_some();
        }
        if colors_changed {
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(indices.len())
    }

    /// Deletes one queued track: moves the file to the Recycle Bin when
    /// `to_trash` is true, otherwise only removes it from the playlist
    /// (`excludedTracks` keeps it gone after restart; re-adding restores it).
    pub fn delete_track_with_mode(&mut self, index: usize, to_trash: bool) -> Result<(), String> {
        if to_trash {
            self.delete_track_to_trash(index)
        } else {
            self.remove_track(index)
        }
    }

    /// Deletes every queued track of `folder_key`; returns how many were removed.
    /// With `to_trash` false only the playlist entries are removed and the
    /// files stay on disk.
    pub fn delete_folder_with_mode(
        &mut self,
        folder_key: &str,
        to_trash: bool,
    ) -> Result<usize, String> {
        if to_trash {
            return self.delete_folder_to_trash(folder_key);
        }
        let count = self
            .queue
            .iter()
            .filter(|track| track.folder_key.eq_ignore_ascii_case(folder_key))
            .count();
        if count == 0 {
            return Ok(0);
        }
        self.remove_folder(folder_key)?;
        Ok(count)
    }

    /// Deletes one library track. With `to_trash` true the audio file is moved
    /// to the Recycle Bin and removed from both library and playlist; with
    /// `to_trash` false only the library entry is hidden (persisted in
    /// `excludedLibraryTracks`), the file stays on disk and any playlist entry
    /// is preserved independently.
    pub fn delete_library_track_with_mode(
        &mut self,
        path: &str,
        to_trash: bool,
    ) -> Result<(), String> {
        let track = self
            .library
            .iter()
            .find(|track| track.path.eq_ignore_ascii_case(path))
            .cloned()
            .ok_or_else(|| "라이브러리에서 곡을 찾을 수 없습니다.".to_string())?;
        let track_key = comparable_path(&track.path);
        if to_trash {
            if let Some(index) = self
                .queue
                .iter()
                .position(|item| item.path.eq_ignore_ascii_case(&track.path))
            {
                // Existing helper stops playback, recycles the file, drops a
                // matching single-file source and removes queue/library entries.
                return self.delete_track_to_trash(index);
            }
            self.settings
                .sources
                .retain(|source| comparable_path(source) != track_key);
            self.settings
                .library_only_sources
                .retain(|source| comparable_path(source) != track_key);
            self.settings
                .playlist_extras
                .retain(|extra| !extra.eq_ignore_ascii_case(&track.path));
            self.settings
                .excluded_library_tracks
                .retain(|entry| comparable_path(entry) != track_key);
            let file = PathBuf::from(&track.path);
            if file.is_file() {
                recycle::move_to_recycle_bin(&[file])?;
            }
            self.library
                .retain(|item| !item.path.eq_ignore_ascii_case(&track.path));
            let _ = self.track_colors.remove(&track.id);
            let _ = self.settings.track_colors.remove(&track.id);
            self.persist_order();
            self.state_dirty = true;
            self.save_settings();
            return Ok(());
        }
        if !self
            .settings
            .excluded_library_tracks
            .iter()
            .any(|entry| comparable_path(entry) == track_key)
        {
            self.settings
                .excluded_library_tracks
                .push(track.path.to_lowercase());
        }
        self.library
            .retain(|item| !item.path.eq_ignore_ascii_case(&track.path));
        // Keep an already-queued playlist entry across rescans/restarts even
        // though the track is no longer derived from the library catalog.
        if self
            .queue
            .iter()
            .any(|item| item.path.eq_ignore_ascii_case(&track.path))
            && !self
                .settings
                .playlist_extras
                .iter()
                .any(|extra| extra.eq_ignore_ascii_case(&track.path))
        {
            self.settings.playlist_extras.push(track.path.clone());
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Deletes a library folder group (all library tracks whose `folder_key`
    /// matches). With `to_trash` true the folder's library audio files are moved
    /// to the Recycle Bin and matching playlist entries are removed; with
    /// `to_trash` false the folder is hidden from the library only (persisted in
    /// `excludedLibraryFolders`) while files and playlist membership stay intact.
    pub fn delete_library_folder_with_mode(
        &mut self,
        folder_key: &str,
        to_trash: bool,
    ) -> Result<usize, String> {
        let folder_cmp = comparable_path(folder_key);
        let matches_folder = |track: &Track| {
            track.folder_key.eq_ignore_ascii_case(folder_key)
                || comparable_path(&track.folder_key) == folder_cmp
        };
        let tracks: Vec<Track> = self
            .library
            .iter()
            .filter(|track| matches_folder(track))
            .cloned()
            .collect();
        let count = tracks.len();
        if count == 0 {
            return Ok(0);
        }
        if to_trash {
            let path_keys: HashSet<String> = tracks
                .iter()
                .map(|track| comparable_path(&track.path))
                .collect();
            let queue_indices: Vec<usize> = self
                .queue
                .iter()
                .enumerate()
                .filter(|(_, track)| path_keys.contains(&comparable_path(&track.path)))
                .map(|(index, _)| index)
                .collect();
            let ids: Vec<String> = tracks.iter().map(|track| track.id.clone()).collect();
            if !queue_indices.is_empty() {
                self.prepare_paths_for_trash(&queue_indices);
            }
            let mut files: Vec<PathBuf> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for track in &tracks {
                let path = PathBuf::from(&track.path);
                let key = path.to_string_lossy().to_lowercase();
                if path.is_file() && seen.insert(key) {
                    files.push(path);
                }
            }
            if !files.is_empty() {
                recycle::move_to_recycle_bin(&files)?;
            }
            self.settings
                .sources
                .retain(|source| !path_keys.contains(&comparable_path(source)));
            self.settings
                .library_only_sources
                .retain(|source| !path_keys.contains(&comparable_path(source)));
            self.settings
                .playlist_extras
                .retain(|path| !path_keys.contains(&comparable_path(path)));
            self.settings
                .excluded_library_tracks
                .retain(|path| !path_keys.contains(&comparable_path(path)));
            self.settings
                .excluded_library_folders
                .retain(|path| comparable_path(path) != folder_cmp);
            self.library
                .retain(|track| !path_keys.contains(&comparable_path(&track.path)));
            if !queue_indices.is_empty() {
                self.remove_indices(&queue_indices, false);
            }
            for id in ids {
                let _ = self.track_colors.remove(&id);
                let _ = self.settings.track_colors.remove(&id);
            }
            self.persist_order();
            self.state_dirty = true;
            self.save_settings();
            return Ok(count);
        }
        if !self
            .settings
            .excluded_library_folders
            .iter()
            .any(|entry| comparable_path(entry) == folder_cmp)
        {
            self.settings
                .excluded_library_folders
                .push(folder_key.to_lowercase());
        }
        self.library.retain(|track| !matches_folder(track));
        let extras: Vec<String> = self
            .queue
            .iter()
            .filter(|track| matches_folder(track))
            .map(|track| track.path.clone())
            .collect();
        for path in extras {
            if !self
                .settings
                .playlist_extras
                .iter()
                .any(|extra| extra.eq_ignore_ascii_case(&path))
            {
                self.settings.playlist_extras.push(path);
            }
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();
        Ok(count)
    }

    /// Releases audio handles on files that are about to be moved to the
    /// Recycle Bin (stops playback if the current track is affected).
    fn prepare_paths_for_trash(&mut self, indices: &[usize]) {
        let set: HashSet<usize> = indices.iter().copied().collect();
        if self.current_index.is_some_and(|current| set.contains(&current)) {
            self.engine.stop();
            self.serial = self.allocate_serial();
            self.status = PlaybackStatus::Stopped;
            self.current_index = None;
            self.pending_advance = None;
            self.last_position = None;
        } else if self
            .pending_advance
            .as_ref()
            .is_some_and(|pending| set.contains(&pending.next_index))
        {
            let _ = self.engine.set_next_track(None);
            self.pending_advance = None;
        }
    }

    /// Saves (or overwrites by case-insensitive name) a named search query.
    /// Returns the full saved list so the caller can update its UI immediately.
    pub fn save_smart_playlist(
        &mut self,
        name: &str,
        query: &str,
    ) -> Result<Vec<SmartPlaylist>, String> {
        let name = name.trim();
        let query = query.trim();
        if name.is_empty() {
            return Err("스마트 재생목록 이름을 입력하세요".to_string());
        }
        if name.chars().count() > 40 {
            return Err("스마트 재생목록 이름은 40자 이하여야 합니다".to_string());
        }
        if search::parse_query(query).is_empty() {
            return Err("저장할 검색식이 비어 있거나 올바르지 않습니다".to_string());
        }
        if let Some(existing) = self
            .settings
            .smart_playlists
            .iter_mut()
            .find(|item| item.name.eq_ignore_ascii_case(name))
        {
            existing.name = name.to_string();
            existing.query = query.to_string();
        } else {
            if self.settings.smart_playlists.len() >= 20 {
                return Err("스마트 재생목록은 최대 20개까지 저장할 수 있습니다".to_string());
            }
            self.settings.smart_playlists.push(SmartPlaylist {
                name: name.to_string(),
                query: query.to_string(),
            });
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(self.settings.smart_playlists.clone())
    }

    /// Renames a smart playlist (case-insensitive lookup). The new name must be
    /// non-empty, at most 40 characters and not collide with another saved name;
    /// the query and list position are preserved.
    pub fn rename_smart_playlist(
        &mut self,
        old_name: &str,
        new_name: &str,
    ) -> Result<Vec<SmartPlaylist>, String> {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err("스마트 재생목록 이름을 입력하세요".to_string());
        }
        if new_name.chars().count() > 40 {
            return Err("스마트 재생목록 이름은 40자 이하여야 합니다".to_string());
        }
        let Some(index) = self
            .settings
            .smart_playlists
            .iter()
            .position(|item| item.name.eq_ignore_ascii_case(old_name))
        else {
            return Err(format!("스마트 재생목록을 찾을 수 없습니다: {old_name}"));
        };
        if self
            .settings
            .smart_playlists
            .iter()
            .enumerate()
            .any(|(other, item)| other != index && item.name.eq_ignore_ascii_case(new_name))
        {
            return Err(format!(
                "같은 이름의 스마트 재생목록이 이미 있습니다: {new_name}"
            ));
        }
        if self.settings.smart_playlists[index].name == new_name {
            return Ok(self.settings.smart_playlists.clone());
        }
        self.settings.smart_playlists[index].name = new_name.to_string();
        self.state_dirty = true;
        self.save_settings();
        Ok(self.settings.smart_playlists.clone())
    }

    /// Deletes the smart playlist with this name (case-insensitive; missing = no-op).
    pub fn delete_smart_playlist(&mut self, name: &str) -> Result<(), String> {
        let before = self.settings.smart_playlists.len();
        self.settings
            .smart_playlists
            .retain(|item| !item.name.eq_ignore_ascii_case(name));
        if self.settings.smart_playlists.len() != before {
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(())
    }

    /// Saves a user-defined container template (overwrites by case-insensitive
    /// name, max 20). The element must deserialize as a skin-core `Container`
    /// with a sane size; it is stored in normalized serialized form. Returns
    /// the full list so the editor can update immediately.
    pub fn save_custom_template(
        &mut self,
        name: &str,
        element: &serde_json::Value,
    ) -> Result<Vec<CustomTemplate>, String> {
        let name = name.trim();
        let count = name.chars().count();
        if count == 0 {
            return Err("템플릿 이름을 입력하세요".to_string());
        }
        if count > 40 {
            return Err("템플릿 이름은 40자 이하여야 합니다".to_string());
        }
        if name.chars().any(char::is_control) {
            return Err("템플릿 이름에 제어 문자를 사용할 수 없습니다".to_string());
        }
        let parsed: skin_core::Element = serde_json::from_value(element.clone())
            .map_err(|error| format!("템플릿 요소가 올바른 스킨 요소가 아닙니다: {error}"))?;
        let normalized = match &parsed {
            skin_core::Element::Container(container) => {
                let [_, _, width, height] = container.rect;
                if !width.is_finite()
                    || !height.is_finite()
                    || !(8.0..=4000.0).contains(&width)
                    || !(8.0..=4000.0).contains(&height)
                {
                    return Err("템플릿 컨테이너 크기는 8~4000px여야 합니다".to_string());
                }
                serde_json::to_value(&parsed).map_err(|error| error.to_string())?
            }
            _ => return Err("컨테이너(Container) 요소만 템플릿으로 저장할 수 있습니다".to_string()),
        };
        let key = name.to_lowercase();
        if let Some(existing) = self
            .settings
            .custom_templates
            .iter_mut()
            .find(|item| item.name.to_lowercase() == key)
        {
            existing.name = name.to_string();
            existing.element = normalized;
        } else {
            if self.settings.custom_templates.len() >= 20 {
                return Err("사용자 템플릿은 최대 20개까지 저장할 수 있습니다".to_string());
            }
            self.settings.custom_templates.push(CustomTemplate {
                name: name.to_string(),
                element: normalized,
            });
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(self.settings.custom_templates.clone())
    }

    /// Deletes the user-defined template with this name (case-insensitive;
    /// missing = no-op). Returns the remaining list.
    pub fn delete_custom_template(&mut self, name: &str) -> Result<Vec<CustomTemplate>, String> {
        let key = name.trim().to_lowercase();
        let before = self.settings.custom_templates.len();
        self.settings
            .custom_templates
            .retain(|item| item.name.to_lowercase() != key);
        if self.settings.custom_templates.len() != before {
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(self.settings.custom_templates.clone())
    }

    /// Enables/disables folder watching (persisted). The host stops or starts
    /// the filesystem watcher when the state snapshot reflects the change.
    pub fn set_watch_folders(&mut self, enabled: bool) -> Result<(), String> {
        if self.settings.watch_folders != enabled {
            self.settings.watch_folders = enabled;
            self.state_dirty = true;
            self.save_settings();
        }
        Ok(())
    }

    /// Full rescan of the configured sources (watcher re-enable, backend
    /// overflow/error, or when the library changed while a background scan ran).
    ///
    /// Existing order, excluded tracks and playback of a still-present current
    /// track are kept; if the current track disappeared, playback stops. New
    /// tracks are appended (or placed by the saved order) and missing tracks
    /// are dropped, matching what a restart would restore.
    pub fn rescan_sources(&mut self) -> RescanSummary {
        let excluded: HashSet<String> = self
            .settings
            .excluded_tracks
            .iter()
            .map(|path| path.to_lowercase())
            .collect();
        let library = {
            let mut ctx = ScanContext::new(self.index.as_mut());
            let tracks = scan_sources(&self.settings.sources, &mut ctx);
            ctx.flush();
            let keep: HashSet<String> = tracks
                .iter()
                .map(|track| track.path.to_lowercase())
                .collect();
            ctx.retain(&keep);
            tracks
        };
        let library = self.filter_library_exclusions(library);
        let library = Self::sort_library_tracks(&library, &self.settings.library_track_order);
        let new_queue = build_queue_tracks(
            &library,
            &self.settings.library_only_sources,
            &self.settings.playlist_extras,
            &self.settings.sources,
            &excluded,
            &self.settings.track_order,
            self.index.as_mut(),
        );
        let library_changed = self.library != library;
        self.library = library;
        let mut summary = self.reconcile_queue(new_queue);
        if library_changed {
            self.state_dirty = true;
            summary.changed = true;
        }
        summary
    }

    /// Captures the library sources for an off-lock background scan
    /// (`run_background_scan` + `finish_background_scan`). Marks the core as
    /// scanning with a fresh `0/0` progress snapshot so the UI shows progress.
    pub fn begin_scan(&mut self) -> ScanRequest {
        self.scanning = true;
        self.scan_progress = Some(ScanProgress::default());
        self.state_dirty = true;
        ScanRequest {
            config_path: self.config_path.clone(),
            sources: self.settings.sources.clone(),
            excluded: self
                .settings
                .excluded_tracks
                .iter()
                .map(|path| path.to_lowercase())
                .collect(),
            saved_order: self.settings.track_order.clone(),
        }
    }

    /// True while the deferred initial scan or an incremental add scan has not finished.
    pub fn is_scanning(&self) -> bool {
        self.scanning
    }

    /// Prepares a background scan for newly added folders/files. Only quick path
    /// validation/exclusion cleanup happens here; walking the folders and reading
    /// tags runs inside [`run_add_paths_scan`] off the core lock.
    pub fn begin_add_scan(&mut self, paths: &[String]) -> Result<AddScanRequest, String> {
        self.begin_add_scan_target(paths, AddScanTarget::Both)
    }

    /// Prepares a background scan that registers the paths in the library only.
    pub fn begin_library_scan(&mut self, paths: &[String]) -> Result<AddScanRequest, String> {
        self.begin_add_scan_target(paths, AddScanTarget::Library)
    }

    /// Prepares a background scan that appends the paths to the playlist only
    /// (no library source registration).
    pub fn begin_playlist_scan(&mut self, paths: &[String]) -> Result<AddScanRequest, String> {
        self.begin_add_scan_target(paths, AddScanTarget::Playlist)
    }

    fn begin_add_scan_target(
        &mut self,
        paths: &[String],
        target: AddScanTarget,
    ) -> Result<AddScanRequest, String> {
        if self.scanning {
            return Err("이미 음악 스캔이 진행 중입니다".to_string());
        }
        if paths.is_empty() {
            return Err("추가할 폴더가 없습니다".to_string());
        }
        let mut canonical_paths: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for raw in paths {
            match fs::canonicalize(raw) {
                Ok(canonical) => {
                    let is_dir = canonical.is_dir();
                    if !is_dir && !(canonical.is_file() && is_audio_file(&canonical)) {
                        errors.push(format!(
                            "{raw}: 폴더 또는 지원되는 오디오 파일이 아닙니다"
                        ));
                        continue;
                    }
                    let canonical_lower = canonical.to_string_lossy().to_lowercase();
                    let prefix = format!(
                        "{}{}",
                        canonical_lower,
                        std::path::MAIN_SEPARATOR
                    );
                    // Explicitly adding to the playlist (or legacy combined add)
                    // clears earlier removals under the dropped paths so removed
                    // tracks come back. A library-only add never touches the
                    // playlist or its removal memory.
                    if target != AddScanTarget::Library {
                        self.settings.excluded_tracks.retain(|entry| {
                            let lower = entry.to_lowercase();
                            !(lower == canonical_lower
                                || (is_dir && lower.starts_with(&prefix)))
                        });
                    }
                    // Explicitly adding paths to the library (or legacy combined
                    // add) revives tracks/folders previously removed from the
                    // library sidebar. Playlist-only drops never change library.
                    if target != AddScanTarget::Playlist {
                        let target_path = comparable_path(&canonical.to_string_lossy());
                        self.settings.excluded_library_tracks.retain(|entry| {
                            !is_within(&comparable_path(entry), &target_path)
                        });
                        self.settings.excluded_library_folders.retain(|entry| {
                            !is_within(&comparable_path(entry), &target_path)
                        });
                    }
                    let source_string = canonical.to_string_lossy().to_string();
                    if !canonical_paths
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&source_string))
                    {
                        canonical_paths.push(source_string);
                    }
                }
                Err(error) => errors.push(format!("{raw}: {error}")),
            }
        }
        if canonical_paths.is_empty() {
            let message = if errors.is_empty() {
                "추가할 폴더가 없습니다".to_string()
            } else {
                errors.join(" / ")
            };
            self.error = Some(message.clone());
            self.state_dirty = true;
            return Err(message);
        }
        self.scanning = true;
        self.scan_progress = Some(ScanProgress::default());
        self.state_dirty = true;
        Ok(AddScanRequest {
            config_path: self.config_path.clone(),
            paths: canonical_paths,
            target,
            errors,
        })
    }

    /// Applies the tracks from an incremental background scan and clears the
    /// scanning state. Library scans register sources and extend only the
    /// library catalog; playlist scans append only to the playlist queue
    /// (persisted as explicit playlist extras, never registering sources).
    /// Legacy combined scans do both. Existing playlist order and playback stay
    /// intact; new playlist tracks append at the end (partial tracks are kept
    /// when cancelled). Returns the number of newly added tracks.
    pub fn finish_add_paths_scan(
        &mut self,
        request: &AddScanRequest,
        outcome: AddScanOutcome,
    ) -> usize {
        let scanned_tracks: Vec<Track> = outcome.tracks;
        let added_count;
        match request.target {
            AddScanTarget::Playlist => {
                // Playlist-only drop: never register sources or library entries.
                let mut existing: HashSet<String> = self
                    .queue
                    .iter()
                    .map(|track| track.path.to_lowercase())
                    .collect();
                let mut added: Vec<Track> = Vec::new();
                for track in scanned_tracks {
                    let lower = track.path.to_lowercase();
                    if existing.insert(lower) {
                        added.push(track);
                    }
                }
                added_count = added.len();
                if added_count > 0 {
                    for track in &added {
                        if !self
                            .settings
                            .playlist_extras
                            .iter()
                            .any(|path| path.eq_ignore_ascii_case(&track.path))
                        {
                            self.settings.playlist_extras.push(track.path.clone());
                        }
                    }
                    self.queue.extend(added);
                    self.error = None;
                    if self.shuffle {
                        let len = self.queue.len();
                        self.shuffle_order = shuffled_order(len, self.current_index);
                        self.shuffle_pos = 0;
                    }
                    if self.status != PlaybackStatus::Stopped {
                        self.schedule_gapless();
                    }
                } else if !request.errors.is_empty() {
                    self.error = Some(request.errors.join(" / "));
                }
            }
            AddScanTarget::Library | AddScanTarget::Both => {
                // Library (and legacy Both): register sources in the library.
                let scanned_tracks = self.filter_library_exclusions(scanned_tracks);
                let register_sources = !scanned_tracks.is_empty() || request.errors.is_empty();
                if register_sources {
                    for source in &request.paths {
                        let already_known = self
                            .settings
                            .sources
                            .iter()
                            .any(|existing| existing.eq_ignore_ascii_case(source));
                        if !already_known {
                            self.settings.sources.push(source.clone());
                            if request.target == AddScanTarget::Library {
                                // New library-only source: its tracks stay out of
                                // the playlist unless explicitly added there.
                                self.settings.library_only_sources.push(source.clone());
                            }
                        } else if request.target == AddScanTarget::Both {
                            // Legacy combined add restores playlist membership.
                            self.settings
                                .library_only_sources
                                .retain(|existing| !existing.eq_ignore_ascii_case(source));
                        }
                    }
                }
                let mut existing_library: HashSet<String> = self
                    .library
                    .iter()
                    .map(|track| track.path.to_lowercase())
                    .collect();
                let mut added_library: Vec<Track> = Vec::new();
                for track in &scanned_tracks {
                    if existing_library.insert(track.path.to_lowercase()) {
                        added_library.push(track.clone());
                    }
                }
                let added_library_count = added_library.len();
                self.library.extend(added_library);
                if request.target == AddScanTarget::Both {
                    let mut existing_queue: HashSet<String> = self
                        .queue
                        .iter()
                        .map(|track| track.path.to_lowercase())
                        .collect();
                    let mut added_queue: Vec<Track> = Vec::new();
                    for track in scanned_tracks {
                        if existing_queue.insert(track.path.to_lowercase()) {
                            added_queue.push(track);
                        }
                    }
                    added_count = added_queue.len();
                    if added_count > 0 {
                        self.queue.extend(added_queue);
                        self.error = None;
                        if self.shuffle {
                            let len = self.queue.len();
                            self.shuffle_order = shuffled_order(len, self.current_index);
                            self.shuffle_pos = 0;
                        }
                        if self.status != PlaybackStatus::Stopped {
                            self.schedule_gapless();
                        }
                    } else if !request.errors.is_empty() {
                        self.error = Some(request.errors.join(" / "));
                    }
                } else {
                    // Library-only: playlist queue is untouched.
                    added_count = added_library_count;
                    if !request.errors.is_empty() && self.library.is_empty() {
                        self.error = Some(request.errors.join(" / "));
                    } else {
                        self.error = None;
                    }
                }
            }
        }
        self.scanning = false;
        self.scan_progress = None;
        self.state_dirty = true;
        self.persist_order();
        self.save_settings();
        added_count
    }

    /// Clears the scanning state without applying anything (e.g. worker spawn failure).
    pub fn abort_scan(&mut self) {
        self.scanning = false;
        self.scan_progress = None;
        self.state_dirty = true;
    }

    /// Updates scan progress from the worker thread; only effective while scanning.
    pub fn set_scan_progress(&mut self, scanned: usize, total: usize) {
        if !self.scanning {
            return;
        }
        let progress = ScanProgress { scanned, total };
        if self.scan_progress != Some(progress) {
            self.scan_progress = Some(progress);
            self.state_dirty = true;
        }
    }

    /// Applies the tracks produced by [`run_background_scan`] for `request` and
    /// leaves the scanning state. If sources, exclusions or the manual order
    /// changed while scanning (and the scan was not cancelled), a full
    /// `rescan_sources` reconciliation is used instead so concurrent edits win.
    /// A cancelled scan applies the partial tracks scanned so far without
    /// triggering a full rescan.
    pub fn finish_background_scan(
        &mut self,
        request: &ScanRequest,
        outcome: BackgroundScan,
    ) -> RescanSummary {
        let BackgroundScan {
            tracks, cancelled, ..
        } = outcome;
        let current_excluded: HashSet<String> = self
            .settings
            .excluded_tracks
            .iter()
            .map(|path| path.to_lowercase())
            .collect();
        let config_changed = request.sources != self.settings.sources
            || request.excluded != current_excluded
            || request.saved_order != self.settings.track_order;
        let summary = if config_changed && !cancelled {
            self.rescan_sources()
        } else {
            let tracks = self.filter_library_exclusions(tracks);
            let tracks = Self::sort_library_tracks(&tracks, &self.settings.library_track_order);
            let library_changed = self.library != tracks;
            self.library = tracks;
            let new_queue = build_queue_tracks(
                &self.library,
                &self.settings.library_only_sources,
                &self.settings.playlist_extras,
                &self.settings.sources,
                &current_excluded,
                &request.saved_order,
                self.index.as_mut(),
            );
            let mut summary = self.reconcile_queue(new_queue);
            if library_changed {
                self.state_dirty = true;
                summary.changed = true;
            }
            summary
        };
        self.scanning = false;
        self.scan_progress = None;
        if !summary.changed {
            // Always notify the UI so the loading state clears (e.g. empty library).
            self.state_dirty = true;
        }
        summary
    }

    /// Reconciles the queue with a freshly scanned queue (shared by full rescan
    /// and the deferred initial scan).
    fn reconcile_queue(&mut self, new_queue: Vec<Track>) -> RescanSummary {
        if new_queue == self.queue {
            return RescanSummary::default();
        }

        let old_index: HashMap<String, usize> = self
            .queue
            .iter()
            .enumerate()
            .map(|(index, track)| (track.path.to_lowercase(), index))
            .collect();
        let new_index: HashMap<String, usize> = new_queue
            .iter()
            .enumerate()
            .map(|(index, track)| (track.path.to_lowercase(), index))
            .collect();
        let added = new_queue
            .iter()
            .filter(|track| !old_index.contains_key(&track.path.to_lowercase()))
            .count();
        let removed = self
            .queue
            .iter()
            .filter(|track| !new_index.contains_key(&track.path.to_lowercase()))
            .count();
        let updated = new_queue
            .iter()
            .filter(|track| {
                old_index
                    .get(&track.path.to_lowercase())
                    .is_some_and(|&old| self.queue[old] != **track)
            })
            .count();

        let current_path = self
            .current_index
            .and_then(|index| self.queue.get(index))
            .map(|track| track.path.to_lowercase());
        let resolved_current = current_path
            .as_ref()
            .and_then(|path| new_index.get(path).copied());
        let current_missing = current_path.is_some() && resolved_current.is_none();

        self.queue = new_queue;
        if current_missing {
            // The current track vanished from disk (or was excluded): stop playback.
            self.engine.stop();
            self.serial = self.allocate_serial();
            self.status = PlaybackStatus::Stopped;
            self.current_index = None;
            self.pending_advance = None;
            self.last_position = None;
        } else {
            self.current_index = resolved_current;
        }

        if self.shuffle {
            self.shuffle_order = shuffled_order(self.queue.len(), self.current_index);
            self.shuffle_pos = 0;
        }
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();

        RescanSummary {
            added,
            removed,
            updated,
            changed: true,
        }
    }

    /// Incrementally reconciles the queue with filesystem changes reported by
    /// the folder watcher (`changed` holds the debounced event paths).
    ///
    /// Only the affected files/folders are scanned (metadata comes from the
    /// SQLite index); image additions/removals re-resolve covers for the
    /// affected folder subtree. Existing queue order and playback are kept
    /// unless the current track disappeared. Callers use [`Self::rescan_sources`]
    /// for full refreshes (startup, watcher re-enable, backend `need_rescan`).
    pub fn apply_fs_changes(&mut self, changed: &[PathBuf]) -> RescanSummary {
        if changed.is_empty() {
            return RescanSummary::default();
        }
        let sources = SourceEntry::collect(&self.settings.sources);
        if sources.is_empty() {
            return RescanSummary::default();
        }
        let excluded: HashSet<String> = self
            .settings
            .excluded_tracks
            .iter()
            .map(|path| path.to_lowercase())
            .collect();
        let known_folders: HashSet<String> = self
            .queue
            .iter()
            .map(|track| clean_lower(Path::new(&track.folder_key)))
            .chain(
                sources
                    .iter()
                    .filter(|source| source.is_dir)
                    .map(|source| source.lower.clone()),
            )
            .collect();

        let mut remove_files: HashSet<String> = HashSet::new();
        let mut remove_prefixes: HashSet<String> = HashSet::new();
        let mut cover_dirs: HashSet<String> = HashSet::new();
        let mut upserts: HashMap<String, Track> = HashMap::new();
        let mut handled_dirs: Vec<String> = Vec::new();

        for raw in changed {
            if raw.as_os_str().is_empty() {
                continue;
            }
            let canonical = fs::canonicalize(raw).ok();
            let lower = clean_lower(canonical.as_deref().unwrap_or(raw.as_path()));

            let Some(canonical) = canonical else {
                // Path no longer exists: deletion or moved-away file/folder.
                if is_image_file(raw) {
                    if let Some(parent) = raw.parent() {
                        if !parent.as_os_str().is_empty() {
                            cover_dirs.insert(clean_lower(parent));
                        }
                    }
                } else if is_audio_file(raw) {
                    if sources.iter().any(|source| source.contains_lower(&lower)) {
                        remove_files.insert(lower);
                    }
                } else if sources
                    .iter()
                    .any(|source| source.is_dir && is_strictly_within(&lower, &source.lower))
                {
                    // Removed/renamed directory: drop every cached track underneath it.
                    remove_prefixes.insert(lower);
                }
                continue;
            };

            if canonical.is_dir() {
                let Some(source) = sources
                    .iter()
                    .find(|source| source.is_dir && is_within(&lower, &source.lower))
                else {
                    continue;
                };
                if handled_dirs.iter().any(|done| is_within(&lower, done)) {
                    continue;
                }
                handled_dirs.push(lower.clone());
                let root = source.canonical.clone();
                let mut ctx = ScanContext::new(self.index.as_mut());
                // A known folder (already represented in the queue) only needs its
                // direct files re-checked — a directory-mtime bump from a change in a
                // large folder must not re-walk the whole subtree. New/unknown folders
                // are scanned recursively so nested files arriving with the folder
                // are picked up even if their own events were coalesced away.
                let mut tracks = if known_folders.contains(&lower) {
                    scan_flat(&root, &canonical, &mut ctx)
                } else {
                    scan_subtree(&root, &canonical, &mut ctx)
                };
                ctx.flush();
                for track in tracks.drain(..) {
                    upserts.insert(track.path.to_lowercase(), track);
                }
                continue;
            }

            if !canonical.is_file() {
                continue;
            }

            if let Some(single) = sources
                .iter()
                .find(|source| !source.is_dir && source.lower == lower)
            {
                // Single-file source: refresh that one track (covers from its folder).
                let mut ctx = ScanContext::new(self.index.as_mut());
                let track = scan_single_file(&single.canonical, &mut ctx);
                ctx.flush();
                upserts.insert(lower, track);
                continue;
            }

            if let Some(source) = sources
                .iter()
                .find(|source| source.is_dir && is_within(&lower, &source.lower))
            {
                let root = source.canonical.clone();
                handle_source_file(
                    &root,
                    &canonical,
                    &lower,
                    &mut upserts,
                    &mut cover_dirs,
                    self.index.as_mut(),
                );
                continue;
            }

            if is_image_file(&canonical) {
                // Cover image in the parent folder of a single-file source.
                if let Some(parent) = canonical.parent() {
                    let parent_lower = clean_lower(parent);
                    let single_file_parent = sources.iter().any(|source| {
                        !source.is_dir
                            && Path::new(&source.canonical)
                                .parent()
                                .is_some_and(|path| clean_lower(path) == parent_lower)
                    });
                    if single_file_parent {
                        cover_dirs.insert(parent_lower);
                    }
                }
            }
        }

        // Drop cache rows for files/folders that disappeared.
        if let Some(index) = self.index.as_mut() {
            for key in &remove_files {
                let _ = index.delete_exact(key);
            }
            for prefix in &remove_prefixes {
                let _ = index.delete_prefix(&format!("{prefix}\\"));
            }
        }

        // Rebuild the queue: existing positions are kept, fresh tracks replace
        // their old versions in place, new files are appended in path order.
        let current_path = self
            .current_index
            .and_then(|index| self.queue.get(index))
            .map(|track| track.path.to_lowercase());
        let upserts_snapshot = upserts.clone();
        let old_queue = std::mem::take(&mut self.queue);
        let mut removed = 0usize;
        let mut updated = 0usize;
        let mut new_queue: Vec<Track> = Vec::with_capacity(old_queue.len());
        for track in old_queue {
            let lower = track.path.to_lowercase();
            let removed_file = remove_files.contains(&lower)
                || remove_prefixes
                    .iter()
                    .any(|prefix| is_strictly_within(&lower, prefix));
            if removed_file {
                removed += 1;
                continue;
            }
            match upserts.remove(&lower) {
                Some(fresh) => {
                    if fresh != track {
                        updated += 1;
                    }
                    new_queue.push(fresh);
                }
                None => new_queue.push(track),
            }
        }
        let mut added_tracks: Vec<Track> = upserts
            .into_values()
            .filter(|track| !excluded.contains(&track.path.to_lowercase()))
            .collect();
        added_tracks.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
        let library_excluded_tracks: HashSet<String> = self
            .settings
            .excluded_library_tracks
            .iter()
            .map(|path| comparable_path(path))
            .collect();
        let library_excluded_folders: HashSet<String> = self
            .settings
            .excluded_library_folders
            .iter()
            .map(|path| comparable_path(path))
            .collect();
        // New files under library-only sources or removed from the playlist stay
        // in the library and are not auto-added to the playlist. Normal sources
        // keep the legacy auto-playlist behavior.
        let queue_added: Vec<Track> = added_tracks
            .iter()
            .filter(|track| {
                let lower = track.path.to_lowercase();
                !excluded.contains(&lower)
                    && !path_in_sources(&track.path, &self.settings.library_only_sources)
                    && !track_in_library_exclusions(
                        track,
                        &library_excluded_tracks,
                        &library_excluded_folders,
                    )
            })
            .cloned()
            .collect();
        let added = queue_added.len();
        new_queue.extend(queue_added);

        // Update the independent library catalog (all source changes).
        let old_library = std::mem::take(&mut self.library);
        let mut library_changed = false;
        let mut new_library: Vec<Track> = Vec::with_capacity(old_library.len() + added_tracks.len());
        for track in old_library {
            let lower = track.path.to_lowercase();
            if track_in_library_exclusions(
                &track,
                &library_excluded_tracks,
                &library_excluded_folders,
            ) {
                library_changed = true;
                continue;
            }
            let removed_file = remove_files.contains(&lower)
                || remove_prefixes
                    .iter()
                    .any(|prefix| is_strictly_within(&lower, prefix));
            if removed_file {
                library_changed = true;
                continue;
            }
            match upserts_snapshot.get(&lower) {
                Some(fresh) => {
                    if *fresh != track {
                        library_changed = true;
                    }
                    new_library.push(fresh.clone());
                }
                None => new_library.push(track),
            }
        }
        for track in added_tracks {
            if track_in_library_exclusions(
                &track,
                &library_excluded_tracks,
                &library_excluded_folders,
            ) {
                continue;
            }
            if !new_library
                .iter()
                .any(|existing| existing.path.eq_ignore_ascii_case(&track.path))
            {
                new_library.push(track);
                library_changed = true;
            }
        }

        // Cover image changes: re-resolve covers for the affected folder subtrees.
        if !cover_dirs.is_empty() {
            updated += refresh_affected_covers(&mut new_queue, &cover_dirs, &sources);
            if refresh_affected_covers(&mut new_library, &cover_dirs, &sources) > 0 {
                library_changed = true;
            }
        }

        let changed = added > 0 || removed > 0 || updated > 0 || library_changed;
        self.queue = new_queue;
        let new_library =
            Self::sort_library_tracks(&new_library, &self.settings.library_track_order);
        self.library = new_library;
        if !changed {
            return RescanSummary::default();
        }

        match current_path {
            Some(path) => {
                if let Some(index) = self
                    .queue
                    .iter()
                    .position(|track| track.path.to_lowercase() == path)
                {
                    self.current_index = Some(index);
                } else {
                    self.engine.stop();
                    self.serial = self.allocate_serial();
                    self.status = PlaybackStatus::Stopped;
                    self.current_index = None;
                    self.pending_advance = None;
                    self.last_position = None;
                }
            }
            None => self.current_index = None,
        }
        if self.shuffle {
            self.shuffle_order = shuffled_order(self.queue.len(), self.current_index);
            self.shuffle_pos = 0;
        }
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();

        RescanSummary {
            added,
            removed,
            updated,
            changed: true,
        }
    }

    pub fn set_spectrum_active(&mut self, active: bool) {
        self.spectrum_active = active;
        self.engine.set_spectrum_active(active);
    }

    pub fn clear_error(&mut self) {
        if self.error.take().is_some() {
            self.state_dirty = true;
        }
    }

    /// Removes one track from the playlist and remembers the removal so it stays
    /// gone from the playlist after restart. The library catalog and library
    /// sources are untouched. Removing the playing track stops playback.
    pub fn remove_track(&mut self, index: usize) -> Result<(), String> {
        if index >= self.queue.len() {
            return Err(format!("invalid queue index: {index}"));
        }
        let removed_path = self.queue.get(index).map(|track| track.path.clone());
        self.remove_indices(&[index], true);
        if let Some(path) = removed_path {
            self.settings
                .playlist_extras
                .retain(|extra| !extra.eq_ignore_ascii_case(&path));
            self.save_settings();
        }
        Ok(())
    }

    /// Removes all queued tracks that live directly in `folder_key`.
    pub fn remove_folder(&mut self, folder_key: &str) -> Result<(), String> {
        let indices: Vec<usize> = self
            .queue
            .iter()
            .enumerate()
            .filter(|(_, track)| track.folder_key.eq_ignore_ascii_case(folder_key))
            .map(|(index, _)| index)
            .collect();
        if indices.is_empty() {
            return Ok(());
        }
        self.remove_indices(&indices, true);
        Ok(())
    }

    /// Removes a configured music folder (or single-file source) from the
    /// library: every queued track inside it is removed and the source is
    /// dropped from settings so it stays gone after restart. Unknown paths are
    /// a no-op. Returns true when a source was removed.
    pub fn remove_source(&mut self, path: &str) -> Result<bool, String> {
        // Compare normalized (verbatim prefix stripped) lower-case keys: sources
        // restored from settings may be plain paths while queued tracks carry
        // canonical `\\?\` paths.
        let target = comparable_path(path);
        if target.is_empty() {
            return Ok(false);
        }
        let before = self.settings.sources.len();
        self.settings
            .sources
            .retain(|source| comparable_path(source) != target);
        if self.settings.sources.len() == before {
            return Ok(false);
        }
        self.settings
            .library_only_sources
            .retain(|source| comparable_path(source) != target);
        self.settings
            .playlist_extras
            .retain(|path| !is_within(&comparable_path(path), &target));
        self.settings
            .excluded_library_tracks
            .retain(|path| !is_within(&comparable_path(path), &target));
        self.settings
            .excluded_library_folders
            .retain(|path| !is_within(&comparable_path(path), &target));
        self.library
            .retain(|track| !is_within(&comparable_path(&track.path), &target));
        let indices: Vec<usize> = self
            .queue
            .iter()
            .enumerate()
            .filter(|(_, track)| is_within(&comparable_path(&track.path), &target))
            .map(|(index, _)| index)
            .collect();
        if !indices.is_empty() {
            // remove_indices also stops/adjusts playback and saves settings.
            self.remove_indices(&indices, true);
        }
        self.state_dirty = true;
        self.save_settings();
        Ok(true)
    }

    /// Removes every configured music folder/source and all queued tracks from
    /// the library. Files on disk are untouched; removed tracks are remembered
    /// in `excludedTracks` (re-adding a folder restores them). Returns how many
    /// queued tracks were removed.
    pub fn remove_all_sources(&mut self) -> Result<usize, String> {
        let count = self.queue.len();
        if count == 0 && self.settings.sources.is_empty() {
            return Ok(0);
        }
        if count > 0 {
            let indices: Vec<usize> = (0..count).collect();
            self.remove_indices(&indices, true);
        }
        self.settings.sources.clear();
        self.settings.library_only_sources.clear();
        self.settings.playlist_extras.clear();
        self.settings.excluded_library_tracks.clear();
        self.settings.excluded_library_folders.clear();
        self.library.clear();
        self.state_dirty = true;
        self.persist_order();
        self.save_settings();
        Ok(count)
    }

    /// Sorts the queue in place by `key` (ascending or descending) and saves the
    /// new order. The playing track keeps playing: `current_index` follows it,
    /// shuffle order is rebuilt around it and gapless next-track is rescheduled.
    /// Ties keep the existing relative order; missing artist/album values sort
    /// last in both directions.
    pub fn sort_queue(&mut self, key: SortKey, descending: bool) -> Result<(), String> {
        if self.queue.len() < 2 {
            return Ok(());
        }
        let current_path = self
            .current_index
            .and_then(|index| self.queue.get(index))
            .map(|track| track.path.clone());
        self.queue
            .sort_by(|a, b| compare_tracks(a, b, key, descending));
        if let Some(path) = current_path {
            self.current_index = self.queue.iter().position(|track| track.path == path);
        }
        if self.shuffle {
            self.shuffle_order = shuffled_order(self.queue.len(), self.current_index);
            self.shuffle_pos = 0;
        }
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Returns the indices (in queue order) of tracks matching the advanced
    /// search query. An empty/invalid query matches every track.
    pub fn search_queue(&self, query: &str) -> Vec<usize> {
        let terms = search::parse_query(query);
        self.queue
            .iter()
            .enumerate()
            .filter(|(_, track)| search::track_matches(track, &terms))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn move_track(&mut self, from: usize, to: usize) -> Result<(), String> {
        let len = self.queue.len();
        if from >= len || to >= len {
            return Err("invalid move range".to_string());
        }
        if from == to {
            return Ok(());
        }
        let track = self.queue.remove(from);
        self.queue.insert(to, track);
        if let Some(current) = self.current_index {
            if current == from {
                self.current_index = Some(to);
            } else if from < current && to >= current {
                self.current_index = Some(current - 1);
            } else if from > current && to <= current {
                self.current_index = Some(current + 1);
            }
        }
        if self.shuffle {
            self.shuffle_order = shuffled_order(len, self.current_index);
            self.shuffle_pos = 0;
        }
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Moves a folder group within the manual queue order. `folder_key` is the
    /// folder being dragged and `target_key` the folder it is dropped before or
    /// after. All tracks of every folder keep their relative order and become
    /// contiguous in the rebuilt queue. Playback follows the current track.
    pub fn move_folder(
        &mut self,
        folder_key: &str,
        target_key: &str,
        after: bool,
    ) -> Result<(), String> {
        if folder_key.eq_ignore_ascii_case(target_key) {
            return Ok(());
        }
        let mut order: Vec<String> = Vec::new();
        for track in &self.queue {
            if !order
                .iter()
                .any(|key| key.eq_ignore_ascii_case(&track.folder_key))
            {
                order.push(track.folder_key.clone());
            }
        }
        let Some(from_pos) = order
            .iter()
            .position(|key| key.eq_ignore_ascii_case(folder_key))
        else {
            return Err("folder not found in queue".to_string());
        };
        if !order
            .iter()
            .any(|key| key.eq_ignore_ascii_case(target_key))
        {
            return Err("target folder not found in queue".to_string());
        }
        let moved = order.remove(from_pos);
        let target_pos = order
            .iter()
            .position(|key| key.eq_ignore_ascii_case(target_key))
            .ok_or_else(|| "target folder not found in queue".to_string())?;
        let insert_at = if after { target_pos + 1 } else { target_pos };
        if insert_at == from_pos {
            // Dropping right before the next folder or right after the previous
            // one keeps the existing order.
            order.insert(from_pos, moved);
            return Ok(());
        }
        order.insert(insert_at, moved);

        let current_path = self
            .current_index
            .and_then(|index| self.queue.get(index))
            .map(|track| track.path.clone());
        let old_queue = std::mem::take(&mut self.queue);
        let mut buckets: Vec<(String, Vec<Track>)> = order
            .iter()
            .map(|key| (key.clone(), Vec::new()))
            .collect();
        for track in old_queue {
            if let Some((_, bucket)) = buckets
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case(&track.folder_key))
            {
                bucket.push(track);
            } else {
                buckets.push((track.folder_key.clone(), vec![track]));
            }
        }
        self.queue = buckets
            .into_iter()
            .flat_map(|(_, tracks)| tracks)
            .collect();
        if let Some(path) = current_path {
            self.current_index = self.queue.iter().position(|track| track.path == path);
        }
        if self.shuffle {
            let len = self.queue.len();
            self.shuffle_order = shuffled_order(len, self.current_index);
            self.shuffle_pos = 0;
        }
        if self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();
        Ok(())
    }

    /// Drops remembered M3U files that no longer exist, persists the change and
    /// returns the remaining paths (most recent first).
    pub fn sync_m3u_paths(&mut self) -> Vec<String> {
        let existing = self.existing_m3u_paths();
        if existing != self.settings.m3u_paths {
            self.settings.m3u_paths = existing.clone();
            self.state_dirty = true;
            self.save_settings();
        }
        existing
    }

    fn existing_m3u_paths(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut paths = Vec::new();
        for raw in &self.settings.m3u_paths {
            let Some(path) = normalize_existing_m3u_path(raw) else {
                continue;
            };
            if seen.insert(comparable_path(&path)) {
                paths.push(path);
            }
        }
        paths
    }

    /// Moves an existing M3U file to the front of the remembered list.
    fn remember_m3u_path(&mut self, raw: &str) -> bool {
        let Some(path) = normalize_existing_m3u_path(raw) else {
            return false;
        };
        let key = comparable_path(&path);
        let mut paths = self.existing_m3u_paths();
        paths.retain(|entry| comparable_path(entry) != key);
        paths.insert(0, path);
        let changed = paths != self.settings.m3u_paths;
        self.settings.m3u_paths = paths;
        changed
    }

    /// Writes the queue as an extended M3U playlist (UTF-8, absolute paths) and
    /// remembers the saved file location (most recent first).
    pub fn export_m3u(&mut self, path: &str) -> Result<usize, String> {
        let mut out = String::from("#EXTM3U\n");
        for track in &self.queue {
            let title = sanitize_line(&track.title);
            let artist = track
                .artist
                .as_deref()
                .map(sanitize_line)
                .filter(|value| !value.is_empty());
            let display = match artist {
                Some(artist) => format!("{artist} - {title}"),
                None => title,
            };
            out.push_str(&format!(
                "#EXTINF:{},{}\n{}\n",
                track.duration_ms / 1000,
                display,
                track.path
            ));
        }
        if let Some(parent) = Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        fs::write(path, out).map_err(|error| format!("M3U 저장 실패: {error}"))?;
        self.remember_m3u_path(path);
        self.state_dirty = true;
        self.save_settings();
        Ok(self.queue.len())
    }

    /// Imports paths from an M3U/M3U8 file (absolute, file:// URLs, or paths
    /// relative to the playlist file), appends the playable ones to the queue as
    /// playlist-only tracks (persisted as playlist extras, never registering
    /// library sources), and remembers the opened file location (most recent
    /// first).
    pub fn import_m3u(&mut self, path: &str) -> Result<Vec<Track>, String> {
        let playlist_path =
            fs::canonicalize(path).map_err(|error| format!("M3U 열기 실패: {error}"))?;
        let content = fs::read_to_string(&playlist_path)
            .map_err(|error| format!("M3U 읽기 실패: {error}"))?;
        let base = playlist_path.parent().unwrap_or_else(|| Path::new("."));
        let content = content.trim_start_matches('\u{feff}');
        let mut entries: Vec<String> = Vec::new();
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(resolved) = resolve_playlist_entry(base, line) {
                entries.push(resolved);
            }
        }
        if entries.is_empty() {
            return Err("M3U에서 재생 가능한 파일을 찾지 못했습니다".to_string());
        }

        // M3U entries are playlist-only additions: reuse library metadata when
        // available and scan other files like playlist drops, so a later folder
        // rescan keeps them in the queue instead of filtering them out.
        let mut seen: HashSet<String> = HashSet::new();
        let mut files: Vec<PathBuf> = Vec::new();
        for raw in &entries {
            let Ok(canonical) = fs::canonicalize(raw) else {
                continue;
            };
            if !canonical.is_file() || !is_audio_file(&canonical) {
                continue;
            }
            if seen.insert(comparable_path(&canonical.to_string_lossy())) {
                files.push(canonical);
            }
        }
        if files.is_empty() {
            return Err("M3U에서 재생 가능한 파일을 찾지 못했습니다".to_string());
        }

        let mut candidates: Vec<Track> = Vec::new();
        let mut ctx = ScanContext::new(self.index.as_mut());
        for file in &files {
            let key = comparable_path(&file.to_string_lossy());
            let library_track = self
                .library
                .iter()
                .find(|track| comparable_path(&track.path) == key)
                .cloned();
            if let Some(track) = library_track {
                candidates.push(track);
            } else {
                candidates.push(scan_playlist_extra_file(
                    file,
                    &self.settings.sources,
                    &mut ctx,
                ));
            }
        }
        ctx.flush();

        let mut existing: HashSet<String> = self
            .queue
            .iter()
            .map(|track| comparable_path(&track.path))
            .collect();
        let mut added: Vec<Track> = Vec::new();
        let mut changed = false;
        for track in candidates {
            let key = comparable_path(&track.path);
            // Explicitly opening an M3U clears earlier playlist removals for its
            // tracks, like dropping them onto the playlist.
            let before = self.settings.excluded_tracks.len();
            self.settings
                .excluded_tracks
                .retain(|entry| comparable_path(entry) != key);
            changed |= self.settings.excluded_tracks.len() != before;
            if !self
                .settings
                .playlist_extras
                .iter()
                .any(|extra| comparable_path(extra) == key)
            {
                self.settings.playlist_extras.push(track.path.clone());
                changed = true;
            }
            if existing.insert(key) {
                added.push(track);
                changed = true;
            }
        }
        if !added.is_empty() {
            self.queue.extend(added.iter().cloned());
            self.error = None;
            if self.shuffle {
                let len = self.queue.len();
                self.shuffle_order = shuffled_order(len, self.current_index);
                self.shuffle_pos = 0;
            }
            if self.status != PlaybackStatus::Stopped {
                self.schedule_gapless();
            }
        } else if changed {
            self.error = None;
        }
        if changed {
            self.persist_order();
        }
        self.remember_m3u_path(path);
        self.state_dirty = true;
        self.save_settings();
        Ok(added)
    }

    fn remove_indices(&mut self, indices: &[usize], remember_excluded: bool) {
        let remove_set: HashSet<usize> = indices
            .iter()
            .copied()
            .filter(|&index| index < self.queue.len())
            .collect();
        if remove_set.is_empty() {
            return;
        }

        let current_removed = self
            .current_index
            .is_some_and(|current| remove_set.contains(&current));

        if remember_excluded {
            for &index in &remove_set {
                if let Some(track) = self.queue.get(index) {
                    let lower = track.path.to_lowercase();
                    if !self
                        .settings
                        .excluded_tracks
                        .iter()
                        .any(|entry| entry.eq_ignore_ascii_case(&lower))
                    {
                        self.settings.excluded_tracks.push(lower);
                    }
                }
            }
        }

        let mut new_queue = Vec::with_capacity(self.queue.len() - remove_set.len());
        for (index, track) in self.queue.drain(..).enumerate() {
            if !remove_set.contains(&index) {
                new_queue.push(track);
            }
        }
        self.queue = new_queue;

        if current_removed {
            self.engine.stop();
            self.serial = self.allocate_serial();
            self.status = PlaybackStatus::Stopped;
            self.current_index = None;
            self.pending_advance = None;
            self.last_position = None;
        } else if let Some(current) = self.current_index {
            let removed_before = remove_set.iter().filter(|&&index| index < current).count();
            self.current_index = Some(current - removed_before);
        }

        if self.shuffle {
            self.shuffle_order = shuffled_order(self.queue.len(), self.current_index);
            self.shuffle_pos = 0;
        }
        if !current_removed && self.status != PlaybackStatus::Stopped {
            self.schedule_gapless();
        }
        self.persist_order();
        self.state_dirty = true;
        self.save_settings();
    }

    fn persist_order(&mut self) {
        self.settings.track_order = self.queue.iter().map(|track| track.path.clone()).collect();
        // Keep the library's independent folder order complete for new/removed
        // folders, but never reorder existing entries to match the playlist.
        self.settings.library_folder_order = self.effective_library_folder_order();
    }

    /// Called frequently by the host: processes engine events, auto-advances the
    /// queue at end of track, and returns state/position/spectrum updates.
    pub fn tick(&mut self) -> TickResult {
        for event in self.engine.take_events() {
            match event {
                AudioEvent::TrackAdvanced {
                    from_serial,
                    to_serial,
                    boundary_frames,
                } => {
                    if from_serial == self.serial {
                        if let Some(pending) = self.pending_advance.as_mut() {
                            if pending.from_serial == from_serial
                                && pending.next_serial == to_serial
                            {
                                pending.boundary_frames = Some(boundary_frames);
                            }
                        }
                    }
                }
                AudioEvent::TrackEnded { serial } if serial == self.serial => {
                    if self.status == PlaybackStatus::Playing {
                        let next = self
                            .current_index
                            .and_then(|index| self.next_gapless_index(index));
                        match next {
                            Some(next_index) => {
                                if let Err(message) = self.play_index(next_index) {
                                    self.error = Some(message);
                                    self.status = PlaybackStatus::Stopped;
                                    self.pending_advance = None;
                                    self.state_dirty = true;
                                }
                            }
                            None => {
                                self.status = PlaybackStatus::Stopped;
                                self.pending_advance = None;
                                self.last_position = None;
                                self.state_dirty = true;
                            }
                        }
                    }
                }
                AudioEvent::Error { serial, message } if serial == self.serial => {
                    self.engine.stop();
                    self.status = PlaybackStatus::Stopped;
                    self.error = Some(message);
                    self.pending_advance = None;
                    self.last_position = None;
                    self.state_dirty = true;
                }
                _ => {}
            }
        }

        // Runtime plugin failures (trap / non-zero code) are bypassed by the
        // engine and surfaced once here.
        let plugin_errors = self.engine.take_plugin_errors();
        if !plugin_errors.is_empty() {
            let message = plugin_errors.join(" / ");
            self.error = Some(match self.error.take() {
                Some(existing) if existing != message => format!("{existing} / {message}"),
                _ => message,
            });
            self.state_dirty = true;
        }

        // Gapless handoff: the next stream was already appended to the same ring.
        // Switch the UI/current track once playback reaches its boundary frame.
        let mut advanced_gapless = false;
        if self.status == PlaybackStatus::Playing {
            if let Some(pending) = self.pending_advance {
                if pending.from_serial == self.serial {
                    if let Some(boundary) = pending.boundary_frames {
                        if boundary > 0 && self.engine.played_frames() >= boundary {
                            self.current_index = Some(pending.next_index);
                            self.serial = pending.next_serial;
                            if self.shuffle {
                                if let Some(pos) = self
                                    .shuffle_order
                                    .iter()
                                    .position(|&index| index == pending.next_index)
                                {
                                    self.shuffle_pos = pos;
                                }
                            }
                            self.engine.mark_track_boundary(boundary);
                            self.last_position = None;
                            self.error = None;
                            self.state_dirty = true;
                            advanced_gapless = true;
                        }
                    }
                }
            }
        }
        if advanced_gapless {
            // Schedule the track after the one that just started playing.
            self.schedule_gapless();
        }

        let state = if self.state_dirty {
            self.state_dirty = false;
            Some(self.state())
        } else {
            None
        };
        let state_changed = state.is_some();

        let position = self.current_index.and_then(|index| {
            self.queue.get(index).map(|track| {
                let raw = self.engine.position_ms();
                PositionUpdate {
                    position_ms: if track.duration_ms > 0 {
                        raw.min(track.duration_ms)
                    } else {
                        raw
                    },
                    duration_ms: track.duration_ms,
                }
            })
        });
        let position_changed = position != self.last_position;
        self.last_position = position.clone();
        let position_out = if self.status != PlaybackStatus::Stopped
            || state_changed
            || position_changed
        {
            position
        } else {
            None
        };

        let (spectrum, levels) = if self.spectrum_active && self.status == PlaybackStatus::Playing {
            (
                Some(self.engine.spectrum_snapshot()),
                Some(self.engine.levels_snapshot()),
            )
        } else {
            (None, None)
        };

        TickResult {
            state,
            position: position_out,
            spectrum,
            levels,
        }
    }

    fn next_index_after(&self, index: usize, wrap: bool) -> Option<usize> {
        let len = self.queue.len();
        if len == 0 {
            return None;
        }
        if self.shuffle && self.shuffle_order.len() == len {
            let pos = if self.shuffle_order.get(self.shuffle_pos) == Some(&index) {
                self.shuffle_pos
            } else {
                self.shuffle_order.iter().position(|&i| i == index)?
            };
            let next = pos + 1;
            if next < len {
                Some(self.shuffle_order[next])
            } else if wrap {
                Some(self.shuffle_order[0])
            } else {
                None
            }
        } else {
            let next = index + 1;
            if next < len {
                Some(next)
            } else if wrap {
                Some(0)
            } else {
                None
            }
        }
    }

    fn save_settings(&self) {
        let Some(path) = &self.config_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.settings) {
            let _ = fs::write(path, json);
        }
    }
}

/// Reads cover art bytes for the UI (served to the WebView as a Blob URL).
pub fn read_cover_bytes(path: &str) -> Result<Vec<u8>, String> {
    let path = Path::new(path);
    if !is_image_file(path) {
        return Err("지원하지 않는 이미지 형식입니다".into());
    }
    let metadata = fs::metadata(path).map_err(|e| format!("커버 이미지를 열 수 없습니다: {e}"))?;
    if !metadata.is_file() {
        return Err("커버 이미지가 파일이 아닙니다".into());
    }
    if metadata.len() > MAX_COVER_BYTES {
        return Err("커버 이미지가 너무 큽니다".into());
    }
    fs::read(path).map_err(|e| format!("커버 이미지를 읽을 수 없습니다: {e}"))
}

/// Reads a cover for display, shrinking large raster artwork to a JPEG
/// thumbnail no larger than `max_side` pixels on its longest edge. Small
/// images, SVGs and undecodable files are returned as-is so the UI can sniff
/// the format and render them directly.
pub fn read_cover_thumb_bytes(path: &str, max_side: u32) -> Result<Vec<u8>, String> {
    let _slot = CoverThumbSlot::acquire();
    let raw = read_cover_bytes(path)?;
    let max_side = max_side.clamp(64, 2048);
    let Ok(reader) = image::ImageReader::new(Cursor::new(&raw)).with_guessed_format() else {
        return Ok(raw);
    };
    let Ok((width, height)) = reader.into_dimensions() else {
        return Ok(raw);
    };
    if width == 0 || height == 0 || width.max(height) <= max_side {
        return Ok(raw);
    }
    let Ok(image) = image::load_from_memory(&raw) else {
        return Ok(raw);
    };
    let scale = max_side as f64 / width.max(height) as f64;
    let target_width = ((width as f64 * scale).round() as u32).max(1);
    let target_height = ((height as f64 * scale).round() as u32).max(1);
    let resized = image
        .resize(
            target_width,
            target_height,
            image::imageops::FilterType::Lanczos3,
        )
        .to_rgb8();
    let mut encoded = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, COVER_THUMB_QUALITY);
    if encoder.encode_image(&resized).is_err() {
        return Ok(raw);
    }
    Ok(encoded)
}

fn sanitize_line(value: &str) -> String {
    value.replace(['\r', '\n'], " ").trim().to_string()
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16)?;
            let low = (bytes[index + 2] as char).to_digit(16)?;
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Resolves one M3U entry to an existing local file: absolute path, `file://`
/// URL, or a path relative to the playlist's own directory.
fn resolve_playlist_entry(base_dir: &Path, raw: &str) -> Option<String> {
    let entry = raw.trim();
    if entry.is_empty() {
        return None;
    }
    let decoded = match entry.strip_prefix("file://") {
        Some(rest) => percent_decode(rest).unwrap_or_else(|| rest.to_string()),
        None => entry.to_string(),
    };
    let mut candidate = decoded.replace('/', std::path::MAIN_SEPARATOR_STR);
    #[cfg(windows)]
    {
        // file:///C:/Music becomes "/C:/Music"; drop the separator before the drive letter.
        let bytes = candidate.as_bytes();
        if bytes.len() >= 3 && bytes[0] == b'\\' && bytes[2] == b':' {
            candidate = candidate[1..].to_string();
        }
    }
    let path = PathBuf::from(candidate);
    let resolved = if path.is_absolute() {
        path
    } else {
        base_dir.join(path)
    };
    resolved
        .is_file()
        .then(|| resolved.to_string_lossy().to_string())
}

/// Fisher-Yates shuffle driven by a small xorshift PRNG (no extra dependency).
/// When `first` is given, that index is placed at the head of the order.
fn compare_text(a: &str, b: &str, descending: bool) -> Ordering {
    let ord = a.to_lowercase().cmp(&b.to_lowercase());
    if descending {
        ord.reverse()
    } else {
        ord
    }
}

/// Missing/blank values stay after present values regardless of direction.
fn compare_optional_text(a: Option<&str>, b: Option<&str>, descending: bool) -> Ordering {
    let a = a.map(str::trim).filter(|value| !value.is_empty());
    let b = b.map(str::trim).filter(|value| !value.is_empty());
    match (a, b) {
        (Some(a), Some(b)) => compare_text(a, b, descending),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_tracks(a: &Track, b: &Track, key: SortKey, descending: bool) -> Ordering {
    match key {
        SortKey::Title => compare_text(&a.title, &b.title, descending),
        SortKey::FileName => compare_text(&a.file_name, &b.file_name, descending),
        SortKey::Folder => compare_text(&a.folder_label, &b.folder_label, descending)
            .then_with(|| compare_text(&a.file_name, &b.file_name, descending)),
        SortKey::Artist => {
            compare_optional_text(a.artist.as_deref(), b.artist.as_deref(), descending)
                .then_with(|| compare_text(&a.title, &b.title, descending))
        }
        SortKey::Album => {
            compare_optional_text(a.album.as_deref(), b.album.as_deref(), descending)
                .then_with(|| {
                    compare_optional_text(a.artist.as_deref(), b.artist.as_deref(), descending)
                })
                .then_with(|| compare_text(&a.title, &b.title, descending))
        }
        SortKey::Duration => {
            let ord = a.duration_ms.cmp(&b.duration_ms);
            let ord = if descending { ord.reverse() } else { ord };
            ord.then_with(|| compare_text(&a.title, &b.title, descending))
        }
    }
}

fn shuffled_order(len: usize, first: Option<usize>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    if len > 1 {
        let mut seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15);
        seed ^= (len as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        if seed == 0 {
            seed = 0xdead_beef_cafe_babe;
        }
        for i in (1..len).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let j = (seed % (i as u64 + 1)) as usize;
            order.swap(i, j);
        }
    }
    if let Some(first) = first {
        if let Some(pos) = order.iter().position(|&index| index == first) {
            order.swap(0, pos);
        }
    }
    order
}

/// True when `track` matches a persisted list-only library deletion (exact
/// track path or its folder group key, both compared verbatim-prefix agnostic).
fn track_in_library_exclusions(
    track: &Track,
    excluded_tracks: &HashSet<String>,
    excluded_folders: &HashSet<String>,
) -> bool {
    (!excluded_tracks.is_empty() && excluded_tracks.contains(&comparable_path(&track.path)))
        || (!excluded_folders.is_empty()
            && excluded_folders.contains(&comparable_path(&track.folder_key)))
}

/// True when `path` is one of the configured library-only sources or lies under one.
fn path_in_sources(path: &str, sources: &[String]) -> bool {
    let target = comparable_path(path);
    sources.iter().any(|source| {
        let root = comparable_path(source);
        is_within(&target, &root)
    })
}

/// Builds the playlist queue from the scanned library: tracks from normal
/// (auto) sources are included, tracks from library-only sources are excluded
/// unless explicitly listed in `playlist_extras` (e.g. played from library or
/// dropped directly onto the playlist). Extra paths outside the library are
/// scanned on demand without registering sources.
fn build_queue_tracks(
    library: &[Track],
    library_only_sources: &[String],
    playlist_extras: &[String],
    sources: &[String],
    excluded: &HashSet<String>,
    saved_order: &[String],
    index: Option<&mut LibraryIndex>,
) -> Vec<Track> {
    let mut tracks: Vec<Track> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut by_path: HashMap<String, Track> = HashMap::new();
    for track in library {
        by_path.insert(track.path.to_lowercase(), track.clone());
    }
    for track in library {
        let lower = track.path.to_lowercase();
        if excluded.contains(&lower) || path_in_sources(&track.path, library_only_sources) {
            continue;
        }
        if seen.insert(lower) {
            tracks.push(track.clone());
        }
    }
    let mut ctx = ScanContext::new(index);
    for raw in playlist_extras {
        let lower = raw.to_lowercase();
        if excluded.contains(&lower) || !seen.insert(lower.clone()) {
            continue;
        }
        if let Some(track) = by_path.get(&lower) {
            tracks.push(track.clone());
            continue;
        }
        let path = Path::new(raw);
        if path.is_file() && is_audio_file(path) {
            tracks.push(scan_playlist_extra_file(path, sources, &mut ctx));
        }
    }
    ctx.flush();
    apply_saved_order(&mut tracks, saved_order);
    tracks
}

/// Scans one playlist-extra file that is not in the library catalog. Uses the
/// owning configured source as its scan root when available so relative paths,
/// folder labels and inherited covers match the original library track.
fn scan_playlist_extra_file(
    path: &Path,
    sources: &[String],
    ctx: &mut ScanContext,
) -> Track {
    let Ok(canonical) = fs::canonicalize(path) else {
        return scan_single_file(path, ctx);
    };
    let canonical_lower = clean_lower(&canonical);
    for source in sources {
        let Ok(root) = fs::canonicalize(source) else {
            continue;
        };
        if root.is_file() {
            if root == canonical {
                return scan_single_file(&canonical, ctx);
            }
            continue;
        }
        if root.is_dir() && is_within(&canonical_lower, &clean_lower(&root)) {
            let parent = canonical
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone());
            let cover = resolve_cover(&root, &parent);
            return build_track_cached(&root, &canonical, &parent, cover, ctx);
        }
    }
    scan_single_file(&canonical, ctx)
}

/// Scans every configured source for the library catalog. Library data is
/// independent from the playlist: exclusions and saved playlist order are
/// applied later when the playlist queue is built from the catalog.
fn scan_sources(sources: &[String], ctx: &mut ScanContext) -> Vec<Track> {
    let mut tracks: Vec<Track> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for source in sources {
        if ctx.cancelled() {
            break;
        }
        let Ok(canonical) = fs::canonicalize(source) else {
            continue;
        };
        let candidates = if canonical.is_dir() {
            scan_tree(&canonical, &canonical, ctx)
        } else if is_audio_file(&canonical) {
            if ctx.cancelled() {
                Vec::new()
            } else {
                vec![scan_single_file(&canonical, ctx)]
            }
        } else {
            continue;
        };
        for track in candidates {
            let lower = track.path.to_lowercase();
            if seen.insert(lower) {
                tracks.push(track);
            }
        }
    }
    tracks
}

/// Stable-sorts `tracks` so paths listed in `saved_order` keep their saved
/// positions; paths not listed keep their relative order after the listed ones.
fn apply_saved_order(tracks: &mut [Track], saved_order: &[String]) {
    if saved_order.is_empty() {
        return;
    }
    let order: HashMap<&str, usize> = saved_order
        .iter()
        .enumerate()
        .map(|(index, path)| (path.as_str(), index))
        .collect();
    tracks.sort_by_key(|track| order.get(track.path.as_str()).copied().unwrap_or(usize::MAX));
}

/// Full scan of a directory source: walks `dir` (normally == `root`), collects
/// folder covers inside the walk and reads metadata through the index.
fn scan_tree(root: &Path, dir: &Path, ctx: &mut ScanContext) -> Vec<Track> {
    let mut audio_files: Vec<PathBuf> = Vec::new();
    let mut images_by_dir: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();

    for entry in WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if ctx.cancelled() {
            return Vec::new();
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if is_audio_file(path) {
            audio_files.push(path.to_path_buf());
        } else if is_image_file(path) {
            if let Some(parent) = path.parent() {
                images_by_dir
                    .entry(parent.to_path_buf())
                    .or_default()
                    .push(path.to_path_buf());
            }
        }
    }

    let mut dir_cover: HashMap<PathBuf, PathBuf> = HashMap::new();
    for (dir, mut images) in images_by_dir {
        images.sort_by_key(|path| cover_rank(path));
        if let Some(best) = images.into_iter().next() {
            dir_cover.insert(dir, best);
        }
    }

    let mut tracks = Vec::with_capacity(audio_files.len());
    for path in audio_files {
        if ctx.cancelled() {
            break;
        }
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let cover = find_cover_for_dir(&parent, root, &dir_cover);
        tracks.push(build_track_cached(root, &path, &parent, cover, ctx));
    }
    sort_by_relative_path(&mut tracks);
    tracks
}

/// Full scan of one directory source.
fn scan_source(root: &Path, ctx: &mut ScanContext) -> Vec<Track> {
    scan_tree(root, root, ctx)
}

/// Scans only the direct audio files of `dir` (no recursion). Used for known
/// folders when a directory-mtime event arrives without any new file.
fn scan_flat(root: &Path, dir: &Path, ctx: &mut ScanContext) -> Vec<Track> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let cover = resolve_cover(root, dir);
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_audio_file(path))
        .collect();
    paths.sort();
    let mut tracks: Vec<Track> = Vec::with_capacity(paths.len());
    for path in paths {
        if ctx.cancelled() {
            break;
        }
        tracks.push(build_track_cached(root, &path, dir, cover.clone(), ctx));
    }
    sort_by_relative_path(&mut tracks);
    tracks
}

/// Recursively scans a newly discovered folder under a directory source,
/// resolving covers against the full ancestor chain up to `root`.
fn scan_subtree(root: &Path, dir: &Path, ctx: &mut ScanContext) -> Vec<Track> {
    let mut audio_files: Vec<PathBuf> = Vec::new();
    for entry in WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file() && is_audio_file(entry.path()) {
            audio_files.push(entry.path().to_path_buf());
        }
    }
    let mut covers: HashMap<(PathBuf, PathBuf), Option<PathBuf>> = HashMap::new();
    let mut tracks = Vec::with_capacity(audio_files.len());
    for path in audio_files {
        if ctx.cancelled() {
            break;
        }
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let cover = resolve_cover_cached(root, &parent, &mut covers);
        tracks.push(build_track_cached(root, &path, &parent, cover, ctx));
    }
    sort_by_relative_path(&mut tracks);
    tracks
}

fn sort_by_relative_path(tracks: &mut [Track]) {
    tracks.sort_by(|a, b| {
        a.relative_path
            .to_lowercase()
            .cmp(&b.relative_path.to_lowercase())
    });
}

fn scan_single_file(path: &Path, ctx: &mut ScanContext) -> Track {
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let cover = resolve_cover(&parent, &parent);
    build_track_cached(&parent, path, &parent, cover, ctx)
}

fn images_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_image_file(path))
        .collect()
}

/// Finds the nearest folder cover, walking up towards the source root. This lets
/// `Album/cover.jpg` apply to tracks in `Album/CD1/` when `CD1` has no image.
fn find_cover_for_dir(
    start: &Path,
    root: &Path,
    dir_cover: &HashMap<PathBuf, PathBuf>,
) -> Option<PathBuf> {
    let mut dir = start;
    loop {
        if let Some(cover) = dir_cover.get(dir) {
            return Some(cover.clone());
        }
        if dir == root {
            break;
        }
        match dir.parent() {
            Some(parent) if parent.starts_with(root) => dir = parent,
            _ => break,
        }
    }
    None
}

/// Resolves the cover for `folder` by walking up to `root`: the nearest folder
/// containing images wins, and inside a folder the best-ranked image wins.
fn resolve_cover(root: &Path, folder: &Path) -> Option<PathBuf> {
    let mut dir = folder.to_path_buf();
    loop {
        if let Some(best) = images_in_dir(&dir)
            .into_iter()
            .min_by_key(|path| cover_rank(path))
        {
            return Some(best);
        }
        if dir == root {
            break;
        }
        match dir.parent() {
            Some(parent) if parent.starts_with(root) && parent != dir => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    None
}

fn resolve_cover_cached(
    root: &Path,
    folder: &Path,
    cache: &mut HashMap<(PathBuf, PathBuf), Option<PathBuf>>,
) -> Option<PathBuf> {
    let key = (root.to_path_buf(), folder.to_path_buf());
    if let Some(found) = cache.get(&key) {
        return found.clone();
    }
    let found = resolve_cover(root, folder);
    cache.insert(key, found.clone());
    found
}

// ---- Incremental filesystem-change handling (watcher events) ----

/// Normalizes a path for case-insensitive prefix comparisons (lowercase, `/` -> `\`).
fn clean_lower(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let trimmed = raw.trim_end_matches('\\');
    if trimmed.is_empty() || trimmed.ends_with(':') {
        raw
    } else {
        trimmed.to_string()
    }
}

/// Lower-cased path key with Windows verbatim prefixes (`\\?\`, `\\?\UNC\`)
/// removed so plain configured sources and canonicalized track paths compare equal.
fn comparable_path(raw: &str) -> String {
    let cleaned = clean_lower(Path::new(raw));
    if let Some(rest) = cleaned.strip_prefix(r"\\?\unc\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = cleaned.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        cleaned
    }
}

/// Removes a Windows verbatim prefix (`\\?\` / `\\?\UNC\`) for display and
/// persistence, leaving other platforms' paths untouched.
fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| text.strip_prefix(r"\\?\unc\"))
    {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// Canonicalizes an existing M3U file path for the remembered list; missing
/// files and directories return None.
fn normalize_existing_m3u_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let canonical = fs::canonicalize(trimmed).ok()?;
    if !canonical.is_file() {
        return None;
    }
    Some(
        strip_verbatim_prefix(&canonical)
            .to_string_lossy()
            .to_string(),
    )
}

/// `path_lower` is `dir_lower` itself or anywhere underneath it.
fn is_within(path_lower: &str, dir_lower: &str) -> bool {
    path_lower == dir_lower
        || (path_lower.len() > dir_lower.len()
            && path_lower.starts_with(dir_lower)
            && path_lower
                .as_bytes()
                .get(dir_lower.len())
                .is_some_and(|byte| *byte == b'\\'))
}

/// `path_lower` is strictly underneath `dir_lower` (not equal).
fn is_strictly_within(path_lower: &str, dir_lower: &str) -> bool {
    path_lower.len() > dir_lower.len() && is_within(path_lower, dir_lower)
}

/// A configured source (folder or single audio file) resolved for incremental
/// event matching. Membership follows `scan_sources` order: first match wins.
struct SourceEntry {
    canonical: PathBuf,
    lower: String,
    is_dir: bool,
}

impl SourceEntry {
    fn collect(sources: &[String]) -> Vec<Self> {
        sources
            .iter()
            .filter_map(|source| {
                let canonical = fs::canonicalize(source).ok()?;
                let is_dir = canonical.is_dir();
                if !is_dir && !is_audio_file(&canonical) {
                    return None;
                }
                let lower = clean_lower(&canonical);
                Some(Self {
                    canonical,
                    lower,
                    is_dir,
                })
            })
            .collect()
    }

    fn contains_lower(&self, path_lower: &str) -> bool {
        if self.is_dir {
            is_within(path_lower, &self.lower)
        } else {
            path_lower == self.lower
        }
    }
}

/// Handles an existing file that lives inside a directory source: audio files
/// are re-scanned/added, images mark their parent folder for cover refresh.
fn handle_source_file(
    root: &Path,
    canonical: &Path,
    lower: &str,
    upserts: &mut HashMap<String, Track>,
    cover_dirs: &mut HashSet<String>,
    index: Option<&mut LibraryIndex>,
) {
    if is_audio_file(canonical) {
        let parent = canonical
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.to_path_buf());
        let cover = resolve_cover(root, &parent);
        let mut ctx = ScanContext::new(index);
        let track = build_track_cached(root, canonical, &parent, cover, &mut ctx);
        ctx.flush();
        upserts.insert(lower.to_string(), track);
    } else if is_image_file(canonical) {
        if let Some(parent) = canonical.parent() {
            cover_dirs.insert(clean_lower(parent));
        }
    }
}

/// Re-resolves covers for queue tracks whose folder is at or under any of
/// `cover_dirs`; returns how many tracks changed.
fn refresh_affected_covers(
    queue: &mut [Track],
    cover_dirs: &HashSet<String>,
    sources: &[SourceEntry],
) -> usize {
    let mut cache: HashMap<(PathBuf, PathBuf), Option<PathBuf>> = HashMap::new();
    let mut updated = 0usize;
    for track in queue.iter_mut() {
        let lower = track.path.to_lowercase();
        let Some(source) = sources
            .iter()
            .find(|source| source.contains_lower(&lower))
        else {
            continue;
        };
        let folder = PathBuf::from(&track.folder_key);
        let folder_lower = clean_lower(&folder);
        if !cover_dirs
            .iter()
            .any(|dir| is_within(&folder_lower, dir))
        {
            continue;
        }
        let root = if source.is_dir {
            source.canonical.clone()
        } else {
            folder.clone()
        };
        let cover = resolve_cover_cached(&root, &folder, &mut cache)
            .map(|path| path.to_string_lossy().to_string());
        if track.cover_path != cover {
            track.cover_path = cover;
            updated += 1;
        }
    }
    updated
}

fn cover_rank(
    path: &Path,
) -> (
    u8,
    std::cmp::Reverse<u32>,
    std::cmp::Reverse<u32>,
    std::cmp::Reverse<String>,
) {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Dated/numbered covers generated by the cover-finder plugin take priority,
    // newest date and highest number first, without deleting older files.
    if let Some((date, number)) = cover_finder::dated_cover_key(&stem) {
        return (
            0,
            std::cmp::Reverse(date),
            std::cmp::Reverse(number),
            std::cmp::Reverse(stem),
        );
    }
    let priority = match stem.as_str() {
        "cover" => 1,
        "folder" => 2,
        "front" => 3,
        "album" => 4,
        "artwork" => 5,
        "thumb" => 6,
        _ => 11,
    };
    (
        priority,
        std::cmp::Reverse(0),
        std::cmp::Reverse(0),
        std::cmp::Reverse(stem),
    )
}

fn build_track_cached(
    root: &Path,
    path: &Path,
    parent: &Path,
    cover: Option<PathBuf>,
    ctx: &mut ScanContext,
) -> Track {
    let stem = path
        .file_stem()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default()
        });
    let meta = ctx.meta_for(path, &stem);
    build_track(root, path, parent, cover, meta)
}

fn build_track(
    root: &Path,
    path: &Path,
    parent: &Path,
    cover: Option<PathBuf>,
    meta: TrackMeta,
) -> Track {
    let path_string = path.to_string_lossy().to_string();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let relative_path = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let folder_key = parent.to_string_lossy().to_string();
    let folder_label = parent
        .strip_prefix(root)
        .ok()
        .map(|relative| {
            if relative.as_os_str().is_empty() {
                ".".to_string()
            } else {
                relative.to_string_lossy().replace('\\', "/")
            }
        })
        .unwrap_or_else(|| ".".to_string());
    let cover_path = cover.map(|value| value.to_string_lossy().to_string());

    Track {
        id: path_string.clone(),
        path: path_string,
        file_name,
        relative_path,
        folder_key,
        folder_label,
        cover_path,
        title: meta.title,
        artist: meta.artist,
        album: meta.album,
        duration_ms: meta.duration_ms,
        track_number: meta.track_number,
        replaygain_track_gain: meta.replaygain_track_gain,
        replaygain_track_peak: meta.replaygain_track_peak,
        replaygain_album_gain: meta.replaygain_album_gain,
        replaygain_album_peak: meta.replaygain_album_peak,
    }
}

/// Parses ReplayGain gain strings such as "-7.13 dB" or "+2.0dB".
pub(crate) fn parse_gain_db(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    let number = trimmed
        .strip_suffix("dB")
        .or_else(|| trimmed.strip_suffix("db"))
        .or_else(|| trimmed.strip_suffix("DB"))
        .unwrap_or(trimmed)
        .trim();
    number
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
}

pub(crate) fn parse_peak(raw: &str) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)
}

fn is_audio_file(path: &Path) -> bool {
    extension_matches(path, AUDIO_EXTENSIONS)
}

fn is_image_file(path: &Path) -> bool {
    extension_matches(path, IMAGE_EXTENSIONS)
}

fn extension_matches(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| extensions.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_checks_are_case_insensitive() {
        assert!(is_audio_file(Path::new("song.MP3")));
        assert!(is_audio_file(Path::new("a/b/track.flac")));
        assert!(!is_audio_file(Path::new("cover.jpg")));
        assert!(is_image_file(Path::new("folder.JPG")));
        assert!(!is_image_file(Path::new("notes.txt")));
    }

    #[test]
    fn replaygain_mode_selects_the_right_tags() {
        // Off always bypasses ReplayGain.
        assert_eq!(
            replaygain_gain_for_mode(ReplayGainMode::Off, Some(-6.0206), None, Some(-9.0), None),
            1.0
        );
        // Track mode uses track tags.
        let track = replaygain_gain_for_mode(
            ReplayGainMode::Track,
            Some(-6.0206),
            None,
            Some(-12.0),
            None,
        );
        assert!((track - 0.5).abs() < 0.002, "track gain: {track}");
        // Album mode prefers album tags...
        let album = replaygain_gain_for_mode(
            ReplayGainMode::Album,
            Some(-6.0206),
            None,
            Some(-12.0),
            None,
        );
        assert!((album - 0.25).abs() < 0.002, "album gain: {album}");
        // ...and falls back to track tags when album gain is missing.
        let fallback = replaygain_gain_for_mode(
            ReplayGainMode::Album,
            Some(-6.0206),
            Some(0.5),
            None,
            None,
        );
        assert!((fallback - 0.5).abs() < 0.002, "fallback gain: {fallback}");
        // Peak limiting applies in album mode too.
        let limited = replaygain_gain_for_mode(
            ReplayGainMode::Album,
            None,
            None,
            Some(6.0),
            Some(0.8),
        );
        assert!((limited - 1.25).abs() < 0.002, "limited gain: {limited}");
    }

    #[test]
    fn replaygain_tag_strings_are_parsed() {
        assert_eq!(parse_gain_db("-7.13 dB"), Some(-7.13));
        assert_eq!(parse_gain_db(" +2.0db "), Some(2.0));
        assert_eq!(parse_gain_db("1.5"), Some(1.5));
        assert_eq!(parse_gain_db("loud"), None);
        assert_eq!(parse_gain_db("NaN"), None);
        assert_eq!(parse_peak("0.976562"), Some(0.976562));
        assert_eq!(parse_peak("0"), None);
        assert_eq!(parse_peak("bad"), None);
    }

    #[test]
    fn shuffle_order_is_a_permutation_with_requested_head() {
        let order = shuffled_order(10, Some(4));
        assert_eq!(order.len(), 10);
        assert_eq!(order[0], 4);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..10).collect::<Vec<_>>());

        assert!(shuffled_order(0, None).is_empty());
        assert_eq!(shuffled_order(1, Some(0)), vec![0]);
    }
}
