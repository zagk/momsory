import { open, save } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api } from "./ipc/api";
import {
  EQ_BANDS,
  SPECTRUM_BANDS,
  type Appearance,
  type AppearanceScope,
  type AppearanceSettings,
  type LibraryView,
  type PlayerState,
  type PlaylistView,
  type PositionUpdate,
  type RepeatMode,
  type ReplayGainMode,
  type SortKey,
  type Track,
  type VuMeterSkinsResponse,
} from "./ipc/types";
import type { SkinBundle } from "./skin/types";
import { invalidateCover } from "./covers";
import {
  DEFAULT_LIBRARY_WIDTH,
  MAX_LIBRARY_WIDTH,
  MIN_LIBRARY_WIDTH,
  defaultLayout,
  findPanelHidden,
  layoutForPreset,
  canHidePlaylist,
  layoutLibraryWidth,
  normalizeLayout,
  setPanelHiddenInTree,
  setPanelSizeInTree,
  type LayoutConfig,
  type PanelId,
} from "./layout";

const DEFAULT_APPEARANCE: Appearance = {
  library: {
    titleSize: 13,
    titleColor: "#e3eaf2",
    trackSize: 12.5,
    trackColor: "#c6d2e0",
    thumbnailScale: 100,
  },
  playlist: {
    titleSize: 13,
    titleColor: "#e3eaf2",
    trackSize: 12.5,
    trackColor: "#c6d2e0",
    thumbnailScale: 100,
  },
};
const APPEARANCE_SCOPES: AppearanceScope[] = ["library", "playlist"];

interface ConfirmDialogState {
  title: string;
  message: string;
  detail?: string;
  note?: string;
  confirmLabel: string;
  cancelLabel: string;
  tone: "danger" | "normal";
  resolve: (confirmed: boolean) => void;
}

interface ConfirmOptions {
  title: string;
  message: string;
  detail?: string;
  note?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  tone?: "danger" | "normal";
}

/** Shows drive/UNC paths without the Windows verbatim (`\\?\`) prefix. */
function plainPath(path: string): string {
  if (path.startsWith("\\\\?\\UNC\\")) return `\\\\${path.slice(8)}`;
  if (path.startsWith("\\\\?\\")) return path.slice(4);
  return path;
}

function clampNumber(value: number, min: number, max: number, fallback: number): number {
  return Number.isFinite(value) ? Math.min(max, Math.max(min, value)) : fallback;
}

function sanitizeAppearance(settings: AppearanceSettings): AppearanceSettings {
  const hexColor = (value: string, fallback: string) =>
    /^#[0-9a-fA-F]{6}$/.test(value) ? value.toLowerCase() : fallback;
  return {
    titleSize: clampNumber(settings.titleSize, 10, 24, DEFAULT_APPEARANCE.library.titleSize),
    titleColor: hexColor(settings.titleColor, DEFAULT_APPEARANCE.library.titleColor),
    trackSize: clampNumber(settings.trackSize, 9, 22, DEFAULT_APPEARANCE.library.trackSize),
    trackColor: hexColor(settings.trackColor, DEFAULT_APPEARANCE.library.trackColor),
    thumbnailScale: clampNumber(
      settings.thumbnailScale,
      60,
      160,
      DEFAULT_APPEARANCE.library.thumbnailScale,
    ),
  };
}

const SORT_LABELS: Record<SortKey, string> = {
  title: "제목",
  artist: "아티스트",
  album: "앨범",
  duration: "시간",
  fileName: "파일명",
  folder: "폴더",
};

function emptyState(): PlayerState {
  return {
    stateSeq: 0,
    scanning: false,
    scanProgress: null,
    status: "stopped",
    currentTrack: null,
    currentIndex: null,
    queue: [],
    libraryTracks: [],
    volume: 0.7,
    sources: [],
    error: null,
    repeatMode: "off",
    shuffle: false,
    eqEnabled: false,
    eqGains: new Array(EQ_BANDS).fill(0),
    playlistView: "list",
    libraryView: "list",
    libraryWidth: 310,
    smartPlaylists: [],
    m3uPaths: [],
    customTemplates: [],
    activeSkin: "default",
    skins: [
      {
        id: "default",
        name: "Modern (기본)",
        author: "momsory",
        description: null,
        builtIn: true,
      },
    ],
    plugins: [],
    activeVisualizer: null,
    replayGain: "off",
    watchFolders: true,
    appearance: {
      library: { ...DEFAULT_APPEARANCE.library },
      playlist: { ...DEFAULT_APPEARANCE.playlist },
    },
    closeToTray: true,
    trackColors: {},
    portable: false,
    storageDir: null,
    confirmDelete: true,
    deleteToTrash: false,
    libraryHidden: false,
    playlistHidden: false,
    layout: defaultLayout(),
    libraryFolderOrder: [],
  };
}

class PlayerStore {
  state = $state<PlayerState>(emptyState());
  /** Position anchor sent by Rust: positionMs was valid at anchorAt (performance.now()). */
  position = $state<PositionUpdate>({ positionMs: 0, durationMs: 0 });
  anchorAt = $state(0);
  /** Local clock, ticked by requestAnimationFrame in App.svelte. */
  now = $state(0);
  /** Latest 32 spectrum band levels (0..1) streamed from Rust while playing. */
  spectrum = $state<number[]>(new Array(SPECTRUM_BANDS).fill(0));
  /** Latest stereo RMS meter levels `[left, right]` (0..1) streamed from Rust while playing. */
  levels = $state<[number, number]>([0, 0]);
  /** Bumped after cover files are written so CoverImage re-runs its loader. */
  coverRevision = $state(0);
  ready = $state(false);
  scanning = $state(false);
  dragActive = $state(false);
  /** Which pane the OS file drag is currently hovering: library / playlist. */
  dragTarget = $state<"library" | "playlist" | null>(null);
  /** True while dragging a library folder/track over the playlist panel (internal drag). */
  libraryDragActive = $state(false);
  eqOpen = $state(false);
  /** Transient success notice (e.g. "M3U 저장 완료"). */
  notice = $state<string | null>(null);
  /** Active declarative skin bundle; null means the built-in Modern UI. */
  skin = $state<SkinBundle | null>(null);
  /** Skin maker overlay visibility. */
  editorOpen = $state(false);
  /** Plugin manager overlay visibility. */
  pluginPanelOpen = $state(false);
  /** Auto-updater dialog visibility. */
  updaterOpen = $state(false);
  /** Options (settings) dialog visibility. */
  optionsOpen = $state(false);
  /** Color-change / delete popup opened by right-clicking a song row. */
  trackMenu = $state<{
    track: Track;
    index: number;
    x: number;
    y: number;
    source: "playlist" | "library";
  } | null>(null);
  /** Folder menu opened by right-clicking a library folder/thumbnail. */
  libraryFolderMenu = $state<{
    key: string;
    title: string;
    count: number;
    x: number;
    y: number;
  } | null>(null);
  /** Global layout preset popover request (opened by bar, overlay or skin button). */
  layoutMenuRequest = $state<{ x: number; y: number; seq: number } | null>(null);
  private layoutMenuSeq = 0;
  /** Global confirmation/alert dialog request (e.g. delete to Recycle Bin). */
  confirmDialog = $state<ConfirmDialogState | null>(null);
  /** JS source of the active visualizer plugin (null = built-in spectrum bars). */
  visualizerScript = $state<{ id: string; source: string } | null>(null);
  /** Analog VU meter skins/bundle when the built-in `vumeter` plugin is active. */
  vumeter = $state<VuMeterSkinsResponse | null>(null);
  /** OS login autostart registration (fetched from Rust; not part of PlayerState). */
  autostart = $state(false);

