import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppearanceScope,
  AppearanceSettings,
  LibraryView,
  PlayerState,
  PlaylistView,
  PositionUpdate,
  RepeatMode,
  ReplayGainMode,
  SortKey,
  SmartPlaylist,
  Track,
  UpdateInfo,
  UpdateProgress,
  CustomTemplate,
  CoverFinderResult,
  VuMeterSkinBundle,
  VuMeterSkinsResponse,
} from "./types";
import type { SkinBundle, SkinInfo } from "../skin/types";
import type { LayoutConfig } from "../layout";

// UI -> Rust: commands only. Rust -> UI: state snapshot, position anchors, spectrum frames.
export const api = {
  getState: () => invoke<PlayerState>("get_state"),
  addPaths: (paths: string[]) => invoke<void>("add_paths", { paths }),
  addLibraryPaths: (paths: string[]) => invoke<void>("add_library_paths", { paths }),
  addPlaylistPaths: (paths: string[]) => invoke<void>("add_playlist_paths", { paths }),
  addLibraryPathsToPlaylist: (paths: string[]) =>
    invoke<number>("add_library_paths_to_playlist", { paths }),
  playLibraryPath: (path: string) => invoke<void>("play_library_path", { path }),
  readCover: (path: string) => invoke<ArrayBuffer | number[]>("read_cover", { path }),
  readCoverThumb: (path: string, maxSide?: number) =>
    invoke<ArrayBuffer | number[]>("read_cover_thumb", { path, maxSide }),
  playIndex: (index: number) => invoke<void>("play_index", { index }),
  togglePause: () => invoke<void>("toggle_pause"),
  nextTrack: () => invoke<void>("next_track"),
  prevTrack: () => invoke<void>("prev_track"),
  stop: () => invoke<void>("stop"),
  seek: (positionMs: number) => invoke<void>("seek", { positionMs }),
  setVolume: (volume: number) => invoke<void>("set_volume", { volume }),
  setRepeatMode: (mode: RepeatMode) => invoke<void>("set_repeat_mode", { mode }),
  setShuffle: (enabled: boolean) => invoke<void>("set_shuffle", { enabled }),
  setEqEnabled: (enabled: boolean) => invoke<void>("set_eq_enabled", { enabled }),
  setEqGains: (gains: number[]) => invoke<void>("set_eq_gains", { gains }),
  setPlaylistView: (view: PlaylistView) => invoke<void>("set_playlist_view", { view }),
  setLibraryView: (view: LibraryView) => invoke<void>("set_library_view", { view }),
  setLayout: (layout: LayoutConfig) => invoke<void>("set_layout", { layout }),
  setLibraryWidth: (width: number) => invoke<void>("set_library_width", { width }),
  setAppearance: (scope: AppearanceScope, settings: AppearanceSettings) =>
    invoke<void>("set_appearance", { scope, settings }),
  setCloseToTray: (enabled: boolean) =>
    invoke<void>("set_close_to_tray", { enabled }),
  setTrackColor: (trackId: string, color: string | null) =>
    invoke<void>("set_track_color", { trackId, color }),
  setConfirmDelete: (enabled: boolean) => invoke<void>("set_confirm_delete", { enabled }),
  setDeleteToTrash: (enabled: boolean) => invoke<void>("set_delete_to_trash", { enabled }),
  setLibraryHidden: (hidden: boolean) => invoke<void>("set_library_hidden", { hidden }),
  setPlaylistHidden: (hidden: boolean) => invoke<void>("set_playlist_hidden", { hidden }),
  setLibraryFolderOrder: (order: string[]) =>
    invoke<void>("set_library_folder_order", { order }),
  moveFolder: (folderKey: string, targetKey: string, after: boolean) =>
    invoke<void>("move_folder", { folderKey, targetKey, after }),
  revealInExplorer: (path: string) => invoke<void>("reveal_in_explorer", { path }),
  setPortableStorage: (enabled: boolean) =>
    invoke<void>("set_portable_storage", { enabled }),
  deleteTrack: (index: number, toTrash: boolean) =>
    invoke<void>("delete_track", { index, toTrash }),
  deleteFolder: (folderKey: string, toTrash: boolean) =>
    invoke<number>("delete_folder", { folderKey, toTrash }),
  deleteLibraryTrack: (path: string, toTrash: boolean) =>
    invoke<void>("delete_library_track", { path, toTrash }),
  deleteLibraryFolder: (folderKey: string, toTrash: boolean) =>
    invoke<number>("delete_library_folder", { folderKey, toTrash }),
  removeSource: (path: string) => invoke<boolean>("remove_source", { path }),
  removeAllSources: () => invoke<number>("remove_all_sources"),
  setSpectrumActive: (active: boolean) => invoke<void>("set_spectrum_active", { active }),
  clearError: () => invoke<void>("clear_error"),
  moveTrack: (from: number, to: number) => invoke<void>("move_track", { from, to }),
  sortQueue: (key: SortKey, descending: boolean) =>
    invoke<void>("sort_queue", { key, descending }),
  searchTracks: (query: string) => invoke<number[]>("search_tracks", { query }),
  saveSmartPlaylist: (name: string, query: string) =>
    invoke<SmartPlaylist[]>("save_smart_playlist", { name, query }),
  deleteSmartPlaylist: (name: string) => invoke<void>("delete_smart_playlist", { name }),
  saveCustomTemplate: (name: string, elementJson: string) =>
    invoke<CustomTemplate[]>("save_custom_template", { name, elementJson }),
  deleteCustomTemplate: (name: string) =>
    invoke<CustomTemplate[]>("delete_custom_template", { name }),
  exportM3u: (path: string) => invoke<number>("export_m3u", { path }),
  importM3u: (path: string) => invoke<Track[]>("import_m3u", { path }),
  syncM3uPaths: () => invoke<string[]>("sync_m3u_paths"),
  getSkinBundle: () => invoke<SkinBundle | null>("get_skin_bundle"),
  openSkinEditorWindow: () => invoke<void>("open_skin_editor_window"),
  setSkin: (id: string) => invoke<void>("set_skin", { id }),
  getSkinBundleFor: (id: string) => invoke<SkinBundle | null>("get_skin_bundle_for", { id }),
  saveSkin: (skinJson: string, assets: Record<string, string>) =>
    invoke<SkinInfo>("save_skin", { skinJson, assets }),
  deleteSkin: (id: string) => invoke<boolean>("delete_skin", { id }),
  setPluginEnabled: (id: string, enabled: boolean) =>
    invoke<void>("set_plugin_enabled", { id, enabled }),
  setPluginParam: (pluginId: string, paramId: string, value: number) =>
    invoke<void>("set_plugin_param", { pluginId, paramId, value }),
  getVisualizerScript: (id: string) => invoke<string>("get_visualizer_script", { id }),
  getVuMeterSkins: (pluginId: string) =>
    invoke<VuMeterSkinsResponse>("get_vumeter_skins", { pluginId }),
  setVuMeterSkin: (pluginId: string, skinId: string) =>
    invoke<VuMeterSkinBundle>("set_vumeter_skin", { pluginId, skinId }),
  findCoverForTrack: (trackId: string) =>
    invoke<CoverFinderResult>("find_cover_for_track", { trackId }),
  setReplayGainMode: (mode: ReplayGainMode) =>
    invoke<void>("set_replay_gain_mode", { mode }),
  quitApp: () => invoke<void>("quit_app"),
  setWatchFolders: (enabled: boolean) => invoke<void>("set_watch_folders", { enabled }),
  cancelScan: () => invoke<boolean>("cancel_scan"),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (enabled: boolean) => invoke<boolean>("set_autostart", { enabled }),
  appVersion: () => invoke<string>("app_version"),
  checkUpdate: () => invoke<UpdateInfo | null>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
  onUpdaterProgress: (callback: (progress: UpdateProgress) => void): Promise<UnlistenFn> =>
    listen<UpdateProgress>("updater:progress", (event) => callback(event.payload)),
  onState: (callback: (state: PlayerState) => void): Promise<UnlistenFn> =>
    listen<PlayerState>("player:state", (event) => callback(event.payload)),
  onPosition: (callback: (position: PositionUpdate) => void): Promise<UnlistenFn> =>
    listen<PositionUpdate>("player:position", (event) => callback(event.payload)),
  onSpectrum: (callback: (bands: number[]) => void): Promise<UnlistenFn> =>
    listen<number[]>("player:spectrum", (event) => callback(event.payload)),
  onLevels: (callback: (levels: [number, number]) => void): Promise<UnlistenFn> =>
    listen<[number, number]>("player:levels", (event) => callback(event.payload)),
};
