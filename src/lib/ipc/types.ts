// Mirror of the Rust IPC contract in crates/app-core/src/lib.rs.
// Keep in sync with serde(rename_all = "camelCase") types.

import type { SkinInfo } from "../skin/types";
import type { LayoutConfig } from "../layout";

export type PlaybackStatus = "stopped" | "playing" | "paused";
export type RepeatMode = "off" | "all" | "one";
export type PlaylistView = "list" | "gallery" | "thumbnail" | "masonry";
export type LibraryView = "list" | "grid" | "thumbnailTracks";
export type ReplayGainMode = "off" | "track" | "album";
export type AppearanceScope = "library" | "playlist";

/** Text sizes/colors and thumbnail scale for one sidebar/playlist pane. */
export interface AppearanceSettings {
  /** Folder/album title size in CSS px (10..24). */
  titleSize: number;
  /** Folder/album title color as #rrggbb. */
  titleColor: string;
  /** Track list size in CSS px (9..22). */
  trackSize: number;
  /** Track list color as #rrggbb. */
  trackColor: string;
  /** Thumbnail scale percentage (60..160, 100 = default). */
  thumbnailScale: number;
}

export interface Appearance {
  library: AppearanceSettings;
  playlist: AppearanceSettings;
}

export const EQ_BANDS = 10;
export const SPECTRUM_BANDS = 32;

export interface Track {
  id: string;
  path: string;
  fileName: string;
  relativePath: string;
  folderKey: string;
  folderLabel: string;
  coverPath: string | null;
  title: string;
  artist: string | null;
  album: string | null;
  durationMs: number;
  trackNumber: number | null;
  replaygainTrackGain?: number | null;
  replaygainTrackPeak?: number | null;
  replaygainAlbumGain?: number | null;
  replaygainAlbumPeak?: number | null;
}

export type SortKey = "title" | "artist" | "album" | "duration" | "fileName" | "folder";

/** Named search query saved as a reusable "smart playlist". */
export interface SmartPlaylist {
  name: string;
  query: string;
}

/** User-defined container template ("symbol") captured from the skin maker. */
export interface CustomTemplate {
  name: string;
  /** Normalized skin-core Container element JSON. */
  element: Record<string, unknown>;
}

export interface ScanProgress {
  scanned: number;
  total: number;
}

export interface PlayerState {
  /** Monotonic snapshot sequence; older snapshots are ignored by the store. */
  stateSeq: number;
  /** Initial background library scan is still running (queue fills in when done). */
  scanning: boolean;
  /** Progress of the running background scan (null outside the initial scan). */
  scanProgress: ScanProgress | null;
  status: PlaybackStatus;
  currentTrack: Track | null;
  currentIndex: number | null;
  /** Playlist queue (playback order, independent from the library catalog). */
  queue: Track[];
  /** All tracks scanned from configured library sources (library sidebar). */
  libraryTracks: Track[];
  volume: number;
  sources: string[];
  error: string | null;
  repeatMode: RepeatMode;
  shuffle: boolean;
  eqEnabled: boolean;
  eqGains: number[];
  playlistView: PlaylistView;
  /** Left library pane presentation. */
  libraryView: LibraryView;
  /** Left library pane width in CSS pixels (resizable 220..560, persisted). */
  libraryWidth: number;
  smartPlaylists: SmartPlaylist[];
  /** Remembered M3U playlist files (most recent first; missing files removed). */
  m3uPaths: string[];
  /** User-defined container templates ("symbols"). */
  customTemplates: CustomTemplate[];
  activeSkin: string;
  skins: SkinInfo[];
  plugins: PluginInfo[];
  activeVisualizer: string | null;
  replayGain: ReplayGainMode;
  /** Configured source folders are watched for filesystem changes. */
  watchFolders: boolean;
  /** Text sizes/colors and thumbnail scale for the library and playlist panes. */
  appearance: Appearance;
  /** Closing the window keeps the app in the system tray (off = exit on close). */
  closeToTray: boolean;
  /** Per-track custom row background colors (#rrggbb) keyed by Track.id. */
  trackColors: Record<string, string>;
  /** Settings + library index are stored next to the executable (portable). */
  portable: boolean;
  /** Folder currently holding settings.json / library-index.sqlite3. */
  storageDir: string | null;
  /** Ask before deleting songs/folders (default on). */
  confirmDelete: boolean;
  /** Move deleted song/folder files to the Recycle Bin (default off = list only). */
  deleteToTrash: boolean;
  /** Left library sidebar hidden (panel dock toggle, persisted). */
  libraryHidden: boolean;
  /** Playlist panel hidden (panel dock toggle, persisted). */
  playlistHidden: boolean;
  /** Versioned in-window panel layout tree (library / player / playlist). */
  layout: LayoutConfig;
  /** Independent folder display order for the library sidebar (not synced with playlist). */
  libraryFolderOrder: string[];
}

export interface PluginParamInfo {
  id: string;
  name: string;
  min: number;
  max: number;
  default: number;
  step: number;
  unit: string | null;
  value: number;
}

export interface PluginInfo {
  id: string;
  name: string;
  version: string;
  author: string | null;
  description: string | null;
  kind: string;
  /** Action id for kind "action" (e.g. "cover-finder"). */
  action: string | null;
  /** Right-click menu label for kind "action". */
  menuLabel: string | null;
  builtIn: boolean;
  /** DSP: in the audio chain. Visualizer: active visualizer. Action: enabled tool. */
  enabled: boolean;
  params: PluginParamInfo[];
}

/** AIMP analog VU panel parameters from skin.ini ([VU] / [VU_L] / [VU_R]). */
export interface VuPanelConfig {
  minAngle: number;
  minLevel: number;
  zeroAngle: number;
  zeroLevel: number;
  maxAngle: number;
  maxLevel: number;
  pivotPointX: number;
  pivotPointY: number;
  mobilityNegative: number;
  mobilityPositive: number;
}

/** One analog VU panel: face/needle/glass PNG data URLs plus pivot config. */
export interface VuPanelBundle {
  face: string;
  needle: string;
  glass: string | null;
  width: number;
  height: number;
  config: VuPanelConfig;
}

export interface VuMeterSkinInfo {
  id: string;
  name: string;
  builtIn: boolean;
}

export interface VuMeterSkinBundle {
  id: string;
  name: string;
  background: string | null;
  left: VuPanelBundle;
  right: VuPanelBundle | null;
  single: boolean;
}

export interface VuMeterSkinsResponse {
  skins: VuMeterSkinInfo[];
  activeSkin: string;
  bundle: VuMeterSkinBundle;
}

/** Result returned by the `find_cover_for_track` plugin command. */
export interface CoverFinderResult {
  trackId: string;
  coverPath: string;
  matchedAlbum: string;
  matchedArtist: string;
  provider: string;
  updatedTracks: number;
}

export interface PositionUpdate {
  positionMs: number;
  durationMs: number;
}

/** Release announced by the update manifest (when newer than the current app). */
export interface UpdateInfo {
  currentVersion: string;
  version: string;
  notes: string | null;
  /** Publish time as Unix seconds, when present in the manifest. */
  date: number | null;
  target: string;
}

/** Progress event for `install_update` (`updater:progress`). */
export interface UpdateProgress {
  phase: "downloading" | "installing";
  downloaded: number;
  total: number | null;
}