  private volumeBeforeMute: number | null = null;
  private volumeTimer: ReturnType<typeof setTimeout> | undefined;
  private eqTimer: ReturnType<typeof setTimeout> | undefined;
  private noticeTimer: ReturnType<typeof setTimeout> | undefined;
  private loadedSkinId: string | null = null;
  private skinRequest = 0;
  private loadedVisualizerId: string | null = null;
  private visualizerRequest = 0;
  private pluginParamsUntil = 0;
  private pluginParamTimers = new Map<string, ReturnType<typeof setTimeout>>();
  /** Highest stateSeq applied; guards against stale snapshots from interleaved replies/events. */
  private lastStateSeq = 0;
  /** Custom drag-region handling installed once (overrides Tauri's built-in listener). */
  private dragRegionsInstalled = false;
  /** True after the user asked to cancel the initial scan (drives the notice). */
  private scanCancelRequested = false;
  /** Ignore stale backend EQ echoes while the user is dragging / just changed gains. */
  private eqLocalUntil = 0;
  /** Debounced appearance updates (sliders/color pickers apply instantly, save after 90ms). */
  private appearanceTimers = new Map<AppearanceScope, ReturnType<typeof setTimeout>>();
  private appearancePending = new Map<AppearanceScope, AppearanceSettings>();
  private appearanceLocalUntil = new Map<AppearanceScope, number>();

  get durationMs(): number {
    const fromTrack = this.state.currentTrack?.durationMs ?? 0;
    return fromTrack > 0 ? fromTrack : this.position.durationMs;
  }

  /** Menu label when an enabled action plugin provides the cover finder. */
  get coverFinderMenuLabel(): string | null {
    const plugin = this.state.plugins.find(
      (item) => item.kind === "action" && item.action === "cover-finder" && item.enabled,
    );
    return plugin ? (plugin.menuLabel ?? plugin.name) : null;
  }

  get positionMs(): number {
    if (this.state.status === "playing") {
      const elapsed = Math.max(0, this.now - this.anchorAt);
      const target = this.position.positionMs + elapsed;
      const duration = this.durationMs;
      return duration > 0 ? Math.min(target, duration) : target;
    }
    return this.position.positionMs;
  }

  get progress(): number {
    const duration = this.durationMs;
    if (duration <= 0) return 0;
    return Math.min(1, Math.max(0, this.positionMs / duration));
  }

  applyState(next: PlayerState) {
    let incoming = next;
    // Events (tick loop) and command replies (get_state) can interleave: never let
    // an older snapshot overwrite a newer one (e.g. a drag event arriving after a sort).
    if (incoming.stateSeq > 0) {
      if (incoming.stateSeq < this.lastStateSeq) return;
      this.lastStateSeq = incoming.stateSeq;
    }
    // Optimistic EQ edits: keep local values until the backend has surely caught up.
    if (performance.now() < this.eqLocalUntil) {
      incoming = {
        ...incoming,
        eqGains: this.state.eqGains.slice(),
        eqEnabled: this.state.eqEnabled,
      };
    }
    // Optimistic appearance edits: keep local values until the backend caught up.
    {
      const now = performance.now();
      const merged = { ...incoming.appearance };
      let overridden = false;
      for (const scope of APPEARANCE_SCOPES) {
        if (
          this.appearancePending.has(scope) ||
          now < (this.appearanceLocalUntil.get(scope) ?? 0)
        ) {
          merged[scope] = this.state.appearance[scope];
          overridden = true;
        }
      }
      if (overridden) incoming = { ...incoming, appearance: merged };
    }
    // Optimistic plugin parameter edits: keep local slider values until echoed.
    if (performance.now() < this.pluginParamsUntil) {
      const localValues = new Map<string, Map<string, number>>();
      for (const plugin of this.state.plugins) {
        localValues.set(
          plugin.id,
          new Map(plugin.params.map((param) => [param.id, param.value])),
        );
      }
      incoming = {
        ...incoming,
        plugins: incoming.plugins.map((plugin) => {
          const local = localValues.get(plugin.id);
          if (!local || plugin.params.length === 0) return plugin;
          return {
            ...plugin,
            params: plugin.params.map((param) => ({
              ...param,
              value: local.get(param.id) ?? param.value,
            })),
          };
        }),
      };
    }

    // Player/playlist vertical sizes are locked (player natural height, playlist fills).
    incoming = { ...incoming, layout: normalizeLayout(incoming.layout) };
    const previous = this.state;
    const trackChanged = previous.currentTrack?.id !== incoming.currentTrack?.id;

    if (incoming.currentTrack === null) {
      this.position = { positionMs: 0, durationMs: 0 };
      this.anchorAt = performance.now();
      this.now = this.anchorAt;
    } else if (trackChanged) {
      this.position = { positionMs: 0, durationMs: incoming.currentTrack.durationMs };
      this.anchorAt = performance.now();
      this.now = this.anchorAt;
    } else if (previous.status !== incoming.status) {
      // Keep the visible position continuous across pause / resume.
      const current = this.positionMs;
      this.position = { ...this.position, positionMs: current };
      this.anchorAt = performance.now();
      this.now = this.anchorAt;
    }

    this.state = incoming;
    // The user cancelled the initial scan: report how many tracks were kept.
    if (this.scanCancelRequested && !incoming.scanning) {
      this.scanCancelRequested = false;
      this.showNotice(
        incoming.queue.length > 0
          ? `스캔을 취소했습니다 (${incoming.queue.length}곡 불러옴)`
          : "스캔을 취소했습니다",
      );
    } else if (!incoming.scanning) {
      this.scanCancelRequested = false;
    }
    if (incoming.activeSkin !== this.loadedSkinId) {
      void this.loadActiveSkin(incoming.activeSkin);
    }
    if (incoming.activeVisualizer !== this.loadedVisualizerId) {
      void this.loadVisualizer(incoming.activeVisualizer);
    }
  }

  private async loadVisualizer(id: string | null) {
    this.loadedVisualizerId = id;
    const request = ++this.visualizerRequest;
    this.visualizerScript = null;
    if (!id) {
      this.vumeter = null;
      return;
    }
    // Analog VU meter skins are rendered natively by VisualizerHost (not a JS Worker).
    const plugin = this.state.plugins.find((item) => item.id === id);
    if (plugin?.kind === "vumeter") {
      this.vumeter = null;
      try {
        const skins = await api.getVuMeterSkins(id);
        if (request !== this.visualizerRequest) return;
        this.vumeter = skins;
      } catch (error) {
        if (request !== this.visualizerRequest) return;
        this.vumeter = null;
        this.reportError(error);
      }
      return;
    }
    this.vumeter = null;
    try {
      const source = await api.getVisualizerScript(id);
      if (request !== this.visualizerRequest) return;
      this.visualizerScript = { id, source };
    } catch (error) {
      if (request !== this.visualizerRequest) return;
      this.visualizerScript = null;
      this.reportError(error);
    }
  }

  /** Re-reads the analog VU skin list/bundle from disk (e.g. when opening the meter menu). */
  async refreshVuMeterSkins() {
    const id = this.vumeter?.skins ? this.loadedVisualizerId : null;
    if (!id) return;
    const plugin = this.state.plugins.find((item) => item.id === id);
    if (plugin?.kind !== "vumeter") return;
    const request = this.visualizerRequest;
    try {
      const skins = await api.getVuMeterSkins(id);
      if (request !== this.visualizerRequest) return;
      this.vumeter = skins;
    } catch (error) {
      if (request !== this.visualizerRequest) return;
      this.reportError(error);
    }
  }

  /** Switches the analog VU meter skin and keeps the selection persisted in Rust. */
  async setVuMeterSkin(skinId: string) {
    const plugin = this.state.plugins.find((item) => item.id === this.loadedVisualizerId);
    if (plugin?.kind !== "vumeter") return;
    if (this.vumeter?.activeSkin === skinId) return;
    try {
      const bundle = await api.setVuMeterSkin(plugin.id, skinId);
      if (this.loadedVisualizerId !== plugin.id) return;
      this.vumeter = this.vumeter
        ? { ...this.vumeter, activeSkin: bundle.id, bundle }
        : { skins: [{ id: bundle.id, name: bundle.name, builtIn: false }], activeSkin: bundle.id, bundle };
    } catch (error) {
      this.reportError(error);
    }
  }

  setPluginParam(pluginId: string, paramId: string, value: number) {
    this.pluginParamsUntil = performance.now() + 600;
    this.state.plugins = this.state.plugins.map((plugin) =>
      plugin.id !== pluginId
        ? plugin
        : {
            ...plugin,
            params: plugin.params.map((param) =>
              param.id === paramId
                ? { ...param, value: Math.min(param.max, Math.max(param.min, value)) }
                : param,
            ),
          },
    );
    const key = `${pluginId}\u0000${paramId}`;
    const existing = this.pluginParamTimers.get(key);
    if (existing) clearTimeout(existing);
    this.pluginParamTimers.set(
      key,
      setTimeout(() => {
        this.pluginParamTimers.delete(key);
        api.setPluginParam(pluginId, paramId, value).catch((error) => this.reportError(error));
      }, 60),
    );
  }

  private async loadActiveSkin(id: string) {
    this.loadedSkinId = id;
    const request = ++this.skinRequest;
    try {
      // The built-in Modern UI renders through the exact same declarative
      // template that "Edit Modern" opens as Modern Copy, so editing and
      // saving without changes stays pixel/function identical.
      const bundleId = id === "default" ? "modern" : id;
      const bundle = await api.getSkinBundleFor(bundleId);
      if (request !== this.skinRequest) return;
      this.skin = bundle;
    } catch (error) {
      if (request !== this.skinRequest) return;
      this.skin = null;
      this.reportError(error);
    }
  }

  async setSkin(id: string) {
    if (this.state.activeSkin !== id) {
      try {
        await api.setSkin(id);
      } catch (error) {
        this.reportError(error);
      }
      await this.refreshState();
      return;
    }
    // Same id: re-fetch the bundle so edits saved in the skin maker (size,
    // containers, anchors, ...) show up immediately in the main renderer.
    await this.loadActiveSkin(id);
  }

  /**
   * Opens the Skin Maker in its own Tauri window (`skin-editor`) so the main
   * window stays visible with live palette preview. Falls back to the inline
   * overlay when the window API is unavailable (e.g. browser dev preview).
   */
  /** Moves a user skin folder to the Recycle Bin and refreshes the skin list. */
  async deleteSkin(id: string): Promise<boolean> {
    const name = this.state.skins.find((item) => item.id === id)?.name ?? id;
    try {
      const deleted = await api.deleteSkin(id);
      await this.refreshState();
      if (deleted) {
        this.showNotice(`스킨 '${name}'을(를) 휴지통으로 이동했습니다`);
      }
      return deleted;
    } catch (error) {
      this.reportError(error);
      return false;
    }
  }

  openSkinEditor() {
    void (async () => {
      try {
        await api.openSkinEditorWindow();
      } catch {
        this.editorOpen = true;
      }
    })();
  }

  closeSkinEditor() {
    this.editorOpen = false;
  }

  openPluginPanel() {
    this.pluginPanelOpen = true;
  }

  closePluginPanel() {
    this.pluginPanelOpen = false;
  }

  openUpdater() {
    this.updaterOpen = true;
  }

  closeUpdater() {
    this.updaterOpen = false;
  }

  openOptions() {
    this.optionsOpen = true;
  }

  closeOptions() {
    this.optionsOpen = false;
  }

  async setPluginEnabled(id: string, enabled: boolean) {
    this.state.plugins = this.state.plugins.map((plugin) =>
      plugin.id === id ? { ...plugin, enabled } : plugin,
    );
    try {
      await api.setPluginEnabled(id, enabled);
    } catch (error) {
      this.reportError(error);
    }
    await this.refreshState();
  }

  applyPosition(update: PositionUpdate) {
    this.position = update;
    this.anchorAt = performance.now();
    this.now = this.anchorAt;
  }

  async init() {
    this.installDragRegions();
    try {
      await api.onState((state) => this.applyState(state));
      await api.onPosition((update) => this.applyPosition(update));
      await api.onSpectrum((bands) => {
        if (Array.isArray(bands) && bands.length === SPECTRUM_BANDS) {
          this.spectrum = bands;
        }
      });
      await api.onLevels((levels) => {
        if (
          Array.isArray(levels) &&
          levels.length === 2 &&
          Number.isFinite(levels[0]) &&
          Number.isFinite(levels[1])
        ) {
          this.levels = [levels[0], levels[1]];
        }
      });

      // Native folder/file drag & drop: target pane decides library vs playlist.
      await getCurrentWebview().onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === "enter" || payload.type === "over") {
          this.dragActive = true;
          this.dragTarget = this.dropTargetAt(payload.position.x, payload.position.y);
        } else if (payload.type === "drop") {
          const target = this.dropTargetAt(payload.position.x, payload.position.y) ?? this.dragTarget;
          this.dragActive = false;
          this.dragTarget = null;
          if (payload.paths.length > 0) {
            if (target === "library") void this.addLibraryPaths(payload.paths);
            else if (target === "playlist") void this.addPlaylistPaths(payload.paths);
            else this.showNotice("음악 폴더/파일은 라이브러리 창 또는 재생목록 창 위에 놓아주세요");
          }
        } else if (payload.type === "leave") {
          this.dragActive = false;
          this.dragTarget = null;
        }
      });

      const state = await api.getState();
      this.applyState(state);
      try {
        this.autostart = await api.getAutostart();
      } catch {
        // OS autostart integration is optional; keep the toggle off on failure.
        this.autostart = false;
      }
      this.ready = true;
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Cancels the running initial background scan (partial tracks are kept). */
  async cancelScan() {
    if (!this.state.scanning) return;
    this.scanCancelRequested = true;
    try {
      const cancelled = await api.cancelScan();
      if (!cancelled) this.scanCancelRequested = false;
    } catch (error) {
      this.scanCancelRequested = false;
      this.reportError(error);
    }
  }

  /** Enables/disables launch at login (starts hidden in the tray). */
  async setAutostart(enabled: boolean) {
    const previous = this.autostart;
    this.autostart = enabled;
    try {
      this.autostart = await api.setAutostart(enabled);
      this.showNotice(
        this.autostart
          ? "로그인 시 자동 시작을 켰습니다 (트레이에서 시작)"
          : "로그인 시 자동 시작을 껐습니다",
      );
    } catch (error) {
      this.autostart = previous;
      this.reportError(error);
    }
  }

  /** Enables/disables watching source folders for added/removed files. */
  async setWatchFolders(enabled: boolean) {
    if (this.state.watchFolders === enabled) return;
    const previous = this.state.watchFolders;
    this.state.watchFolders = enabled;
    try {
      await api.setWatchFolders(enabled);
      this.showNotice(
        enabled ? "폴더 변경 감시를 켰습니다" : "폴더 변경 감시를 껐습니다",
      );
    } catch (error) {
      this.state.watchFolders = previous;
      this.reportError(error);
    }
  }

  /** Resolves the drop target pane from physical webview coordinates. */
  private dropTargetAt(physicalX: number, physicalY: number): "library" | "playlist" | null {
    const dpr = window.devicePixelRatio || 1;
    const element = document.elementFromPoint(physicalX / dpr, physicalY / dpr);
    if (element?.closest(".sidebar")) return "library";
    if (element?.closest(".playlist")) return "playlist";
    return null;
  }

  async chooseFolder() {
    try {
      const selected = await open({
        directory: true,
        multiple: true,
        title: "음악 폴더 추가",
      });
      const paths =
        typeof selected === "string"
          ? [selected]
          : Array.isArray(selected)
            ? selected
            : [];
      if (paths.length > 0) {
        await this.addLibraryPaths(paths);
      }
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Library pane drop / Options folder add: library only, never playlist. */
  async addLibraryPaths(paths: string[]) {
    if (paths.length === 0 || this.state.scanning || this.scanning) return;
    this.scanning = true;
    try {
      await api.addLibraryPaths(paths);
      const state = await api.getState();
      this.applyState(state);
    } catch (error) {
      this.reportError(error);
    } finally {
      this.scanning = false;
    }
  }

  /** Playlist pane drop: playlist queue only, never registers library sources. */
  async addPlaylistPaths(paths: string[]) {
    if (paths.length === 0 || this.state.scanning || this.scanning) return;
    this.scanning = true;
    try {
      await api.addPlaylistPaths(paths);
      const state = await api.getState();
      this.applyState(state);
    } catch (error) {
      this.reportError(error);
    } finally {
      this.scanning = false;
    }
  }

  /** Plays a library item; appends it to the playlist queue if not present yet. */
  async playLibraryTrack(track: Track) {
    try {
      await api.playLibraryPath(track.path);
    } catch (error) {
      this.reportError(error);
    }
  }

  async addPaths(paths: string[]) {
    if (paths.length === 0 || this.state.scanning || this.scanning) return;
    this.scanning = true;
    try {
      // Legacy combined add (sources + playlist); kept for compatibility.
      await api.addPaths(paths);
      const state = await api.getState();
      this.applyState(state);
    } catch (error) {
      this.reportError(error);
    } finally {
      this.scanning = false;
    }
  }

  async playIndex(index: number) {
    try {
      await api.playIndex(index);
    } catch (error) {
      this.reportError(error);
    }
  }

  async togglePlay() {
    try {
      await api.togglePause();
    } catch (error) {
      this.reportError(error);
    }
  }

  async next() {
    try {
      await api.nextTrack();
    } catch (error) {
      this.reportError(error);
    }
  }

  async prev() {
    try {
      await api.prevTrack();
    } catch (error) {
      this.reportError(error);
    }
  }

  async stop() {
    try {
      await api.stop();
    } catch (error) {
      this.reportError(error);
    }
  }

  async seek(positionMs: number) {
    const duration = this.durationMs;
    const target = Math.max(
      0,
      Math.round(duration > 0 ? Math.min(positionMs, duration) : positionMs),
    );
    // Optimistic anchor; Rust echoes the authoritative position right after the seek.
    this.position = { positionMs: target, durationMs: duration };
    this.anchorAt = performance.now();
    this.now = this.anchorAt;
    try {
      await api.seek(target);
    } catch (error) {
      this.reportError(error);
    }
  }

  setVolume(next: number) {
    const volume = Math.min(1, Math.max(0, next));
    this.state.volume = volume;
    clearTimeout(this.volumeTimer);
    this.volumeTimer = setTimeout(() => {
      api.setVolume(volume).catch((error) => this.reportError(error));
    }, 120);
  }

  /** Mutes at 0, or restores the last non-zero volume (70% when unknown). */
  toggleMute() {
    if (this.state.volume > 0) {
      this.volumeBeforeMute = this.state.volume;
      this.setVolume(0);
    } else {
      this.setVolume(this.volumeBeforeMute ?? 0.7);
    }
  }

  async cycleRepeat() {
    const order: RepeatMode[] = ["off", "all", "one"];
    const next = order[(order.indexOf(this.state.repeatMode) + 1) % order.length];
    this.state.repeatMode = next;
    try {
      await api.setRepeatMode(next);
    } catch (error) {
      this.reportError(error);
    }
  }

  async toggleShuffle() {
    const next = !this.state.shuffle;
    this.state.shuffle = next;
    try {
      await api.setShuffle(next);
    } catch (error) {
      this.reportError(error);
    }
  }

  async cycleReplayGain() {
    const order: ReplayGainMode[] = ["off", "track", "album"];
    const next = order[(order.indexOf(this.state.replayGain) + 1) % order.length];
    this.state.replayGain = next;
    try {
      await api.setReplayGainMode(next);
    } catch (error) {
      this.reportError(error);
    }
  }

  toggleEqPanel() {
    this.eqOpen = !this.eqOpen;
  }

  async setEqEnabled(enabled: boolean) {
    this.state.eqEnabled = enabled;
    this.eqLocalUntil = performance.now() + 500;
    try {
      await api.setEqEnabled(enabled);
    } catch (error) {
      this.reportError(error);
    }
  }

  setEqBand(index: number, gainDb: number) {
    if (index < 0 || index >= EQ_BANDS) return;
    const gains = this.state.eqGains.slice();
    gains[index] = Math.min(12, Math.max(-12, gainDb));
    this.state.eqGains = gains;
    this.eqLocalUntil = performance.now() + 700;
    this.queueEqSend(120);
  }

  applyEqPreset(gains: number[]) {
    this.state.eqGains = Array.from({ length: EQ_BANDS }, (_, index) =>
      Math.min(12, Math.max(-12, gains[index] ?? 0)),
    );
    this.eqLocalUntil = performance.now() + 700;
    this.queueEqSend(30);
  }

  async setPlaylistView(view: PlaylistView) {
    if (this.state.playlistView === view) return;
    this.state.playlistView = view;
    try {
      await api.setPlaylistView(view);
    } catch (error) {
      this.reportError(error);
    }
  }

  async setLibraryView(view: LibraryView) {
    if (this.state.libraryView === view) return;
    this.state.libraryView = view;
    try {
      await api.setLibraryView(view);
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Applies the layout tree optimistically and mirrors its legacy fields. */
  private applyLayout(layout: LayoutConfig) {
    const normalized = normalizeLayout(layout);
    const width = layoutLibraryWidth(normalized);
    this.state = {
      ...this.state,
      layout: normalized,
      ...(width !== null ? { libraryWidth: width } : {}),
      libraryHidden: findPanelHidden(normalized.root, "library"),
      playlistHidden: findPanelHidden(normalized.root, "playlist"),
    };
  }

  /** Persists a new layout tree (validated/clamped again by Rust). */
  async setLayout(layout: LayoutConfig) {
    const next = normalizeLayout(layout);
    const previous = this.state;
    if (JSON.stringify(previous.layout) === JSON.stringify(next)) return;
    this.applyLayout(next);
    try {
      await api.setLayout(next);
    } catch (error) {
      this.state = {
        ...this.state,
        layout: previous.layout,
        libraryWidth: previous.libraryWidth,
        libraryHidden: previous.libraryHidden,
        playlistHidden: previous.playlistHidden,
      };
      this.reportError(error);
    }
  }

  /** Switches to a preset arrangement, keeping hidden panels and tuned sizes. */
  async applyLayoutPreset(preset: string) {
    await this.setLayout(layoutForPreset(preset, this.state.layout));
  }

  /** Restores the default arrangement, sizes and visible panels. */
  async resetLayout() {
    await this.setLayout(defaultLayout(DEFAULT_LIBRARY_WIDTH, false, false));
  }

  /** Shows or hides one panel leaf inside the layout tree. */
  async setPanelHidden(panel: PanelId, hidden: boolean) {
    if (panel === "playlist" && hidden && !canHidePlaylist(this.state.layout)) return;
    if (findPanelHidden(this.state.layout.root, panel) === hidden) return;
    const root = setPanelHiddenInTree(this.state.layout.root, panel, hidden);
    await this.setLayout({ ...this.state.layout, root });
  }

  /** Persists the resized library pane width (220..560 px). */
  async setLibraryWidth(width: number) {
    if (!Number.isFinite(width)) return;
    const next = Math.round(Math.min(MAX_LIBRARY_WIDTH, Math.max(MIN_LIBRARY_WIDTH, width)));
    if (this.state.libraryWidth === next && layoutLibraryWidth(this.state.layout) === next) return;
    const root = setPanelSizeInTree(this.state.layout.root, "library", next);
    if (!root) return;
    await this.setLayout({ ...this.state.layout, root });
  }

  /**
   * Updates text size/color or thumbnail scale for the library or playlist
   * pane. The change is applied optimistically and persisted (debounced).
   */
  setAppearance(scope: AppearanceScope, patch: Partial<AppearanceSettings>) {
    const next = sanitizeAppearance({ ...this.state.appearance[scope], ...patch });
    this.state = {
      ...this.state,
      appearance: { ...this.state.appearance, [scope]: next },
    };
    this.appearancePending.set(scope, next);
    this.appearanceLocalUntil.set(scope, performance.now() + 1500);
    const existing = this.appearanceTimers.get(scope);
    if (existing) clearTimeout(existing);
    this.appearanceTimers.set(
      scope,
      setTimeout(async () => {
        const payload = this.appearancePending.get(scope);
        if (!payload) return;
        this.appearancePending.delete(scope);
        try {
          await api.setAppearance(scope, payload);
          if (!this.appearancePending.has(scope)) {
            this.appearanceLocalUntil.set(
              scope,
              Math.max(this.appearanceLocalUntil.get(scope) ?? 0, performance.now() + 120),
            );
          }
        } catch (error) {
          this.appearancePending.delete(scope);
          this.appearanceLocalUntil.delete(scope);
          this.reportError(error);
          await this.refreshState();
        }
      }, 90),
    );
  }

  /** Restores default appearance for one pane, or both when omitted. */
  resetAppearance(scope?: AppearanceScope) {
    const scopes = scope ? [scope] : APPEARANCE_SCOPES;
    for (const id of scopes) this.setAppearance(id, { ...DEFAULT_APPEARANCE[id] });
  }

  /** Restores a single appearance field (e.g. double-click on a slider) to default. */
  resetAppearanceField(scope: AppearanceScope, field: keyof AppearanceSettings) {
    this.setAppearance(scope, {
      [field]: DEFAULT_APPEARANCE[scope][field],
    } as Partial<AppearanceSettings>);
  }

  /**
   * Window dragging / double-click maximize for every `[data-tauri-drag-region]`
   * element (capture phase, so Tauri's built-in script does not also run).
   *
   * The built-in handler ignores mousedown events with `detail >= 3` (which is
   * what the next press gets right after a double-click) and tries to start a
   * drag on the first click of a double-click while maximized, which left the
   * window undraggable after double-click maximize → double-click restore.
   * Here exactly `detail === 2` toggles maximize; every other press starts a
   * drag unless the window is currently maximized (so the second click of a
   * double-click can restore it cleanly).
   */
  private installDragRegions() {
    if (this.dragRegionsInstalled) return;
    this.dragRegionsInstalled = true;
    const clickable =
      "button, a, input, select, textarea, label, summary, [contenteditable='true'], " +
      "[role='button'], [role='link'], [role='menuitem'], [role='tab'], " +
      "[role='checkbox'], [role='radio'], [role='switch'], [role='slider']";
    window.addEventListener(
      "mousedown",
      (event) => {
        if (event.button !== 0) return;
        const target = event.target;
        if (!(target instanceof Element)) return;
        if (target.closest(clickable)) return;
        const region = target.closest("[data-tauri-drag-region]");
        if (!region || region.getAttribute("data-tauri-drag-region") === "false") return;
        event.preventDefault();
        event.stopImmediatePropagation();
        const win = getCurrentWindow();
        if (event.detail === 2) {
          void win.toggleMaximize().catch(() => {});
          return;
        }
        void (async () => {
          try {
            if (await win.isMaximized()) return;
            await win.startDragging();
          } catch {
            // Window API is unavailable outside the Tauri shell.
          }
        })();
      },
      true,
    );
  }

  /** Opens the song color/delete menu at the pointer (clamped inside the viewport). */
  openTrackMenu(
    event: MouseEvent,
    track: Track,
    index?: number,
    source: "playlist" | "library" = "playlist",
  ) {
    event.preventDefault();
    event.stopPropagation();
    const width = 236;
    const height = this.coverFinderMenuLabel ? 289 : 252;
    const x = Math.max(8, Math.min(event.clientX, window.innerWidth - width - 8));
    const y = Math.max(8, Math.min(event.clientY, window.innerHeight - height - 8));
    const resolved =
      index !== undefined && index >= 0 && index < this.state.queue.length
        ? index
        : this.state.queue.findIndex((item) => item.id === track.id);
    this.libraryFolderMenu = null;
    this.trackMenu = { track, index: resolved, x, y, source };
  }

  closeTrackMenu() {
    this.trackMenu = null;
  }

  /** Opens the library folder context menu at the pointer (clamped inside the viewport). */
  openLibraryFolderMenu(
    event: MouseEvent,
    group: { key: string; title: string; count: number },
  ) {
    event.preventDefault();
    event.stopPropagation();
    const width = 228;
    const height = 148;
    const x = Math.max(8, Math.min(event.clientX, window.innerWidth - width - 8));
    const y = Math.max(8, Math.min(event.clientY, window.innerHeight - height - 8));
    this.trackMenu = null;
    this.libraryFolderMenu = { ...group, x, y };
  }

  closeLibraryFolderMenu() {
    this.libraryFolderMenu = null;
  }

  /**
   * Runs the enabled album-cover-finder action plugin for one queue track:
   * backend searches iTunes, saves cover.jpg/png next to the file, refreshes
   * queue cover paths, then the cover cache is invalidated so artwork updates.
   */
  async findCoverForTrack(track: Track) {
    this.state.error = null;
    try {
      const result = await api.findCoverForTrack(track.id);
      await this.refreshState();
      invalidateCover(result.coverPath);
      this.coverRevision += 1;
      const album = result.matchedAlbum.trim() || track.album || track.title;
      const artist = result.matchedArtist.trim();
      const label = artist ? `${album} · ${artist}` : album;
      this.showNotice(
        `${label} 커버를 찾았습니다 (${result.updatedTracks}곡 적용 · ${result.provider})`,
      );
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Sets or clears one track's custom row background color (persisted). */
  async setTrackColor(trackId: string, color: string | null) {
    const previous = this.state.trackColors;
    const normalized = color ? color.toLowerCase() : null;
    const next = { ...previous };
    if (normalized) next[trackId] = normalized;
    else delete next[trackId];
    this.state = { ...this.state, trackColors: next };
    try {
      await api.setTrackColor(trackId, normalized);
    } catch (error) {
      this.state = { ...this.state, trackColors: previous };
      this.reportError(error);
      await this.refreshState();
    }
  }

  /**
   * "종료 시 트레이": on = closing hides the window to the tray (tray 종료
   * still quits); off = the tray icon is removed and closing exits the app.
   */
  async setCloseToTray(enabled: boolean) {
    if (this.state.closeToTray === enabled) return;
    const previous = this.state.closeToTray;
    this.state.closeToTray = enabled;
    try {
      await api.setCloseToTray(enabled);
      this.showNotice(
        enabled
          ? "종료 시 트레이를 켰습니다 · 창을 닫으면 트레이에 남습니다"
          : "종료 시 트레이를 껐습니다 · 창을 닫으면 바로 종료합니다",
      );
    } catch (error) {
      this.state.closeToTray = previous;
      this.reportError(error);
    }
  }

  dismissError() {
    this.state.error = null;
    api.clearError().catch(() => {});
  }

  /** "삭제 시 확인": on = show a confirmation message before deleting. */
  async setConfirmDelete(enabled: boolean) {
    if (this.state.confirmDelete === enabled) return;
    const previous = this.state.confirmDelete;
    this.state.confirmDelete = enabled;
    try {
      await api.setConfirmDelete(enabled);
      this.showNotice(
        enabled
          ? "삭제 시 확인을 켰습니다 · 삭제 전에 확인 메시지가 표시됩니다"
          : "삭제 시 확인을 껐습니다 · 확인 없이 바로 삭제합니다",
      );
    } catch (error) {
      this.state.confirmDelete = previous;
      this.reportError(error);
    }
  }

  /** "삭제 시 휴지통으로 이동": off (default) = list only, on = Recycle Bin. */
  async setDeleteToTrash(enabled: boolean) {
    if (this.state.deleteToTrash === enabled) return;
    const previous = this.state.deleteToTrash;
    this.state.deleteToTrash = enabled;
    try {
      await api.setDeleteToTrash(enabled);
      this.showNotice(
        enabled
          ? "삭제 시 휴지통으로 이동을 켰습니다 · 삭제하면 실제 파일이 휴지통으로 이동합니다"
          : "삭제 시 휴지통으로 이동을 껐습니다 · 삭제하면 재생목록에서만 제거됩니다",
      );
    } catch (error) {
      this.state.deleteToTrash = previous;
      this.reportError(error);
    }
  }

  /** Minimize the borderless window via the custom title controls. */
  async minimizeWindow() {
    try {
      await getCurrentWindow().minimize();
    } catch {
      // Window API is unavailable outside the Tauri shell.
    }
  }

  /** Close the window (respects the 종료 시 트레이 setting in Rust). */
  async closeWindow() {
    try {
      await getCurrentWindow().close();
    } catch {
      // Closing goes through the native close handler.
    }
  }

  /** Opens the shared confirmation dialog and resolves with the user's choice. */
  askConfirm(options: ConfirmOptions): Promise<boolean> {
    if (this.confirmDialog) {
      const pending = this.confirmDialog;
      this.confirmDialog = null;
      pending.resolve(false);
    }
    return new Promise((resolve) => {
      this.confirmDialog = {
        title: options.title,
        message: options.message,
        detail: options.detail,
        note: options.note,
        confirmLabel: options.confirmLabel ?? "확인",
        cancelLabel: options.cancelLabel ?? "취소",
        tone: options.tone ?? "danger",
        resolve,
      };
    });
  }

  resolveConfirm(confirmed: boolean) {
    const dialog = this.confirmDialog;
    if (!dialog) return;
    this.confirmDialog = null;
    dialog.resolve(confirmed);
  }

  /**
   * Moves settings.json + library-index.sqlite3 next to the executable
   * (portable) or back to the app-data folder. Skins/plugins stay in AppData.
   */
  async setPortableStorage(enabled: boolean) {
    if (this.state.portable === enabled) return;
    const previous = { portable: this.state.portable, storageDir: this.state.storageDir };
    this.state.portable = enabled;
    try {
      await api.setPortableStorage(enabled);
      await this.refreshState();
      this.showNotice(
        enabled
          ? "설정과 라이브러리를 실행 파일 폴더에 저장합니다"
          : "설정과 라이브러리를 앱 데이터 폴더에 저장합니다",
      );
    } catch (error) {
      this.state.portable = previous.portable;
      this.state.storageDir = previous.storageDir;
      this.reportError(error);
    }
  }

  /**
   * Deletes a song: shows the confirmation message when "삭제 시 확인" is on,
   * then removes it from the playlist and/or moves the file to the Recycle Bin
   * according to "삭제 시 휴지통으로 이동".
   */
  async promptDeleteTrack(track: Track | null | undefined, index: number | null) {
    if (!track || index === null || index < 0 || index >= this.state.queue.length) return;
    const toTrash = this.state.deleteToTrash;
    if (this.state.confirmDelete) {
      const ok = await this.askConfirm({
        title: "곡 삭제",
        message: toTrash
          ? `“${track.title}” 곡 파일을 삭제할까요?`
          : `“${track.title}” 곡을 재생목록에서 삭제할까요?`,
        detail: track.relativePath,
        note: toTrash
          ? "Windows 휴지통으로 이동하며, 휴지통에서 복원할 수 있습니다."
          : "파일은 삭제되지 않고 재생목록에서만 제거됩니다.",
        confirmLabel: "삭제",
        cancelLabel: "취소",
        tone: "danger",
      });
      if (!ok) return;
    }
    await this.deleteTrack(index);
  }

  /** Deletes a folder group (same confirm/Recycle Bin settings as songs). */
  async promptDeleteFolder(group: { key: string; title: string; count: number }) {
    const toTrash = this.state.deleteToTrash;
    if (this.state.confirmDelete) {
      const ok = await this.askConfirm({
        title: "폴더 삭제",
        message: toTrash
          ? `“${group.title}” 폴더의 ${group.count}곡 파일을 삭제할까요?`
          : `“${group.title}” 폴더의 ${group.count}곡을 재생목록에서 삭제할까요?`,
        detail: plainPath(group.key),
        note: toTrash
          ? "Windows 휴지통으로 이동하며, 휴지통에서 복원할 수 있습니다."
          : "파일은 삭제되지 않고 재생목록에서만 제거됩니다.",
        confirmLabel: "삭제",
        cancelLabel: "취소",
        tone: "danger",
      });
      if (!ok) return;
    }
    await this.deleteFolder(group.key, group.title);
  }

  /** Removes a queued track (list only) or moves its file to the Recycle Bin. */
  async deleteTrack(index: number) {
    const toTrash = this.state.deleteToTrash;
    const title = this.state.queue[index]?.title ?? "곡";
    try {
      await api.deleteTrack(index, toTrash);
      await this.refreshState();
      this.showNotice(
        toTrash
          ? `휴지통으로 이동: ${title}`
          : `재생목록에서 삭제: ${title}`,
      );
    } catch (error) {
      this.reportError(error);
      await this.refreshState();
    }
  }

  /** Deletes every track of a folder group (list only, or files to Recycle Bin). */
  async deleteFolder(folderKey: string, title: string) {
    const toTrash = this.state.deleteToTrash;
    try {
      const removed = await api.deleteFolder(folderKey, toTrash);
      await this.refreshState();
      if (removed > 0) {
        this.showNotice(
          toTrash
            ? `휴지통으로 이동: ${title} (${removed}곡)`
            : `재생목록에서 삭제: ${title} (${removed}곡)`,
        );
      }
    } catch (error) {
      this.reportError(error);
      await this.refreshState();
    }
  }

  /** Library -> playlist drag: appends library folder/track to the playlist only. */
  async addLibraryToPlaylist(paths: string[], label?: string) {
    if (paths.length === 0) return;
    try {
      const added = await api.addLibraryPathsToPlaylist(paths);
      await this.refreshState();
      if (added > 0) {
        const suffix = added > 1 ? ` (${added}곡)` : "";
        this.showNotice(`재생목록에 추가: ${label ?? "라이브러리"}${suffix}`);
      } else {
        this.showNotice(
          label ? `이미 재생목록에 있습니다: ${label}` : "이미 재생목록에 있는 곡입니다",
        );
      }
    } catch (error) {
      this.reportError(error);
      await this.refreshState();
    }
  }

  /** Deletes a library track: list-only hides it from the library; trash removes the file. */
  async promptDeleteLibraryTrack(track: Track | null | undefined) {
    if (!track) return;
    const toTrash = this.state.deleteToTrash;
    if (this.state.confirmDelete) {
      const ok = await this.askConfirm({
        title: "곡 삭제",
        message: toTrash
          ? `“${track.title}” 곡 파일을 삭제할까요?`
          : `“${track.title}” 곡을 라이브러리에서 삭제할까요?`,
        detail: track.relativePath,
        note: toTrash
          ? "Windows 휴지통으로 이동하며, 휴지통에서 복원할 수 있습니다."
          : "파일은 삭제되지 않고 라이브러리에서만 제외됩니다. 재생목록은 유지됩니다.",
        confirmLabel: "삭제",
        cancelLabel: "취소",
        tone: "danger",
      });
      if (!ok) return;
    }
    await this.deleteLibraryTrack(track);
  }

  async deleteLibraryTrack(track: Track) {
    const toTrash = this.state.deleteToTrash;
    try {
      await api.deleteLibraryTrack(track.path, toTrash);
      await this.refreshState();
      this.showNotice(
        toTrash
          ? `휴지통으로 이동: ${track.title}`
          : `라이브러리에서 삭제: ${track.title}`,
      );
    } catch (error) {
      this.reportError(error);
      await this.refreshState();
    }
  }

  /** Deletes a library folder group (list-only hides from library; trash moves files). */
  async promptDeleteLibraryFolder(group: { key: string; title: string; count: number }) {
    const toTrash = this.state.deleteToTrash;
    if (this.state.confirmDelete) {
      const ok = await this.askConfirm({
        title: "폴더 삭제",
        message: toTrash
          ? `“${group.title}” 폴더의 ${group.count}곡 파일을 삭제할까요?`
          : `“${group.title}” 폴더의 ${group.count}곡을 라이브러리에서 삭제할까요?`,
        detail: plainPath(group.key),
        note: toTrash
          ? "Windows 휴지통으로 이동하며, 휴지통에서 복원할 수 있습니다. 재생목록의 해당 곡도 함께 제거됩니다."
          : "파일은 삭제되지 않고 라이브러리에서만 제외됩니다. 재생목록은 유지됩니다.",
        confirmLabel: "삭제",
        cancelLabel: "취소",
        tone: "danger",
      });
      if (!ok) return;
    }
    await this.deleteLibraryFolder(group.key, group.title);
  }

  async deleteLibraryFolder(folderKey: string, title: string) {
    const toTrash = this.state.deleteToTrash;
    try {
      const removed = await api.deleteLibraryFolder(folderKey, toTrash);
      await this.refreshState();
      if (removed > 0) {
        this.showNotice(
          toTrash
            ? `휴지통으로 이동: ${title} (${removed}곡)`
            : `라이브러리에서 삭제: ${title} (${removed}곡)`,
        );
      }
    } catch (error) {
      this.reportError(error);
      await this.refreshState();
    }
  }

  /** Removes a configured music folder/file source and all of its tracks. */
  async removeSource(path: string) {
    try {
      await api.removeSource(path);
      await this.refreshState();
    } catch (error) {
      this.reportError(error);
    }
  }

  /**
   * Moves a queue entry (from -> to, both final queue indices).
   * Applied optimistically so drag & drop feels instant; Rust confirms via state event.
   */
  async moveTrack(from: number, to: number) {
    const queue = this.state.queue.slice();
    if (
      from === to ||
      from < 0 ||
      to < 0 ||
      from >= queue.length ||
      to >= queue.length
    ) {
      return;
    }
    const [moved] = queue.splice(from, 1);
    queue.splice(to, 0, moved);

    let current = this.state.currentIndex;
    if (current !== null) {
      if (current === from) current = to;
      else if (from < current && to >= current) current -= 1;
      else if (from > current && to <= current) current += 1;
    }
    this.state = {
      ...this.state,
      queue,
      currentIndex: current,
      currentTrack: current !== null ? (queue[current] ?? null) : null,
    };

    try {
      await api.moveTrack(from, to);
    } catch (error) {
      this.reportError(error);
      await this.refreshState();
    }
  }

  /**
   * Moves a folder group (all tracks of the folder, keeping their relative
   * order) before/after another folder group. Applied optimistically; Rust
   * rebuilds the queue, follows the current track and persists the order.
   */
  async moveFolder(folderKey: string, targetKey: string, after: boolean) {
    if (folderKey === targetKey) return;
    const queue = this.state.queue;
    const order: string[] = [];
    for (const track of queue) {
      if (!order.includes(track.folderKey)) order.push(track.folderKey);
    }
    const fromPos = order.indexOf(folderKey);
    if (fromPos < 0 || !order.includes(targetKey)) return;
    const moved = order.splice(fromPos, 1)[0];
    const targetPos = order.indexOf(targetKey);
    const insertAt = after ? targetPos + 1 : targetPos;
    if (insertAt === fromPos) {
      order.splice(fromPos, 0, moved);
      return;
    }
    order.splice(insertAt, 0, moved);

    const currentId = this.state.currentTrack?.id ?? null;
    const buckets = new Map<string, Track[]>();
    for (const key of order) buckets.set(key, []);
    for (const track of queue) {
      const bucket = buckets.get(track.folderKey);
      if (bucket) bucket.push(track);
      else buckets.set(track.folderKey, [track]);
    }
    const nextQueue: Track[] = [];
    for (const key of order) nextQueue.push(...(buckets.get(key) ?? []));
    const nextCurrent =
      currentId === null ? -1 : nextQueue.findIndex((track) => track.id === currentId);
    this.state = {
      ...this.state,
      queue: nextQueue,
      currentIndex: nextCurrent >= 0 ? nextCurrent : this.state.currentIndex,
      currentTrack:
        nextCurrent >= 0 ? (nextQueue[nextCurrent] ?? null) : this.state.currentTrack,
    };
    try {
      await api.moveFolder(folderKey, targetKey, after);
    } catch (error) {
      this.reportError(error);
      await this.refreshState();
    }
  }

  /** Distinct folder keys currently present in the library catalog, in catalog order. */
  private libraryFolderKeys(): string[] {
    const keys: string[] = [];
    for (const track of this.state.libraryTracks) {
      if (!keys.some((key) => key.toLowerCase() === track.folderKey.toLowerCase())) {
        keys.push(track.folderKey);
      }
    }
    return keys;
  }

  /** Library folder order normalized against the current library folders. */
  private effectiveLibraryFolderOrder(): string[] {
    const libraryKeys = this.libraryFolderKeys();
    const result: string[] = [];
    for (const saved of this.state.libraryFolderOrder) {
      const canonical = libraryKeys.find((key) => key.toLowerCase() === saved.toLowerCase());
      if (canonical && !result.some((key) => key.toLowerCase() === canonical.toLowerCase())) {
        result.push(canonical);
      }
    }
    for (const key of libraryKeys) {
      if (!result.some((existing) => existing.toLowerCase() === key.toLowerCase())) {
        result.push(key);
      }
    }
    return result;
  }

  /**
   * Moves a folder in the library sidebar only. Independent from the playlist
   * queue order: does not touch queue/trackOrder or playlist folder groups.
   */
  async moveLibraryFolder(folderKey: string, targetKey: string, after: boolean) {
    if (folderKey.toLowerCase() === targetKey.toLowerCase()) return;
    const order = this.effectiveLibraryFolderOrder();
    const fromPos = order.findIndex((key) => key.toLowerCase() === folderKey.toLowerCase());
    if (fromPos < 0 || !order.some((key) => key.toLowerCase() === targetKey.toLowerCase())) return;
    const next = order.slice();
    const [moved] = next.splice(fromPos, 1);
    let targetPos = next.findIndex((key) => key.toLowerCase() === targetKey.toLowerCase());
    if (targetPos < 0) return;
    const insertAt = after ? targetPos + 1 : targetPos;
    if (insertAt === fromPos) return;
    next.splice(insertAt, 0, moved);
    const previous = this.state.libraryFolderOrder;
    this.state = { ...this.state, libraryFolderOrder: next };
    try {
      await api.setLibraryFolderOrder(next);
    } catch (error) {
      this.state = { ...this.state, libraryFolderOrder: previous };
      this.reportError(error);
      await this.refreshState();
    }
  }

  /** Removes every configured source and queued track (files stay on disk). */
  async removeAllSources(): Promise<boolean> {
    try {
      const count = await api.removeAllSources();
      await this.refreshState();
      this.showNotice(
        count > 0 ? `음악 폴더를 모두 제거했습니다 (${count}곡)` : "음악 폴더를 모두 제거했습니다",
      );
      return true;
    } catch (error) {
      this.reportError(error);
      return false;
    }
  }

  /** Opens Explorer with the track's folder and highlights the file. */
  async revealInExplorer(track: Track) {
    try {
      await api.revealInExplorer(track.path);
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Shows or hides the library sidebar (optimistic + persisted in layout). */
  async setLibraryHidden(hidden: boolean) {
    await this.setPanelHidden("library", hidden);
  }

  /** Shows or hides the playlist panel (optimistic + persisted in layout). */
  async setPlaylistHidden(hidden: boolean) {
    await this.setPanelHidden("playlist", hidden);
  }

  /** Opens the global layout preset menu anchored at a screen point. */
  requestLayoutMenu(x: number, y: number) {
    this.layoutMenuRequest = { x, y, seq: ++this.layoutMenuSeq };
  }

  closeLayoutMenu() {
    if (this.layoutMenuRequest) this.layoutMenuRequest = null;
  }

  /** Sorts the whole queue in Rust and shows a confirmation toast. */
  async sortQueue(key: SortKey, descending: boolean) {
    try {
      await api.sortQueue(key, descending);
      await this.refreshState();
      this.showNotice(
        `재생목록 정렬: ${SORT_LABELS[key]} ${descending ? "내림차순 ↓" : "오름차순 ↑"}`,
      );
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Runs the advanced search query in Rust; resolves to matching queue indices. */
  async searchQueue(query: string): Promise<number[]> {
    try {
      return await api.searchTracks(query);
    } catch (error) {
      this.reportError(error);
      return [];
    }
  }

  /** Saves (or overwrites) the current search query as a named smart playlist. */
  async saveSmartPlaylist(name: string, query: string): Promise<boolean> {
    try {
      const updated = await api.saveSmartPlaylist(name, query);
      this.state = { ...this.state, smartPlaylists: updated };
      this.showNotice(`스마트 재생목록 저장: ${name.trim()}`);
      return true;
    } catch (error) {
      this.reportError(error);
      return false;
    }
  }

  async deleteSmartPlaylist(name: string) {
    try {
      await api.deleteSmartPlaylist(name);
      this.state = {
        ...this.state,
        smartPlaylists: this.state.smartPlaylists.filter(
          (item) => item.name.toLowerCase() !== name.toLowerCase(),
        ),
      };
      this.showNotice(`스마트 재생목록 삭제: ${name}`);
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Re-checks remembered M3U files, dropping ones that disappeared on disk. */
  async syncM3uPaths() {
    try {
      await api.syncM3uPaths();
      await this.refreshState();
    } catch (error) {
      this.reportError(error);
    }
  }

  async saveM3u() {
    if (this.state.queue.length === 0) {
      this.showNotice("저장할 곡이 없습니다");
      return;
    }
    try {
      const path = await save({
        title: "M3U로 재생목록 저장",
        defaultPath: "momsory-playlist.m3u",
        filters: [{ name: "M3U 재생목록", extensions: ["m3u", "m3u8"] }],
      });
      if (!path) return;
      const count = await api.exportM3u(path);
      await this.refreshState();
      this.showNotice(`M3U 저장 완료 · ${count}곡`);
    } catch (error) {
      this.reportError(error);
    }
  }

  private async loadM3u(path: string) {
    const added = await api.importM3u(path);
    await this.refreshState();
    this.showNotice(
      added.length > 0
        ? `M3U에서 ${added.length}곡 추가`
        : "추가할 곡이 없습니다 (이미 재생목록에 있거나 파일을 찾을 수 없음)",
    );
  }

  async importM3u() {
    try {
      const path = await open({
        title: "M3U 파일 불러오기",
        multiple: false,
        filters: [{ name: "M3U 재생목록", extensions: ["m3u", "m3u8"] }],
      });
      if (typeof path !== "string" || path.length === 0) return;
      await this.loadM3u(path);
    } catch (error) {
      this.reportError(error);
    }
  }

  /** Opens one entry from the playlist menu's remembered M3U file list. */
  async openM3uPath(path: string) {
    try {
      await this.loadM3u(path);
    } catch (error) {
      await this.syncM3uPaths();
      this.reportError(error);
    }
  }

  async refreshState() {
    try {
      const state = await api.getState();
      this.applyState(state);
    } catch (error) {
      this.reportError(error);
    }
  }

  showNotice(text: string) {
    this.notice = text;
    clearTimeout(this.noticeTimer);
    this.noticeTimer = setTimeout(() => {
      this.notice = null;
    }, 2800);
  }

  private queueEqSend(delay: number) {
    clearTimeout(this.eqTimer);
    this.eqTimer = setTimeout(() => {
      const gains = this.state.eqGains.slice();
      api.setEqGains(gains).catch((error) => this.reportError(error));
    }, delay);
  }

  private reportError(error: unknown) {
    this.state.error = error instanceof Error ? error.message : String(error);
  }
}

export const player = new PlayerStore();
